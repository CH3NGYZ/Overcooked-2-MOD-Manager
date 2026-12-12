use super::{PreparedTransaction, check, durable, engine, paths, types::*};
use crate::{file_check, file_metadata::FileIdentity};
use std::{
    fs::File,
    path::{Path, PathBuf},
};

impl PreparedTransaction {
    pub(super) fn publish_file(
        &mut self,
        index: usize,
        payload: &Path,
        temporary: &Path,
        target: &Path,
        payload_fingerprint: &Fingerprint,
    ) -> Result<(), String> {
        let direct_write = matches!(
            &self.journal.records[index].operation,
            RecordedMutation::File {
                direct_write: true,
                ..
            }
        );
        if direct_write {
            return self.publish_file_direct(
                index,
                payload,
                target,
                payload_fingerprint,
                |transaction, file| transaction.record_temporary(index, target, file, None),
            );
        }
        durable::copy_verified(
            payload,
            temporary,
            payload_fingerprint,
            check::STAGED,
            check::WRITE,
            |file| self.record_temporary(index, temporary, file, None),
        )?;
        let Record {
            operation:
                RecordedMutation::File {
                    after,
                    before,
                    original_identity,
                    ..
                },
            publication: Some(FilePublication::Staged(identity)),
            ..
        } = &self.journal.records[index]
        else {
            return Err(paths::INVALID.into());
        };
        prepare_file(temporary, after, Some(identity))?;
        if let Some(original) = original_identity {
            engine::verify_file_before(target, before, true)?;
            expect_identity(target, check::TARGET, original)?;
            super::permissions::make_writable(target)
                .map_err(|error| check::writing(target, &error))?;
            expect_identity(target, check::TARGET, original)?;
        }
        match durable::rename_durable(temporary, target, original_identity.is_some(), check::WRITE)
        {
            Ok(()) => Ok(()),
            Err(durable::RenameFailure::Unchanged(error)) => {
                self.journal.records[index].publication =
                    Some(FilePublication::Unpublished(identity.clone()));
                self.persist()?;
                Err(error)
            }
            Err(durable::RenameFailure::Sync(error)) => Err(error),
        }
    }

    pub(super) fn publish_file_direct(
        &mut self,
        index: usize,
        payload: &Path,
        target: &Path,
        payload_fingerprint: &Fingerprint,
        register: impl FnOnce(&mut Self, &File) -> Result<(), String>,
    ) -> Result<(), String> {
        self.hold_direct_file(index)?;
        check::expect(target, check::TARGET, &Fingerprint::Missing)?;
        self.journal.records[index].publication = Some(FilePublication::Creating);
        self.persist()?;
        let mut created = false;
        if let Err(error) = durable::copy_verified(
            payload,
            target,
            payload_fingerprint,
            check::STAGED,
            check::WRITE,
            |file| {
                created = true;
                register(self, file)
            },
        ) {
            if !created
                && matches!(
                    self.journal.records[index].publication,
                    Some(FilePublication::Creating)
                )
            {
                self.journal.records[index].publication = Some(FilePublication::NotStaged);
                self.persist()?;
            }
            return Err(error);
        }
        let Record {
            operation: RecordedMutation::File { after, .. },
            publication: Some(FilePublication::Staged(identity)),
            ..
        } = &self.journal.records[index]
        else {
            return Err(paths::INVALID.into());
        };
        prepare_file(target, after, Some(identity))?;
        self.journal.records[index].publication =
            Some(FilePublication::DirectComplete(identity.clone()));
        self.persist()
    }

