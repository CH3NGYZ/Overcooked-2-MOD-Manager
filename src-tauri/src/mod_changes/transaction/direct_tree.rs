use super::{check, durable, paths, publication, tree, types::*};
use crate::{file_check, file_metadata::FileIdentity};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const OWNERSHIP_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct OwnedEntry {
    relative: String,
    identity: FileIdentity,
    directory: bool,
}

struct Ownership {
    entries: BTreeMap<String, OwnedEntry>,
    partial_file: Option<String>,
    complete: bool,
}

pub(super) fn is_map(target: &TransactionPath) -> bool {
    target.root == RootKind::Game && is_map_tree_path(Path::new(&target.relative))
}

pub(crate) fn is_map_tree_path(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let parent = paths::key(parent);
    let disabled = paths::key(&crate::level_sets::disabled_root(Path::new("")));
    parent == disabled
        || (parent.ends_with("/levels")
            && parent.starts_with(&format!(
                "{}/",
                paths::key(Path::new(crate::mods::file_state::PLUGINS_DIR))
            )))
}

fn identity(path: &Path, directory: bool) -> Result<FileIdentity, String> {
    paths::validate_absolute(path)?;
    let result = if directory {
        FileIdentity::capture_directory(path)
    } else {
        FileIdentity::capture(path)
    };
    result
        .map_err(|error| file_check::report_io(check::TARGET, path, error, file_check::READ))?
        .ok_or_else(|| file_check::report(check::TARGET, path, file_check::MISSING))
}

fn rejected(path: &Path) -> String {
    file_check::report(check::TARGET, path, file_check::CONTENT)
}

fn writing(path: &Path, error: std::io::Error) -> String {
    durable::diagnostic_io(check::WRITE, path, error, file_check::WRITE)
}

fn ownership_path(directory: &Path, payload: &str) -> Result<PathBuf, String> {
    durable::private_path(directory, &format!("{payload}.ownership"), check::STAGED)
}

pub(super) fn register(
    log: &mut File,
    journal: &Path,
    root: &Path,
    path: &Path,
    file: Option<&File>,
) -> Result<(), String> {
    let identity = if let Some(file) = file {
        FileIdentity::from_file(file).map_err(|error| writing(path, error))?
    } else {
        identity(path, true)?
    };
    write_owned(log, journal, root, path, identity, file.is_none())
}

fn write_owned(
    log: &mut File,
    journal: &Path,
    root: &Path,
    path: &Path,
    identity: FileIdentity,
    directory: bool,
) -> Result<(), String> {
    let relative = path.strip_prefix(root).map_err(|_| paths::INVALID)?;
    let relative = relative
        .to_str()
        .ok_or(paths::UNSAFE)?
        .replace(char::from(92), "/");
    if !relative.is_empty() {
        paths::validate_relative(&relative)?;
    }
    let entry = OwnedEntry {
        relative,
        identity,
        directory,
    };
    serde_json::to_writer(&mut *log, &entry)
        .map_err(|error| writing(journal, std::io::Error::other(error)))?;
    log.write_all(b"\n")
        .and_then(|()| log.sync_all())
        .map_err(|error| writing(journal, error))
}

