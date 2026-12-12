use super::*;

pub(in crate::mod_changes::transaction) fn revert(
    directory: &Path,
    target: &Path,
    backup: &Path,
    before: &Fingerprint,
    after: &Fingerprint,
    payload: Option<&str>,
    old_log: Option<&Path>,
) -> Result<(), String> {
    let original = check::capture_like(backup, check::BACKUP, before)?;
    let expected = if original == Fingerprint::Missing {
        before
    } else {
        after
    };
    let actual = check::capture_like(target, check::TARGET, expected)?;
    if original == Fingerprint::Missing && actual == *before {
        return Ok(());
    }

    let publication = payload
        .map(|relative| ownership_path(directory, relative))
        .transpose()?;
    if let Some(log) = old_log
        && original != Fingerprint::Missing
        && actual != Fingerprint::Missing
        && !publication_started(publication.as_deref())?
        && let Some(source) = read_source_ownership(log)?
    {
        // No new tree was written. Any remaining live entries must belong to the old tree.
        let backup_ownership = read_ownership(log)?;
        let actual_before = check::capture(target, check::TARGET)?;
        if actual_before == *before {
            verify_tree_entries(target, &source)?;
            remove_owned_tree(backup, &backup_ownership, target)?;
            return check::expect(target, check::RESULT, before);
        }
        let removal = source_removal_path(log);
        if !tree::checked_metadata(&removal, check::BACKUP)?
            .is_some_and(|metadata| metadata.is_file() && metadata.len() == 0)
        {
            return Err(rejected(target));
        }
        if let Some(payload) = payload {
            check::expect(
                &durable::private_path(directory, payload, check::STAGED)?,
                check::STAGED,
                after,
            )?;
        }
        check::compare(backup, check::BACKUP, &original, before)?;
        verify_backup(log, backup)?;
        remove_owned_tree(target, &source, backup)?;
        return restore(backup, target, before, old_log);
    }

    if original != Fingerprint::Missing && actual == *before {
        check::compare(backup, check::BACKUP, &original, before)?;
        verify_backup(old_log.ok_or(paths::INVALID)?, backup)?;
        return Err(rejected(target));
    }
    check::compare(backup, check::BACKUP, &original, before)?;
    if original != Fingerprint::Missing
        && let Some(log) = old_log
    {
        verify_backup(log, backup)?;
    }
    if actual != Fingerprint::Missing {
        if !publication_started(publication.as_deref())? {
            return Err(rejected(target));
        }
        let relative = payload.ok_or_else(|| rejected(target))?;
        let source = durable::private_path(directory, relative, check::STAGED)?;
        check::expect(&source, check::STAGED, after)?;
        let ownership = read_ownership(publication.as_deref().ok_or(paths::INVALID)?)?;
        remove_owned_tree(target, &ownership, &source)?;
    }
    restore(backup, target, before, old_log)
}

fn publication_started(log: Option<&Path>) -> Result<bool, String> {
    let Some(log) = log else {
        return Ok(false);
    };
    Ok(tree::checked_metadata(log, check::STAGED)?.is_some_and(|meta| meta.len() != 0))
}

fn read_source_ownership(backup_log: &Path) -> Result<Option<Ownership>, String> {
    let log = source_ownership_path(backup_log);
    if tree::checked_metadata(&log, check::BACKUP)?.is_none() {
        return Ok(None);
    }
    let ownership = read_ownership(&log)?;
    if !ownership.complete {
        return Err(rejected(&log));
    }
    Ok(Some(ownership))
}

fn remove_owned_tree(root: &Path, ownership: &Ownership, source: &Path) -> Result<(), String> {
    let mut observed = Vec::new();
    inspect(root, root, ownership, Some(source), &mut observed)?;
    for relative in observed.iter().rev() {
        let entry = &ownership.entries[relative];
        if entry.directory {
            let path = root.join(relative);
            if identity(&path, true)? != entry.identity {
                return Err(rejected(&path));
            }
            super::super::permissions::make_writable(&path)?;
        }
    }
    for relative in observed {
        let entry = &ownership.entries[&relative];
        let path = root.join(&relative);
        if entry.directory {
            if identity(&path, true)? != entry.identity {
                return Err(rejected(&path));
            }
            fs::remove_dir(&path).map_err(|error| writing(&path, error))?;
            durable::sync_parent(&path)?;
        } else {
            let current = check::capture(&path, check::TARGET)?;
            if !copy_matches(
                &path,
                &source.join(&relative),
                ownership.partial_file.as_deref() == Some(&relative),
            )? || identity(&path, false)? != entry.identity
            {
                return Err(rejected(&path));
            }
            durable::remove_file_checked(&path, &current, true)?;
        }
    }
    check::expect(root, check::RESULT, &Fingerprint::Missing)
}

fn restore(
    backup: &Path,
    target: &Path,
    before: &Fingerprint,
    old_log: Option<&Path>,
) -> Result<(), String> {
    if *before != Fingerprint::Missing {
        check::expect(backup, check::BACKUP, before)?;
        if let Some(log) = old_log {
            let ownership = verify_owned_tree(log, backup)?;
            let root = ownership.entries.get("").ok_or(paths::INVALID)?;
            publication::rename_owned(backup, target, &root.identity, true, check::WRITE).map_err(
                |failure| match failure {
                    durable::RenameFailure::Unchanged(error)
                    | durable::RenameFailure::Sync(error) => error,
                },
            )?;
        } else {
            durable::rename(backup, target, false)?;
        }
    }
    check::expect(target, check::RESULT, before)
}