    pub(super) fn hold_direct_file(&mut self, index: usize) -> Result<(), String> {
        let Record {
            operation:
                RecordedMutation::File {
                    target,
                    before,
                    before_identity,
                    held_identity,
                    temporary,
                    direct_write: true,
                    ..
                },
            ..
        } = self.journal.records[index].clone()
        else {
            return Err(paths::INVALID.into());
        };
        if before == Fingerprint::Missing {
            check::expect(
                &check::resolve(&temporary, &self.journal.roots, check::STAGED)?,
                check::STAGED,
                &Fingerprint::Missing,
            )?;
            return Ok(());
        }
        let source = check::resolve(&target, &self.journal.roots, check::TARGET)?;
        let held = check::resolve(&temporary, &self.journal.roots, check::BACKUP)?;
        let identity = before_identity.as_ref().ok_or(paths::INVALID)?;
        let held_actual = check::capture(&held, check::BACKUP)?;
        if held_actual != Fingerprint::Missing {
            let held_identity = held_identity.as_ref().unwrap_or(identity);
            check::compare(&held, check::BACKUP, &held_actual, &before)?;
            return expect_identity(&held, check::BACKUP, held_identity);
        }
        check::expect(&source, check::TARGET, &before)?;
        expect_identity(&source, check::TARGET, identity)?;
        paths::guard_single_link(&source)?;
        check::expect(&held, check::BACKUP, &Fingerprint::Missing)?;
        match rename_owned(&source, &held, identity, false, check::WRITE_BACKUP) {
            Ok(moved) => {
                self.register_held_file(index, moved)?;
                check::expect(&held, check::BACKUP, &before)
            }
            Err(durable::RenameFailure::Sync(error)) => Err(error),
            Err(durable::RenameFailure::Unchanged(_)) => {
                check::expect(&source, check::TARGET, &before)?;
                expect_identity(&source, check::TARGET, identity)?;
                durable::copy_verified(
                    &source,
                    &held,
                    &before,
                    check::TARGET,
                    check::WRITE_BACKUP,
                    |file| {
                        let copied = FileIdentity::from_file(file)
                            .map_err(|error| identity_error(&held, check::BACKUP, error))?;
                        self.register_held_file(index, copied)
                    },
                )?;
                let RecordedMutation::File {
                    held_identity: Some(copied),
                    ..
                } = &self.journal.records[index].operation
                else {
                    return Err(paths::INVALID.into());
                };
                expect_identity(&held, check::BACKUP, copied)?;
                paths::guard_single_link(&held)?;
                check::expect(&source, check::TARGET, &before)?;
                expect_identity(&source, check::TARGET, identity)?;
                durable::remove_file_checked(&source, &before, true)?;
                check::expect(&source, check::TARGET, &Fingerprint::Missing)
            }
        }
    }

    fn register_held_file(&mut self, index: usize, identity: FileIdentity) -> Result<(), String> {
        let RecordedMutation::File { held_identity, .. } =
            &mut self.journal.records[index].operation
        else {
            return Err(paths::INVALID.into());
        };
        *held_identity = Some(identity);
        self.persist()
    }

