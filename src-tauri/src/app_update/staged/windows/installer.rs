use super::{administrator, lock_file, payload::Payload, protected, retry_io, target};
use crate::app_update::receipt::{Attempt, Outcome};
use crate::app_update::{deferred_nsis_args, installer_directory};
use crate::shell_open;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::windows::{ffi::OsStringExt, io::AsRawHandle, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use winapi::um::processthreadsapi::GetExitCodeProcess;
use winapi::um::synchapi::WaitForSingleObject;
use winapi::um::winbase::{INFINITE, WAIT_OBJECT_0};

const NSIS_RESULT: &str = "update-result.txt";
const MSI_LOG: &str = "update-msi.log";
pub(super) const WINDOWS_RESULT: &str = "windows-install-result.txt";

pub(super) fn verify_msi(path: &Path) -> io::Result<()> {
    // The version-bound signature covers the complete download. A signed EXE or
    // macOS archive from the same release is not a Windows Installer database.
    let mut header = [0; 8];
    lock_file(path)?.read_exact(&mut header)?;
    if header != [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Not a Windows Installer database",
        ));
    }
    #[link(name = "msi")]
    unsafe extern "system" {
        fn MsiVerifyPackageW(package: *const u16) -> u32;
    }
    let status = unsafe { MsiVerifyPackageW(super::wide(path.as_os_str()).as_ptr()) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    Ok(())
}

pub(super) fn apply_and_observe(
    attempt: &mut Attempt,
    package: &Path,
    owner_pid: u32,
    payload: Option<&Payload>,
    previous: std::fs::File,
    elevated: bool,
) -> (Outcome, String) {
    let mut details = format!(
        "version={} format={} destination={:?}",
        attempt.version, attempt.installer_type, attempt.destination
    );
    let result = match (attempt.installer_type.as_str(), payload) {
        ("exe", Some(payload)) => apply_nsis(
            attempt,
            package,
            owner_pid,
            payload,
            previous,
            elevated,
            &mut details,
        ),
        ("msi", None) if attempt.source == attempt.destination => {
            drop(previous);
            let exit = run_msi(
                &attempt.destination,
                package,
                &attempt.work_path().join(MSI_LOG),
                elevated,
            );
            let installed = retry_io(|| protected::pin_file(&attempt.destination, None))
                .is_ok_and(|_lock| target::manager_image(&attempt.destination, &attempt.version));
            details.push_str(&format!(" exit={exit:?} verified={installed}"));
            Ok(classify("msi", exit.ok(), Ok(None), installed))
        }
        _ => Err(io::Error::other("unsupported installer format")),
    };
    details.push_str(&format!(" outcome={result:?}"));
    (result.unwrap_or(Outcome::Failed), details)
}

fn may_repair(attempt: &Attempt, elevated: bool, error: &io::Error) -> bool {
    use winapi::shared::winerror::{
        ERROR_ACCESS_DENIED, ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL, ERROR_LOCK_VIOLATION,
        ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE, ERROR_WRITE_PROTECT,
    };
    !elevated
        && attempt.installer_type == "exe"
        && attempt.ordinary_attempt.is_none()
        && attempt.source == attempt.destination
        && matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(
                ERROR_ACCESS_DENIED
                    | ERROR_DISK_FULL
                    | ERROR_HANDLE_DISK_FULL
                    | ERROR_LOCK_VIOLATION
                    | ERROR_SHARING_VIOLATION
                    | ERROR_USER_MAPPED_FILE
                    | ERROR_WRITE_PROTECT
            )
        )
}

fn can_run_nsis(source: &Path, destination: &Path) -> bool {
    // Native NSIS replaces existing files. At a newly confirmed location use
    // only create-without-replacement, even if another file appears mid-install.
    if source != destination {
        return false;
    }
    let Some(directory) = destination.parent() else {
        return false;
    };
    // A long path may be safe for the handle-based installer, but is not safe
    // to pass through the native installer's fixed-length path buffers.
    if directory.as_os_str().len() > 230 {
        return false;
    }
    let uninstall = directory.join("uninstall.exe");
    match std::fs::symlink_metadata(&uninstall) {
        Err(error) => return error.kind() == io::ErrorKind::NotFound,
        Ok(metadata) if !metadata.is_file() => return false,
        Ok(_) => {}
    }
    lock_file(&uninstall).is_ok_and(|file| {
        protected::single_link(&file).is_ok()
            && crate::file_metadata::read_version_string(&uninstall, "ProductName").as_deref()
                == Some("OC2ModManager")
    })
}

