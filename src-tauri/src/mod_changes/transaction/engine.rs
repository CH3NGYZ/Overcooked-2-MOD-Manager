use super::{PreparedTransaction, check, diagnostics, durable, paths, publication, types::*};
use crate::{directory_watch::CommittedPaths, file_check, file_metadata::Stamp};
use std::{fs, path::Path};

pub(crate) enum RecordProgress {
    Applying(usize),
    Processed(usize),
    Failed(usize),
    Finalizing,
    Committed,
}

pub(super) fn verify_file_before(
    path: &Path,
    before: &Fingerprint,
    require_single_link: bool,
) -> Result<(), String> {
    check::expect(path, check::TARGET, before)?;
    if require_single_link && before != &Fingerprint::Missing {
        paths::guard_single_link(path)?;
    }
    Ok(())
}

pub(super) fn verify_before(record: &Record, roots: &TransactionRoots) -> Result<(), String> {
    match &record.operation {
        RecordedMutation::File {
            target,
            before,
            original_identity,
            require_single_link,
            direct_write,
            before_identity,
            ..
        } => {
            let target = check::resolve(target, roots, check::TARGET)?;
            verify_file_before(&target, before, *require_single_link || *direct_write)?;
            if let Some(identity) = original_identity.as_ref().or(before_identity.as_ref()) {
                publication::expect_identity(&target, check::TARGET, identity)?;
            }
        }
        RecordedMutation::Tree {
            target,
            before,
            backup,
            temporary,
            ..
        } => {
            check::expect(
                &check::resolve(target, roots, check::TARGET)?,
                check::TARGET,
                before,
            )?;
            check::expect(
                &check::resolve(backup, roots, check::BACKUP)?,
                check::BACKUP,
                &Fingerprint::Missing,
            )?;
            check::expect(
                &check::resolve(temporary, roots, check::STAGED)?,
                check::STAGED,
                &Fingerprint::Missing,
            )?;
        }
        RecordedMutation::Move { from, to, before } => {
            check::expect(
                &check::resolve(from, roots, check::TARGET)?,
                check::TARGET,
                before,
            )?;
            check::expect(
                &check::resolve(to, roots, check::TARGET)?,
                check::TARGET,
                &Fingerprint::Missing,
            )?;
        }
    }
    Ok(())
}

fn verify_after(directory: &Path, record: &Record, roots: &TransactionRoots) -> Result<(), String> {
    check_after(directory, record, roots, |path, _, _| {
        Fingerprint::capture(path)
    })
}

fn check_after(
    directory: &Path,
    record: &Record,
    roots: &TransactionRoots,
    mut capture: impl FnMut(&Path, RootKind, bool) -> Result<Fingerprint, String>,
) -> Result<(), String> {
    if let Some(removal) = publication::HeldRemoval::from_operation(&record.operation) {
        removal.verify_applied(roots)?;
    }
    let mut verify = |target: &TransactionPath, tree: bool, expected: &Fingerprint| {
        let path = check::resolve(target, roots, check::RESULT)?;
        let observed = capture(&path, target.root, tree)
            .map_err(|error| check::context(check::RESULT, &path, &error))?;
        check::compare(&path, check::RESULT, &observed, expected)?;
        if let Some(FilePublication::Staged(identity) | FilePublication::DirectComplete(identity)) =
            &record.publication
        {
            publication::expect_identity(&path, check::RESULT, identity)?;
        }
        if record.operation.guards_original() && !record.operation.guards_removal() {
            paths::guard_single_link(&path)?;
        }
        Ok(())
    };
    match &record.operation {
        RecordedMutation::File { target, after, .. } => verify(target, false, after),
        RecordedMutation::Tree {
            target,
            after,
            payload,
            direct_map,
            ..
        } => {
            verify(target, true, after)?;
            if let (true, Some(payload)) = (direct_map, payload) {
                let target = check::resolve(target, roots, check::RESULT)?;
                super::direct_tree::verify_published(directory, &target, payload)?;
            }
            Ok(())
        }
        RecordedMutation::Move { from, to, before } => {
            let tree = matches!(before, Fingerprint::Directory { .. });
            verify(from, tree, &Fingerprint::Missing)?;
            verify(to, tree, before)
        }
    }
}

impl PreparedTransaction {
    pub(crate) fn id(&self) -> &str {
        &self.journal.id
    }

    #[cfg(test)]
    pub(crate) fn state(&self) -> JournalState {
        self.journal.state
    }

    #[cfg(test)]
    pub(crate) fn apply(self) -> Result<CommittedPaths, String> {
        self.apply_with_cancel(|| false, |_| {})
    }