    pub(super) fn revert_direct_file(&mut self, index: usize) -> Result<(), String> {
        let record = self.journal.records[index].clone();
        let RecordedMutation::File {
            target,
            before,
            before_identity,
            held_identity,
            after,
            payload,
            backup,
            temporary,
            direct_write: true,
            ..
        } = record.operation
        else {
            return Err(paths::INVALID.into());
        };
        let target = check::resolve(&target, &self.journal.roots, check::TARGET)?;
        let held = check::resolve(&temporary, &self.journal.roots, check::BACKUP)?;
        let actual = check::capture(&target, check::TARGET)?;
        let held_actual = check::capture(&held, check::BACKUP)?;
        let publication = record.publication.as_ref();
        let blocked = |path: &Path| file_check::report(check::TARGET, path, file_check::CONTENT);
        if before == Fingerprint::Missing {
            return match (actual, publication) {
                (Fingerprint::Missing, _) | (_, Some(FilePublication::NotStaged)) => Ok(()),
                (
                    actual,
                    Some(
                        FilePublication::Staged(identity)
                        | FilePublication::DirectComplete(identity),
                    ),
                ) => self.remove_direct_output(
                    &target,
                    &actual,
                    &after,
                    identity,
                    partial_payload(publication, payload.as_deref()),
                ),
                _ => Err(blocked(&target)),
            };
        }

        let original = before_identity.as_ref().ok_or(paths::INVALID)?;
        let held_owner = held_identity.as_ref().unwrap_or(original);
        if held_actual != Fingerprint::Missing {
            expect_identity(&held, check::BACKUP, held_owner)?;
            paths::guard_single_link(&held)?;
        }
        if actual == before && capture_identity(&target, check::TARGET)?.as_ref() == Some(original)
        {
            if held_actual != Fingerprint::Missing {
                if held_identity.is_none()
                    || !super::direct_tree::copy_matches(&held, &target, true)?
                {
                    return Err(blocked(&held));
                }
                expect_identity(&held, check::BACKUP, held_owner)?;
                durable::remove_file_checked(&held, &held_actual, true)?;
            }
            return Ok(());
        }
        if held_actual != Fingerprint::Missing {
            check::compare(&held, check::BACKUP, &held_actual, &before)?;
        }
        let backup_path = || {
            durable::private_path(
                &self.directory,
                backup.as_deref().ok_or(paths::INVALID)?,
                check::BACKUP,
            )
        };
        if let Some(FilePublication::RestoringDirect(restored)) = publication
            && actual != Fingerprint::Missing
        {
            expect_identity(&target, check::TARGET, restored)?;
            paths::guard_single_link(&target)?;
            if actual == before {
                if held_actual != Fingerprint::Missing {
                    expect_identity(&held, check::BACKUP, held_owner)?;
                    durable::remove_file_checked(&held, &before, true)?;
                }
                return Ok(());
            }
            let saved = backup_path()?;
            check::expect(&saved, check::BACKUP, &before)?;
            if !super::direct_tree::copy_matches(&target, &saved, true)? {
                return Err(blocked(&target));
            }
            expect_identity(&target, check::TARGET, restored)?;
            durable::remove_file_checked(&target, &actual, true)?;
        } else if actual != Fingerprint::Missing {
            let Some(
                FilePublication::Staged(published) | FilePublication::DirectComplete(published),
            ) = publication
            else {
                return Err(blocked(&target));
            };
            expect_identity(&target, check::TARGET, published)?;
            if held_actual == Fingerprint::Missing {
                check::compare(&target, check::TARGET, &actual, &after)?;
                check::expect(&backup_path()?, check::BACKUP, &before)?;
            }
            self.remove_direct_output(
                &target,
                &actual,
                &after,
                published,
                partial_payload(publication, payload.as_deref()),
            )?;
        }
        check::expect(&target, check::TARGET, &Fingerprint::Missing)?;
        if held_actual != Fingerprint::Missing {
            match rename_owned(&held, &target, held_owner, false, check::WRITE_BACKUP) {
                Ok(restored) => {
                    self.journal.records[index].publication =
                        Some(FilePublication::RestoringDirect(restored));
                    self.persist()?;
                    return check::expect(&target, check::RESULT, &before);
                }
                Err(durable::RenameFailure::Sync(error)) => return Err(error),
                Err(durable::RenameFailure::Unchanged(_)) => (),
            }
        }
        let saved = backup_path()?;
        self.journal.records[index].publication = Some(FilePublication::Creating);
        self.persist()?;
        durable::copy_verified(
            &saved,
            &target,
            &before,
            check::BACKUP,
            check::WRITE_BACKUP,
            |file| {
                let identity = FileIdentity::from_file(file)
                    .map_err(|error| identity_error(&target, check::RESULT, error))?;
                self.journal.records[index].publication =
                    Some(FilePublication::RestoringDirect(identity));
                self.persist()
            },
        )?;
        let Some(FilePublication::RestoringDirect(identity)) =
            &self.journal.records[index].publication
        else {
            return Err(paths::INVALID.into());
        };
        expect_identity(&target, check::RESULT, identity)?;
        paths::guard_single_link(&target)?;
        if held_actual != Fingerprint::Missing {
            expect_identity(&held, check::BACKUP, held_owner)?;
            durable::remove_file_checked(&held, &before, true)?;
        }
        Ok(())
    }

    fn remove_direct_output(
        &self,
        target: &Path,
        actual: &Fingerprint,
        after: &Fingerprint,
        owner: &FileIdentity,
        payload: Option<&str>,
    ) -> Result<(), String> {
        expect_identity(target, check::TARGET, owner)?;
        paths::guard_single_link(target)?;
        if actual != after {
            let Some(payload) = payload else {
                return check::compare(target, check::TARGET, actual, after);
            };
            let source = durable::private_path(&self.directory, payload, check::STAGED)?;
            check::expect(&source, check::STAGED, after)?;
            if !super::direct_tree::copy_matches(target, &source, true)? {
                return check::compare(target, check::TARGET, actual, after);
            }
            expect_identity(target, check::TARGET, owner)?;
        }
        durable::remove_file_checked(target, actual, true)
    }

    pub(super) fn cleanup_direct_file(&self, operation: &RecordedMutation) -> Result<(), String> {
        let RecordedMutation::File {
            before,
            before_identity,
            held_identity,
            temporary,
            direct_write: true,
            ..
        } = operation
        else {
            return Ok(());
        };
        if before == &Fingerprint::Missing {
            return Ok(());
        }
        let held = check::resolve(temporary, &self.journal.roots, check::BACKUP)?;
        let actual = check::capture(&held, check::BACKUP)?;
        if actual == Fingerprint::Missing {
            return Ok(());
        }
        check::compare(&held, check::BACKUP, &actual, before)?;
        let identity = held_identity
            .as_ref()
            .or(before_identity.as_ref())
            .ok_or(paths::INVALID)?;
        expect_identity(&held, check::BACKUP, identity)?;
        durable::remove_file_checked(&held, &actual, true)
    }

