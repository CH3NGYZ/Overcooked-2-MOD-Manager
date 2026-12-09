//! Persistent filesystem transaction shared by every action in a confirmed change plan.
//! This layer neither downloads nor solves dependencies and never acquires AppState locks.
mod check;
mod diagnostics;
mod direct_tree;
mod durable;
mod engine;
mod fingerprint;
mod paths;
mod permissions;
mod prepare;
mod publication;
mod recovery;
mod recovery_control;
mod tree;
mod types;
#[cfg(windows)]
mod volume;

pub(crate) use check::needs_recovery;
pub(crate) use diagnostics::time_phase;
pub(crate) use direct_tree::is_map_tree_path;
pub(crate) use durable::{copy_verified, rename as durable_rename};
pub(crate) use engine::RecordProgress;
pub(super) use paths::is_link;
pub(crate) use paths::{has_single_link, key as path_key};
pub(crate) use paths::{validate_absolute as validate_path, validate_relative};
#[cfg(test)]
pub(crate) use prepare::prepare;
pub(crate) use prepare::prepare_for_operation;
pub(super) use prepare::prepare_with_owned_staging;
pub(super) use prepare::verify_frozen_targets;
pub(super) use publication::prepare_file;
pub(crate) use recovery::remove_private_tree;
#[cfg(test)]
pub(crate) use recovery_control::has_pending;
pub(crate) use recovery_control::{
    abandon_recovery, has_retained_material, list_recoveries, pause_recovery, recover_all,
    retry_recovery,
};
pub(crate) use tree::copy_tree as stage_tree;
pub(crate) use tree::copy_tree_with_bytes as stage_tree_with_bytes;
pub(crate) use tree::copy_tree_with_fingerprints as stage_tree_with_fingerprints;
pub(crate) use tree::preserve_replaced_permissions as preserve_replaced_tree_permissions;
pub(crate) use types::{
    FileChange, Fingerprint, MoveChange, Mutation, RecoveryDecisionState, RecoveryEntry,
    RecoveryPathKind, RootKind, StagedFile, StagedTree, TransactionPath, TransactionRoots,
    TreeChange,
};
#[cfg(test)]
pub(crate) use types::{JournalState, RecoveryPath, RecoveryReport};
#[cfg(windows)]
pub(super) use volume::check_write_roots;

pub(crate) struct PreparedTransaction {
    directory: std::path::PathBuf,
    journal: types::Journal,
}

pub(crate) const DIRECTORY_NAME: &str = "mod-change-transactions";

#[cfg(test)]
mod application_progress_tests;
#[cfg(test)]
mod publication_tests;
#[cfg(test)]
mod recovery_control_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tree_tests;
#[cfg(all(test, windows))]
mod volume_tests;
