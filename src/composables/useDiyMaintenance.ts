import { computed, ref, shallowRef, watch, type Ref } from 'vue'
import { appUpdateBlocksOperations } from '../appUpdateState.ts'
import type { DiyMaintenancePreview, DiyRepairProgress } from '../diyMaintenanceTypes'
import { api } from '../services/tauri'

export type DiyMaintenanceMode = 'repair' | 'backup'

export function useDiyMaintenance(mode: Readonly<Ref<DiyMaintenanceMode | null>>) {
  const activeMode = ref<DiyMaintenanceMode>('repair')
  const preview = shallowRef<DiyMaintenancePreview | null>(null)
  const inspecting = ref(false)
  const working = ref(false)
  const progress = shallowRef<DiyRepairProgress | null>(null)
  const skipSaves = ref(false)
  const skipLevels = ref(false)
  const backupPath = ref<string | null>(null)
  const done = ref(false)
  const error = shallowRef<{ reason: unknown } | null>(null)
  let inspection = 0

  const canApply = computed(() => {
    if (!mode.value || !preview.value || preview.value.game_running || inspecting.value || working.value
      || error.value || done.value || appUpdateBlocksOperations()) return false
    const { diy_level: target } = preview.value
    return mode.value === 'backup'
      ? !!target?.savefiles_path
      : !!preview.value.repair_packages?.length
        && (!!target?.savefiles_path || skipSaves.value) && (!!target?.levels_path || skipLevels.value)
  })

  async function inspect() {
    if (working.value) return
    const current = ++inspection
    if (!mode.value) return
    activeMode.value = mode.value
    preview.value = null
    progress.value = null
    error.value = null
    backupPath.value = null
    done.value = false
    skipSaves.value = false
    skipLevels.value = false
    inspecting.value = true

    try {
      const result = await api.inspectDiyMaintenance(activeMode.value === 'repair')
      if (inspection === current) preview.value = result
    } catch (reason) {
      if (inspection === current) error.value = { reason }
    } finally {
      if (inspection === current) inspecting.value = false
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
        }, value => { if (receiving) progress.value = value })
        receiving = false
        progress.value = result.progress
        backupPath.value = result.backup_path
        done.value = result.ok
        if (!result.ok) error.value = { reason: result.message }
      }
    } catch (reason) {
      error.value = { reason }
    } finally {
      receiving = false
      working.value = false
    }
  }

  return { activeMode, preview, inspecting, working, progress, skipSaves, skipLevels, backupPath, done, error, canApply, inspect, apply }
}