    pub(super) fn record_temporary(
        &mut self,
        index: usize,
        path: &Path,
        file: &File,
        published: Option<&FileIdentity>,
    ) -> Result<(), String> {
        let identity = FileIdentity::from_file(file)
            .map_err(|error| identity_error(path, check::STAGED, error))?;
        self.journal.records[index].publication = Some(match published {
            Some(published) => FilePublication::Restoring {
                published: published.clone(),
                temporary: identity,
            },
            None => FilePublication::Staged(identity),
        });
        self.persist()?;
        paths::guard_single_link(path)
    }

    pub(super) fn discard_unpublished_file(&mut self, index: usize) -> Result<bool, String> {
        let record = &self.journal.records[index];
        let RecordedMutation::File { temporary, .. } = &record.operation else {
            return Err(paths::INVALID.into());
        };
        let temporary = check::resolve(temporary, &self.journal.roots, check::STAGED)?;
        if let Some(actual) = capture_identity(&temporary, check::STAGED)? {
            let unpublished = match &record.publication {
                Some(FilePublication::Staged(expected)) if expected == &actual => {
                    self.journal.records[index].publication =
                        Some(FilePublication::Unpublished(actual.clone()));
                    self.persist()?;
                    true
                }
                Some(FilePublication::Unpublished(expected)) if expected == &actual => true,
                Some(FilePublication::Restoring { temporary, .. }) if temporary == &actual => false,
                _ => {
                    return Err(file_check::report(
                        check::STAGED,
                        &temporary,
                        file_check::CONTENT,
                    ));
                }
            };
            let fingerprint = check::capture(&temporary, check::STAGED)?;
            expect_identity(&temporary, check::STAGED, &actual)?;
            durable::remove_file_checked(&temporary, &fingerprint, true)?;
            return Ok(unpublished);
        }
        Ok(matches!(
            record.publication,
            Some(FilePublication::Unpublished(_) | FilePublication::NotStaged)
        ))
    }

    pub(super) fn revert_new_file(&mut self, index: usize) -> Result<(), String> {
        if self.discard_unpublished_file(index)? {
            return Ok(());
        }
        let record = &self.journal.records[index];
        let RecordedMutation::File { target, after, .. } = &record.operation else {
            return Err(paths::INVALID.into());
        };
        let target = check::resolve(target, &self.journal.roots, check::TARGET)?;
        let actual = check::capture(&target, check::TARGET)?;
        if actual == Fingerprint::Missing {
            return Ok(());
        }
        let Some(FilePublication::Staged(identity)) = &record.publication else {
            return Err(file_check::report(
                check::TARGET,
                &target,
                file_check::CONTENT,
            ));
        };
        check::compare(&target, check::TARGET, &actual, after)?;
        expect_identity(&target, check::TARGET, identity)?;
        durable::remove_file_checked(&target, &actual, true)
    }
}

pub(in crate::mod_changes) fn prepare_file(
    path: &Path,
    fingerprint: &Fingerprint,
    identity: Option<&FileIdentity>,
) -> Result<(), String> {
    let check_identity = || {
        if let Some(identity) = identity {
            expect_identity(path, check::STAGED, identity)?;
            paths::guard_single_link(path)?;
        }
        Ok::<(), String>(())
    };
    check_identity()?;
    check::expect(path, check::STAGED, fingerprint)?;
    check_identity()
}

pub(super) struct HeldRemoval<'a> {
    target: &'a TransactionPath,
    temporary: &'a TransactionPath,
    before: &'a Fingerprint,
    identity: &'a FileIdentity,
    held_identity: Option<&'a FileIdentity>,
}

impl<'a> HeldRemoval<'a> {
    pub(super) fn from_operation(operation: &'a RecordedMutation) -> Option<Self> {
        let RecordedMutation::File {
            target,
            temporary,
            before,
            original_identity,
            before_identity,
            held_identity,
            direct_write,
            payload: None,
            after: Fingerprint::Missing,
            ..
        } = operation
        else {
            return None;
        };
        let identity = original_identity.as_ref().or_else(|| {
            (*direct_write)
                .then_some(before_identity.as_ref())
                .flatten()
        })?;
        Some(Self {
            target,
            temporary,
            before,
            identity,
            held_identity: held_identity.as_ref(),
        })
    }

    pub(super) fn apply(&self, target: &Path, temporary: &Path) -> Result<(), String> {
        engine::verify_file_before(target, self.before, true)?;
        expect_identity(target, check::TARGET, self.identity)?;
        durable::rename_checked(target, temporary, false, check::WRITE)
    }

