import { computed, onScopeDispose, ref, shallowRef, watch, type Ref } from 'vue'
import { appUpdateBlocksOperations } from '../appUpdateState.ts'
import type { DiyMaintenancePreview, DiyRepairProgress } from '../diyMaintenanceTypes'
import { activeDownloadProgress, beginDownloadTask, cancelDownloadTask, downloadTaskState, endDownloadTask, updateDownloadProgress } from '../downloadTask.ts'
import { backendPayloadOf } from '../locale/backend.ts'
import { markModChangesApplied } from '../modChanges/store'
import { api } from '../services/tauri'
import { useModRepositoryRefresh } from './useModRepositoryRefresh'

export type DiyMaintenanceMode = 'repair' | 'backup'

function missingRelease(reason: unknown) {
  return backendPayloadOf(reason)?.tag === 'tools.diyReleaseCacheMissing'
}

function repairTransfer(value: DiyRepairProgress | null) {
  if (value?.steps.download !== 'applying') return null
  const transfer = value.packages.find(item => item.stage === 'downloading')?.download
  return transfer && !transfer.finished ? transfer : null
}

export function useDiyMaintenance(mode: Readonly<Ref<DiyMaintenanceMode | null>>) {
  const repositoryRefresh = useModRepositoryRefresh()
  const activeMode = ref<DiyMaintenanceMode>('repair')
  const preview = shallowRef<DiyMaintenancePreview | null>(null)
  const inspecting = ref(false)
  const refreshingReleases = ref(false)
  const working = ref(false)
  const progress = shallowRef<DiyRepairProgress | null>(null)
  const skipSaves = ref(false)
  const skipLevels = ref(false)
  const backupPath = ref<string | null>(null)
  const done = ref(false)
  const error = shallowRef<{ reason: unknown } | null>(null)
  let inspection = 0
  onScopeDispose(() => { inspection += 1 })

  const canApply = computed(() => {
    if (!mode.value || !preview.value || preview.value.game_running || inspecting.value || working.value
      || error.value || done.value || appUpdateBlocksOperations()) return false
    const { diy_level: target } = preview.value
    return mode.value === 'backup'
      ? !!target?.savefiles_path
      : !!preview.value.repair_packages?.length
        && (!!target?.savefiles_path || skipSaves.value) && (!!target?.levels_path || skipLevels.value)
  })

  async function refreshAndInspect(isCurrent: () => boolean, hadRefreshAtStart: boolean) {
    refreshingReleases.value = true
    while (hadRefreshAtStart || repositoryRefresh.anyRefreshing.value) {
      hadRefreshAtStart = false
      await repositoryRefresh.whenIdle({ includePaused: true })
      if (!isCurrent()) return
      try {
        return await api.inspectDiyMaintenance(true)
      } catch (reason) {
        if (!missingRelease(reason)) throw reason
      }
    }
    if (!isCurrent()) return
    await repositoryRefresh.refreshEverything({ force: true }).catch(() => undefined)
    if (isCurrent()) return api.inspectDiyMaintenance(true)
  }

  async function inspect() {
    if (working.value) return
    const current = ++inspection
    const action = mode.value
    const isCurrent = () => inspection === current && mode.value === action
    refreshingReleases.value = false
    inspecting.value = !!action
    if (!action) return
    activeMode.value = action
    preview.value = null
    progress.value = null
    error.value = null
    backupPath.value = null
    done.value = false
    skipSaves.value = false
    skipLevels.value = false
    const hadRefreshAtStart = action === 'repair' && repositoryRefresh.anyRefreshing.value
    try {
      const result = await api.inspectDiyMaintenance(action === 'repair').catch(reason => {
        if (isCurrent() && action === 'repair' && missingRelease(reason)) return refreshAndInspect(isCurrent, hadRefreshAtStart)
        throw reason
      })
      if (isCurrent() && result) preview.value = result
    } catch (reason) {
      if (isCurrent()) error.value = { reason }
    } finally {
      if (isCurrent()) {
        inspecting.value = false
        refreshingReleases.value = false
      }
    }
  }

  watch(mode, inspect, { immediate: true, flush: 'sync' })

  async function apply() {
    const target = preview.value
    const action = mode.value
    if (!canApply.value || !target || !action) return

    working.value = true
    progress.value = null
    let receiving = true
    let downloadToken: number | null = null
    try {
      if (action === 'backup') {
        const result = await api.backupDiySavefiles(target.revision)
        backupPath.value = result.backup_path
        done.value = true
      } else {
        const result = await api.repairDiyLevels({
          revision: target.revision,
          skip_missing_savefiles: !target.diy_level?.savefiles_path && skipSaves.value,
          skip_missing_levels: !target.diy_level?.levels_path && skipLevels.value,
        }, value => {
          if (!receiving) return
          progress.value = value
          const transfer = repairTransfer(value)
          if (transfer && downloadToken === null) {
            const token = beginDownloadTask({ label: 'tools.diyRepair', retry: inspect, cancel: async () => {
              if (!receiving || downloadTaskState.running?.id !== token || !activeDownloadProgress.value) return
              await api.cancelDownload()
              cancelDownloadTask(token)
            } })
            downloadToken = token
          }
          if (downloadToken !== null) updateDownloadProgress(transfer, downloadToken)
        })
        receiving = false
        progress.value = result.progress
        backupPath.value = result.backup_path
        done.value = result.ok
        if (result.ok) markModChangesApplied()
        else error.value = { reason: result.message }
      }
    } catch (reason) {
      error.value = { reason }
    } finally {
      receiving = false
      if (downloadToken !== null) endDownloadTask(downloadToken)
      working.value = false
    }
  }

  return { activeMode, preview, inspecting, refreshingReleases, working, progress, skipSaves, skipLevels, backupPath, done, error, canApply, inspect, apply }
}
