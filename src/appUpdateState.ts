import { readonly, shallowReactive } from 'vue'
import type { AppDistribution, AppUpdateCheckResult, AppUpdateInfo, DownloadProgress } from './types.ts'

type InstallerStatus = 'systemApplying' | 'systemReboot' | 'restartFailed'
export type UpdateStage = 'idle' | 'checking' | 'current' | 'checkFailed' | 'downloading' | 'stageFailed'
  | 'ready' | 'applying' | 'openingWebsite' | 'handoff' | InstallerStatus
export type UpdateExitAction = 'apply' | 'website' | 'quit'

// Development builds cannot install signed releases. Match the native dev gate;
// missing build metadata is never permission to bypass a production check.
export const updatePreview = import.meta.env?.DEV === true
const state = shallowReactive<{
  distribution: AppDistribution | null
  update: AppUpdateInfo | null
  stage: UpdateStage
  progress: DownloadProgress | null
  manifestSource: string | null
  error: unknown
  recoveryPending: 'map' | 'transaction' | null
}>({ distribution: null, update: null, stage: 'idle', progress: null, manifestSource: null, error: '', recoveryPending: null })
export const appUpdateState = readonly(state)

export function appUpdateBlocksOperations(): boolean {
  return !updatePreview && state.distribution !== 'microsoft_store' && state.stage !== 'current'
}

export function setAppDistribution(distribution: AppDistribution): void {
  state.distribution = distribution
  if (distribution === 'microsoft_store') {
    state.update = null
    state.stage = 'idle'
    state.error = ''
    state.progress = null
    state.manifestSource = null
    state.recoveryPending = null
  }
}

export function appUpdateExitInProgress(): boolean {
  return state.stage === 'applying' || state.stage === 'openingWebsite' || state.stage === 'handoff'
}

export function canCheckAppUpdate(): boolean {
  return state.distribution !== 'microsoft_store' && !appUpdateExitInProgress()
    && state.stage !== 'checking' && state.stage !== 'downloading' && state.stage !== 'ready'
}

// An unreachable server does not prove that the previous installer finished.
let previousInstaller: InstallerStatus | undefined
export function beginAppUpdateCheck(restart = false): boolean {
  const stage = state.stage
  if (!(restart && stage === 'checking') && !canCheckAppUpdate()) return false
  if (stage !== 'checking') {
    previousInstaller = stage === 'systemApplying' || stage === 'systemReboot' || stage === 'restartFailed' ? stage : undefined
  }
  state.stage = 'checking'
  state.update = null
  state.manifestSource = null
  state.error = ''
  state.recoveryPending = null
  return true
}

function fail(error: unknown, tag = error, fallback: UpdateStage = 'stageFailed'): void {
  state.progress = null
  state.error = error
  state.stage = tag === 'update.inProgress' ? 'systemApplying' : tag === 'update.rebootRequired' ? 'systemReboot'
    : tag === 'update.restartFailed' ? 'restartFailed' : fallback
}

function packageError(update: AppUpdateInfo): string | undefined {
  if (!update.installer_url?.trim() || !update.installer_signature?.trim()) return 'update.manifestOrSignatureUnavailable'
  if (update.install_mode !== 'deferred' && update.install_mode !== 'administrator') return 'update.formatUnsupported'
  if (!update.version?.trim()) return 'update.manifestInvalid'
}

