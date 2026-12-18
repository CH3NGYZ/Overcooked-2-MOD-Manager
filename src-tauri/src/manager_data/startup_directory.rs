use super::{
    LOCK_TIMEOUT, UNSAFE, completed_reset_token, directory_prompt,
    storage::{ResetPaths, ResetRecord, overlaps, wait_for_lock},
};
use crate::mod_changes::transaction;
use crate::user_paths::{self, DataRoot, DataRootError, DirectoryProblem, windows_data_root};
use directory_prompt::{Choice, Issue};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(super) fn select(
    location: &Path,
    default: impl Fn() -> Result<PathBuf, String>,
) -> Result<Option<DataRoot>, String> {
    loop {
        match user_paths::locate_root_with_default(location, &default) {
            Ok(root) => return Ok(Some(root)),
            Err(DataRootError::Location(error)) => return Err(error),
            Err(DataRootError::Directory {
                requested,
                custom,
                problem,
            }) => {
                if !Failure::Locate(&requested, custom, problem).prompt(location, &default)? {
                    return Ok(None);
                }
            }
        }
    }
}

pub(super) enum Failure<'a> {
    Locate(&'a Path, bool, DirectoryProblem),
    DataRoot(&'a DataRoot),
}

impl Failure<'_> {
    fn source(&self) -> &Path {
        match self {
            Self::Locate(path, ..) => path,
            Self::DataRoot(root) => &root.path,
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

    pub(super) fn prompt(
        &self,
        location: &Path,
        default: impl Fn() -> Result<PathBuf, String>,
    ) -> Result<bool, String> {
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
                    let reselect = |confirmed| {
                        self.reselect(
                            location,
                            &selected,
                            confirmed,
                            &default,
                            crate::game::detect_game_root,
                        )
                    };
                    let mut result = reselect(false)?;
                    if result == Reselection::ConfirmFresh {
                        if !directory_prompt::confirm_fresh(&selected) {
                            continue;
                        }
                        result = reselect(true)?;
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
            _ => Ok(false),
        }
    }

    fn reselect(
        &self,
        location: &Path,
        selected: &Path,
        confirmed_fresh: bool,
        default: impl Fn() -> Result<PathBuf, String>,
        detect_game: impl Fn(&crate::models::GameConfig) -> Option<PathBuf>,
    ) -> Result<Reselection, String> {
        let invalid = Reselection::Rejected(if self.unavailable() {
            Issue::InvalidReplacement
        } else {
            Issue::InvalidSelection
        });
        let blocked = Reselection::Rejected(Issue::RecoveryBlocked);
        if windows_data_root(selected, false).is_err() {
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
        let Some(empty) = check_selection(&paths, selected, self.unavailable(), &detect_game)
        else {
            return Ok(invalid);
        };
        if confirmed_fresh && !empty {
            return Ok(invalid);
        }
        if !transaction::list_recoveries(&paths.root.join(transaction::DIRECTORY_NAME), None)
            .is_ok_and(|entries| entries.iter().all(|entry| entry.scope_known))
        {
            return Ok(blocked);
        }
        if !self.still_failing(location, &default, record.as_ref())? {
            return Ok(Reselection::Restart);
        }
        if !self.can_leave() {
            return Ok(blocked);
        }
        if empty && !confirmed_fresh {
            return Ok(Reselection::ConfirmFresh);
        }
        if check_selection(&paths, selected, self.unavailable(), &detect_game) != Some(empty) {
            return Ok(invalid);
        }
        user_paths::write_location_at(location, selected)?;
        Ok(Reselection::Restart)
    }

    fn can_leave(&self) -> bool {
        let source = self.source();
        match windows_data_root(source, true) {
            Ok(()) => transaction::has_retained_material(&source.join(transaction::DIRECTORY_NAME))
                .is_ok_and(|retained| !retained),
            Err(DirectoryProblem::NotDirectory) => true,
            Err(DirectoryProblem::Unavailable) => {
                self.unavailable() && fs::symlink_metadata(source).is_err_and(missing_or_offline)
            }
            Err(DirectoryProblem::Unsafe) => false,
        }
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

fn check_selection(
    paths: &ResetPaths,
    selected: &Path,
    allow_empty: bool,
    detect_game: impl FnOnce(&crate::models::GameConfig) -> Option<PathBuf>,
) -> Option<bool> {
    windows_data_root(selected, false).ok()?;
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
    if let Some(detected) = detect_game(&game) {
        paths.protect(&detected).ok()?;
    }
    probe_writable(selected).ok()?;
    Some(empty)
}

#[cfg(test)]
mod tests;
