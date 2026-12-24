//! Whole-directory replacement uses same-volume sibling renames and a retained
//! original tree. No recursive live deletion occurs before the durable commit.
use super::{check, durable, paths, recovery::remove_private_tree, types::*};
use crate::file_check;
use std::{fs, path::Path};

pub(crate) fn copy_tree(
    source: &Path,
    target: &Path,
    expected: &Fingerprint,
) -> Result<Fingerprint, String> {
    copy_tree_with_bytes(source, target, expected, None)
}

pub(crate) fn copy_tree_with_bytes(
    source: &Path,
    target: &Path,
    expected: &Fingerprint,
    bytes: Option<&mut dyn FnMut(u64)>,
) -> Result<Fingerprint, String> {
    if !matches!(expected, Fingerprint::Directory { .. }) {
        return Err(file_check::report(check::STAGED, source, file_check::TYPE));
    }
    copy_checked_tree(source, target, expected, bytes, &mut |_, _| Ok(()))
}

/// Collect the destination file fingerprints during the copy's readback pass.
pub(crate) fn copy_tree_with_fingerprints(
    source: &Path,
    target: &Path,
    expected: &Fingerprint,
    visit: &mut impl FnMut(&Path, &Fingerprint) -> Result<(), String>,
) -> Result<(), String> {
    if !matches!(expected, Fingerprint::Directory { .. }) {
        return Err(file_check::report(check::STAGED, source, file_check::TYPE));
    }
    copy_checked_tree(source, target, expected, None, visit)?;
    Ok(())
}

fn copy_checked_tree(
    source: &Path,
    target: &Path,
    expected: &Fingerprint,
    mut bytes: Option<&mut dyn FnMut(u64)>,
    visit: &mut impl FnMut(&Path, &Fingerprint) -> Result<(), String>,
) -> Result<Fingerprint, String> {
    check::expect(source, check::STAGED, expected)?;
    copy_directory(source, target, &mut |_, _| Ok(()), &mut bytes)?;
    check::expect(source, check::STAGED, expected)?;
    let after = Fingerprint::capture_with_files(target, visit)
        .map_err(|error| check::context(check::STAGED, target, &error))?;
    check::compare(target, check::STAGED, &after, expected)?;
    Ok(after)
}

pub(super) fn move_verified_tree(
    source: &Path,
    target: &Path,
    expected: &Fingerprint,
) -> Result<bool, String> {
    let mut single_links = true;
    let actual = Fingerprint::capture_with_files(source, &mut |path, _| {
        single_links &= paths::guard_single_link(path).is_ok();
        Ok(())
    })
    .map_err(|error| check::context(check::STAGED, source, &error))?;
    check::compare(source, check::STAGED, &actual, expected)?;
    if !single_links {
        return Ok(false);
    }
    move_private_tree(source, target)
}

fn move_private_tree(source: &Path, target: &Path) -> Result<bool, String> {
    match durable::rename_durable(source, target, false, check::WRITE) {
        Ok(()) => Ok(true),
        Err(durable::RenameFailure::Unchanged(_)) => Ok(false),
        Err(durable::RenameFailure::Sync(error)) => Err(error),
    }
}

pub(super) fn checked_metadata(path: &Path, stage: &str) -> Result<Option<fs::Metadata>, String> {
    paths::validate_absolute(path).map_err(|error| check::context(stage, path, &error))?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if !paths::is_link(&metadata) && (metadata.is_dir() || metadata.is_file()) => {
            Ok(Some(metadata))
        }
        Ok(_) => Err(file_check::report(stage, path, file_check::UNSAFE)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(durable::diagnostic_io(stage, path, error, file_check::READ)),
    }
}