fn read_ownership(path: &Path) -> Result<Ownership, String> {
    paths::validate_absolute(path)?;
    let mut contents = String::new();
    File::open(path)
        .and_then(|file| file.take(OWNERSHIP_LIMIT + 1).read_to_string(&mut contents))
        .map_err(|error| file_check::report_io(check::STAGED, path, error, file_check::READ))?;
    if contents.len() as u64 > OWNERSHIP_LIMIT || !contents.ends_with('\n') {
        return Err(paths::INVALID.into());
    }
    let mut entries = BTreeMap::new();
    let mut lines = contents.lines().peekable();
    let mut partial_file = None;
    let mut complete = false;
    while let Some(line) = lines.next() {
        let entry: Option<OwnedEntry> = serde_json::from_str(line).map_err(|_| paths::INVALID)?;
        let Some(entry) = entry else {
            if lines.peek().is_some() || entries.is_empty() {
                return Err(paths::INVALID.into());
            }
            complete = true;
            break;
        };
        if !entry.relative.is_empty() {
            paths::validate_relative(&entry.relative)?;
        } else if !entry.directory {
            return Err(paths::INVALID.into());
        }
        if lines.peek().is_none() && !entry.directory {
            partial_file = Some(entry.relative.clone());
        }
        if entries.insert(entry.relative.clone(), entry).is_some() {
            return Err(paths::INVALID.into());
        }
    }
    Ok(Ownership {
        entries,
        partial_file,
        complete,
    })
}

pub(super) fn apply(
    directory: &Path,
    target: &Path,
    backup: &Path,
    before: &Fingerprint,
    after: &Fingerprint,
    payload: Option<&str>,
    old_log: &Path,
) -> Result<(), String> {
    let staged = payload
        .map(|relative| {
            let source = durable::private_path(directory, relative, check::STAGED)?;
            check::expect(&source, check::STAGED, after)?;
            let journal = ownership_path(directory, relative)?;
            let log = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&journal)
                .map_err(|error| writing(&journal, error))?;
            durable::sync_parent(&journal)?;
            Ok::<_, String>((source, journal, log))
        })
        .transpose()?;
    if staged.is_some() != matches!(after, Fingerprint::Directory { .. }) {
        return Err(paths::INVALID.into());
    }
    check::expect(target, check::TARGET, before)?;
    if *before != Fingerprint::Missing {
        move_or_copy_original_tree(target, backup, before, old_log, publication::rename_owned)?;
    }
    if let Some((source, journal, mut log)) = staged {
        tree::copy_directory(
            &source,
            target,
            &mut |path, file| register(&mut log, &journal, target, path, file),
            &mut None,
        )?;
        check::expect(target, check::RESULT, after)?;
        check::expect(&source, check::STAGED, after)?;
        finish_log(&mut log, &journal)?;
    }
    Ok(())
}

struct TreeEntry {
    relative: PathBuf,
    identity: FileIdentity,
    directory: bool,
}

pub(super) fn move_or_copy_original_tree(
    source: &Path,
    backup: &Path,
    before: &Fingerprint,
    journal: &Path,
    rename: impl FnOnce(
        &Path,
        &Path,
        &FileIdentity,
        bool,
        &str,
    ) -> Result<FileIdentity, durable::RenameFailure>,
) -> Result<(), String> {
    check::expect(source, check::TARGET, before)?;
    let identities = capture_identities(source)?;
    check::expect(source, check::TARGET, before)?;
    check::expect(backup, check::BACKUP, &Fingerprint::Missing)?;
    let mut log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(journal)
        .map_err(|error| writing(journal, error))?;
    durable::sync_parent(journal)?;
    match rename(
        source,
        backup,
        &identities[0].identity,
        true,
        check::WRITE_BACKUP,
    ) {
        Ok(moved) => {
            for (index, entry) in identities.into_iter().enumerate() {
                let path = backup.join(&entry.relative);
                let expected = if index == 0 {
                    moved.clone()
                } else {
                    entry.identity
                };
                if identity(&path, entry.directory)? != expected {
                    return Err(rejected(&path));
                }
                if !entry.directory {
                    paths::guard_single_link(&path)?;
                }
                write_owned(&mut log, journal, backup, &path, expected, entry.directory)?;
            }
            check::expect(backup, check::BACKUP, before)?;
            finish_log(&mut log, journal)
        }
        Err(durable::RenameFailure::Sync(error)) => Err(error),
        Err(durable::RenameFailure::Unchanged(_)) => {
            check::expect(source, check::TARGET, before)?;
            verify_identities(source, &identities)?;
            write_source_ownership(journal, source, &identities)?;
            tree::copy_directory(
                source,
                backup,
                &mut |path, file| register(&mut log, journal, backup, path, file),
                &mut None,
            )?;
            check::expect(backup, check::BACKUP, before)?;
            verify_owned_tree(journal, backup)?;
            finish_log(&mut log, journal)?;
            check::expect(source, check::TARGET, before)?;
            verify_identities(source, &identities)?;
            mark_source_removal(journal)?;
            remove_original_tree(source, backup, &identities)
        }
    }
}

