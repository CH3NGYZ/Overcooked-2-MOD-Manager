use crate::{
    app_state::AppState,
    file_check,
    file_metadata::FileIdentity,
    framework::ensure_copy_paths_disjoint,
    mod_changes::{
        guard,
        transaction::{self, Fingerprint},
    },
    mods::file_state::PLUGINS_DIR,
};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

pub(crate) const SAVE_FILES: &str = "savefiles";
pub(super) const LEVELS: &str = "levels";
const BACKUP_WRITE: &str = "modChanges.writeInstallBackup";
const STAGED_VERIFY: &str = "modChanges.verifyStagedFile";
const STAGED_WRITE: &str = "modChanges.writeInstallFile";
const BACKUP_TIMESTAMP: &str = "%Y-%m-%d_%H-%M-%S_%3f";
pub(super) const REPAIR_BACKUP_MARKER: &str = ".oc2mm-diy-repair";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RepairTrees {
    pub plugins: PathBuf,
    pub save_files: Option<PathBuf>,
    pub levels: Option<PathBuf>,
}

impl RepairTrees {
    pub(crate) fn in_backup(&self, backup: &Path) -> Result<Self, String> {
        let plugins = backup.join("plugins");
        transaction::validate_path(&plugins)?;
        let within_snapshot = |path: &Path| {
            let relative = path
                .strip_prefix(&self.plugins)
                .map_err(|_| "archive.pathEscape")?;
            let target = plugins.join(relative);
            transaction::validate_path(&target)?;
            Ok::<_, String>(target)
        };
        Ok(Self {
            save_files: self
                .save_files
                .as_deref()
                .map(within_snapshot)
                .transpose()?,
            levels: self.levels.as_deref().map(within_snapshot).transpose()?,
            plugins,
        })
    }
}

pub(crate) fn inspect(
    game_root: &Path,
    package_root: Option<&Path>,
) -> Result<RepairTrees, String> {
    let plugins = game_root.join(PLUGINS_DIR);
    read_directory(&plugins)?;
    let (save_files, levels) = match package_root {
        Some(package) => {
            ensure_package_root(&plugins, package)?;
            (
                nonempty_directory(package.join(SAVE_FILES))?,
                nonempty_directory(package.join(LEVELS))?,
            )
        }
        None => (None, None),
    };
    Ok(RepairTrees {
        plugins,
        save_files,
        levels,
    })
}

fn ensure_package_root(plugins: &Path, package: &Path) -> Result<(), String> {
    if !package.starts_with(plugins) {
        return Err(file_check::report(
            STAGED_VERIFY,
            package,
            file_check::UNSAFE,
        ));
    }
    if read_directory(package)?.is_none() {
        return Err(file_check::report(
            STAGED_VERIFY,
            package,
            file_check::MISSING,
        ));
    }
    Ok(())
}

