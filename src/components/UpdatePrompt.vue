<script setup lang="ts">
import { computed } from 'vue'
import { NButton, NProgress } from 'naive-ui'
import { appUpdateExitInProgress, appUpdateState, canCheckAppUpdate, canExitForAppUpdate, clearExitRecovery, type UpdateExitAction } from '../appUpdateState'
import { checkForAppUpdate, useAppUpdatePromptOpen } from '../composables/useAppUpdates'
import { downloadAmount, downloadPercent, downloadRate } from '../downloadPresentation'
import { t } from '../i18n'
import { backendMessageOf, backendPayloadOf } from '../locale/backend'
import ChangeRecoveryPanel from '../modChanges/ChangeRecoveryPanel.vue'
import { openTransactionRecovery } from '../modChanges/transactionRecovery'
import { useNotify } from '../useNotify'
import AppModal from './AppModal.vue'
import AppUpdateNotes from './AppUpdateNotes.vue'

const emit = defineEmits<{ 'update-exit': [action: UpdateExitAction] }>()
defineProps<{ confirmingClose: boolean }>()
const notify = useNotify()
const appUpdatePromptOpen = useAppUpdatePromptOpen()
const stage = computed(() => appUpdateState.stage)
const update = computed(() => appUpdateState.update)
const attempt = computed(() => appUpdateState.manifestAttempt)
const progress = computed(() => appUpdateState.progress)
const percent = computed(() => progress.value ? downloadPercent(progress.value) : null)
const transferring = computed(() => ['idle', 'checking', 'downloading'].includes(stage.value))
const ready = computed(() => canExitForAppUpdate('apply'))
const canOpenWebsite = computed(() => canExitForAppUpdate('website'))
const heading = computed(() => {
  switch (stage.value) {
    case 'idle': case 'checking': return t('update.checking')
    case 'downloading': return t(progress.value?.finished || progress.value?.phase === 'verifying'
      ? 'update.verifyingUpdate' : 'update.downloadingInstaller')
    case 'ready': return t('dialogs.versionAvailable', { version: 'v' + update.value?.version })
    case 'checkFailed': return t('dialogs.updateCheckFailed')
    case 'stageFailed': return t('update.failed')
    case 'applying': return t('update.applyingUpdate')
    case 'openingWebsite': return t('update.openingWebsite')
    default: return t('update.managerUpdate')
  }
})
const status = computed(() => {
  switch (stage.value) {
    case 'systemApplying': return t('update.waitForInstaller')
    case 'systemReboot': return t('update.rebootRequired')
    case 'restartFailed': return backendPayloadOf(appUpdateState.error)?.tag === 'update.restartFailed'
      ? backendMessageOf(appUpdateState.error).trim() : t('update.restartFailed', { reason: '' }).trim()
    default: return ''
  }
})
const detail = computed(() => {
  if (!appUpdateState.error) return ''
  const text = backendMessageOf(appUpdateState.error).trim()
  return text === heading.value || text === status.value ? '' : text
})
async function retry() {
  try { await checkForAppUpdate() }
  catch (reason) { notify.error(backendMessageOf(reason)) }
}
</script>

<template>
  <AppModal :show="appUpdatePromptOpen && !confirmingClose" :closable="false" :mask-closable="false" exclude-from-dialog-queue
    :z-index="4500" max-width="min(520px, 92%)" max-height="85%"
    :aria-label="t('update.managerUpdate')" data-testid="app-update-notes" :data-update-stage="stage">
    <div class="update-body">
      <h2 role="status">{{ heading }}</h2>
      <template v-if="transferring">
        <div role="progressbar" :aria-label="heading" :aria-valuenow="percent ?? undefined">
          <NProgress type="line" :percentage="percent ?? 100" :processing="percent === null" :show-indicator="false" :height="4" aria-hidden="true" />
        </div>
        <div v-if="progress" class="update-progress muted"><span>{{ downloadAmount(progress) }}</span><span>{{ downloadRate(progress) }}</span></div>
      </template>
      <div v-if="attempt" class="update-route muted" data-testid="app-update-manifest-attempt" aria-live="polite">
        <div>{{ t('update.manifestRoute', { index: attempt.index, total: attempt.total }) }} · {{ attempt.source }}</div>
        <div class="update-route-url" dir="ltr">{{ attempt.url }}</div>
      </div>
      <template v-if="ready && update && !appUpdateState.recoveryPending">
        <span class="version-line muted">v{{ update.current_version }} → v{{ update.version }}</span>
        <p v-if="update.install_mode === 'administrator'" data-testid="app-update-permission-info">{{ t('update.adminInstallHelp') }}</p>
        <p v-else>{{ t('update.installHelp') }}</p>
        <AppUpdateNotes :update="update" />
      </template>
      <p v-if="canOpenWebsite && !ready">{{ t('update.downloadAndExitHelp') }}</p>
      <p v-if="status" class="update-status">{{ status }}</p>
      <p v-if="detail" class="update-error" role="alert">{{ detail }}</p>
      <ChangeRecoveryPanel v-if="appUpdateState.recoveryPending === 'map'" during-update @resolved="clearExitRecovery('map')" />
      <NButton v-if="appUpdateState.recoveryPending === 'transaction'" secondary @click="openTransactionRecovery">{{ t('modChanges.transactionRecovery.title') }}</NButton>
    </div>
    <template #footer>
      <div class="update-footer">
        <NButton :disabled="appUpdateExitInProgress()" data-testid="app-update-quit" @click="emit('update-exit', 'quit')">{{ t('update.quit') }}</NButton>
        <NButton v-if="canOpenWebsite" secondary data-testid="app-update-website" @click="emit('update-exit', 'website')">{{ t('update.goToWebsite') }}</NButton>
        <NButton v-if="!transferring && canCheckAppUpdate()" type="primary" data-testid="app-update-check-again" @click="retry">{{ t('update.retryOnline') }}</NButton>
        <NButton v-if="ready" type="primary" data-testid="app-update-install-now" @click="emit('update-exit', 'apply')">{{ t('update.applyNow') }}</NButton>
      </div>
    </template>
  </AppModal>
</template>

<style scoped>
.update-body { display: flex; flex-direction: column; gap: 10px; overflow-wrap: anywhere; }
.update-body h2 { margin: 0; font-size: 21px; line-height: 1.3; }
.update-body p { margin: 0; }
.version-line, .update-progress, .update-route { font-size: 13px; font-variant-numeric: tabular-nums; }
.update-route-url { font-size: 12px; margin-top: 3px; user-select: text; }
.update-progress { display: flex; justify-content: space-between; flex-wrap: wrap; gap: 4px 12px; }
.update-error, .update-status { white-space: pre-wrap; -webkit-user-select: text; user-select: text; }
.update-error { color: var(--oc2-status-error); }
.update-footer { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 8px; }
.update-footer :deep(.n-button) { min-width: 0; max-width: 100%; height: auto; min-height: var(--n-height); white-space: normal; }
.update-footer :deep(.n-button__content) { min-width: 0; overflow-wrap: anywhere; }
</style>
