import { computed, readonly, shallowReactive, shallowRef } from 'vue'
import { api } from '../services/tauri'
import { appUpdateBlocksOperations } from '../appUpdateState'
import { beginDownloadTask, cancelDownloadTask, downloadTaskState, endDownloadTask, updateDownloadProgress } from '../downloadTask'
import { createChangeWorkflow } from './workflow'
import { setEvaluationSnapshotReader } from './evaluationProjection'
import { installNoteKey, localizedInstallNotes, type InstallNote } from './planNotes'
import { changeStatusKey } from './presentation'
import type { ChangeWorkflowState } from './workflow'
import type { PackageReleaseNote } from '../packageReleaseNotes'
import type { ChangeExecutionStage, ChangeInstallNote, ChangePlan, ChangePreparationProgress, ChangeRequest, EvaluationSnapshot, EvaluationSubject } from './types'

export interface PackageReviewRelease {
  name: string
  installedTag?: string
  releases: readonly PackageReleaseNote[]
}

interface PackageReview {
  show: boolean
  release?: PackageReviewRelease
  note: ChangeInstallNote | null
}

const state = shallowRef<ChangeWorkflowState | null>(null)
const packageReview = shallowRef<PackageReview | null>(null)
const installRelease = shallowRef<PackageReviewRelease>()
const packageReviewNotes = computed(() => localizedInstallNotes(packageReview.value?.note ? [packageReview.value.note] : []))
let reviewingPackage = false
let settleReview: ((notes: readonly InstallNote[] | null) => void) | undefined
let reviewedNotes: readonly InstallNote[] | null = null
const preparation = shallowRef<ChangePreparationProgress | null>(null)
const execution = shallowReactive(new Map<string, ChangeExecutionStage>())
const cancellingDownload = shallowRef(false)
const evaluation = shallowRef<EvaluationSnapshot | null>(null)
const evaluating = shallowRef(false)
const appliedRevision = shallowRef(0)
const applyFailureRevision = shallowRef(0)
const readNotes = shallowRef<ReadonlySet<string>>(new Set())
function unreadNotes(plan: Pick<ChangePlan, 'install_notes'>) {
  return localizedInstallNotes(plan.install_notes).filter(note => !readNotes.value.has(installNoteKey(note)))
}
const installNotes = computed<readonly InstallNote[]>(() => {
  const current = state.value
  if (current?.plan?.status !== 'ready' || (current.phase !== 'confirming' && current.phase !== 'reconfirming')) return []
  return unreadNotes(current.plan)
})
setEvaluationSnapshotReader(() => evaluation.value)
let revision = 0
let pending: Promise<void> | undefined
let invalidated = false
let evaluationPaused = false
const registeredSubjects = new Map<string, EvaluationSubject>()
let subjectSequence = 0
let preparationSequence = 0
let preparationTaskId: number | undefined

/** Hold the finished marks briefly, without waiting for a frame in a minimized window. */
function presentPrepared(): Promise<void> | undefined {
  if (typeof document === 'undefined' || document.hidden) return
  return new Promise(resolve => {
    const finish = () => {
      clearTimeout(timer)
      document.removeEventListener('visibilitychange', finish)
      resolve()
    }
    const timer = setTimeout(finish, 350)
    document.addEventListener('visibilitychange', finish)
  })
}

export function registerEvaluationSubject(subject: EvaluationSubject) {
  const token = String(++subjectSequence)
  registeredSubjects.set(token, subject)
  void invalidate().catch(() => undefined)
  return () => { registeredSubjects.delete(token) }
}

export function markModChangesApplied() {
  appliedRevision.value += 1
}

