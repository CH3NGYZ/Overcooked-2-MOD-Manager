use super::{
    diagnostics, paths,
    types::{Fingerprint, RootKind, TransactionPath, TransactionRoots},
};
use crate::file_check;
use std::path::Path;

pub(super) const TARGET: &str = "modChanges.verifyInstallTarget";
pub(super) const STAGED: &str = "modChanges.verifyStagedFile";
pub(super) const BACKUP: &str = "modChanges.verifyInstallBackup";
pub(super) const RESULT: &str = "modChanges.verifyInstallResult";
pub(super) const WRITE: &str = "modChanges.writeInstallFile";
pub(super) const WRITE_BACKUP: &str = "modChanges.writeInstallBackup";
const RECOVERY_PENDING: &str = "modChanges.installRecoveryPending";

pub(super) fn resolve(
    target: &TransactionPath,
    roots: &TransactionRoots,
    stage: &str,
) -> Result<std::path::PathBuf, String> {
    target.resolve(roots).map_err(|error| {
        let root = match target.root {
            RootKind::Game => &roots.game_root,
            RootKind::Data => &roots.data_root,
        };
        context(stage, &root.join(&target.relative), &error)
    })
}

pub(super) fn capture(path: &Path, stage: &str) -> Result<Fingerprint, String> {
    Fingerprint::capture(path).map_err(|error| context(stage, path, &error))
}

pub(super) fn context(stage: &str, path: &Path, error: &str) -> String {
    let reason = match error {
        paths::MODIFIED => file_check::CONTENT,
        paths::UNSAFE => file_check::UNSAFE,
        paths::CONFLICT => file_check::EXISTS,
        paths::IO_ERROR => {
            if matches!(stage, WRITE | WRITE_BACKUP) {
                file_check::WRITE
            } else {
                file_check::READ
            }
        }
        _ => return error.to_owned(),
    };
    file_check::report(stage, path, reason)
}

pub(super) fn compare(
    path: &Path,
    stage: &str,
    observed: &Fingerprint,
    expected: &Fingerprint,
) -> Result<(), String> {
    if observed == expected {
        return Ok(());
    }
    let reason = match (observed, expected) {
        (Fingerprint::Missing, _) => file_check::MISSING,
        (_, Fingerprint::Missing) => file_check::EXISTS,
        (Fingerprint::Directory { .. }, Fingerprint::File { .. })
        | (Fingerprint::File { .. }, Fingerprint::Directory { .. }) => file_check::TYPE,
        _ => file_check::CONTENT,
    };
    log_mismatch(path, stage, observed, expected);
    Err(file_check::report(stage, path, reason))
}

pub(super) fn log_mismatch(
    path: &Path,
    stage: &str,
    observed: &Fingerprint,
    expected: &Fingerprint,
) {
    log::warn!(
        target: diagnostics::TARGET,
        "整链事务校验不符：{}步骤={stage}，路径={:?}，期望={}，实测={}",
        diagnostics::Location, diagnostics::path(path), diagnostics::Stamp(expected), diagnostics::Stamp(observed)
    );
}

pub(super) fn capture_like(
    path: &Path,
    stage: &str,
    expected: &Fingerprint,
) -> Result<Fingerprint, String> {
    if matches!(
        expected,
        Fingerprint::Directory {
            content_only: false,
            ..
        }
    ) {
        return Fingerprint::capture_legacy_tree(path)
            .map_err(|error| context(stage, path, &error));
    }
    capture(path, stage)
}

pub(super) fn expect(path: &Path, stage: &str, expected: &Fingerprint) -> Result<(), String> {
    compare(path, stage, &capture_like(path, stage, expected)?, expected)
}

pub(super) fn writing(path: &Path, error: &str) -> String {
    context(WRITE, path, error)
}

pub(super) fn recovery_pending(reason: &str) -> String {
    crate::locale_tag::with_params(RECOVERY_PENDING, &[("reason", reason)])
}

pub(crate) fn needs_recovery(error: &str) -> bool {
    error.split('?').next() == Some(RECOVERY_PENDING)
}