pub(super) fn copy_directory(
    source: &Path,
    target: &Path,
    created: &mut impl FnMut(&Path, Option<&fs::File>) -> Result<(), String>,
    bytes: &mut Option<&mut dyn FnMut(u64)>,
) -> Result<(), String> {
    match checked_metadata(source, check::STAGED)? {
        Some(metadata) if metadata.is_dir() => (),
        Some(_) => return Err(file_check::report(check::STAGED, source, file_check::TYPE)),
        None => {
            return Err(file_check::report(
                check::STAGED,
                source,
                file_check::MISSING,
            ));
        }
    }
    paths::validate_absolute(target)?;
    fs::create_dir(target)
        .map_err(|error| durable::diagnostic_io(check::WRITE, target, error, file_check::WRITE))?;
    created(target, None)?;
    let read_error = |error| durable::diagnostic_io(check::STAGED, source, error, file_check::READ);
    for entry in fs::read_dir(source).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        let source = entry.path();
        let target = target.join(entry.file_name());
        if entry.file_type().map_err(read_error)?.is_dir() {
            copy_directory(&source, &target, created, bytes)?;
            continue;
        }
        match checked_metadata(&source, check::STAGED)? {
            Some(metadata) if metadata.is_file() => durable::copy_new_file(
                &source,
                &target,
                check::STAGED,
                check::WRITE,
                |file| created(&target, Some(file)),
                bytes,
            )?,
            Some(_) => {
                return Err(file_check::report(check::STAGED, &source, file_check::TYPE));
            }
            None => {
                return Err(file_check::report(
                    check::STAGED,
                    &source,
                    file_check::MISSING,
                ));
            }
        }
    }
    durable::sync_parent(target).map_err(|error| check::writing(target, &error))
}

pub(super) fn apply(
    directory: &Path,
    operation: &RecordedMutation,
    roots: &TransactionRoots,
) -> Result<(), String> {
    let RecordedMutation::Tree {
        target,
        before,
        after,
        payload,
        backup,
        temporary,
        direct_map,
    } = operation
    else {
        return Err(paths::INVALID.into());
    };
    let target_is_data = target.root == RootKind::Data;
    let target = check::resolve(target, roots, check::TARGET)?;
    let backup = check::resolve(backup, roots, check::BACKUP)?;
    let temporary = check::resolve(temporary, roots, check::STAGED)?;
    check::expect(&target, check::TARGET, before)?;
    check::expect(&backup, check::BACKUP, &Fingerprint::Missing)?;
    check::expect(&temporary, check::STAGED, &Fingerprint::Missing)?;
    if *direct_map {
        return super::direct_tree::apply(
            directory,
            &target,
            &backup,
            before,
            after,
            payload.as_deref(),
            &backup_log(directory, &backup)?,
        );
    }
    if let Some(payload) = payload {
        let payload = durable::private_path(directory, payload, check::STAGED)?;
        let mut single_links = true;
        let stored = Fingerprint::capture_with_files(&payload, &mut |path, _| {
            if target_is_data {
                single_links &= paths::guard_single_link(path).is_ok();
            }
            Ok(())
        })
        .map_err(|error| check::context(check::STAGED, &payload, &error))?;
        check::compare(&payload, check::STAGED, &stored, after)?;
        let moved = if target_is_data && single_links {
            // Data trees are already synced in the journal. Transfer the private
            // payload to the recovery-owned sibling without rewriting its files.
            move_private_tree(&payload, &temporary)?
        } else {
            false
        };
        if !moved {
            copy_tree(&payload, &temporary, after)?;
        }
    } else if *after != Fingerprint::Missing {
        return Err(paths::INVALID.into());
    }
    check::expect(&target, check::TARGET, before)?;
    if *before != Fingerprint::Missing {
        durable::rename_checked(&target, &backup, false, check::WRITE_BACKUP)?;
    }
    if *after != Fingerprint::Missing {
        if target_is_data && *before == Fingerprint::Missing {
            durable::publish_new_data_tree(&temporary, &target)?;
        } else {
            durable::rename(&temporary, &target, false)?;
        }
    }
    Ok(())
}