    #[cfg(test)]
    pub(in crate::mod_changes) fn apply_with_cancel(
        self,
        cancelled: impl Fn() -> bool,
        observe: impl FnMut(RecordProgress),
    ) -> Result<CommittedPaths, String> {
        self.apply_checked(cancelled, || Ok(()), || Ok(()), observe)
    }

    /// Run domain checks around live writes before publishing a durable commit.
    /// Cancellation is observed between records; a whole-chain plan keeps prior writes.
    pub(crate) fn apply_checked(
        mut self,
        cancelled: impl Fn() -> bool,
        before_apply: impl FnOnce() -> Result<(), String>,
        before_commit: impl FnOnce() -> Result<(), String>,
        mut observe: impl FnMut(RecordProgress),
    ) -> Result<CommittedPaths, String> {
        let _scope = diagnostics::enter(&self.journal.id);
        let mut entered_live_write = false;
        let result = self.apply_inner(&cancelled, before_apply, before_commit, &mut |event| {
            if matches!(&event, RecordProgress::Applying(_)) {
                entered_live_write = true;
            }
            observe(event);
        });
        let mut committed = match result {
            Ok(committed) => committed,
            Err(error) => {
                if self.discard_on_failure {
                    diagnostics::transaction(
                        &self.journal,
                        &self.directory,
                        "apply_failed",
                        &error,
                    );
                    self.discard();
                    return Err(error);
                }
                if self.journal.state == JournalState::Committed {
                    // A failed durable commit write can have reached disk. Only restart
                    // recovery may decide from the published journal whether to undo it.
                    diagnostics::transaction(
                        &self.journal,
                        &self.directory,
                        "commit_durability_unknown",
                        &error,
                    );
                    self.record_ambiguous_commit_error(&error);
                    return Err(check::recovery_pending(&error));
                }
                diagnostics::transaction(&self.journal, &self.directory, "apply_failed", &error);
                let applied = self
                    .journal
                    .records
                    .iter()
                    .any(|record| record.phase == RecordPhase::Applied)
                    || self.journal.created_directory_count != 0;
                self.journal.application_error = Some(error.clone());
                if let Err(restore_error) = self.rollback_after_apply_failure() {
                    self.record_recovery_error(&restore_error);
                    let stage = if entered_live_write || applied {
                        "rollback_failed"
                    } else {
                        "no_live_write_cleanup_failed"
                    };
                    diagnostics::transaction(&self.journal, &self.directory, stage, &restore_error);
                    return Err(check::recovery_pending(&restore_error));
                }
                let stage = if applied {
                    "rolled_back"
                } else if entered_live_write {
                    "apply_started_recovery_completed"
                } else {
                    "no_live_write"
                };
                diagnostics::transaction(&self.journal, &self.directory, stage, &error);
                return Err(error);
            }
        };
        observe(RecordProgress::Committed);
        let _cleanup_time = diagnostics::phase("cleanup");
        // A durable commit is final. Cleanup failure must never turn into a rollback.
        if self.discard_on_failure {
            self.discard();
        } else if let Err(error) = self.cleanup() {
            self.record_recovery_error(&error);
            diagnostics::transaction(
                &self.journal,
                &self.directory,
                "committed_cleanup_failed",
                &error,
            );
        }
        self.finish_watch_paths(&mut committed);
        Ok(committed)
    }

    fn record_ambiguous_commit_error(&self, error: &str) {
        let result = durable::read_journal(&self.directory).and_then(|mut durable| {
            if durable.id != self.journal.id || durable.roots != self.journal.roots {
                return Err(paths::INVALID.into());
            }
            durable
                .application_error
                .get_or_insert_with(|| error.to_owned());
            durable::write_journal(&self.directory, &durable)
        });
        if let Err(persist_error) = result {
            diagnostics::transaction(
                &self.journal,
                &self.directory,
                "persist_ambiguous_commit_error",
                &persist_error,
            );
        }
    }

    pub(super) fn record_recovery_error(&mut self, error: &str) {
        self.journal.recovery_error = Some(error.to_owned());
        let _ = self.persist();
    }

