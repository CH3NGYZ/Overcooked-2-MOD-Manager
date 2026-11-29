use super::{check, durable, engine, paths, tree, types::*};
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
    let relative = path.strip_prefix(root).map_err(|_| paths::INVALID)?;
    let relative = relative.to_str().ok_or(paths::UNSAFE)?.replace('\\', "/");
    if !relative.is_empty() {
        paths::validate_relative(&relative)?;
    }
    let entry = OwnedEntry {
        relative,
        identity: if let Some(file) = file {
            FileIdentity::from_file(file).map_err(|error| writing(path, error))?
        } else {
            identity(path, true)?
        },
        directory: file.is_none(),
    };
    serde_json::to_writer(&mut *log, &entry)
        .map_err(|error| writing(journal, std::io::Error::other(error)))?;
    log.write_all(b"\n")
        .and_then(|()| log.sync_all())
        .map_err(|error| writing(journal, error))
}

fn read_ownership(path: &Path) -> Result<Ownership, String> {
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
        durable::rename_checked(target, backup, false, check::WRITE_BACKUP)?;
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
        log.write_all(b"null\n")
            .and_then(|()| log.sync_all())
            .map_err(|error| writing(&journal, error))?;
    }
    Ok(())
}

fn copy_matches(path: &Path, source: &Path, allow_prefix: bool) -> Result<bool, String> {
    paths::validate_absolute(source)?;
    let read = |error| file_check::report_io(check::TARGET, path, error, file_check::READ);
    let mut observed = File::open(path).map_err(read)?;
    let mut staged = File::open(source).map_err(read)?;
    let len = observed.metadata().map_err(read)?.len();
    let source_len = staged.metadata().map_err(read)?.len();
    if len > source_len || (!allow_prefix && len != source_len) {
        return Ok(false);
    }
    let mut available = len;
    let mut left = [0; 16 * 1024];
    let mut right = [0; 16 * 1024];
    while available > 0 {
        let count = available.min(left.len() as u64) as usize;
        observed.read_exact(&mut left[..count]).map_err(read)?;
        staged.read_exact(&mut right[..count]).map_err(read)?;
        if left[..count] != right[..count] {
            return Ok(false);
        }
        available -= count as u64;
    }
    Ok(observed.metadata().map_err(read)?.len() == len)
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
    let ownership = read_ownership(&ownership_path(directory, payload)?)?;
    let mut observed = Vec::new();
    inspect(target, target, &ownership, None, &mut observed)?;
    if !ownership.complete || observed.len() != ownership.entries.len() {
        return Err(rejected(target));
    }
    Ok(())
}

pub(super) fn revert(
    directory: &Path,
    target: &Path,
    backup: &Path,
    before: &Fingerprint,
    after: &Fingerprint,
    payload: Option<&str>,
) -> Result<(), String> {
    let actual = check::capture(target, check::TARGET)?;
    let original = check::capture(backup, check::BACKUP)?;
    if original == Fingerprint::Missing && actual == *before {
        return Ok(());
    }
    check::compare(backup, check::BACKUP, &original, before, false)?;
    if actual != Fingerprint::Missing {
        let relative = payload.ok_or_else(|| rejected(target))?;
        let source = durable::private_path(directory, relative, check::STAGED)?;
        check::expect(&source, check::STAGED, after)?;
        let ownership = read_ownership(&ownership_path(directory, relative)?)?;
        let mut observed = Vec::new();
        inspect(target, target, &ownership, Some(&source), &mut observed)?;
        for relative in observed.iter().rev() {
            let entry = &ownership.entries[relative];
            if entry.directory {
                let path = target.join(relative);
                if identity(&path, true)? != entry.identity {
                    return Err(rejected(&path));
                }
                engine::make_writable(&path, &check::capture(&path, check::TARGET)?)?;
            }
        }
        for relative in observed {
            let entry = &ownership.entries[&relative];
            let path = target.join(&relative);
            if identity(&path, entry.directory)? != entry.identity {
                return Err(rejected(&path));
            }
            if entry.directory {
                fs::remove_dir(&path).map_err(|error| writing(&path, error))?;
                durable::sync_parent(&path)?;
            } else {
                let current = check::capture(&path, check::TARGET)?;
                if !copy_matches(
                    &path,
                    &source.join(&relative),
                    ownership.partial_file.as_deref() == Some(&relative),
                )? {
                    return Err(rejected(&path));
                }
                durable::remove_file_checked(&path, &current, true)?;
            }
        }
    }
    if *before != Fingerprint::Missing {
        check::expect(backup, check::BACKUP, before)?;
        durable::rename(backup, target, false)?;
    }
    check::expect(target, check::RESULT, before)
}
