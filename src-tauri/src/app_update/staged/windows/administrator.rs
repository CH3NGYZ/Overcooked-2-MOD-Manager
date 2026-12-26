use super::{installer, protected, target};
use crate::app_update::{installer_directory, staged::native_message};
use crate::display_path::display_path;
use crate::elevation::wide;
use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Command;
use tauri::{AppHandle, Manager};
use winapi::um::winuser::{IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW};

pub(super) const UNAVAILABLE: &str = "update.adminInstallUnavailable";

pub(crate) fn protected_root(create: bool) -> Result<Option<protected::Root>, String> {
    protected::root(create).map_err(refused)
}

pub(super) fn authenticated_supervisor(
    package: &Path,
    helper: &Path,
    attempt: &super::Attempt,
) -> Result<String, String> {
    use super::{lock_file, payload, read_signature, retry_io, start_error};
    use std::io::Read;
    let work = attempt.work_path();
    // Re-authenticate the locked copy before the first high-integrity process
    // (the extract-only entry point), not merely in the child after launch.
    let mut bytes = Vec::new();
    let mut locked = retry_io(|| lock_file(package)).map_err(start_error)?;
    locked.read_to_end(&mut bytes).map_err(start_error)?;
    crate::app_update::verify_download(&bytes, &read_signature(work)?, &attempt.version)?;
    drop(bytes);
    payload::verify_package(package, &attempt.version)?;
    let payload =
        payload::Payload::extract(package, &attempt.version, true).map_err(start_error)?;
    let digest = payload.copy_to(helper).map_err(start_error)?;
    drop(payload);
    retry_io(|| std::fs::remove_file(work.join(payload::PAYLOAD))).map_err(start_error)?;
    Ok(digest)
}

pub(super) fn check_work(root: &Path, attempt: &super::Attempt) -> Result<(), String> {
    if attempt.work_path() != root.join(attempt.id.to_string()) {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

// Only a machine-protected, already running manager can act as the UAC relay.
// The per-user repair path never asks Windows to elevate the previous image.
pub(super) fn authorization_target(
    source: &Path,
    destination: &Path,
    version: &str,
) -> Result<target::Target, String> {
    if source != destination {
        return Err(UNAVAILABLE.into());
    }
    target::safe_location(installer_directory(source)?)?;
    target::pin_existing(source, version, None)
}

pub(super) fn command(executable: &Path, work: &Path) -> io::Result<Command> {
    let system = installer::system_directory()?;
    let windows = system
        .parent()
        .ok_or_else(|| io::Error::other("Missing Windows directory"))?;
    let mut command = Command::new(executable);
    command
        .current_dir(work)
        .env_clear()
        .env("SystemRoot", windows)
        .env("WINDIR", windows)
        .env("PATH", &system)
        .env("TEMP", work)
        .env("TMP", work);
    Ok(command)
}

pub(in crate::app_update) fn confirm(
    app: &AppHandle,
    locale: &str,
    version: &str,
    destination: &Path,
) -> Result<bool, String> {
    let owner = if crate::gpui_host::active(app) {
        std::ptr::null_mut()
    } else {
        let window = app.get_webview_window("main").ok_or(UNAVAILABLE)?;
        window.hwnd().map_err(refused)?.0.cast()
    };
    let source = std::env::current_exe().map_err(refused)?;
    let mut body = native_message("adminInstallConfirm", locale)
        .replace("{version}", version)
        .replace("{path}", &display_path(destination));
    if source != destination {
        body.push_str("\n\n");
        body.push_str(&repair_message(locale, version, &source, destination));
    }
    ask(owner, &body)
}

pub(super) fn confirm_repair(
    source: &Path,
    destination: &Path,
    version: &str,
) -> Result<(), String> {
    let locale = crate::manager_data::native_notice_language(None);
    if !ask(
        std::ptr::null_mut(),
        &repair_message(&locale, version, source, destination),
    )? {
        return Err("update.adminInstallCancelled".into());
    }
    Ok(())
}

fn repair_message(locale: &str, version: &str, source: &Path, destination: &Path) -> String {
    native_message("repairInstallConfirm", locale)
        .replace("{version}", version)
        .replace("{source}", &display_path(source))
        .replace("{path}", &display_path(destination))
}

fn ask(owner: winapi::shared::windef::HWND, body: &str) -> Result<bool, String> {
    let result = unsafe {
        MessageBoxW(
            owner,
            wide(body.as_ref()).as_ptr(),
            wide(OsStr::new(crate::APP_DISPLAY_NAME)).as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        )
    };
    if result == 0 {
        return Err(refused(io::Error::last_os_error()));
    }
    Ok(result == IDYES)
}

pub(super) fn refused(reason: impl std::fmt::Display) -> String {
    log::warn!("[update] 受限 Windows 更新被拒绝：{reason}");
    UNAVAILABLE.into()
}