    fn apply_inner(
        &mut self,
        cancelled: &impl Fn() -> bool,
        before_apply: impl FnOnce() -> Result<(), String>,
        before_commit: impl FnOnce() -> Result<(), String>,
        observe: &mut impl FnMut(RecordProgress),
    ) -> Result<CommittedPaths, String> {
        if self.journal.state != JournalState::Prepared {
            return Err(paths::INVALID.into());
        }
        let verification_time = diagnostics::phase("verify_before_apply");
        for (index, record) in self.journal.records.iter().enumerate() {
            let _step = diagnostics::step(index, "verify_before_apply");
            verify_before(record, &self.journal.roots).inspect_err(|error| {
                diagnostics::record(
                    &self.journal,
                    &self.directory,
                    index,
                    "verify_before_apply",
                    error,
                );
                observe(RecordProgress::Failed(index));
            })?;
        }
        for parent in &self.journal.created_directories {
            check::expect(
                &check::resolve(parent, &self.journal.roots, check::TARGET)?,
                check::TARGET,
                &Fingerprint::Missing,
            )?;
        }
        if cancelled() {
            return Err("download.cancelled".into());
        }
        before_apply()?;
        #[cfg(windows)]
        {
            let roots = &self.journal.roots;
            super::volume::check_write_roots(&roots.game_root, &roots.data_root, &self.directory)?;
            super::volume::check_targets(
                roots,
                self.journal
                    .records
                    .iter()
                    .map(|record| match &record.operation {
                        RecordedMutation::File { target, .. }
                        | RecordedMutation::Tree { target, .. } => (target, None),
                        RecordedMutation::Move { from, to, .. } => (from, Some(to)),
                    }),
            )?;
        }
        self.journal.state = JournalState::Applying;
        self.persist()?;
        drop(verification_time);
        let write_time = diagnostics::phase("write_records");
        for index in 0..self.journal.records.len() {
            if cancelled() {
                return Err("download.cancelled".into());
            }
            let _step = diagnostics::step(index, "apply_record");
            self.apply_record(index, || observe(RecordProgress::Applying(index)))
                .inspect_err(|error| {
                    diagnostics::record(
                        &self.journal,
                        &self.directory,
                        index,
                        "apply_record",
                        error,
                    );
                    observe(RecordProgress::Failed(index));
                })?;
            observe(RecordProgress::Processed(index));
        }
        drop(write_time);
        observe(RecordProgress::Finalizing);
        let finalization_time = diagnostics::phase("verify_before_commit");
        let mut committed = CommittedPaths::default();
        for (index, record) in self.journal.records.iter().enumerate() {
            let _step = diagnostics::step(index, "verify_before_commit");
            check_after(
                &self.directory,
                record,
                &self.journal.roots,
                |path, root, tree| {
                    if root != RootKind::Game {
                        return Fingerprint::capture(path);
                    }
                    let actual = Fingerprint::capture_for_watch(path, &mut committed)?;
                    if actual == Fingerprint::Missing {
                        committed.missing(path.to_path_buf(), tree);
                    }
                    Ok(actual)
                },
            )
            .inspect_err(|error| {
                diagnostics::record(
                    &self.journal,
                    &self.directory,
                    index,
                    "verify_before_commit",
                    error,
                );
                observe(RecordProgress::Failed(index));
            })?;
        }
        before_commit()?;
        if cancelled() {
            return Err("download.cancelled".into());
        }
        for (index, record) in self.journal.records.iter().enumerate() {
            if record.operation.tracks_publication()
                || record.operation.guards_removal()
                || matches!(
                    record.operation,
                    RecordedMutation::Tree {
                        direct_map: true,
                        ..
                    }
                )
            {
                let _step = diagnostics::step(index, "verify_guarded_publication");
                verify_after(&self.directory, record, &self.journal.roots).inspect_err(
                    |error| {
                        diagnostics::record(
                            &self.journal,
                            &self.directory,
                            index,
                            "verify_guarded_publication",
                            error,
                        );
                        observe(RecordProgress::Failed(index));
                    },
                )?;
            }
        }
        drop(finalization_time);
        let _commit_time = diagnostics::phase("persist_commit");
        self.journal.state = JournalState::Committed;
        self.persist()?;
        Ok(committed)
    }

    /// Only now do we know the final state of private siblings, and the change
    /// times of parent directories affected by creating/removing those names.
    fn finish_watch_paths(&self, committed: &mut CommittedPaths) {
        let roots = &self.journal.roots;
        for record in &self.journal.records {
            let (private, tree) = match &record.operation {
                RecordedMutation::File { temporary, .. } => ([Some(temporary), None], false),
                RecordedMutation::Tree {
                    temporary, backup, ..
                } => ([Some(temporary), Some(backup)], true),
                RecordedMutation::Move { .. } => continue,
            };
            for path in private.into_iter().flatten() {
                if path.root == RootKind::Game
                    && let Ok(path) = path.resolve(roots)
                {
                    committed.missing(path, tree);
                }
            }
        }
        for parent in &self.journal.created_directories[..self.journal.created_directory_count] {
            if parent.root == RootKind::Game
                && let Ok(path) = parent.resolve(roots)
                && let Ok(stamp) = Stamp::capture(&path)
            {
                committed.present(&path, stamp);
            }
        }
    }

