<script setup lang="ts">
import { computed, shallowRef, watch } from 'vue'
import { NButton } from 'naive-ui'
import { RefreshOutline } from '@vicons/ionicons5'
import { appUpdateBlocksOperations, appUpdateState } from '../appUpdateState'
import { checkForAppUpdate, openAppUpdatePage, useAppUpdatePromptOpen } from '../composables/useAppUpdates'
import { downloadAmount, downloadPercent, downloadRate } from '../downloadPresentation'
import { t } from '../i18n'
import { backendMessageOf } from '../locale/backend'
import { api } from '../services/tauri'
import { useNotify } from '../useNotify'
import TitleBarProgressTable from './TitleBarProgressTable.vue'
import TitleBarStatusPopover from './TitleBarStatusPopover.vue'

const notify = useNotify()
const open = shallowRef(false)
const prompt = useAppUpdatePromptOpen()
watch(prompt, visible => { if (visible) open.value = false })
const storeManaged = computed(() => appUpdateState.distribution === 'microsoft_store')
const stage = computed(() => appUpdateState.stage)
const downloading = computed(() => stage.value === 'downloading')
const checking = computed(() => stage.value === 'checking')
const tone = computed(() => stage.value === 'stageFailed' || stage.value === 'checkFailed' ? 'error'
  : checking.value || downloading.value ? 'activity' : appUpdateBlocksOperations() ? 'warning' : undefined)
const status = computed(() => {
  if (storeManaged.value) return t('update.microsoftStoreOnly')
  switch (stage.value) {
    case 'current': return t('update.alreadyLatest')
    case 'checkFailed': return t('dialogs.updateCheckFailed')
    case 'stageFailed': return t('update.failed')
    case 'downloading': return t(appUpdateState.progress?.finished || appUpdateState.progress?.phase === 'verifying'
      ? 'update.verifyingUpdate' : 'update.downloadingInstaller')
    case 'ready': return t('update.installPending')
    case 'systemReboot': return t('update.rebootRequired')
    case 'restartFailed': return t('update.restartFailed', { reason: '' })
    case 'applying': case 'systemApplying': return t('update.applyingUpdate')
    case 'openingWebsite': return t('update.openingWebsite')
    default: return t(appUpdateBlocksOperations() ? 'update.checking' : 'update.notChecked')
  }
})
const rows = computed(() => {
  const rows = [{ label: t('update.status'), value: status.value }]
  const progress = appUpdateState.progress
  if (downloading.value && progress) {
    rows.push({ label: t('update.progress'), value: downloadAmount(progress) })
    const rate = downloadRate(progress)
    if (rate) rows.push({ label: t('update.speed'), value: rate })
  }
  return rows
})
const percent = computed(() => downloading.value ? (appUpdateState.progress ? downloadPercent(appUpdateState.progress) : null) : undefined)

async function run(action: 'website' | 'release' | 'check') {
  if (appUpdateBlocksOperations()) return
  try {
    if (action === 'website') await api.openAppUpdateWebsite()
    else if (action === 'release') await openAppUpdatePage()
    else await checkForAppUpdate()
  } catch (reason) { notify.error(backendMessageOf(reason)) }
}
</script>

<template>
  <TitleBarStatusPopover v-model:open="open" :label="t('update.managerUpdate')" :title="status" :heading="t('update.managerUpdate')"
    :tone="tone" :rotating="checking || downloading" data-testid="app-update-status" :data-update-stage="stage">
    <template #icon><RefreshOutline width="17" height="17" aria-hidden="true" /></template>
    <template v-if="!appUpdateBlocksOperations()" #heading-action>
      <NButton size="small" secondary data-testid="app-update-open-website" @click="run('website')">{{ t('update.openWebsite') }}</NButton>
      <NButton size="small" secondary data-testid="app-update-check" @click="run('check')">
        {{ storeManaged ? t('overview.check') : t('common.action.refetch') }}
      </NButton>
    </template>
    <TitleBarProgressTable :label="t('update.managerUpdate')" :rows="rows" :progress="percent" />
    <NButton v-if="!storeManaged && !appUpdateBlocksOperations()" size="small" quaternary data-testid="app-update-release" @click="run('release')">
      {{ t('dialogs.openReleasePage') }}
    </NButton>
  </TitleBarStatusPopover>
</template>
