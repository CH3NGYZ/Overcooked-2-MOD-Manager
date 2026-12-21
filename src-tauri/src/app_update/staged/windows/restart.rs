use super::{installer, installer_directory, lock_file, payload::Payload, retry_io, target, wide};
use crate::app_update::receipt::{Attempt, Outcome};
use crate::app_update::recovery_links::OFFICIAL_WEBSITE;
use crate::app_update::staged::native_message as message;
use crate::elevation::{owned_handle, raw};
use crate::manager_data::native_notice_language;
use crate::shell_open::{self, WebPageKind};
use std::ffi::OsStr;
use std::io;
use std::os::windows::io::OwnedHandle;
use std::path::Path;
use std::process::Command;
use std::ptr::null_mut;
use winapi::shared::winerror::WAIT_TIMEOUT;
use winapi::um::processthreadsapi::{
    GetExitCodeProcess, OpenProcessToken, PROCESS_INFORMATION, STARTUPINFOW,
};
use winapi::um::securitybaseapi::{DuplicateTokenEx, ImpersonateLoggedOnUser, RevertToSelf};
use winapi::um::synchapi::WaitForSingleObject;
use winapi::um::userenv::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use winapi::um::winbase::{CREATE_UNICODE_ENVIRONMENT, CreateProcessWithTokenW, WAIT_OBJECT_0};
use winapi::um::winnt::{
    SecurityImpersonation, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary,
};
use winapi::um::winuser::{MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MessageBoxW};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_ERROR_ICON, TDCBF_CLOSE_BUTTON,
    TaskDialogIndirect,
};
use windows::core::PCWSTR;

const WEBSITE_BUTTON: i32 = 100;

pub(super) fn should_reopen(attempt: &Attempt, elevated: bool) -> bool {
    attempt.restart && (!elevated || attempt.ordinary_attempt.is_some())
}

pub(super) fn after_install(
    attempt: &Attempt,
    outcome: Outcome,
    payload: Option<&Payload>,
    elevated: bool,
    original: Result<Option<&Original>, &str>,
    record: &impl Fn(Outcome) -> Result<(), String>,
) -> Result<(), String> {
    match outcome {
        Outcome::RebootRequired => {
            let locale = native_notice_language(None);
            show_notice(
                message("rebootRequired", &locale),
                MB_OK | MB_ICONINFORMATION,
            );
            return Ok(());
        }
        Outcome::Failed => {
            offer_manual_update(attempt, None, elevated);
            return Err("update.installFailed".into());
        }
        Outcome::Installed if !should_reopen(attempt, elevated) => {
            let locale = native_notice_language(None);
            let path = crate::display_path::display_path(&attempt.destination);
            show_notice(
                &message("adminInstalled", &locale).replace("{path}", &path),
                MB_OK | MB_ICONINFORMATION,
            );
            return Ok(());
        }
        Outcome::Installed => {}
        _ => return Ok(()),
    }
    let result = original.map_err(str::to_owned).and_then(|original| {
        if elevated && original.is_none() {
            return Err("Original user token unavailable".into());
        }
        restart_verified(&attempt.destination, &attempt.version, payload, original)
    });
    let Err(error) = result else {
        if attempt.source != attempt.destination {
            let locale = native_notice_language(None);
            let path = crate::display_path::display_path(&attempt.destination);
            show_notice(
                &message("repairInstalled", &locale).replace("{path}", &path),
                MB_OK | MB_ICONINFORMATION,
            );
        }
        return Ok(());
    };
    let receipt_error = record(Outcome::RestartFailed).err();
    installer::write_diagnostic(
        attempt,
        "windows-restart-result.txt",
        &format!("outcome={outcome:?} launch_error={error} receipt_error={receipt_error:?}"),
    );
    let locale = native_notice_language(None);
    let path = crate::display_path::display_path(&attempt.destination);
    show_notice(
        &message("restartFailed", &locale).replace("{reason}", &format!("{path}\n{error}")),
        MB_OK | MB_ICONINFORMATION,
    );
    Err(error)
}

fn restart_verified(
    path: &Path,
    version: &str,
    payload: Option<&Payload>,
    original: Option<&Original>,
) -> Result<(), String> {
    let directory = installer_directory(path)?;
    let _locked = retry_io(|| match payload {
        Some(payload) => payload.verify_installed(path),
        None => lock_file(path),
    })
    .map_err(|error| error.to_string())?;
    if !target::manager_image(path, version) {
        return Err(format!("Program does not match expected version {version}"));
    }
    let process = if let Some(original) = original {
        retry_io(|| original.launch(path))
    } else {
        super::ensure_process(false)?;
        retry_io(|| Command::new(path).current_dir(directory).spawn()).map(OwnedHandle::from)
    }
    .map_err(|error| error.to_string())?;
    match unsafe { WaitForSingleObject(raw(&process), 1000) } {
        WAIT_TIMEOUT => Ok(()),
        WAIT_OBJECT_0 => {
            let mut code = 0;
            if unsafe { GetExitCodeProcess(raw(&process), &mut code) } == 0 {
                return Err(io::Error::last_os_error().to_string());
            }
            Err(format!("Manager exited during startup: {code}"))
        }
        _ => Err(io::Error::last_os_error().to_string()),
    }
}