fn read_directory(path: &Path) -> Result<Option<fs::ReadDir>, String> {
    transaction::validate_path(path)?;
    match fs::read_dir(path) {
        Ok(entries) => Ok(Some(entries)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(file_check::report_io(
            STAGED_VERIFY,
            path,
            error,
            file_check::READ,
        )),
    }
}

fn nonempty_directory(path: PathBuf) -> Result<Option<PathBuf>, String> {
    let Some(mut entries) = read_directory(&path)? else {
        return Ok(None);
    };
    let entry = entries
        .next()
        .transpose()
        .map_err(|error| file_check::report_io(STAGED_VERIFY, &path, error, file_check::READ))?;
    Ok(entry.is_some().then_some(path))
}

pub(crate) fn ensure_repairable_plugins(plugins: &Path) -> Result<(), String> {
    walk_plugins(plugins, |entry| {
        let path = entry.path();
        let file_type = entry.file_type();
        if file_type.is_file() {
            let file = fs::File::open(path).map_err(|error| {
                file_check::report_io(STAGED_VERIFY, path, error, file_check::READ)
            })?;
            if !transaction::has_single_link(&file) {
                return Err(file_check::report(STAGED_VERIFY, path, file_check::LINK));
            }
        } else if !file_type.is_dir() {
            return Err(file_check::report(STAGED_VERIFY, path, file_check::UNSAFE));
        }
        Ok(None)
    })?;
    Ok(())
}

pub(crate) fn orphaned_data(plugins: &Path) -> Result<Option<PathBuf>, String> {
    walk_plugins(plugins, |entry| {
        let name = entry.file_name();
        if entry.file_type().is_dir()
            && (name.eq_ignore_ascii_case(SAVE_FILES) || name.eq_ignore_ascii_case(LEVELS))
        {
            nonempty_directory(entry.into_path())
        } else {
            Ok(None)
        }
    })
}

fn walk_plugins(
    plugins: &Path,
    mut inspect_entry: impl FnMut(walkdir::DirEntry) -> Result<Option<PathBuf>, String>,
) -> Result<Option<PathBuf>, String> {
    if read_directory(plugins)?.is_none() {
        return Ok(None);
    }
    for item in walkdir::WalkDir::new(plugins)
        .min_depth(1)
        .follow_links(false)
        .follow_root_links(false)
    {
        let entry = item.map_err(|error| {
            file_check::report(
                STAGED_VERIFY,
                error.path().unwrap_or(plugins),
                file_check::READ,
            )
        })?;
        transaction::validate_path(entry.path())?;
        if let Some(path) = inspect_entry(entry)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

pub(crate) fn backup_directory(backups: &Path, label: &str) -> Result<PathBuf, String> {
    if !matches!(label, "diy-repair" | "diy-saves") {
        return Err("backup.wrongKind".into());
    }
    let group = backups.join(label);
    transaction::validate_path(&group)?;
    fs::create_dir_all(&group)
        .map_err(|error| file_check::report_io(BACKUP_WRITE, &group, error, file_check::WRITE))?;
    let timestamp = chrono::Local::now().format(BACKUP_TIMESTAMP).to_string();
    for suffix in 0..1000 {
        let name = if suffix == 0 {
            timestamp.clone()
        } else {
            format!("{timestamp}-{suffix:03}")
        };
        let directory = group.join(name);
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(file_check::report_io(
                    BACKUP_WRITE,
                    &directory,
                    error,
                    file_check::WRITE,
                ));
            }
        }
    }
    Err(file_check::report(BACKUP_WRITE, &group, file_check::EXISTS))
}

fn repair_backup_group(path: &Path) -> Result<&Path, String> {
    let group = path.parent().ok_or("archive.pathEscape")?;
    if group.file_name().and_then(|name| name.to_str()) != Some("diy-repair") {
        return Err("backup.wrongKind".into());
    }
    Ok(group)
}

fn directory_identity(path: &Path) -> Result<FileIdentity, String> {
    transaction::validate_path(path)?;
    FileIdentity::capture_directory(path)
        .map_err(|error| file_check::report_io(BACKUP_WRITE, path, error, file_check::READ))?
        .ok_or_else(|| file_check::report(BACKUP_WRITE, path, file_check::MISSING))
}

fn repair_backup_mark(path: &Path, game: &FileIdentity) -> Result<Vec<u8>, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| is_backup_name(name))
        .ok_or("backup.wrongKind")?;
    serde_json::to_vec(&(name, directory_identity(path)?, game))
        .map_err(|_| "backup.wrongKind".into())
}

pub(super) fn mark_repair_backup(path: &Path, game: &Path) -> Result<(), String> {
    repair_backup_group(path)?;
    let mark = repair_backup_mark(path, &directory_identity(game)?)?;
    let marker = path.join(REPAIR_BACKUP_MARKER);
    transaction::validate_path(&marker)?;
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&marker)
        .and_then(|mut file| {
            file.write_all(&mark)?;
            file.sync_all()
        })
        .map_err(|error| file_check::report_io(BACKUP_WRITE, &marker, error, file_check::WRITE))
}

