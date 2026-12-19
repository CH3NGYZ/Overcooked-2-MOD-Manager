use super::{
    Attempt, INSTALLER_BUSY, INSTALLER_BUSY_EXIT, ManagerProcess, PermissionRoute, REPAIR_EXIT,
    SIGNATURE_FILE, UNAVAILABLE, administrator, ensure_process, installer, installer_directory,
    lock_file, package_path, read_signature, spawn_supervisor, start_error, write_new,
};
use crate::app_update::receipt::Outcome;
use crate::app_update::{
    download::MAX_PACKAGE_BYTES, verify_download, windows_session::owner_route,
};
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

pub(super) fn can_offer_repair(reason: &str) -> bool {
    reason == administrator::UNAVAILABLE
}

pub(super) fn request(
    attempt: &Attempt,
    owner: &ManagerProcess,
    digest: &str,
) -> Result<(), String> {
    let _target = administrator::authorization_target(
        &attempt.source,
        &attempt.destination,
        &attempt.source_version,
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
        // A committed supervisor might already be running. Never launch another.
        return Err(start_error(io::Error::last_os_error()));
    }
    relay_result(code)
}

fn relay_result(code: u32) -> Result<(), String> {
    match code as i32 {
        0 => Ok(()),
        INSTALLER_BUSY_EXIT => Err(INSTALLER_BUSY.into()),
        REPAIR_EXIT => Err(administrator::UNAVAILABLE.into()),
        // A failed verification or a crashed relay must not trigger another handoff.
        _ => Err(UNAVAILABLE.into()),
    }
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
    {
        return Err(UNAVAILABLE.into());
    }
    let _target = administrator::authorization_target(&current, &current, &request.source_version)?;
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
    let attempt = Attempt::create_elevated_handoff(root.path(), &request)?;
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
    fn only_an_unavailable_relay_allows_an_ordinary_confirmed_repair() {
        assert!(relay_result(0).is_ok());
        assert!(can_offer_repair(
            &relay_result(REPAIR_EXIT as u32).unwrap_err()
        ));
        for code in [1, INSTALLER_BUSY_EXIT as u32, u32::MAX] {
            assert!(!can_offer_repair(&relay_result(code).unwrap_err()));
        }
        for error in [
            "update.adminInstallCancelled",
            "update.inProgress",
            "update.signatureInvalid",
            "update.stagedUnavailable",
        ] {
            assert!(!can_offer_repair(error));
        }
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