// Only the verified ordinary owner is captured, never a shell/desktop process.
pub(super) struct Original(OwnedHandle);

impl Original {
    pub(super) fn capture_ordinary(owner: &OwnedHandle) -> io::Result<Self> {
        let mut token = null_mut();
        if unsafe { OpenProcessToken(raw(owner), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = owned_handle(token)?;
        let mut primary = null_mut();
        if unsafe {
            DuplicateTokenEx(
                raw(&token),
                TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY,
                null_mut(),
                SecurityImpersonation,
                TokenPrimary,
                &mut primary,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(owned_handle(primary)?))
    }

    pub(super) fn with_ordinary_user<T>(
        &self,
        action: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        if unsafe { ImpersonateLoggedOnUser(raw(&self.0)) } == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        struct Revert;
        impl Drop for Revert {
            fn drop(&mut self) {
                if unsafe { RevertToSelf() } == 0 {
                    std::process::abort();
                }
            }
        }
        let _revert = Revert;
        action()
    }

    fn launch(&self, path: &Path) -> io::Result<OwnedHandle> {
        struct Environment(winapi::shared::minwindef::LPVOID);
        impl Drop for Environment {
            fn drop(&mut self) {
                unsafe { DestroyEnvironmentBlock(self.0) };
            }
        }
        let system = wide(installer::system_directory()?.as_os_str());
        let application = wide(path.as_os_str());
        let mut arguments = wide(OsStr::new(&format!("\"{}\"", path.display())));
        let token = raw(&self.0);
        let mut environment = null_mut();
        if unsafe { CreateEnvironmentBlock(&mut environment, token, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let environment = Environment(environment);
        let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
        startup.cb = std::mem::size_of_val(&startup) as u32;
        let mut desktop = wide(OsStr::new(r"winsta0\default"));
        startup.lpDesktop = desktop.as_mut_ptr();
        let mut child: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe {
            CreateProcessWithTokenW(
                token,
                0,
                application.as_ptr(),
                arguments.as_mut_ptr(),
                CREATE_UNICODE_ENVIRONMENT,
                environment.0,
                system.as_ptr(),
                &mut startup,
                &mut child,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let _thread = owned_handle(child.hThread)?;
        owned_handle(child.hProcess)
    }
}

pub(super) fn offer_manual_update(attempt: &Attempt, error: Option<&str>, elevated: bool) {
    let locale = native_notice_language(None);
    let title = message("installFailed", &locale);
    let diagnostic =
        crate::display_path::display_path(&attempt.work_path().join(installer::WINDOWS_RESULT));
    let detail = error.map_or(diagnostic.clone(), |error| format!("{error}\n{diagnostic}"));
    let path = crate::display_path::display_path(&attempt.destination);
    let body = format!("{path}\n{detail}\n\n{OFFICIAL_WEBSITE}");
    // Do not activate the user's URL association with the supervisor's high token.
    if !elevated {
        if let Ok(button) = manual_dialog(title, &body, &locale) {
            if button != WEBSITE_BUTTON
                || shell_open::open_web_page(OFFICIAL_WEBSITE, WebPageKind::Release).is_ok()
            {
                return;
            }
        }
    }
    show_notice(&format!("{title}\n\n{body}"), MB_OK | MB_ICONERROR);
}

fn manual_dialog(title: &str, body: &str, locale: &str) -> windows::core::Result<i32> {
    let app_name = wide(OsStr::new(crate::APP_DISPLAY_NAME));
    let title = wide(OsStr::new(title));
    let body = wide(OsStr::new(body));
    let website = wide(OsStr::new(message("goToWebsite", locale)));
    let button = TASKDIALOG_BUTTON {
        nButtonID: WEBSITE_BUTTON,
        pszButtonText: PCWSTR(website.as_ptr()),
    };
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        pszWindowTitle: PCWSTR(app_name.as_ptr()),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_ERROR_ICON,
        },
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(body.as_ptr()),
        cButtons: 1,
        pButtons: &button,
        dwCommonButtons: TDCBF_CLOSE_BUTTON,
        nDefaultButton: winapi::um::winuser::IDCLOSE,
        ..Default::default()
    };
    let mut selected = 0;
    unsafe { TaskDialogIndirect(&config, Some(&mut selected), None, None)? };
    Ok(selected)
}

fn show_notice(body: &str, flags: u32) -> i32 {
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(OsStr::new(body)).as_ptr(),
            wide(OsStr::new(crate::APP_DISPLAY_NAME)).as_ptr(),
            flags | MB_SETFOREGROUND,
        )
    }
}