fn has_repair_backup_mark(path: &Path, game: &FileIdentity) -> bool {
    let marker = path.join(REPAIR_BACKUP_MARKER);
    if transaction::validate_path(&marker).is_err()
        || !fs::symlink_metadata(&marker).is_ok_and(|metadata| metadata.is_file())
    {
        return false;
    }
    let Ok(expected) = repair_backup_mark(path, game) else {
        return false;
    };
    let Ok(file) = fs::File::open(&marker) else {
        return false;
    };
    let mut actual = Vec::new();
    transaction::has_single_link(&file)
        && file
            .take(expected.len() as u64 + 1)
            .read_to_end(&mut actual)
            .is_ok()
        && actual == expected
}

pub(super) fn prune_repair_backups(
    state: &AppState,
    current: &Path,
    game: &Path,
) -> Result<(), String> {
    let group = repair_backup_group(current)?;
    let game = directory_identity(game)?;
    if !has_repair_backup_mark(current, &game) {
        return Err(file_check::report(
            BACKUP_WRITE,
            current,
            file_check::CONTENT,
        ));
    }
    let Some(entries) = read_directory(group)? else {
        return Ok(());
    };
    let current_key = transaction::path_key(current);
    let read_error = |error| file_check::report_io(BACKUP_WRITE, group, error, file_check::READ);
    'backups: for entry in entries {
        let entry = entry.map_err(read_error)?;
        let path = entry.path();
        if transaction::path_key(&path) == current_key
            || !entry.file_name().to_str().is_some_and(is_backup_name)
            || !entry.file_type().map_err(read_error)?.is_dir()
            || !has_repair_backup_mark(&path, &game)
        {
            continue;
        }
        guard::protect_recovery_material(state, std::slice::from_ref(&path))?;
        let Some(children) = read_directory(&path)? else {
            continue;
        };
        let mut owned = Vec::new();
        for child in children {
            let child = child.map_err(read_error)?;
            if child.file_name() == REPAIR_BACKUP_MARKER {
                continue;
            }
            if !matches!(child.file_name().to_str(), Some("plugins" | "manifests"))
                || !child.file_type().map_err(read_error)?.is_dir()
            {
                continue 'backups;
            }
            owned.push(child.path());
        }
        ensure_repairable_plugins(&path)?;
        let write_error = |path: &Path, error| {
            file_check::report_io(BACKUP_WRITE, path, error, file_check::WRITE)
        };
        for directory in owned {
            if !has_repair_backup_mark(&path, &game) {
                return Err(file_check::report(BACKUP_WRITE, &path, file_check::CONTENT));
            }
            transaction::validate_path(&directory)?;
            match fs::remove_dir_all(&directory) {
                Ok(()) => (),
                Err(error) if error.kind() == ErrorKind::NotFound => (),
                Err(error) => return Err(write_error(&directory, error)),
            }
        }
        if !has_repair_backup_mark(&path, &game) {
            return Err(file_check::report(BACKUP_WRITE, &path, file_check::CONTENT));
        }
        let marker = path.join(REPAIR_BACKUP_MARKER);
        fs::remove_file(&marker).map_err(|error| write_error(&marker, error))?;
        fs::remove_dir(&path).map_err(|error| write_error(&path, error))?;
    }
    Ok(())
}

fn is_backup_name(name: &str) -> bool {
    let Some((stamp, suffix)) = name.split_at_checked(23) else {
        return false;
    };
    chrono::NaiveDateTime::parse_from_str(stamp, BACKUP_TIMESTAMP)
        .is_ok_and(|time| time.format(BACKUP_TIMESTAMP).to_string() == stamp)
        && (suffix.is_empty()
            || suffix.len() == 4
                && suffix.starts_with('-')
                && suffix.as_bytes()[1..].iter().all(u8::is_ascii_digit)
                && suffix != "-000")
}

