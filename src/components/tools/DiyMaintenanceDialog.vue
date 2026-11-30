<script setup lang="ts">
import { FolderOpenOutline } from '@vicons/ionicons5'
import { NAlert, NButton, NCheckbox, NSpin } from 'naive-ui'
import { ref } from 'vue'
import { useDiyMaintenance, type DiyMaintenanceMode } from '../../composables/useDiyMaintenance'
import { usePageLeaveGuard } from '../../composables/usePageLeaveGuard'
import { t } from '../../i18n'
import { backendMessageOf, translateBackendMessage } from '../../locale/backend'
import { api } from '../../services/tauri'
import { useNotify } from '../../useNotify'
import AppModal from '../AppModal.vue'
import DiyRepairPlan from './DiyRepairPlan.vue'

const mode = defineModel<DiyMaintenanceMode | null>('mode', { required: true })
const { activeMode, preview, inspecting, refreshingReleases, working, progress, skipSaves, skipLevels, backupPath, done, error, canApply, inspect, apply } = useDiyMaintenance(mode)
const notify = useNotify()

usePageLeaveGuard({ busy: working, dirty: ref(false), confirm: async () => true })

function close(visible = false) {
  if (!visible && !working.value) mode.value = null
}

async function openBackup(path: string) {
  try {
    const result = await api.openBackupDirectory(path)
    if (!result.ok) notify.error(translateBackendMessage(result.message))
  } catch (reason) {
    notify.error(backendMessageOf(reason))
  }
}
</script>

<template>
  <AppModal :show="mode !== null" :title="t(activeMode === 'repair' ? 'tools.diyRepair' : 'tools.diySaveBackup')"
    :max-width="activeMode === 'repair' ? '90%' : 'min(620px, 95%)'" :max-height="activeMode === 'repair' ? '90%' : undefined"
    :closable="!working" :mask-closable="false" card-class="diy-maintenance-dialog"
    @update:show="close">
    <div v-if="inspecting || (working && activeMode === 'backup')" class="diy-maintenance-working" role="status" aria-live="polite"
      :data-testid="refreshingReleases ? 'diy-maintenance-refreshing' : undefined">
      <NSpin size="small" />
      <span>{{ t(refreshingReleases ? 'tools.diyRefreshingReleases' : inspecting ? 'tools.diyInspecting' : 'tools.diyBackingUpSaves') }}</span>
    </div>
    <template v-else-if="done || error">
      <NAlert v-if="done" type="success" :bordered="false" data-testid="diy-maintenance-success">
        {{ t(activeMode === 'repair' ? 'tools.diyRepairDone' : 'tools.diySaveBackupDone') }}
      </NAlert>
      <NAlert v-else-if="error" type="error" :bordered="false" class="diy-maintenance-copy" data-testid="diy-maintenance-error">
        {{ backendMessageOf(error.reason) }}
      </NAlert>
      <p v-if="error && backupPath" class="diy-maintenance-copy">{{ t('tools.diyRepairBackupKept') }}</p>
      <dl v-if="backupPath" class="diy-maintenance-paths" data-testid="diy-maintenance-backup-path">
        <div>
          <dt>{{ t('tools.diyBackupPath') }}</dt>
          <dd class="mono">{{ backupPath }}</dd>
        </div>
      </dl>
    </template>
    <template v-else-if="preview && !working">
      <NAlert v-if="preview.game_running" type="warning" :bordered="false" data-testid="diy-maintenance-game-running">
        {{ translateBackendMessage('game.running') }}
      </NAlert>
      <NAlert v-if="activeMode === 'repair'" type="warning" :bordered="false" data-testid="diy-maintenance-repair-warning">
        {{ t('tools.diyRepairWarning') }}
      </NAlert>
      <dl v-if="activeMode === 'backup' && preview.diy_level" class="diy-maintenance-paths">
        <div v-if="preview.diy_level">
          <dt>DIYLevel <span v-if="preview.diy_level.version" class="mono">{{ preview.diy_level.version }}</span></dt>
          <dd class="mono">{{ preview.diy_level.dll_path }}</dd>
        </div>
        <div v-if="preview.diy_level?.savefiles_path">
          <dt>{{ t('tools.diySavesPath') }}</dt>
          <dd class="mono">{{ preview.diy_level.savefiles_path }}</dd>
        </div>
      </dl>
      <template v-if="activeMode === 'repair'">
        <NCheckbox v-if="!preview.diy_level?.savefiles_path" v-model:checked="skipSaves"
          data-testid="diy-maintenance-skip-saves" :disabled="preview.game_running">{{ t('tools.diySkipSaves') }}</NCheckbox>
        <NCheckbox v-if="!preview.diy_level?.levels_path" v-model:checked="skipLevels"
          data-testid="diy-maintenance-skip-levels" :disabled="preview.game_running">{{ t('tools.diySkipLevels') }}</NCheckbox>
      </template>
      <NAlert v-else-if="!preview.diy_level?.savefiles_path" type="warning" :bordered="false" data-testid="diy-maintenance-missing-saves">
        {{ t('tools.diySavesMissing') }}
      </NAlert>
    </template>
    <DiyRepairPlan v-if="activeMode === 'repair' && preview" :preview="preview" :progress="progress"
      :skip-saves="skipSaves" :skip-levels="skipLevels" />

    <template v-if="!working" #footer>
      <div class="diy-maintenance-actions">
        <NButton @click="close()">{{ t(done || error ? 'nav.close' : 'recycle.cancel') }}</NButton>
        <NButton v-if="backupPath" type="primary" secondary data-testid="diy-maintenance-open-backup" @click="openBackup(backupPath)">
          <template #icon><FolderOpenOutline /></template>
          {{ t('settings.openFolder') }}
        </NButton>
        <NButton v-else-if="error || preview?.game_running || (activeMode === 'backup' && preview && !preview.diy_level?.savefiles_path)"
          secondary data-testid="diy-maintenance-recheck" @click="inspect">{{ t('tools.diyRecheck') }}</NButton>
        <NButton v-else-if="!done && preview" :type="activeMode === 'repair' ? 'error' : 'primary'" :disabled="!canApply"
          data-testid="diy-maintenance-confirm" @click="apply">
          {{ t(activeMode === 'repair' ? 'tools.diyConfirmRepair' : 'tools.diyCreateBackup') }}
        </NButton>
      </div>
    </template>
  </AppModal>
</template>

<style scoped>
.diy-maintenance-copy { margin: 0; overflow-wrap: anywhere; }
.diy-maintenance-paths {
  display: grid;
  gap: 10px;
  min-width: 0;
  margin: 0;
}
.diy-maintenance-paths dt { font-weight: 600; }
.diy-maintenance-paths dd {
  margin: 2px 0 0;
  color: var(--oc2-text-2);
  overflow-wrap: anywhere;
  user-select: text;
}
.diy-maintenance-working {
  display: flex;
  align-items: center;
  gap: 10px;
}
.diy-maintenance-actions {
  display: flex;
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: 8px;
}
</style>
