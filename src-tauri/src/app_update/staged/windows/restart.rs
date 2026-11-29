use super::{
    installer, installer_directory, lock_file, matches_installed_version, payload::Payload,
    protected, wide,
};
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
    CreateProcessW, GetExitCodeProcess, OpenProcessToken, PROCESS_INFORMATION, STARTUPINFOW,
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
    TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_ERROR_ICON, TaskDialogIndirect,
};
use windows::core::{PCWSTR, w};

const WEBSITE_BUTTON: i32 = 100;

pub(super) fn after_install(
    attempt: &Attempt,
    outcome: Outcome,
    payload: Option<&Payload>,
    administrator: bool,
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
            offer_manual_update(attempt, None, administrator);
            return Err("update.installFailedManual".into());
        }
        Outcome::Installed if attempt.restart => {}
        _ => return Ok(()),
    }
    let result = original.map_err(str::to_owned).and_then(|original| {
        restart_verified(&attempt.destination, &attempt.version, payload, original)
    });
    let Err(error) = result else {
        return Ok(());
    };
    let receipt_error = record(Outcome::RestartFailed).err();
    installer::write_diagnostic(
        attempt,
        "windows-restart-result.txt",
        &format!("outcome={outcome:?} launch_error={error} receipt_error={receipt_error:?}"),
    );
    let locale = native_notice_language(None);
    let destination = crate::display_path::display_path(&attempt.destination);
    show_notice(
        &message("restartFailed", &locale).replace("{reason}", &format!("{destination}\n{error}")),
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
    let _protected_target = original
        .filter(|original| matches!(original, Original::Administrator))
        .map(|_| {
            Ok::<_, io::Error>((
                protected::pin_directories(directory, None)?,
                protected::pin_file(path, None)?,
            ))
        })
        .transpose()
        .map_err(|error| {
            format!("The installed program cannot be reopened as administrator: {error}")
        })?;
    let _locked = match payload {
        Some(payload) => payload.verify_installed(path),
        None => lock_file(path),
    }
    .map_err(|error| error.to_string())?;
    if !matches_installed_version(path, version) {
        return Err(format!("Program does not match expected version {version}"));
    }
    let process = if let Some(original) = original {
        original.launch(path)
    } else {
        Command::new(path)
            .current_dir(directory)
            .spawn()
            .map(OwnedHandle::from)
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

pub(super) enum Original {
    Administrator,
    Ordinary(OwnedHandle),
}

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
        Ok(Self::Ordinary(owned_handle(primary)?))
    }

    pub(super) fn with_ordinary_user<T>(
        &self,
        action: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let Self::Ordinary(token) = self else {
            return Err("The original manager token was not an ordinary-user token".into());
        };
        if unsafe { ImpersonateLoggedOnUser(raw(token)) } == 0 {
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
        let token = match self {
            Self::Administrator => null_mut(),
            Self::Ordinary(token) => raw(token),
        };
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
        let result = match self {
            Self::Ordinary(_) => unsafe {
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
            },
            Self::Administrator => {
                let mut restricted = unsafe { restrict_system_path(environment.0, &system) };
                unsafe {
                    CreateProcessW(
                        application.as_ptr(),
                        arguments.as_mut_ptr(),
                        null_mut(),
                        null_mut(),
                        0,
                        CREATE_UNICODE_ENVIRONMENT,
                        restricted.as_mut_ptr().cast(),
                        system.as_ptr(),
                        &mut startup,
                        &mut child,
                    )
                }
            }
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        let _thread = owned_handle(child.hThread)?;
        owned_handle(child.hProcess)
    }
}

unsafe fn restrict_system_path(
    block: winapi::shared::minwindef::LPVOID,
    system: &[u16],
) -> Vec<u16> {
    let mut current = block.cast::<u16>();
    let mut result = Vec::new();
    let path_name = wide(OsStr::new("PATH="));
    let path_name = &path_name[..path_name.len() - 1];
    loop {
        let length = (0..).find(|&offset| unsafe { *current.add(offset) == 0 });
        let Some(length) = length.filter(|length| *length != 0) else {
            break;
        };
        let entry = unsafe { std::slice::from_raw_parts(current, length + 1) };
        if entry.get(..path_name.len()).is_some_and(|prefix| {
            prefix.iter().zip(path_name).all(|(left, right)| {
                u8::try_from(*left).is_ok_and(|left| left.eq_ignore_ascii_case(&(*right as u8)))
            })
        }) {
            result.extend_from_slice(path_name);
            result.extend_from_slice(system);
        } else {
            result.extend_from_slice(entry);
        }
        current = unsafe { current.add(length + 1) };
    }
    if result.is_empty() {
        result.push(0);
    }
    result.push(0);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn administrator_does_not_reopen_from_a_personal_installation_directory() {
        let personal = tempfile::tempdir_in(dirs::data_local_dir().unwrap()).unwrap();
        let image = personal
            .path()
            .join(crate::update_migration::MANAGER_EXECUTABLE);
        std::fs::write(&image, b"not a PE image").unwrap();

        let error =
            restart_verified(&image, "99.1.0", None, Some(&Original::Administrator)).unwrap_err();
        assert!(error.starts_with("The installed program cannot be reopened as administrator:"));
    }

    #[test]
    fn administrator_search_path_is_limited_to_the_system_directory() {
        let mut block = "Path=C:\\writable\0SystemRoot=C:\\Windows\0\0"
            .encode_utf16()
            .collect::<Vec<_>>();
        let system = wide(OsStr::new(r"C:\Windows\System32"));
        let restricted = unsafe { restrict_system_path(block.as_mut_ptr().cast(), &system) };
        let expected = "PATH=C:\\Windows\\System32\0SystemRoot=C:\\Windows\0\0"
            .encode_utf16()
            .collect::<Vec<_>>();
        assert_eq!(restricted, expected);
    }
}

pub(super) fn offer_manual_update(attempt: &Attempt, error: Option<&str>, administrator: bool) {
    let locale = native_notice_language(None);
    let title = message("installFailedManual", &locale);
    let diagnostic =
        crate::display_path::display_path(&attempt.work_path().join(installer::WINDOWS_RESULT));
    let detail = error.map_or(diagnostic.clone(), |error| format!("{error}\n{diagnostic}"));
    let mut body = format!("{detail}\n\n{OFFICIAL_WEBSITE}");
    if administrator {
        show_notice(&format!("{title}\n\n{body}"), MB_OK | MB_ICONERROR);
        return;
    }
    loop {
        let button = match manual_dialog(title, &body, &locale) {
            Ok(button) => button,
            Err(error) => {
                eprintln!("OC2 update supervisor: could not show the update dialog: {error}");
                show_notice(&format!("{title}\n\n{body}"), MB_OK | MB_ICONERROR);
                return;
            }
        };
        if button != WEBSITE_BUTTON {
            return;
        }
        let Err(error) = shell_open::open_web_page(OFFICIAL_WEBSITE, WebPageKind::Release) else {
            return;
        };
        eprintln!("OC2 update supervisor: could not open the update page: {error}");
        let reason = error.split_once('?').and_then(|(_, params)| {
            url::form_urlencoded::parse(params.as_bytes())
                .find(|(key, _)| key == "reason")
                .map(|(_, value)| value.into_owned())
        });
        let failed = message("downloadPageOpenFailed", &locale)
            .replace("{reason}", reason.as_deref().unwrap_or(&error));
        body = format!("{failed}\n\n{detail}\n\n{OFFICIAL_WEBSITE}");
    }
}

fn manual_dialog(title: &str, body: &str, locale: &str) -> windows::core::Result<i32> {
    let title = wide(OsStr::new(title));
    let body = wide(OsStr::new(body));
    let website = wide(OsStr::new(message("openWebsite", locale)));
    let button = TASKDIALOG_BUTTON {
        nButtonID: WEBSITE_BUTTON,
        pszButtonText: PCWSTR(website.as_ptr()),
    };
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        pszWindowTitle: w!("OC2 MOD Manager"),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_ERROR_ICON,
        },
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(body.as_ptr()),
        cButtons: 1,
        pButtons: &button,
        nDefaultButton: WEBSITE_BUTTON,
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
            wide(OsStr::new("OC2 MOD Manager")).as_ptr(),
            flags | MB_SETFOREGROUND,
        )
    }
}