fn write_source_ownership(
    journal: &Path,
    source: &Path,
    entries: &[TreeEntry],
) -> Result<(), String> {
    let path = source_ownership_path(journal);
    let mut log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| writing(&path, error))?;
    durable::sync_parent(&path)?;
    for entry in entries {
        write_owned(
            &mut log,
            &path,
            source,
            &source.join(&entry.relative),
            entry.identity.clone(),
            entry.directory,
        )?;
    }
    finish_log(&mut log, &path)
}

fn finish_log(log: &mut File, journal: &Path) -> Result<(), String> {
    log.write_all(b"null\n")
        .and_then(|()| log.sync_all())
        .map_err(|error| writing(journal, error))
}

fn capture_identities(root: &Path) -> Result<Vec<TreeEntry>, String> {
    fn collect(root: &Path, path: &Path, output: &mut Vec<TreeEntry>) -> Result<(), String> {
        let metadata = tree::checked_metadata(path, check::TARGET)?
            .ok_or_else(|| file_check::report(check::TARGET, path, file_check::MISSING))?;
        let directory = metadata.is_dir();
        if !directory {
            paths::guard_single_link(path)?;
        }
        let relative = path.strip_prefix(root).map_err(|_| paths::INVALID)?;
        output.push(TreeEntry {
            relative: relative.to_path_buf(),
            identity: identity(path, directory)?,
            directory,
        });
        if directory {
            let read = |error| file_check::report_io(check::TARGET, path, error, file_check::READ);
            for child in fs::read_dir(path).map_err(read)? {
                collect(root, &child.map_err(read)?.path(), output)?;
            }
        }
        Ok(())
    }

    let mut entries = Vec::new();
    collect(root, root, &mut entries)?;
    Ok(entries)
}

fn verify_identities(root: &Path, entries: &[TreeEntry]) -> Result<(), String> {
    for entry in entries {
        let path = root.join(&entry.relative);
        if identity(&path, entry.directory)? != entry.identity {
            return Err(rejected(&path));
        }
        if !entry.directory {
            paths::guard_single_link(&path)?;
        }
    }
    Ok(())
}

fn remove_original_tree(root: &Path, backup: &Path, entries: &[TreeEntry]) -> Result<(), String> {
    for entry in entries.iter().rev() {
        let path = root.join(&entry.relative);
        let saved = backup.join(&entry.relative);
        if identity(&path, entry.directory)? != entry.identity {
            return Err(rejected(&path));
        }
        let expected = check::capture(&saved, check::BACKUP)?;
        if entry.directory {
            super::permissions::make_writable(&path)?;
            fs::remove_dir(&path).map_err(|error| writing(&path, error))?;
            durable::sync_parent(&path)?;
        } else {
            paths::guard_single_link(&path)?;
            let actual = check::capture(&path, check::TARGET)?;
            check::compare(&path, check::TARGET, &actual, &expected)?;
            durable::remove_file_checked(&path, &actual, true)?;
        }
    }
    check::expect(root, check::RESULT, &Fingerprint::Missing)
}