pub(crate) fn copy_tree(
    source: &Path,
    target: &Path,
    expected: &Fingerprint,
) -> Result<Fingerprint, String> {
    ensure_copy_paths_disjoint(source, target)?;
    transaction::stage_tree(source, target, expected)
}

pub(super) fn restore_saves(source: &Path, target: &Path) -> Result<(), String> {
    let expected = Fingerprint::capture(source)?;
    if nonempty_directory(target.to_path_buf())?.is_some() {
        return Err(file_check::report(STAGED_WRITE, target, file_check::EXISTS));
    }
    match fs::remove_dir(target) {
        Ok(()) => (),
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(error) => {
            return Err(file_check::report_io(
                STAGED_WRITE,
                target,
                error,
                file_check::WRITE,
            ));
        }
    }
    copy_tree(source, target, &expected)?;
    Ok(())
}

pub(super) fn omit_disabled_samples(
    staged_plugins: &Path,
    new_package_root: &Path,
    game_root: &Path,
) -> Result<(), String> {
    ensure_package_root(staged_plugins, new_package_root)?;
    let disabled = crate::level_sets::disabled_root(game_root);
    ensure_copy_paths_disjoint(&disabled, new_package_root)?;
    let disabled = named_entries(&disabled)?;
    if disabled.is_empty() {
        return Ok(());
    }
    let levels = new_package_root.join(LEVELS);
    for (key, (name, kind)) in named_entries(&levels)? {
        if kind.is_dir() && disabled.contains_key(&key) {
            transaction::remove_private_tree(&levels.join(name))?;
        }
    }
    Ok(())
}

pub(super) fn restore_levels(source: &Path, target: &Path) -> Result<(), String> {
    ensure_copy_paths_disjoint(source, target)?;
    let expected = Fingerprint::capture(source)?;
    if Fingerprint::capture(target)? == Fingerprint::Missing {
        copy_tree(source, target, &expected)?;
        return Ok(());
    }
    let old = named_entries(source)?;
    let new = named_entries(target)?;
    for (name, (path, kind)) in &new {
        if let Some((_, old_kind)) = old.get(name)
            && !(old_kind.is_dir() && kind.is_dir())
        {
            return Err(file_check::report(
                STAGED_WRITE,
                &target.join(path),
                file_check::EXISTS,
            ));
        }
    }
    let parent = target.parent().ok_or("archive.pathEscape")?;
    let scratch = tempfile::Builder::new()
        .prefix(".diy-levels-")
        .tempdir_in(parent)
        .map_err(|error| file_check::report_io(STAGED_WRITE, parent, error, file_check::WRITE))?;
    let restored = scratch.path().join("restored");
    copy_tree(source, &restored, &expected)?;
    for (name, (path, _)) in new {
        if !old.contains_key(&name) {
            transaction::durable_rename(&target.join(&path), &restored.join(&path), false)?;
        }
    }
    transaction::durable_rename(target, &scratch.path().join("bundled"), false)?;
    transaction::durable_rename(&restored, target, false)?;
    transaction::remove_private_tree(scratch.path())?;
    Ok(())
}

fn named_entries(path: &Path) -> Result<BTreeMap<String, (OsString, fs::FileType)>, String> {
    let Some(entries) = read_directory(path)? else {
        return Ok(BTreeMap::new());
    };
    let read_error = |error| file_check::report_io(STAGED_VERIFY, path, error, file_check::READ);
    let mut by_name = BTreeMap::new();
    for entry in entries {
        let entry = entry.map_err(read_error)?;
        let name = entry.file_name();
        let key = transaction::path_key(Path::new(&name));
        let kind = entry.file_type().map_err(read_error)?;
        if by_name.insert(key, (name, kind)).is_some() {
            return Err(file_check::report(
                STAGED_VERIFY,
                &entry.path(),
                file_check::EXISTS,
            ));
        }
    }
    Ok(by_name)
}

#[cfg(test)]
mod tests;
