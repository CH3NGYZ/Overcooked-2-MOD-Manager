import { computed } from 'vue'
import {
  appUpdateState, beginAppUpdateCheck, finishAppUpdateCheck, finishBackgroundAppUpdate,
  setAppDistribution, setAppUpdateManifestSource, setBackgroundAppUpdateProgress, updatePreview,
} from '../appUpdateState.ts'
import { backendPayloadOf } from '../locale/backend'
import { useModChanges } from '../modChanges/store'
import { showTransactionRecovery } from '../modChanges/transactionRecovery'
import { isChangePlanLocked } from '../modChanges/workflow'
import { api } from '../services/tauri'
import type { UserRegion } from '../types'

export function useAppUpdatePromptOpen() {
  const changes = useModChanges()
  // Only a running transaction takes precedence. A completed plan or a hidden dialog
  // must never keep the update prompt waiting for a user who cannot reach it.
  return computed(() => !updatePreview && appUpdateState.distribution !== 'microsoft_store'
    && !isChangePlanLocked(changes.state.value?.phase) && !showTransactionRecovery.value
    && !['current', 'handoff'].includes(appUpdateState.stage))
}

let check: Promise<void> | undefined
let checkGeneration = 0
let openingStore: Promise<void> | undefined
let distribution: Promise<void> | undefined

async function stageUpdate(channel: string): Promise<void> {
  // Rust exhausts the eligible mirrors and verifies the package. Never spin or try to
  // launch another installer on a busy/reboot receipt. Ignore late channel events.
  let active = true
  try {
    const update = await api.stageAppUpdate(channel, progress => {
      if (active) setBackgroundAppUpdateProgress(progress)
    }, setAppUpdateManifestSource)
    finishBackgroundAppUpdate({ update })
  } catch (reason) {
    finishBackgroundAppUpdate({ error: reason, tag: backendPayloadOf(reason)?.tag })
  } finally {
    active = false
  }
}

export function openAppUpdatePage(version?: string): Promise<void> {
  const open = (targetVersion?: string) => api.openUpdateRepository(targetVersion).then(result => {
    if (!result.ok) throw new Error(result.message)
  })
  if (appUpdateState.distribution !== 'microsoft_store') return open(version)
  return openingStore ??= open().finally(() => { openingStore = undefined })
}

async function runCheck(force: boolean, generation: number, region?: UserRegion): Promise<void> {
  if (appUpdateState.stage === 'idle' && distribution) await distribution
  if (generation !== checkGeneration) return
  if (appUpdateState.distribution === 'microsoft_store') {
    if (force && !region) await openAppUpdatePage()
    return
  }
  const online = force || !['idle', 'current'].includes(appUpdateState.stage)
  if (!beginAppUpdateCheck(region !== undefined)) return
  let result
  try {
    result = await api.checkAppUpdate(online, source => {
      if (generation === checkGeneration) setAppUpdateManifestSource(source)
    }, region)
  } catch (reason) {
    if (generation === checkGeneration) finishAppUpdateCheck(undefined, reason, backendPayloadOf(reason)?.tag)
    return
  }
  if (generation !== checkGeneration) return
  const channel = finishAppUpdateCheck(result)
  if (channel) void stageUpdate(channel)
  else if (force && !region && result?.distribution === 'microsoft_store') await openAppUpdatePage()
}

export function checkForAppUpdate(force = true, region?: UserRegion): Promise<void> {
  if (check && !region) return check
  const generation = ++checkGeneration
  return check = runCheck(force, generation, region).finally(() => {
    if (generation === checkGeneration) check = undefined
  })
}

export function initializeAppUpdates(): void {
  if (updatePreview || distribution) return
  distribution = api.getAppDistribution().then(setAppDistribution).catch(() => undefined)
  void checkForAppUpdate(false)
}
