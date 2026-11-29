use super::{installer, matches_installed_version, protected, validated_destination};
use crate::app_update::{installer_directory, staged::native_message, windows_session};
use crate::elevation::wide;
use crate::update_migration::MANAGER_EXECUTABLE;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::process::Command;
use tauri::{AppHandle, Manager};
use winapi::um::winuser::{IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW};
use winreg::{RegKey, enums::*};

const UNAVAILABLE: &str = "update.adminInstallUnavailable";
const UNINSTALLER: &str = "uninstall.exe";

pub(in crate::app_update) fn eligible() -> bool {
    let check = || -> Result<(), String> {
        let source = std::env::current_exe().map_err(refused)?;
        let destination = validated_destination(&source, "exe")?;
        target(&source, &destination, env!("CARGO_PKG_VERSION"))?;
        protected_root(false)?;
        Ok(())
    };
    if let Err(reason) = check() {
        log::info!("[update] 管理员 NSIS 原位安装不符合条件：{reason}");
        return false;
    }
    true
}

pub(crate) fn protected_root(create: bool) -> Result<Option<protected::Root>, String> {
    protected::root(create).map_err(refused)
}

pub(super) struct Target {
    pub(super) image: File,
    pub(super) _directories: Vec<File>,
}

pub(super) fn target(source: &Path, destination: &Path, version: &str) -> Result<Target, String> {
    let account = windows_session::current_account().map_err(refused)?;
    checked_target(source, destination, version, Some(&account))
}

pub(super) fn checked_target(
    source: &Path,
    destination: &Path,
    version: &str,
    account: Option<&str>,
) -> Result<Target, String> {
    let directory = installer_directory(source)?;
    if source != destination
        || source.file_name() != Some(OsStr::new(MANAGER_EXECUTABLE))
        || directory.as_os_str().len() > 230
    {
        return Err(refused(
            "Restricted update requires the existing main EXE at an in-place NSIS target",
        ));
    }
    let directories = protected::pin_directories(directory, account).map_err(refused)?;
    let image = protected::pin_file(source, account).map_err(refused)?;
    let uninstall = directory.join(UNINSTALLER);
    let _uninstaller = protected::pin_file(&uninstall, account).map_err(refused)?;
    if !matches_installed_version(source, version) || !registered(directory, &uninstall) {
        return Err(refused(
            "Current version or NSIS registration does not match the running installation",
        ));
    }
    verify_entries(directory)?;
    Ok(Target {
        image,
        _directories: directories,
    })
}

pub(super) fn verify_entries(directory: &Path) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(refused)? {
        let name = entry.map_err(refused)?.file_name();
        if name != MANAGER_EXECUTABLE && !name.eq_ignore_ascii_case(UNINSTALLER) {
            return Err(refused(
                "Unexpected files in the restricted NSIS installation directory",
            ));
        }
    }
    Ok(())
}

fn registered(directory: &Path, uninstall: &Path) -> bool {
    let matches = |key: &RegKey, name, path: &Path| {
        key.get_value::<String, _>(name).is_ok_and(|value| {
            path.to_str().is_some_and(|path| {
                value
                    .strip_prefix('"')
                    .and_then(|value| value.strip_suffix('"'))
                    .unwrap_or(&value)
                    .eq_ignore_ascii_case(path)
            })
        })
    };
    [KEY_WOW64_32KEY, KEY_WOW64_64KEY].into_iter().any(|view| {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OC2ModManager",
                KEY_READ | view,
            )
            .is_ok_and(|key| {
                key.get_value::<String, _>("MainBinaryName").as_deref().ok()
                    == Some(MANAGER_EXECUTABLE)
                    && matches(&key, "InstallLocation", directory)
                    && matches(&key, "UninstallString", uninstall)
            })
    })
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
    on_quit: bool,
) -> Result<bool, String> {
    let window = app.get_webview_window("main").ok_or(UNAVAILABLE)?;
    let owner = window.hwnd().map_err(refused)?;
    let key = if on_quit {
        "adminInstallOnQuitConfirm"
    } else {
        "adminInstallConfirm"
    };
    let body = native_message(key, locale)
        .replace("{version}", version)
        .replace("{path}", &crate::display_path::display_path(destination));
    let result = unsafe {
        MessageBoxW(
            owner.0.cast(),
            wide(body.as_ref()).as_ptr(),
            wide(OsStr::new("OC2 MOD Manager")).as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        )
    };
    if result == 0 {
        return Err(refused(io::Error::last_os_error()));
    }
    Ok(result == IDYES)
}

pub(super) fn refused(reason: impl std::fmt::Display) -> String {
    log::warn!("[update] 受限 NSIS 更新被拒绝：{reason}");
    UNAVAILABLE.into()
}
