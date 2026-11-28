use super::{
    Attempt, INSTALLER_BUSY, INSTALLER_BUSY_EXIT, ManagerProcess, Outcome, PermissionRoute, SIGNATURE_FILE, UNAVAILABLE, administrator,
    ensure_process, installer, installer_directory, lock_file, package_path, read_signature,
    spawn_supervisor, start_error, validated_destination, write_new,
};
use crate::app_update::{verify_download, windows_session::owner_route};
use crate::elevation::{raw, wait_for};
use crate::shell_open;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use uuid::Uuid;
use winapi::shared::winerror::ERROR_CANCELLED;
use winapi::um::processthreadsapi::GetExitCodeProcess;
use winapi::um::winbase::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, INFINITE};
use winapi::um::winnt::{
    DELETE, FILE_ADD_FILE, FILE_DELETE_CHILD, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

pub(super) const FLAG: &str = "--oc2-authorize-update";
const MAX_PACKAGE_BYTES: u64 = 128 * 1024 * 1024;

pub(super) fn required(source: &Path) -> io::Result<bool> {
    let directory = installer_directory(source).map_err(io::Error::other)?;
    let can_open = |path: &Path, access| match OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(false),
        Err(error) => Err(error),
    };
    Ok(!can_open(directory, FILE_ADD_FILE)?
        || !(can_open(directory, FILE_DELETE_CHILD)? || can_open(source, DELETE)?))
}

pub(super) fn request(
    attempt: &Attempt,
    owner: &ManagerProcess,
    digest: &str,
) -> Result<(), String> {
    let _target = administrator::checked_target(
        &attempt.source,
        &attempt.destination,
        &attempt.source_version,
        None,
    )?;
    let args = format!(
        "{FLAG} {} {} {} {digest}:{}",
        owner.pid,
        owner.created,
        attempt.id,
        u8::from(attempt.restart)
    );
    let system = installer::system_directory().map_err(start_error)?;
    let child = shell_open::launch_elevated(&attempt.source, args.as_ref(), Some(&system))
        .map_err(|error| {
            if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
                "update.adminInstallCancelled".into()
            } else {
                administrator::refused(error)
            }
        })?;
    wait_for(
        &child,
        INFINITE,
        "The Windows update authorization did not finish",
    )
    .map_err(start_error)?;
    let mut code = 0;
    if unsafe { GetExitCodeProcess(raw(&child), &mut code) } == 0 {
        return Err(administrator::refused(io::Error::last_os_error()));
    }
    if code == INSTALLER_BUSY_EXIT as u32 {
        return Err(INSTALLER_BUSY.into());
    }
    if code != 0 {
        return Err(administrator::refused(format!(
            "Windows authorization did not accept the update: {code}"
        )));
    }
    Ok(())
}

pub(super) fn relay(owner: &ManagerProcess, id: Uuid, approval: &str) -> Result<(), String> {
    ensure_process(true)?;
    let (digest, restart) = parse_approval(approval).ok_or(UNAVAILABLE)?;
    let current = std::env::current_exe().map_err(start_error)?;
    let owner_handle = owner.open(&current).map_err(start_error)?;
    if owner_route(&owner_handle).map_err(administrator::refused)? != PermissionRoute::User {
        return Err(UNAVAILABLE.into());
    }
    let request = Attempt::read(id)?;
    if request.source != current
        || request.destination != current
        || request.installer_type != "exe"
        || request.restart != restart
        || request.source_version != env!("CARGO_PKG_VERSION")
        || validated_destination(&current, "exe")? != current
    {
        return Err(UNAVAILABLE.into());
    }
    let _target = administrator::checked_target(&current, &current, &request.source_version, None)?;
    let mut bytes = Vec::new();
    lock_file(&package_path(request.work_path(), "exe")?)
        .map_err(start_error)?
        .take(MAX_PACKAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(start_error)?;
    let signature = read_signature(request.work_path())?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES
        || crate::archive::sha256_reader(bytes.as_slice()).map_err(start_error)? != digest
    {
        return Err(UNAVAILABLE.into());
    }
    verify_download(&bytes, &signature, &request.version)?;
    let root = administrator::protected_root(true)?.ok_or(UNAVAILABLE)?;
    let attempt = Attempt::create(
        root.path(),
        &current,
        &current,
        &request.version,
        "exe",
        request.restart,
    )?;
    let result = (|| {
        let package = package_path(attempt.work_path(), "exe")?;
        write_new(&package, &mut bytes.as_slice()).map_err(start_error)?;
        write_new(
            &attempt.work_path().join(SIGNATURE_FILE),
            &mut signature.as_bytes(),
        )
        .map_err(start_error)?;
        drop(bytes);
        let _package_lock = lock_file(&package).map_err(start_error)?;
        super::payload::verify_package(&package, &request.version)?;
        spawn_supervisor(&attempt, owner, true, &package)
    })();
    if result.is_err() {
        attempt.record_outcome(Outcome::Abandoned)?;
    }
    result
}

fn parse_approval(approval: &str) -> Option<(&str, bool)> {
    let (digest, restart) = approval.split_once(':')?;
    if digest.len() != 64 || !digest.bytes().all(|value| value.is_ascii_hexdigit()) {
        return None;
    }
    Some((
        digest,
        match restart {
            "0" => false,
            "1" => true,
            _ => return None,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_writable_per_user_install_does_not_request_elevation() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("OC2ModManager.exe");
        std::fs::write(&source, b"fixture").unwrap();
        assert!(!required(&source).unwrap());
    }

    #[test]
    fn approval_binds_package_and_restart_choice() {
        let digest = "f".repeat(64);
        assert_eq!(
            parse_approval(&format!("{digest}:0")),
            Some((digest.as_str(), false))
        );
        assert_eq!(
            parse_approval(&format!("{digest}:1")),
            Some((digest.as_str(), true))
        );
        assert!(parse_approval(&format!("{digest}:1:0")).is_none());
        assert!(parse_approval(&format!("{}:1", "g".repeat(64))).is_none());
        assert!(parse_approval("1:1").is_none());
    }
}