    pub(super) fn persist(&self) -> Result<(), String> {
        let _time = diagnostics::slow_phase("write_journal");
        durable::write_journal(&self.directory, &self.journal).inspect_err(|error| {
            diagnostics::transaction(&self.journal, &self.directory, "persist_journal", error);
        })
    }

    pub(super) fn apply_record(
        &mut self,
        index: usize,
        started: impl FnOnce(),
    ) -> Result<(), String> {
        let _time = diagnostics::slow_phase("write_record");
        verify_before(&self.journal.records[index], &self.journal.roots)?;
        self.journal.records[index].phase = RecordPhase::Applying;
        self.persist()?;
        started();
        let destination = match &self.journal.records[index].operation {
            RecordedMutation::File { target, .. } | RecordedMutation::Tree { target, .. } => target,
            RecordedMutation::Move { to, .. } => to,
        };
        let root = destination.root;
        let relative = paths::key(Path::new(&destination.relative));
        if matches!(
            self.journal.records[index].operation,
            RecordedMutation::File {
                direct_write: true,
                before: Fingerprint::File { .. },
                ..
            }
        ) {
            self.hold_direct_file(index)?;
        }
        while self.journal.created_directory_count < self.journal.created_directories.len() {
            let path = &self.journal.created_directories[self.journal.created_directory_count];
            // Preparation collects parents in first-use order. Keep that prefix
            // for recovery, but don't create directories for a later record.
            if path.root != root
                || !relative
                    .strip_prefix(&paths::key(Path::new(&path.relative)))
                    .is_some_and(|rest| rest.starts_with('/'))
            {
                break;
            }
            let absolute = path.resolve(&self.journal.roots)?;
            // create_dir is exclusive: an externally created directory never
            // becomes ours merely because the planned target was missing.
            fs::create_dir(&absolute).map_err(|error| {
                durable::diagnostic_io(check::WRITE, &absolute, error, file_check::WRITE)
            })?;
            self.journal.created_directory_count += 1;
            durable::sync_parent(&absolute)?;
            self.persist()?;
        }
        let record = &self.journal.records[index];
        match &record.operation {
            RecordedMutation::File {
                target,
                before,
                after,
                payload,
                temporary,
                require_single_link,
                direct_write,
                ..
            } => {
                let target = target.resolve(&self.journal.roots)?;
                let temporary = temporary.resolve(&self.journal.roots)?;
                if let Some(payload) = payload {
                    let payload = durable::private_path(&self.directory, payload, check::STAGED)?;
                    let payload_fingerprint = check::capture(&payload, check::STAGED)?;
                    check::compare(&payload, check::STAGED, &payload_fingerprint, after)?;
                    if record.operation.tracks_publication() {
                        self.publish_file(
                            index,
                            &payload,
                            &temporary,
                            &target,
                            &payload_fingerprint,
                        )?;
                    } else {
                        durable::copy_verified(
                            &payload,
                            &temporary,
                            &payload_fingerprint,
                            check::STAGED,
                            check::WRITE,
                            |_| Ok(()),
                        )?;
                        publication::prepare_file(&temporary, after, None)?;
                        verify_file_before(&target, before, *require_single_link)?;
                        super::permissions::make_writable(&target)
                            .map_err(|error| check::writing(&target, &error))?;
                        durable::rename_checked(&temporary, &target, true, check::WRITE)?;
                    }
                } else if *direct_write {
                    self.hold_direct_file(index)?;
                } else if let Some(removal) =
                    publication::HeldRemoval::from_operation(&record.operation)
                {
                    removal.apply(&target, &temporary)?;
                } else {
                    durable::remove_file_checked(&target, before, *require_single_link)?;
                }
            }
            RecordedMutation::Move { from, to, .. } => {
                let target = to.resolve(&self.journal.roots)?;
                durable::rename_checked(
                    &from.resolve(&self.journal.roots)?,
                    &target,
                    false,
                    check::WRITE,
                )?;
            }
            operation @ RecordedMutation::Tree { .. } => {
                super::tree::apply(&self.directory, operation, &self.journal.roots)?
            }
        }
        verify_after(
            &self.directory,
            &self.journal.records[index],
            &self.journal.roots,
        )?;
        self.journal.records[index].phase = RecordPhase::Applied;
        // The durable Applying record already covers recovery after publication.
        // Carry Applied into the next write-ahead or final commit journal write.
        Ok(())
    }
}
