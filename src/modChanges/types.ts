import type { DownloadProgress, MapFileConflict, MapInstallOrigin, ModRepositoryBinding, Provider, RepositoryRelation } from '../types'

/** Rust mod_changes/model.rs is the authority for relation and action semantics. */
export interface RootIntent { node_id: string; candidate_id?: string; enabled: boolean; member_key?: string; asset_name?: string }
export type DependencyRepairTarget = Pick<RootIntent, 'node_id' | 'candidate_id'>
export interface ManifestOverwriteIntent { repositoryId: string; fingerprint: string }
export interface ManifestOverwriteOffer extends ManifestOverwriteIntent {
  manifestPath: string
  recordedPaths: string[]
  conflicts?: { manifestPath: string; recordedPaths: string[]; fingerprint: string }[]
  sourceSwitch?: { previousSource: ModRepositoryBinding; nextSource: ModRepositoryBinding; targetPath: string; installedPath?: string | null } | null
}
export type ChangeRequest = { manifestOverwrite?: ManifestOverwriteIntent; manifestConflictSelections?: string[] } & ({
  roots: RootIntent[]
  repair_dependencies_of?: never
  map_import?: { zip_path: string; selected: string[]; origin?: MapInstallOrigin | null; download_id?: string }
  /** Installed directory selected for a verified online source switch. */
  map_replacement_path?: string
  /** Local scan seen at click and trusted inventory used to resolve its root. */
  toggle_scope?: { generation: number; revision: string }
  bulk_toggle?: boolean
} | {
  repair_dependencies_of: string
  roots?: never
  map_import?: never
  map_replacement_path?: never
  toggle_scope?: never
  bulk_toggle?: never
})
export type ChangeActionKind = 'install' | 'upgrade' | 'downgrade' | 'replace' | 'enable' | 'disable'
/** These actions stage installation payloads, even when their files are already local. */
export const isPackageAction = ({ kind }: Pick<ChangeAction, 'kind'>) => kind !== 'enable' && kind !== 'disable'
export interface ChangeActionReason {
  kind: 'requested' | 'required_by' | 'compatible_upgrade' | 'dependency_version' | 'dependency_disabled' | 'dependency_missing'
    | 'dependency_unconfirmed' | 'compatibility_unconfirmed' | 'conflicts_with' | 'incompatible_with'
  related_node_ids: string[]
  target_guid?: string | null
  requirement?: string | null
  prerelease?: boolean | null
  condition_on_related?: boolean
}
export interface ChangeAction {
  node_id: string
  member_key?: string | null
  kind: ChangeActionKind
  from_candidate_id?: string | null
  to_candidate_id?: string | null
  from_tag?: string | null
  to_tag?: string | null
  reason: string
  caused_by: string[]
  reason_details?: ChangeActionReason[]
}
export interface RelationEvaluation {
  owner_id: string
  relation: RepositoryRelation
  scope: 'runtime' | 'readiness'
  state: 'satisfied' | 'missing' | 'disabled' | 'version_mismatch' | 'conflict' | 'unknown' | 'optional'
  targets: string[]
  /** Matched game-relative paths supplied by the backend for filename relations. */
  paths?: string[]
  reason: string
  group_members?: GroupMemberEvaluation[]
}
export interface GroupMemberEvaluation {
  relation: RepositoryRelation
  /** Missing = not installed; false = installed but disabled. */
  installed_enabled?: boolean
  /** This member's own authoritative relation check, not the group's selected result. */
  state?: RelationEvaluation['state'] | null
  targets?: string[] | null
  reason?: string | null
  /** Group peers in active conflict, by GUID; matching is done only in Rust. */
  conflicts_with?: string[]
}
export interface NodeEvaluation {
  node_id: string
  enabled: boolean
  metadata_known: boolean
  runtime: RelationEvaluation[]
  readiness: RelationEvaluation[]
  file_conflicts?: FileConflictEvaluation[]
}
export interface FileConflictEvaluation {
  rule: MapFileConflict
  state: 'satisfied' | 'conflict' | 'unknown'
  paths: string[]
}
export interface DiagnosticStep {
  owner_id: string
  owner_version?: string | null
  relation?: RepositoryRelation | null
  targets: { node_id: string; version?: string | null; enabled: boolean }[]
  state: RelationEvaluation['state']
  reason: string
}
export interface ChangeDiagnostic {
  code: string
  owner_id?: string | null
  target_guid?: string | null
  message: string
  incomplete: boolean
  /** Each path follows one tried branch and ends at the relation that blocked it. */
  traces?: DiagnosticStep[][]
  traces_truncated?: boolean
}
/** Source text selected against the same trusted inventory as the plan. */
export interface ChangeInstallNote {
  id: string
  name: string
  name_i18n: Record<string, string>
  note: string
  note_i18n: Record<string, string>
}
export interface RetiredModCopy { member_key: string; label: string; version: string; dll_file: string; recycle?: boolean; resource_files?: string[] }
export interface ProviderEvidenceRow {
  node_id?: string
  candidate_id?: string
  member_key?: string
  path?: string
  projected_path?: string
  version?: string
  label?: string
  name_i18n?: Record<string, string>
  repository?: { provider: Provider; owner: string; repository: string }
  origin: 'installed' | 'planned' | 'selected'
  enabled: boolean
  installed_enabled?: boolean
}
export interface ProviderEvidence { guid: string; rows: ProviderEvidenceRow[]; truncated?: boolean; runtime_conflict?: boolean }
export interface BundledDllDisplay {
  parent_node_id: string
  node_id: string
  member_key: string
  dll_file: string
  status_member_key?: string | null
  action_kind: ChangeActionKind
  candidate_id?: string | null
  role?: import('../types').ModPreviewRole
  kind?: ChangeActionKind
  from_version?: string | null
  to_version?: string | null
  map_name?: ChangeLabel & { name_zh?: string | null }
}
export interface ChangeLabel { label: string; name_i18n?: Record<string, string> }
export interface ChangeRecoveryConflict { transaction_id: string; paths: string[] }
export interface PlannedFileChange {
  node_id: string
  kind: 'added' | 'replaced' | 'removed' | 'moved'
  path: string
  from_path?: string
}
export interface ChangePlan {
  plan_id: string
  /** Opaque backend identity for comparing the same request after an inventory change. */
  replan_scope?: string
  status: 'ready' | 'unsatisfiable' | 'incomplete'
  actions: ChangeAction[]
  evaluations: NodeEvaluation[]
  blockers: ChangeDiagnostic[]
  notices?: string[]
  impacts: string[]
  roots: { node_id: string; label: string; tag?: string | null }[]
  nodes: ChangeNode[]
  bundled_dlls?: Record<string, BundledDllDisplay[]>
  relation_labels?: Record<string, ChangeLabel>
  /** Independently installed older copies removed as part of an approved upgrade. */
  retired_mod_copies?: Record<string, RetiredModCopy[]>
  /** Existing files that require overwrite approval in the prepared plan. */
  untracked_overwrites?: { node_id: string; path: string; unverified_source?: boolean; backup_path?: string }[]
  file_conflict_removals?: { node_id: string; path: string }[]
  file_changes?: PlannedFileChange[]
  recovery_conflicts?: ChangeRecoveryConflict[]
  recovery_approval?: string
  provider_choices?: ProviderEvidence[]
  dependency_refresh?: string[]
  install_notes: ChangeInstallNote[]
  prepared: boolean
}
export interface EvaluationSnapshot {
  revision: string
  nodes: ChangeNode[]
  evaluations: NodeEvaluation[]
}
export type ChangePresentationKind = 'mod_package' | 'plugin' | 'dependency'
export interface ChangeNode extends ChangeLabel {
  node_id: string
  kind: string
  presentation_kind?: ChangePresentationKind
  map_name_zh?: string | null
  enabled: boolean
  repository_id?: string | null
  dll_files: string[]
  map_dir_name?: string | null
  map_id?: string | null
  subject_tag?: string | null
  package_id?: string | null
  members?: { key: string; dll_file: string; enabled: boolean; guid?: string | null; role?: import('../types').ModPreviewRole }[]
  bundle_parent_node_id?: string | null
  candidates: { id: string; tag?: string | null }[]
}
export interface EvaluationSubject { repository_id?: string; tag?: string; map_id?: string; dll_file?: string; map_dir_name?: string }
export interface ChangeExecutionResult { ok: boolean; message: string; replan_available: boolean }
export interface ChangeExecutionOutcome extends ChangeExecutionResult { progress: ChangeExecutionProgress }
export type ChangeExecutionStage = 'applying' | 'processed' | 'applied' | 'failed' | 'rolled_back' | 'not_applied'
export type ChangeRowStage = ChangeExecutionStage | 'queued' | 'prepared' | 'downloading' | 'verifying' | 'preparationFailed' | 'blocked'
/** Changes since the previous update of this execute call, keyed by the trusted action's target. */
export interface ChangeExecutionProgress {
  plan_id: string
  items: { node_id: string; member_key?: string | null; stage: ChangeExecutionStage }[]
}
export interface ChangePreparationItem {
  node_id: string
  candidate_id: string
  label: string
  tag?: string | null
  stage: 'queued' | 'downloading' | 'verifying' | 'ready' | 'failed'
  download?: DownloadProgress | null
}
/** Full task-local snapshot, delivered only by the active preparation IPC. */
export interface ChangePreparationProgress {
  plan_id: string
  stage: 'resolving' | 'downloading' | 'verifying' | 'finalizing' | 'ready' | 'failed'
  active_node_id?: string | null
  actions: ChangeAction[]
  bundled_dlls?: Record<string, BundledDllDisplay[]>
  items: ChangePreparationItem[]
  error?: string | null
}
export interface ChangePreparationOutcome {
  plan: ChangePlan | null
  error: string | null
  progress: ChangePreparationProgress
  manifestOverwrite?: ManifestOverwriteOffer
}
export class ChangePreparationError extends Error {
  readonly manifestOverwrite?: ManifestOverwriteOffer

  constructor(message: string, manifestOverwrite?: ManifestOverwriteOffer) {
    super(message)
    this.manifestOverwrite = manifestOverwrite
  }
}
export const TRANSACTION_APPLY_FAILED = 'modChanges.transactionApplyFailed'

export interface ChangeBackend {
  plan(request: ChangeRequest): Promise<ChangePlan>
  operationsBlocked?(): boolean
  prepare(planId: string): Promise<ChangePlan>
  /** Let a visible preparation surface show its terminal state before replacing it. */
  presentPrepared?(): Promise<void> | void
  execute(planId: string, recoveryApproval?: string): Promise<ChangeExecutionResult>
  reportApplyFailure?(): void
  cancel(planId: string): Promise<void>
}
