use crate::file_metadata::FileIdentity;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub(super) const JOURNAL_VERSION: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RootKind {
    Game,
    Data,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TransactionRoots {
    pub game_root: PathBuf,
    pub data_root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TransactionPath {
    pub root: RootKind,
    pub relative: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Fingerprint {
    Missing,
    File {
        size: u64,
        sha256: String,
    },
    Directory {
        sha256: String,
        // Older journals hash child permission snapshots into the tree digest.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        content_only: bool,
    },
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StagedFile {
    pub path: PathBuf,
    pub fingerprint: Fingerprint,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct FileChange {
    pub target: TransactionPath,
    /// A validated, fully downloaded/unpacked file. None removes the target.
    pub source: Option<StagedFile>,
    pub expected: Fingerprint,
    /// Adoption or retirement must not change permissions through another link.
    pub require_single_link: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MoveChange {
    pub from: TransactionPath,
    pub to: TransactionPath,
    pub expected: Fingerprint,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StagedTree {
    pub path: PathBuf,
    pub fingerprint: Fingerprint,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TreeChange {
    pub target: TransactionPath,
    /// A complete validated tree. None removes the whole target tree.
    pub source: Option<StagedTree>,
    pub expected: Fingerprint,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) enum Mutation {
    File(FileChange),
    Tree(TreeChange),
    /// Same-volume rename preserves directory contents and each member's permissions.
    Move(MoveChange),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JournalState {
    Prepared,
    Applying,
    Committed,
    Cleaned,
    RecoveryRequired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Journal {
    pub version: u32,
    pub id: String,
    pub roots: TransactionRoots,
    pub state: JournalState,
    pub records: Vec<Record>,
    pub created_directories: Vec<TransactionPath>,
    /// Only successfully created parents may be removed during rollback. An
    /// interrupted mkdir before this counter persists may leave an empty folder.
    #[serde(default)]
    pub created_directory_count: usize,
    #[serde(default, rename = "error", skip_serializing_if = "Option::is_none")]
    pub legacy_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RecoveryDecisionState {
    #[default]
    Automatic,
    Paused,
    Abandoned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecoveryDecision {
    pub id: String,
    pub state: RecoveryDecisionState,
    pub abandoned_journal_stamp: Option<String>,
    pub unknown_scope_acknowledged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RecoveryPathKind {
    Target,
    Backup,
    Staging,
    Parent,
    Journal,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) struct RecoveryPath {
    pub kind: RecoveryPathKind,
    #[serde(serialize_with = "serialize_display_path")]
    pub path: PathBuf,
}

fn serialize_display_path<S: serde::Serializer>(
    path: &std::path::Path,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&crate::display_path::display_path(path))
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RecoveryEntry {
    pub id: String,
    pub state: RecoveryDecisionState,
    pub archived: bool,
    pub application_error: Option<String>,
    pub recovery_error: Option<String>,
    pub legacy_error: Option<String>,
    pub paths: Vec<RecoveryPath>,
    pub scope_known: bool,
    pub can_decide: bool,
    pub unknown_scope_acknowledged: bool,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Record {
    pub operation: RecordedMutation,
    pub phase: RecordPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<FilePublication>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum FilePublication {
    NotStaged,
    Creating,
    Staged(FileIdentity),
    DirectComplete(FileIdentity),
    Unpublished(FileIdentity),
    Restoring {
        published: FileIdentity,
        temporary: FileIdentity,
    },
    RestoringDirect(FileIdentity),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RecordPhase {
    Pending,
    Applying,
    Applied,
    Reverting,
    Reverted,
    Purging,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum RecordedMutation {
    File {
        target: TransactionPath,
        before: Fingerprint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original_identity: Option<FileIdentity>,
        after: Fingerprint,
        backup: Option<String>,
        payload: Option<String>,
        temporary: TransactionPath,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        require_single_link: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        direct_write: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_identity: Option<FileIdentity>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            alias = "before_copy_identity"
        )]
        held_identity: Option<FileIdentity>,
    },
    Move {
        from: TransactionPath,
        to: TransactionPath,
        before: Fingerprint,
    },
    Tree {
        target: TransactionPath,
        before: Fingerprint,
        after: Fingerprint,
        payload: Option<String>,
        backup: TransactionPath,
        temporary: TransactionPath,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        direct_map: bool,
    },
}

impl RecordedMutation {
    pub(super) fn guards_original(&self) -> bool {
        matches!(
            self,
            Self::File {
                original_identity: Some(_),
                ..
            } | Self::File {
                direct_write: true,
                before_identity: Some(_),
                ..
            }
        )
    }

    pub(super) fn tracks_publication(&self) -> bool {
        self.direct_file()
            || self.creates_file()
            || (self.guards_original() && !self.guards_removal())
    }

    pub(super) fn guards_removal(&self) -> bool {
        matches!(
            self,
            Self::File {
                original_identity: Some(_),
                after: Fingerprint::Missing,
                payload: None,
                ..
            } | Self::File {
                direct_write: true,
                before_identity: Some(_),
                after: Fingerprint::Missing,
                payload: None,
                ..
            }
        )
    }

    pub(super) fn direct_file(&self) -> bool {
        matches!(
            self,
            Self::File {
                direct_write: true,
                ..
            }
        )
    }

    pub(super) fn creates_file(&self) -> bool {
        matches!(
            self,
            Self::File {
                before: Fingerprint::Missing,
                after: Fingerprint::File { .. },
                ..
            }
        )
    }
}

#[derive(Debug, Default)]
pub(crate) struct RecoveryReport {
    pub recovered: Vec<String>,
    pub cleaned: Vec<String>,
    /// Nonempty means all game/data writes must remain blocked.
    pub blocked: Vec<String>,
    /// User decisions stop automatic retries but keep operations scoped.
    pub deferred: Vec<String>,
}