const workflow = createChangeWorkflow({
  plan: request => api.planModChanges(request),
  operationsBlocked: appUpdateBlocksOperations,
  presentPrepared,
  prepare: async planId => {
    const sequence = ++preparationSequence
    preparation.value = null
    const token = beginDownloadTask({ label: 'modChanges.title', retry: () => workflow.retry(),
      cancel: () => cancelPreparationDownload(token) })
    preparationTaskId = token
    let active = true
    try { return await api.prepareModChanges(planId, progress => {
      if (!active || sequence !== preparationSequence || progress.plan_id !== planId) return
      preparation.value = progress
      const item = progress.items.find(item => item.node_id === progress.active_node_id && item.stage === 'downloading')
      // Each snapshot is complete: verification, candidate replacement and failure clear old bytes.
      updateDownloadProgress(progress.stage === 'downloading' ? item?.download ?? null : null, token)
    }) }
    finally {
      active = false
      if (preparationTaskId === token) preparationTaskId = undefined
      endDownloadTask(token)
    }
  },
  execute: async (planId, recoveryApproval) => {
    let committed = false
    let active = true
    execution.clear()
    try {
      const result = await api.executeModChanges(planId, progress => {
        if (!active || progress.plan_id !== planId) return
        for (const { node_id, member_key, stage } of progress.items) execution.set(changeStatusKey(node_id, member_key), stage)
      }, recoveryApproval)
      committed = result.ok
      // The command reply is the authority. Its legacy broadcast can arrive
      // on either side of the reply and must not trigger a second refresh.
      if (committed) markModChangesApplied()
      return result
    } finally {
      active = false
      // A verified write is not a committed batch. Never leave a stale checkmark
      // if the command fails before the final Channel message arrives.
      if (!committed) for (const [key, stage] of execution) {
        if (stage === 'applying' || stage === 'processed') execution.set(key, 'not_applied')
      }
    }
  },
  reportApplyFailure: () => { applyFailureRevision.value += 1 },
  cancel: planId => api.cancelModChanges(planId),
}, value => {
  state.value = value
  if (!value) {
    installRelease.value = undefined
    if (readNotes.value.size) readNotes.value = new Set()
  }
  if (!value || value.phase === 'planning') { preparationSequence += 1; preparation.value = null; execution.clear() }
  if (value?.phase === 'reconfirming') preparation.value = null
}, plan => unreadNotes(plan).length > 0)

async function reviewPackage(release?: PackageReviewRelease, loadNote?: () => Promise<ChangeInstallNote | null>) {
  ensureAvailable()
  reviewingPackage = true
  try {
    const note = loadNote ? await loadNote() : null
    if (appUpdateBlocksOperations()) throw new Error('update.inProgress')
    if (!release && !localizedInstallNotes(note ? [note] : []).length) return []
    return await new Promise<readonly InstallNote[] | null>(resolve => {
      settleReview = resolve
      packageReview.value = { show: true, release, note }
    })
  } finally { reviewingPackage = false }
}

function closePackageReview(accepted: readonly InstallNote[] | null) {
  const current = packageReview.value
  if (!current?.show) return
  const notes = packageReviewNotes.value
  if (accepted && (notes.length !== accepted.length || notes.some((note, index) => installNoteKey(note) !== installNoteKey(accepted[index]!)))) return
  reviewedNotes = accepted
  packageReview.value = { ...current, show: false }
}

function finishPackageReview() {
  if (packageReview.value?.show || !settleReview) return
  const settle = settleReview
  settleReview = undefined
  packageReview.value = null
  const notes = reviewedNotes
  reviewedNotes = null
  settle(appUpdateBlocksOperations() ? null : notes)
}

function ensureAvailable() {
  if (reviewingPackage || state.value || cancellingDownload.value) throw new Error('modChanges.busy')
  if (appUpdateBlocksOperations()) throw new Error('update.inProgress')
}

async function run(request: ChangeRequest, reviewed: readonly InstallNote[] = [], requireReview = false) {
  ensureAvailable()
  readNotes.value = new Set(reviewed.map(installNoteKey))
  return workflow.run(request, requireReview)
}

/** No release preflight can approve this installation. Use the verified plan's own notes and ID. */
async function runInstall(request: ChangeRequest, release?: PackageReviewRelease) {
  ensureAvailable()
  installRelease.value = release
  return workflow.run(request, true, true)
}

function acceptInstallNotes(notes: readonly InstallNote[], planId: string, applyOnRead: boolean) {
  const current = state.value
  if (!current?.plan || current.plan.plan_id !== planId || !!current.noteOnlyReview !== applyOnRead
    || applyOnRead && (!current.plan.prepared || current.phase !== 'reconfirming') || appUpdateBlocksOperations()) return
  const pending = installNotes.value
  const read = notes.map(installNoteKey)
  if (!read.length || pending.length !== read.length || pending.some((note, i) => installNoteKey(note) !== read[i])) return
  // Use source and text, since package verification can change the plan ID or release.
  readNotes.value = new Set([...readNotes.value, ...read])
  if (applyOnRead) return confirm()
}