fn apply_nsis(
    attempt: &mut Attempt,
    package: &Path,
    owner_pid: u32,
    payload: &Payload,
    previous: std::fs::File,
    elevated: bool,
    details: &mut String,
) -> io::Result<Outcome> {
    let identity = target::OriginalImage::capture(&previous)?;
    let previous = if !elevated && can_run_nsis(&attempt.source, &attempt.destination) {
        drop(previous);
        let directory = installer_directory(&attempt.destination).map_err(io::Error::other)?;
        let exit = run_nsis(&attempt.destination, package, owner_pid);
        let report = read_nsis_outcome(
            &attempt.work_path().join(NSIS_RESULT),
            &attempt.version,
            directory,
        );
        let verified = retry_io(|| payload.verify_installed(&attempt.destination));
        let native = classify(
            "exe",
            exit.as_ref().ok().copied(),
            report.as_ref().map(Option::as_deref),
            verified.is_ok(),
        );
        details.push_str(&format!(
            " native={native:?} exit={exit:?} report={report:?}"
        ));
        if verified.is_ok() {
            // A lost native receipt is not a reason to install verified bytes twice.
            if native != Outcome::Installed {
                details.push_str(" recovered=verified-payload");
            }
            return Ok(Outcome::Installed);
        }
        identity.reopen(&attempt.source)
    } else {
        Ok(previous)
    };
    details.push_str(" route=verified-payload");
    let original = if attempt.source == attempt.destination {
        match previous.and_then(|file| payload.publish(&attempt.destination, Some(file), elevated))
        {
            Ok(()) => {
                retry_io(|| payload.verify_installed(&attempt.destination))?;
                return Ok(Outcome::Installed);
            }
            Err(error) if may_repair(attempt, elevated, &error) => {
                details.push_str(&format!(" in_place={error:?}"));
                let original = identity.repair_pin(&attempt.source)?;
                target::confirm_retarget(attempt).map_err(io::Error::other)?;
                original
            }
            Err(error) => return Err(error),
        }
    } else {
        previous?
    };
    let _repair = target::create_repair_directory(&attempt.destination)?;
    publish_repair(attempt, payload, original, &identity, elevated, details)
}

fn publish_repair(
    attempt: &Attempt,
    payload: &Payload,
    original: std::fs::File,
    identity: &target::OriginalImage,
    elevated: bool,
    details: &mut String,
) -> io::Result<Outcome> {
    let destination = &attempt.destination;
    details.push_str(&format!(" repair_destination={destination:?}"));
    payload.publish(destination, None, elevated)?;
    let _verified = retry_io(|| payload.verify_installed(destination))?;
    drop(original);
    if !elevated {
        if let Err(error) = super::shortcuts::repair(&attempt.source, &attempt.destination) {
            details.push_str(&format!(" shortcut_repair={error}"));
        }
    }
    if let Err(error) = target::retire(&attempt.source, identity) {
        // The new image has already passed verification. An occupied old copy
        // must not trigger another installation; show the user the new location.
        details.push_str(&format!(
            " old_image_not_retired={:?} error={error}",
            attempt.source
        ));
    }
    Ok(Outcome::Installed)
}

pub(super) fn write_diagnostic(attempt: &Attempt, name: &str, details: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(attempt.work_path().join(name))
    {
        let _ = writeln!(file, "{details}");
    }
}

fn classify(
    kind: &str,
    exit: Option<u32>,
    nsis_report: Result<Option<&str>, &io::Error>,
    installed: bool,
) -> Outcome {
    match (kind, exit, nsis_report, installed) {
        ("msi", Some(1641 | 3010), _, _) => Outcome::RebootRequired,
        ("msi", Some(0), _, true) | ("exe", Some(0), Ok(Some("installed")), true) => {
            Outcome::Installed
        }
        _ => Outcome::Failed,
    }
}

fn run_nsis(source: &Path, package: &Path, owner_pid: u32) -> io::Result<u32> {
    let directory = installer_directory(source).map_err(io::Error::other)?;
    super::ensure_process(false).map_err(io::Error::other)?;
    let mut command = Command::new(package);
    command.raw_arg(deferred_nsis_args(directory, owner_pid));
    retry_io(|| command.spawn())?
        .wait()?
        .code()
        .map(|code| code as u32)
        .ok_or_else(|| io::Error::other("NSIS exit status missing"))
}

