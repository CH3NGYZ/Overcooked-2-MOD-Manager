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
    recorded
}

impl Attempt {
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
