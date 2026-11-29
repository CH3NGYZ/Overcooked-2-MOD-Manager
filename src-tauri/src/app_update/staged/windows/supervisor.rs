use super::{
    Attempt, InstallerSlot, PermissionRoute, SUPERVISOR_FILE, UNAVAILABLE, WAIT_MS, administrator,
    ensure_process, installer, lock_directory, lock_file, matches_installed_version, package_path,
    payload, read_signature, restart, start_error, validated_destination, verify_installer_format,
};
use crate::app_update::receipt::Outcome;
use crate::app_update::windows_session::owner_route;
use crate::app_update::{UpdateTarget, verify_download};
use crate::archive;
use crate::elevation::{HandoffEvents, ManagerProcess, wait_for};
use std::{
    fs::{self, File},
    io::Read,
    path::PathBuf,
};
use uuid::Uuid;

pub(super) fn run(owner: &ManagerProcess, id: Uuid, administrator: bool) -> Result<(), String> {
    ensure_process(administrator)?;
    let root = if administrator {
        Some(administrator::protected_root(false)?.ok_or(UNAVAILABLE)?)
    } else {
        None
    };
    let attempt = match &root {
        Some(root) => Attempt::read_at(root.path(), id)?,
        None => Attempt::read(id)?,
    };
    let work = attempt.work_path();
    let _work_lock = lock_directory(work).map_err(start_error)?;
    let attempt_lock = attempt.lock_work()?;
    let current = std::env::current_exe().map_err(start_error)?;
    if !same_file::is_same_file(&current, work.join(SUPERVISOR_FILE)).map_err(start_error)?
        || UpdateTarget::current()?.kind != attempt.installer_type
        || (if administrator {
            &attempt.version
        } else {
            &attempt.source_version
        }) != env!("CARGO_PKG_VERSION")
        || validated_destination(&attempt.source, &attempt.installer_type)? != attempt.destination
        || (administrator && attempt.installer_type != "exe")
    {
        return Err(UNAVAILABLE.into());
    }
    let owner_handle = owner.open(&attempt.source).map_err(start_error)?;
    let owner_route = owner_route(&owner_handle).map_err(start_error)?;
    if !administrator && owner_route != PermissionRoute::User {
        return Err(UNAVAILABLE.into());
    }
    let elevated_only_for_install = administrator && owner_route == PermissionRoute::User;
    if elevated_only_for_install != attempt.ordinary_attempt.is_some() {
        return Err(UNAVAILABLE.into());
    }
    let original = if elevated_only_for_install {
        restart::Original::capture_ordinary(&owner_handle)
            .map(Some)
            .map_err(|error| format!("Could not capture the original manager token: {error}"))
    } else {
        Ok(administrator.then_some(restart::Original::Administrator))
    };
    if let Err(error) = &original {
        eprintln!("OC2 update supervisor: {error}");
    }
    let installer_slot = InstallerSlot::enter()?;
    let (source_file, _target_directories) = if administrator {
        let administrator::Target {
            image,
            _directories,
        } = if elevated_only_for_install {
            administrator::checked_target(
                &attempt.source,
                &attempt.destination,
                &attempt.source_version,
                None,
            )?
        } else {
            administrator::target(
                &attempt.source,
                &attempt.destination,
                &attempt.source_version,
            )?
        };
        (image, _directories)
    } else {
        (lock_file(&attempt.source).map_err(start_error)?, Vec::new())
    };
    if !matches_installed_version(&attempt.source, &attempt.source_version) {
        return Err(UNAVAILABLE.into());
    }
    if !administrator {
        let source_digest = archive::sha256_reader(&source_file).map_err(start_error)?;
        if archive::sha256_reader(lock_file(&current).map_err(start_error)?).map_err(start_error)?
            != source_digest
        {
            return Err(UNAVAILABLE.into());
        }
    }

    let path = package_path(work, &attempt.installer_type)?;
    let mut package = lock_file(&path).map_err(start_error)?;
    let signature = read_signature(work)?;
    let mut bytes = Vec::new();
    package.read_to_end(&mut bytes).map_err(start_error)?;
    verify_download(&bytes, &signature, &attempt.version)?;
    drop(bytes);
    verify_installer_format(
        &path,
        &attempt.installer_type,
        &attempt.version,
        administrator,
    )?;
    let extracted = (attempt.installer_type == "exe")
        .then(|| payload::Payload::extract(&path, &attempt.version, administrator))
        .transpose()
        .map_err(start_error)?;
    if administrator {
        extracted
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .verify_installed(&current)
            .map_err(start_error)?;
    }

    HandoffEvents::named(id, false)
        .and_then(|events| events.wait_for_commit(WAIT_MS))
        .map_err(start_error)?;
    let ordinary = original
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .filter(|_| elevated_only_for_install);
    let _ordinary_lock = ordinary.and_then(|original| {
        original
            .with_ordinary_user(|| attempt.original_handoff()?.lock_work())
            .inspect_err(|error| {
                eprintln!("OC2 update supervisor: could not lock the original receipt: {error}");
            })
            .ok()
    });
    let record = |outcome| {
        let result = attempt.record_outcome(outcome);
        if let Some(original) = ordinary {
            if let Err(error) =
                original.with_ordinary_user(|| attempt.original_handoff()?.record_outcome(outcome))
            {
                eprintln!("OC2 update supervisor: could not publish the original receipt: {error}");
            }
        }
        result
    };
    if let Err(error) = wait_for(&owner_handle, WAIT_MS, "The previous manager did not exit") {
        let receipt_error = record(Outcome::Failed).err();
        installer::write_diagnostic(
            &attempt,
            installer::WINDOWS_RESULT,
            &format!("outcome=Failed handoff_error={error} receipt_error={receipt_error:?}"),
        );
        drop(package);
        drop(source_file);
        drop(attempt_lock);
        drop(installer_slot);
        restart::offer_manual_update(&attempt, Some(&error.to_string()), administrator);
        return Err(start_error(error));
    }
    let (outcome, details) = if administrator {
        let result = extracted.as_ref().ok_or(UNAVAILABLE)?;
        let replacement = result
            .replace(&attempt.destination, source_file)
            .and_then(|()| result.verify_installed(&attempt.destination));
        let outcome = if replacement.is_ok() {
            Outcome::Installed
        } else {
            Outcome::Failed
        };
        (
            outcome,
            format!(
                "version={} verified NSIS payload replacement={replacement:?}",
                attempt.version
            ),
        )
    } else {
        drop(source_file);
        installer::apply_and_observe(&attempt, &path, owner.pid, extracted.as_ref())
    };
    finish_install(&attempt, path, package, outcome, &details, &record);
    drop(owner_handle);
    drop(installer_slot);
    let result = restart::after_install(
        &attempt,
        outcome,
        extracted.as_ref(),
        administrator,
        original
            .as_ref()
            .map(Option::as_ref)
            .map_err(String::as_str),
        &record,
    );
    drop(attempt_lock);
    drop(extracted);
    let _ = fs::remove_file(work.join(payload::PAYLOAD));
    result
}

fn finish_install(
    attempt: &Attempt,
    path: PathBuf,
    package_lock: File,
    outcome: Outcome,
    details: &str,
    record: &impl Fn(Outcome) -> Result<(), String>,
) {
    drop(package_lock);
    let receipt_error = record(outcome).err();
    if let Some(error) = &receipt_error {
        eprintln!("OC2 update supervisor: could not write installation receipt: {error}");
    }
    let cleanup_error = fs::remove_file(&path).err();
    installer::write_diagnostic(
        attempt,
        installer::WINDOWS_RESULT,
        &format!("{details} receipt_error={receipt_error:?} cleanup_error={cleanup_error:?}"),
    );
}