pub(super) fn revert(
    directory: &Path,
    operation: &RecordedMutation,
    roots: &TransactionRoots,
) -> Result<(), String> {
    let RecordedMutation::Tree {
        target,
        before,
        after,
        backup,
        temporary,
        payload,
        direct_map,
    } = operation
    else {
        return Err(paths::INVALID.into());
    };
    let target = check::resolve(target, roots, check::TARGET)?;
    let backup = check::resolve(backup, roots, check::BACKUP)?;
    let temporary = check::resolve(temporary, roots, check::STAGED)?;
    if *direct_map {
        let old_log = is_current_tree(before)
            .then(|| backup_log(directory, &backup))
            .transpose()?;
        check::expect(&temporary, check::STAGED, &Fingerprint::Missing)?;
        return super::direct_tree::revert(
            directory,
            &target,
            &backup,
            before,
            after,
            payload.as_deref(),
            old_log.as_deref(),
        );
    }
    let original = check::capture_like(&backup, check::BACKUP, before)?;
    let expected_target = if original == Fingerprint::Missing {
        before
    } else {
        after
    };
    let actual = check::capture_like(&target, check::TARGET, expected_target)?;
    // Already before or interrupted during the initial copy. The UUID sibling is
    // private, but the live tree still must match the exact authorized state.
    if original == Fingerprint::Missing && actual == *before {
        remove_private_tree(&temporary)?;
        return Ok(());
    }
    check::compare(&backup, check::BACKUP, &original, before)?;
    if actual != Fingerprint::Missing {
        check::compare(&target, check::TARGET, &actual, after)?;
    }
    remove_private_tree(&temporary)?;
    if actual != Fingerprint::Missing {
        // Keep the after tree under the owned UUID until before has been restored.
        // A crash at either rename is recognized by this same state machine.
        durable::rename(&target, &temporary, false)?;
    }
    if *before != Fingerprint::Missing {
        durable::rename(&backup, &target, false)?;
    }
    remove_private_tree(&temporary)?;
    check::expect(&target, check::RESULT, before)
}

pub(super) fn validate_cleanup(
    directory: &Path,
    operation: &RecordedMutation,
    roots: &TransactionRoots,
) -> Result<(), String> {
    let RecordedMutation::Tree {
        before,
        backup,
        temporary,
        direct_map,
        ..
    } = operation
    else {
        return Ok(());
    };
    let backup = backup.resolve(roots)?;
    let actual = check::capture_like(&backup, check::BACKUP, before)?;
    if actual != Fingerprint::Missing && actual != *before {
        check::log_mismatch(&backup, check::BACKUP, &actual, before);
        return Err(paths::MODIFIED.into());
    }
    if *direct_map && is_current_tree(before) && actual != Fingerprint::Missing {
        super::direct_tree::verify_backup(&backup_log(directory, &backup)?, &backup)?;
    }
    let temporary = temporary.resolve(roots)?;
    let actual = Fingerprint::capture(&temporary)?;
    if actual != Fingerprint::Missing {
        check::log_mismatch(&temporary, check::STAGED, &actual, &Fingerprint::Missing);
        return Err(paths::MODIFIED.into());
    }
    Ok(())
}

pub(super) fn cleanup(
    operation: &RecordedMutation,
    roots: &TransactionRoots,
) -> Result<(), String> {
    let RecordedMutation::Tree {
        before,
        backup,
        temporary,
        ..
    } = operation
    else {
        return Ok(());
    };
    let backup = backup.resolve(roots)?;
    // Purging was durably recorded after checking before. A partially removed
    // tree remains private on restart; live target is never recursively removed.
    if let Some(metadata) = checked_metadata(&backup, check::BACKUP)?
        && (!metadata.is_dir() || !matches!(before, Fingerprint::Directory { .. }))
    {
        return Err(paths::MODIFIED.into());
    }
    remove_private_tree(&backup)?;
    remove_private_tree(&temporary.resolve(roots)?)
}

fn is_current_tree(fingerprint: &Fingerprint) -> bool {
    matches!(
        fingerprint,
        Fingerprint::Directory {
            content_only: true,
            ..
        }
    )
}

fn backup_log(directory: &Path, backup: &Path) -> Result<std::path::PathBuf, String> {
    let name = backup
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(paths::INVALID)?;
    durable::private_path(
        directory,
        &format!("before/{name}.ownership"),
        check::BACKUP,
    )
}