    pub(super) fn verify_applied(&self, roots: &TransactionRoots) -> Result<(), String> {
        let held = check::resolve(self.temporary, roots, check::BACKUP)?;
        check::expect(&held, check::BACKUP, self.before)?;
        self.verify_identity(&held)
    }

    fn held_identity(&self) -> &FileIdentity {
        self.held_identity.unwrap_or(self.identity)
    }

    fn verify_identity(&self, held: &Path) -> Result<(), String> {
        paths::guard_single_link(held)?;
        expect_identity(held, check::BACKUP, self.held_identity())
    }

    fn held_file(&self, roots: &TransactionRoots) -> Result<Option<PathBuf>, String> {
        let held = check::resolve(self.temporary, roots, check::BACKUP)?;
        let actual = check::capture(&held, check::BACKUP)?;
        if actual == Fingerprint::Missing {
            return Ok(None);
        }
        check::compare(&held, check::BACKUP, &actual, self.before)?;
        self.verify_identity(&held)?;
        Ok(Some(held))
    }

    pub(super) fn revert(&self, roots: &TransactionRoots) -> Result<(), String> {
        let target = check::resolve(self.target, roots, check::TARGET)?;
        if let Some(held) = self.held_file(roots)? {
            check::expect(&target, check::TARGET, &Fingerprint::Missing)?;
            durable::rename_checked(&held, &target, false, check::BACKUP)?;
            expect_identity(&target, check::RESULT, self.held_identity())?;
            check::expect(&target, check::RESULT, self.before)?;
        } else if check::capture(&target, check::TARGET)? == Fingerprint::Missing {
            return Err(file_check::report(
                check::BACKUP,
                &target,
                file_check::MISSING,
            ));
        }
        Ok(())
    }

    pub(super) fn cleanup(&self, roots: &TransactionRoots) -> Result<(), String> {
        if let Some(held) = self.held_file(roots)? {
            durable::remove_file_checked(&held, self.before, true)?;
        }
        Ok(())
    }
}

fn partial_payload<'a>(
    publication: Option<&FilePublication>,
    payload: Option<&'a str>,
) -> Option<&'a str> {
    if matches!(publication, Some(FilePublication::Staged(_))) {
        payload
    } else {
        None
    }
}

// A volume can change an ID on rename. Confirm the new name still points
// to the entry we had open, rather than trusting a matching digest.
pub(super) fn rename_owned(
    source: &Path,
    target: &Path,
    expected: &FileIdentity,
    directory: bool,
    stage: &str,
) -> Result<FileIdentity, durable::RenameFailure> {
    use durable::RenameFailure::{Sync, Unchanged};
    paths::validate_absolute(source)
        .map_err(|error| Unchanged(check::context(stage, source, &error)))?;
    let handle = FileIdentity::open_entry(source)
        .map_err(|error| Unchanged(identity_error(source, stage, error)))?;
    let current = |path: &Path| {
        if directory {
            FileIdentity::capture_directory(path)
                .map_err(|error| identity_error(path, stage, error))
        } else {
            capture_identity(path, stage)
        }
    };
    let identity = |path: &Path| {
        FileIdentity::from_file(&handle).map_err(|error| identity_error(path, stage, error))
    };
    if identity(source).map_err(Unchanged)? != *expected
        || current(source).map_err(Unchanged)?.as_ref() != Some(expected)
    {
        return Err(Unchanged(file_check::report(
            stage,
            source,
            file_check::CONTENT,
        )));
    }
    if !directory && !paths::has_single_link(&handle) {
        return Err(Unchanged(file_check::report(
            stage,
            source,
            file_check::LINK,
        )));
    }
    durable::rename_durable(source, target, false, stage)?;
    let moved = identity(target).map_err(Sync)?;
    if current(target).map_err(Sync)?.as_ref() != Some(&moved) {
        return Err(Sync(file_check::report(stage, target, file_check::CONTENT)));
    }
    Ok(moved)
}

pub(super) fn expect_identity(
    path: &Path,
    stage: &str,
    expected: &FileIdentity,
) -> Result<(), String> {
    if capture_identity(path, stage)?.as_ref() == Some(expected) {
        return Ok(());
    }
    Err(file_check::report(stage, path, file_check::CONTENT))
}

pub(super) fn capture_identity(path: &Path, stage: &str) -> Result<Option<FileIdentity>, String> {
    FileIdentity::capture(path).map_err(|error| identity_error(path, stage, error))
}

fn identity_error(path: &Path, stage: &str, error: std::io::Error) -> String {
    durable::diagnostic_io(stage, path, error, file_check::READ)
}
