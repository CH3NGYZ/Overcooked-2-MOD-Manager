use super::{
    LOCK_TIMEOUT, UNSAFE, completed_reset_token, directory_prompt, legacy,
    storage::{ResetPaths, ResetRecord, normalized, overlaps, wait_for_lock},
};
use crate::mod_changes::transaction;
use crate::user_paths::{self, DataRoot, DataRootError, DirectoryProblem, windows_data_root};
use directory_prompt::{Choice, Issue};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(super) fn select(location: &Path) -> Result<Option<DataRoot>, String> {
    loop {
        match user_paths::locate_root(location) {
            Ok(root) => return Ok(Some(root)),
            Err(DataRootError::Location(error)) => return Err(error),
            Err(DataRootError::Directory {
                requested,
                custom,
                problem,
            }) => {
                if !Failure::Locate(&requested, custom, problem).prompt(location)? {
                    return Ok(None);
                }
            }
        }
    }
}

pub(super) enum Failure<'a> {
    Locate(&'a Path, bool, DirectoryProblem),
    DataRoot(&'a DataRoot),
    LegacyLock(&'a DataRoot),
}

impl Failure<'_> {
    fn source(&self) -> &Path {
        match self {
            Self::Locate(path, ..) => path,
            Self::DataRoot(root) | Self::LegacyLock(root) => &root.path,
        }
    }

    fn unavailable(&self) -> bool {
        !matches!(
            self,
            Self::Locate(
                _,
                _,
                DirectoryProblem::Unsafe | DirectoryProblem::NotDirectory
            )
        )
    }

    pub(super) fn prompt(&self, location: &Path) -> Result<bool, String> {
        let mut issue = if self.unavailable() {
            Issue::Unavailable
        } else {
            Issue::Unsafe
        };
        let mut shown = self.source().to_path_buf();
        loop {
            match directory_prompt::choose(&shown, issue) {
                Choice::Cancel => return Ok(false),
                Choice::Retry => return Ok(true),
                Choice::Directory(selected) => {
                    let mut result =
                        self.reselect(location, &selected, false, user_paths::default_root)?;
                    if result == Reselection::ConfirmFresh {
                        if !directory_prompt::confirm_fresh(&selected) {
                            continue;
                        }
                        result =
                            self.reselect(location, &selected, true, user_paths::default_root)?;
                    }
                    match result {
                        Reselection::Restart => return Ok(true),
                        Reselection::Rejected(next) => {
                            issue = next;
                            shown = if matches!(next, Issue::RecoveryBlocked) {
                                self.source().to_path_buf()
                            } else {
                                selected
                            };
                        }
                        Reselection::ConfirmFresh => unreachable!(),
                    }
                }
            }
        }
    }

    fn still_failing(
        &self,
        location: &Path,
        default: impl FnOnce() -> Result<PathBuf, String>,
        record: Option<&ResetRecord>,
    ) -> Result<bool, String> {
        let current = user_paths::locate_root_with_default(location, default);
        match (self, current) {
            (_, Err(DataRootError::Location(error))) => Err(error),
            (
                Self::Locate(path, custom, problem),
                Err(DataRootError::Directory {
                    requested,
                    custom: current_custom,
                    problem: current_problem,
                }),
            ) => Ok(*path == requested && *custom == current_custom && *problem == current_problem),
            (Self::DataRoot(prior), Ok(current)) if **prior == current => {
                let root = crate::game::resolve_existing_ancestor(&current.path);
                let cleared = root.is_ok_and(|root| completed_reset_token(record, &root).is_some());
                Ok(not_writable(&current, cleared))
            }
            (Self::LegacyLock(prior), Ok(current)) if **prior == current => {
                let paths =
                    ResetPaths::with_control(&current.path, location.parent().ok_or(UNSAFE)?)?;
                match legacy::session(&paths) {
                    Err(error) if is_unavailable(&error) => Ok(true),
                    Err(error) => Err(error),
                    Ok(_) => Ok(false),
                }
            }
            _ => Ok(false),
        }
    }

    fn reselect(
        &self,
        location: &Path,
        selected: &Path,
        confirmed_fresh: bool,
        default: impl Fn() -> Result<PathBuf, String>,
    ) -> Result<Reselection, String> {
        let invalid = Reselection::Rejected(if self.unavailable() {
            Issue::InvalidReplacement
        } else {
            Issue::InvalidSelection
        });
        let blocked = Reselection::Rejected(Issue::RecoveryBlocked);
        if windows_data_root(selected, false, false).is_err() {
            return Ok(invalid);
        }
        let paths = ResetPaths::with_control(selected, location.parent().ok_or(UNSAFE)?)?;
        let lock = paths.open_lock()?;
        wait_for_lock(&lock, false, LOCK_TIMEOUT)?;
        let Ok(record) = paths.record() else {
            return Ok(blocked);
        };
        if !self.still_failing(location, &default, record.as_ref())? {
            return Ok(Reselection::Restart);
        }
        if record.as_ref().is_some_and(ResetRecord::pending) {
            return Ok(blocked);
        }
        if overlaps(&paths.root, self.source()) {
            return Ok(invalid);
        }
        let Some(empty) = check_selection(&paths, selected, self.unavailable()) else {
            return Ok(invalid);
        };
        if confirmed_fresh && !empty {
            return Ok(invalid);
        }
        let Ok(_legacy_lock) = legacy::exclusive(&paths) else {
            return Ok(blocked);
        };
        if !legacy::needs_import(&paths).is_ok_and(|needed| !needed) {
            return Ok(blocked);
        }
        if !transaction::list_recoveries(&paths.root.join(transaction::DIRECTORY_NAME), None)
            .is_ok_and(|entries| entries.iter().all(|entry| entry.scope_known))
        {
            return Ok(blocked);
        }
        if !self.still_failing(location, &default, record.as_ref())? {
            return Ok(Reselection::Restart);
        }
        if !self.can_leave(&paths, default) {
            return Ok(blocked);
        }
        if empty && !confirmed_fresh {
            return Ok(Reselection::ConfirmFresh);
        }
        if check_selection(&paths, selected, self.unavailable()) != Some(empty) {
            return Ok(invalid);
        }
        user_paths::write_location_at(location, selected)?;
        Ok(Reselection::Restart)
    }

    fn can_leave(
        &self,
        target: &ResetPaths,
        default: impl Fn() -> Result<PathBuf, String>,
    ) -> bool {
        let source = self.source();
        let previous = match windows_data_root(source, true, true) {
            Ok((physical, _)) => Some(physical),
            Err(DirectoryProblem::NotDirectory) => None,
            Err(DirectoryProblem::Unavailable)
                if self.unavailable()
                    && fs::symlink_metadata(source).is_err_and(missing_or_offline) =>
            {
                None
            }
            Err(_) => return false,
        };
        if previous.as_ref().is_some_and(|root| {
            overlaps(&target.root, root)
                || !transaction::has_retained_material(&root.join(transaction::DIRECTORY_NAME))
                    .is_ok_and(|retained| !retained)
        }) {
            return false;
        }
        let physical = previous.as_deref().unwrap_or(source);
        let is_default = match self {
            Self::Locate(_, custom, _) => !custom,
            Self::DataRoot(root) | Self::LegacyLock(root) => !root.custom,
        } || default().ok().is_some_and(|default| {
            normalized(&default) == normalized(source)
                || windows_data_root(&default, true, true)
                    .is_ok_and(|(path, _)| normalized(&path) == normalized(physical))
        });
        !is_default
            || physical
                .parent()
                .is_some_and(|parent| match fs::metadata(parent) {
                    Ok(metadata) if metadata.is_dir() => ResetPaths::read_record_at(parent)
                        .is_ok_and(|record| record.is_none_or(|record| !record.pending())),
                    Ok(_) => true,
                    Err(error) => missing_or_offline(error),
                })
    }
}

fn missing_or_offline(error: io::Error) -> bool {
    use winapi::shared::winerror::{
        ERROR_DEVICE_NOT_CONNECTED, ERROR_INVALID_DRIVE, ERROR_NOT_READY,
    };
    error.kind() == io::ErrorKind::NotFound
        || error.raw_os_error().is_some_and(|code| {
            matches!(
                code as u32,
                ERROR_DEVICE_NOT_CONNECTED | ERROR_INVALID_DRIVE | ERROR_NOT_READY
            )
        })
}

#[derive(Debug, PartialEq, Eq)]
enum Reselection {
    Restart,
    Rejected(Issue),
    ConfirmFresh,
}

pub(super) fn is_unavailable(error: &str) -> bool {
    use winapi::shared::winerror::{
        ERROR_ACCESS_DENIED, ERROR_DEVICE_NOT_CONNECTED, ERROR_NOT_READY, ERROR_PATH_NOT_FOUND,
        ERROR_WRITE_PROTECT,
    };
    super::notice::diagnostic_os_code(error).is_some_and(|code| {
        matches!(
            code as u32,
            ERROR_ACCESS_DENIED
                | ERROR_DEVICE_NOT_CONNECTED
                | ERROR_NOT_READY
                | ERROR_PATH_NOT_FOUND
                | ERROR_WRITE_PROTECT
        )
    })
}

pub(super) fn not_writable(root: &DataRoot, cleared: bool) -> bool {
    (root.custom && !cleared && !root.path.is_dir()) || probe_writable(&root.path).is_err()
}

fn probe_writable(path: &Path) -> io::Result<()> {
    let writable = if path.try_exists()? {
        path
    } else {
        path.parent().ok_or(io::ErrorKind::InvalidInput)?
    };
    tempfile::NamedTempFile::new_in(writable)?.close()
}

fn check_selection(paths: &ResetPaths, selected: &Path, allow_empty: bool) -> Option<bool> {
    windows_data_root(selected, false, false).ok()?;
    if fs::canonicalize(selected).ok()? != paths.root {
        return None;
    }
    paths.protect(&paths.parent).ok()?;
    paths.protect(&user_paths::install_dir().ok()?).ok()?;
    let (game, empty) = match crate::config::existing_config_path(selected).ok()? {
        Some(file) => {
            super::storage::reject_link_if_present(&file).ok()?;
            if !file.is_file() {
                return None;
            }
            let text = fs::read_to_string(file).ok()?;
            (
                toml::from_str::<crate::models::AppConfig>(&text).ok()?.game,
                false,
            )
        }
        None if allow_empty && fs::read_dir(selected).ok()?.next().is_none() => {
            (crate::config::default_config().game, true)
        }
        None => return None,
    };
    if !game.path.trim().is_empty() {
        paths.protect(Path::new(&game.path)).ok()?;
    }
    if let Some(detected) = crate::game::detect_game_root(&game) {
        paths.protect(&detected).ok()?;
    }
    probe_writable(selected).ok()?;
    Some(empty)
}

#[cfg(test)]
mod tests;