async function confirm(planId?: string) {
  if (!installNotes.value.length) await workflow.confirm(planId)
}

async function confirmRecovery(planId: string, approval: string) {
  if ((state.value?.installation || !installNotes.value.length) && !appUpdateBlocksOperations()) {
    await workflow.confirmRecovery(planId, approval)
  }
}

function canCancelPreparation() {
  const snapshot = preparation.value
  return state.value?.phase === 'preparing' && snapshot?.stage === 'downloading' && !cancellingDownload.value
    && preparationTaskId !== undefined && downloadTaskState.running?.id === preparationTaskId
    && snapshot.items.some(item => item.node_id === snapshot.active_node_id && item.stage === 'downloading' && !item.download?.finished)
}

/** Invalidate consent before the global cancellation command is sent. */
async function cancelPreparationDownload(token = preparationTaskId) {
  if (token === undefined || token !== preparationTaskId || !canCancelPreparation()) return
  cancellingDownload.value = true
  const preparationSettled = workflow.cancelPreparation()
  cancelDownloadTask(token)
  try { await api.cancelDownload() }
  catch { /* The cancelled plan stays invalid even if the host can no longer stop its download. */ }
  finally {
    await preparationSettled
    cancellingDownload.value = false
  }
}

/** Batch all visible subjects through one backend snapshot; newer refreshes win. */
async function refresh(subjects?: EvaluationSubject[]) {
  const mine = ++revision
  evaluating.value = !evaluationPaused
  try {
    const allSubjects = [...registeredSubjects.values(), ...(subjects ?? [])]
    const unique = allSubjects.filter((subject, index) => allSubjects.findIndex(peer =>
      peer.repository_id === subject.repository_id && peer.map_id === subject.map_id
      && peer.tag === subject.tag && peer.dll_file === subject.dll_file
      && peer.map_dir_name === subject.map_dir_name) === index)
    const result = await api.evaluateModChanges(unique.length ? unique : undefined)
    if (mine === revision && !evaluationPaused) evaluation.value = result
    return result
  } finally {
    if (mine === revision) evaluating.value = false
  }
}

function clearEvaluation() {
  revision += 1
  evaluation.value = null
  evaluating.value = false
}

/** Keep the visible facts while local MOD and map scans settle together. */
function setEvaluationPaused(paused: boolean) {
  if (paused === evaluationPaused) return
  evaluationPaused = paused
  // A request issued before the gate, or for action safety while it was
  // closed, must not overwrite the coordinated snapshot after reopening it.
  revision += 1
  evaluating.value = false
}

/** Coalesce ordinary invalidations; no per-row IPC or relation solver runs here. */
function invalidate() {
  invalidated = true
  if (evaluationPaused) return Promise.resolve()
  if (pending) return pending
  pending = Promise.resolve().then(async () => {
    try {
      while (invalidated && !evaluationPaused) {
        invalidated = false
        try { await refresh() } catch (error) { if (!invalidated && !evaluationPaused) throw error }
      }
    } finally {
      // Release the pending slot in the same turn as the final queue check.
      // A scan publishing before a chained finally could otherwise lose its refresh.
      pending = undefined
    }
  })
  return pending
}

export function useModChanges() {
  return {
    state: readonly(state), preparation: readonly(preparation), execution: readonly(execution), cancellingDownload: readonly(cancellingDownload),
    packageReview: readonly(packageReview), packageReviewNotes, reviewPackage, closePackageReview, finishPackageReview,
    canCancelDownload: computed(canCancelPreparation), cancelPreparationDownload: () => cancelPreparationDownload(),
    installNotes, installRelease: readonly(installRelease), acceptInstallNotes,
    evaluation: readonly(evaluation), evaluating: readonly(evaluating), appliedRevision: readonly(appliedRevision),
    applyFailureRevision: readonly(applyFailureRevision),
    busy: computed(() => state.value !== null || cancellingDownload.value),
    ensureAvailable, run, runInstall, refresh, invalidate, clearEvaluation, setEvaluationPaused, confirm, cancel: workflow.cancel, retry: workflow.retry,
    forceOverwriteManifest: workflow.forceOverwriteManifest, confirmRecovery, invalidateRecoveryApproval: workflow.invalidateRecoveryApproval,
  }
}