pub(super) fn copy_matches(path: &Path, source: &Path, allow_prefix: bool) -> Result<bool, String> {
    if !allow_prefix {
        let expected = check::capture(source, check::STAGED)?;
        return Ok(matches!(expected, Fingerprint::File { .. })
            && check::capture(path, check::TARGET)? == expected);
    }
    for (candidate, stage) in [(path, check::TARGET), (source, check::STAGED)] {
        if !tree::checked_metadata(candidate, stage)?.is_some_and(|metadata| metadata.is_file()) {
            return Ok(false);
        }
    }
    let read = |error| file_check::report_io(check::TARGET, path, error, file_check::READ);
    let mut observed = File::open(path).map_err(read)?;
    let staged = File::open(source)
        .map_err(|error| file_check::report_io(check::STAGED, source, error, file_check::READ))?;
    let len = observed.metadata().map_err(read)?.len();
    if len > staged.metadata().map_err(read)?.len() {
        return Ok(false);
    }
    let observed_hash = crate::archive::sha256_reader(&mut observed).map_err(read)?;
    let mut prefix = staged.take(len);
    let expected_hash = crate::archive::sha256_reader(&mut prefix).map_err(read)?;
    Ok(prefix.limit() == 0
        && observed.metadata().map_err(read)?.len() == len
        && observed_hash == expected_hash)
}

fn inspect(
    root: &Path,
    path: &Path,
    ownership: &Ownership,
    source: Option<&Path>,
    observed: &mut Vec<String>,
) -> Result<(), String> {
    let relative = path.strip_prefix(root).map_err(|_| paths::INVALID)?;
    let relative = relative.to_str().ok_or(paths::UNSAFE)?.replace('\\', "/");
    let entry = ownership
        .entries
        .get(&relative)
        .ok_or_else(|| rejected(path))?;
    if identity(path, entry.directory)? != entry.identity {
        return Err(rejected(path));
    }
    if entry.directory {
        let read = |error| file_check::report_io(check::TARGET, path, error, file_check::READ);
        for child in fs::read_dir(path).map_err(read)? {
            inspect(
                root,
                &child.map_err(read)?.path(),
                ownership,
                source,
                observed,
            )?;
        }
    } else {
        paths::guard_single_link(path)?;
        if let Some(source) = source
            && !copy_matches(
                path,
                &source.join(&relative),
                ownership.partial_file.as_deref() == Some(&relative),
            )?
        {
            return Err(rejected(path));
        }
    }
    observed.push(relative);
    Ok(())
}

pub(super) fn verify_published(
    directory: &Path,
    target: &Path,
    payload: &str,
) -> Result<(), String> {
    let ownership = verify_owned_tree(&ownership_path(directory, payload)?, target)?;
    if !ownership.complete {
        return Err(rejected(target));
    }
    Ok(())
}

pub(super) fn verify_backup(journal: &Path, target: &Path) -> Result<(), String> {
    let ownership = verify_owned_tree(journal, target)?;
    if !ownership.complete {
        return Err(rejected(target));
    }
    Ok(())
}

fn verify_owned_tree(journal: &Path, target: &Path) -> Result<Ownership, String> {
    let ownership = read_ownership(journal)?;
    verify_tree_entries(target, &ownership)?;
    Ok(ownership)
}

fn verify_tree_entries(target: &Path, ownership: &Ownership) -> Result<(), String> {
    let mut observed = Vec::new();
    inspect(target, target, ownership, None, &mut observed)?;
    if observed.len() != ownership.entries.len() {
        return Err(rejected(target));
    }
    Ok(())
}

fn source_ownership_path(backup_log: &Path) -> PathBuf {
    backup_log.with_extension("source-ownership")
}

fn source_removal_path(backup_log: &Path) -> PathBuf {
    backup_log.with_extension("source-removal")
}

fn mark_source_removal(backup_log: &Path) -> Result<(), String> {
    let path = source_removal_path(backup_log);
    paths::validate_absolute(&path)?;
    let marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| writing(&path, error))?;
    marker.sync_all().map_err(|error| writing(&path, error))?;
    durable::sync_parent(&path)
}

mod recovery;
pub(super) use recovery::revert;

#[cfg(test)]
mod tests;
