<script setup lang="ts">
import { BuildOutline, SaveOutline } from '@vicons/ionicons5'
import { ref } from 'vue'
import { t } from '../../i18n'
import type { DiyMaintenanceMode } from '../../composables/useDiyMaintenance'
import SettingsGroup from '../settings/SettingsGroup.vue'
import SettingsRow from '../settings/SettingsRow.vue'
import DiyMaintenanceDialog from './DiyMaintenanceDialog.vue'

const mode = ref<DiyMaintenanceMode | null>(null)
</script>

<template>
  <SettingsGroup :title="t('tools.diyMaintenance')" data-testid="diy-maintenance-group">
    <SettingsRow :icon="BuildOutline" :title="t('tools.diyRepair')" role="button" tabindex="0" aria-haspopup="dialog"
      data-testid="diy-repair-entry" clickable @click="mode = 'repair'" @keydown.enter.prevent="mode = 'repair'"
      @keydown.space.prevent="mode = 'repair'" />
    <SettingsRow :icon="SaveOutline" :title="t('tools.diySaveBackup')" role="button" tabindex="0" aria-haspopup="dialog"
      data-testid="diy-save-backup-entry" clickable @click="mode = 'backup'" @keydown.enter.prevent="mode = 'backup'"
      @keydown.space.prevent="mode = 'backup'" />
  </SettingsGroup>

  <DiyMaintenanceDialog v-model:mode="mode" />
</template>