fn retry_msi(
    mut run: impl FnMut() -> io::Result<u32>,
    mut pause: impl FnMut(std::time::Duration),
) -> io::Result<u32> {
    for seconds in [1, 2, 4] {
        let status = run()?;
        if status != 1618 {
            return Ok(status);
        }
        pause(std::time::Duration::from_secs(seconds));
    }
    run()
}

fn run_msi(destination: &Path, package: &Path, log: &Path, elevated: bool) -> io::Result<u32> {
    use std::os::windows::fs::OpenOptionsExt;
    use winapi::um::winnt::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(log)?;
    let _log = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(winapi::um::winbase::FILE_FLAG_OPEN_REPARSE_POINT)
        .open(log)?;
    super::check_type(&_log, false)?;
    protected::single_link(&_log)?;
    let executable = system_directory()?.join(OsStr::new("msiexec.exe"));
    let args = msi_parameters(destination, package, log)?;
    let working_dir = executable
        .parent()
        .ok_or_else(|| io::Error::other("invalid system directory"))?;
    super::ensure_process(elevated).map_err(io::Error::other)?;
    let work = package
        .parent()
        .ok_or_else(|| io::Error::other("Missing MSI work directory"))?;
    let _work = elevated
        .then(|| protected::pin_directories(work, None))
        .transpose()?;
    retry_msi(
        || {
            if elevated {
                let mut command = administrator::command(&executable, work)?;
                command.current_dir(working_dir).raw_arg(&args);
                return retry_io(|| command.spawn())?
                    .wait()?
                    .code()
                    .map(|code| code as u32)
                    .ok_or_else(|| io::Error::other("MSI exit status missing"));
            }
            let child = shell_open::launch_elevated(&executable, &args, Some(working_dir))?;
            msi_exit(child)
        },
        std::thread::sleep,
    )
}

fn msi_exit(child: std::os::windows::io::OwnedHandle) -> io::Result<u32> {
    let handle = child.as_raw_handle().cast();
    if unsafe { WaitForSingleObject(handle, INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    let mut code = 0;
    if unsafe { GetExitCodeProcess(handle, &mut code) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(code)
}

fn msi_parameters(destination: &Path, package: &Path, log: &Path) -> io::Result<OsString> {
    let directory = installer_directory(destination).map_err(io::Error::other)?;
    let mut args = OsString::from("/i ");
    args.push(quote_path(package)?);
    args.push(" /quiet /norestart INSTALLDIR=");
    args.push(quote_path(directory)?);
    args.push(" /L*v ");
    args.push(quote_path(log)?);
    Ok(args)
}

fn quote_path(path: &Path) -> io::Result<OsString> {
    if !path.is_absolute() || path.to_string_lossy().contains(['"', '\r', '\n', '\0']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid MSI path",
        ));
    }
    use std::os::windows::ffi::OsStrExt;
    let mut wide = vec![u16::from(b'"')];
    wide.extend(path.as_os_str().encode_wide());
    let trailing_backslashes = wide
        .iter()
        .rev()
        .take_while(|unit| **unit == u16::from(b'\\'))
        .count();
    wide.extend(std::iter::repeat_n(u16::from(b'\\'), trailing_backslashes));
    wide.push(u16::from(b'"'));
    Ok(OsString::from_wide(&wide))
}

pub(super) fn system_directory() -> io::Result<PathBuf> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut path = vec![0u16; 32_768];
    let length = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if length == 0 || length >= path.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..length])))
}

fn read_nsis_outcome(
    path: &Path,
    expected_version: &str,
    expected_directory: &Path,
) -> io::Result<Option<String>> {
    let file = match lock_file(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(32_770).read_to_end(&mut bytes)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    parse_nsis_outcome(&bytes, expected_version, expected_directory)
        .map(Some)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid NSIS update receipt"))
}

fn parse_nsis_outcome(
    bytes: &[u8],
    expected_version: &str,
    expected_directory: &Path,
) -> Option<String> {
    if bytes.len() > 32_768 || bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<_> = bytes
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .collect();
    let record = String::from_utf16(&units).ok()?;
    let mut fields = record
        .trim_start_matches('\u{feff}')
        .trim_end_matches(['\r', '\n'])
        .split('|');
    let version = fields.next()?;
    let outcome = fields.next()?;
    let directory = Path::new(fields.next()?);
    if version != expected_version || fields.next()? != "restart=0" || fields.next().is_some() {
        return None;
    }
    if outcome == "installed"
        && (!directory.is_absolute()
            || !same_file::is_same_file(directory, expected_directory).unwrap_or(false))
    {
        return None;
    }
    Some(outcome.to_owned())
}

#[cfg(test)]
mod tests;