export function finishAppUpdateCheck(result?: AppUpdateCheckResult, error?: unknown, tag = error): string | undefined {
  if (state.stage !== 'checking') return
  if (result?.distribution === 'microsoft_store') {
    setAppDistribution(result.distribution)
    return
  }
  if (result?.distribution === 'standalone') setAppDistribution(result.distribution)
  const status = result?.installation_status
  if (status === 'applying') state.stage = 'systemApplying'
  else if (status === 'reboot_required') state.stage = 'systemReboot'
  else if (status === 'restart_failed') {
    state.stage = 'restartFailed'
    if (result?.restart_path) state.error = { tag: 'update.restartFailed', params: { reason: result.restart_path } }
  } else if (status != null || result?.distribution !== 'standalone' || result.all_failed !== false || result.update === undefined) {
    fail(error || result?.channels?.find(channel => channel.error)?.error || 'dialogs.updateCheckFailed', tag, previousInstaller ?? 'checkFailed')
  } else if (result.update === null) {
    // Rust will not confirm the current version if a newer one is already known.
    state.manifestSource = null
    state.stage = 'current'
  } else {
    state.update = result.update
    const reason = packageError(result.update)
    if (reason) fail(reason)
    else if (!result.update.source_channel?.trim()) fail('update.channelUnavailable')
    else {
      state.stage = 'downloading'
      return result.update.source_channel
    }
  }
}

export function setAppUpdateManifestSource(source: string): void {
  if (state.stage === 'checking' || state.stage === 'downloading') {
    state.manifestSource = source
    state.progress = null
  }
}

export function setBackgroundAppUpdateProgress(progress: DownloadProgress): void {
  if (state.stage === 'downloading') state.progress = progress
}

export function finishBackgroundAppUpdate(outcome: { update: AppUpdateInfo | null } | { error: unknown; tag?: string }): void {
  if (state.stage !== 'downloading') return
  state.progress = null
  if ('error' in outcome) return fail(outcome.error || 'update.stageFailed', outcome.tag)
  if (!outcome.update) return fail('update.stagedUnavailable')
  const reason = packageError(outcome.update)
  if (reason) return fail(reason)
  const offer = state.update
  const staged = outcome.update
  // A fallback mirror can change the route, but never the package shown for confirmation.
  if (!offer || offer.version !== staged.version || offer.install_mode !== staged.install_mode
    || offer.installer_signature !== staged.installer_signature || offer.installer_name !== staged.installer_name
    || offer.installer_type !== staged.installer_type) return fail('update.stagedUnavailable')
  state.update = staged
  state.manifestSource = null
  state.stage = 'ready'
}

export function canExitForAppUpdate(action: 'apply' | 'website'): boolean {
  if (state.distribution === 'microsoft_store') return false
  if (action === 'website') return state.stage === 'checkFailed' || state.stage === 'stageFailed'
    || (state.stage === 'ready' && state.recoveryPending === 'transaction')
  return state.stage === 'ready' && !!state.update && !packageError(state.update)
}

export function beginAppUpdateExit(action: 'apply' | 'website'): boolean {
  if (!canExitForAppUpdate(action)) return false
  state.error = ''
  state.recoveryPending = null
  state.stage = action === 'apply' ? 'applying' : 'openingWebsite'
  return true
}

// Recovery is the only work the locked prompt may expose. It never resumes a business plan.
export function recordExitRecovery(error: unknown, tag = error): boolean {
  if (!appUpdateBlocksOperations()) return false
  if (tag === 'modChanges.recoveryRequired') state.recoveryPending = 'transaction'
  else if (tag === 'assetBundle.recoveryPending' || tag === 'levelSet.recoveryRequired') state.recoveryPending = 'map'
  else return false
  state.error = error
  return true
}

export function clearExitRecovery(kind: 'map' | 'transaction'): void {
  if (state.recoveryPending !== kind) return
  state.recoveryPending = null
  state.error = ''
}

export function finishAppUpdateExit(previousStage: UpdateStage, error?: unknown, tag = error): void {
  if (state.stage !== 'applying' && state.stage !== 'openingWebsite') return
  if (error === undefined) {
    state.stage = 'handoff'
  } else if (tag === 'update.adminInstallCancelled' || recordExitRecovery(error, tag)) {
    state.stage = previousStage
  } else {
    fail(error, tag, state.stage === 'openingWebsite' && previousStage === 'checkFailed' ? 'checkFailed' : 'stageFailed')
  }
}
