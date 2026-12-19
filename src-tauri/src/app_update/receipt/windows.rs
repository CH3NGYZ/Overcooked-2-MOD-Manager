use super::{Attempt, INVALID, Installation, InstallationState, attempts_dir, inspect_current};
use crate::app_update::{UpdateTarget, staged::windows};
use std::path::Path;

pub(super) fn read_status(target: UpdateTarget) -> Result<Option<InstallationState>, String> {
    let applying = windows::installation_in_progress();
    let recorded = (|| {
        if crate::is_elevated() {
            let Some(root) = windows::administrator::protected_root(false)? else {
                return Ok(None);
            };
            inspect_current(root.path(), target)
        } else {
            inspect_current(&attempts_dir()?, target)
        }
    })();
    if applying {
        return Ok(Some(
            recorded
                .ok()
                .flatten()
                .filter(|record| record.status == Installation::Applying)
                .unwrap_or_else(|| InstallationState::unbound(Installation::Applying)),
        ));
    }
    let mut recorded = recorded?;
    if let Some(record) = &mut recorded
        && matches!(record.status, Installation::RestartFailed(_))
    {
        let current = std::env::current_exe().map_err(super::receipt_error)?;
        recheck_completed(record, &current, target.kind, windows::installed_repair);
    }
    Ok(recorded)
}

fn recheck_completed(
    record: &mut InstallationState,
    current: &Path,
    kind: &str,
    installed: impl FnOnce(&Path, &str) -> bool,
) {
    let Installation::RestartFailed(path) = &record.status else {
        return;
    };
    // The running Windows image is still older than this receipt. A rollback,
    // or a repair copy that has since disappeared, must not veto a fresh update.
    if kind != "exe"
        || current == path
        || !record
            .version
            .as_ref()
            .is_some_and(|version| installed(path, &version.to_string()))
    {
        record.status = Installation::Failed;
    }
}

#[cfg(test)]
#[test]
fn a_rolled_back_or_removed_repair_cannot_permanently_block_online_retry() {
    let fixture = tempfile::tempdir().unwrap();
    let old = fixture.path().join("old.exe");
    let new = fixture.path().join("new.exe");
    let version = semver::Version::new(99, 1, 0);
    for (kind, path, verified, retryable) in [
        ("exe", &old, true, true),
        ("msi", &old, true, true),
        ("exe", &new, false, true),
        ("exe", &new, true, false),
    ] {
        let mut record = InstallationState {
            status: Installation::RestartFailed(path.clone()),
            version: Some(version.clone()),
        };
        recheck_completed(&mut record, &old, kind, |candidate, expected| {
            assert_eq!(candidate, new);
            assert_eq!(expected, "99.1.0");
            verified
        });
        assert_eq!(record.status == Installation::Failed, retryable);
        assert_eq!(record.version.as_ref(), Some(&version));
    }
}

impl Attempt {
    /// Called once under the supervisor's work lock, after user confirmation.
    /// The installer independently pins and creates the new standard directory.
    pub(in crate::app_update) fn retarget(&mut self, destination: &Path) -> Result<(), String> {
        if self.installer_type != "exe"
            || self.ordinary_attempt.is_some()
            || self.source != self.destination
            || self.source == destination
            || self.source.file_name() != destination.file_name()
            || !super::valid_path(destination)
            || self.outcome()? != super::Outcome::Pending
        {
            return Err(INVALID.into());
        }
        self.destination = destination.to_owned();
        if let Err(error) = super::write_json(&self.work.join(super::ATTEMPT), self, true) {
            self.destination.clone_from(&self.source);
            return Err(error);
        }
        Ok(())
    }

    pub(in crate::app_update) fn create_elevated_handoff(
        root: &Path,
        request: &Self,
    ) -> Result<Self, String> {
        if request.ordinary_attempt.is_some() {
            return Err(INVALID.into());
        }
        Self {
            ordinary_attempt: Some(request.id),
            ..Self::new(
                root,
                &request.source,
                &request.destination,
                &request.version,
                &request.installer_type,
                request.restart,
            )
        }
        .store()
    }

    pub(in crate::app_update) fn original_handoff(&self) -> Result<Self, String> {
        self.original_handoff_at(&attempts_dir()?)
    }

    pub(super) fn original_handoff_at(&self, root: &Path) -> Result<Self, String> {
        let original = Self::read_at(root, self.ordinary_attempt.ok_or(INVALID)?)?;
        if original.ordinary_attempt.is_some()
            || original.source != self.source
            || original.destination != self.destination
            || original.version != self.version
            || original.source_version != self.source_version
            || original.installer_type != self.installer_type
            || original.restart != self.restart
        {
            return Err(INVALID.into());
        }
        Ok(original)
    }
}
