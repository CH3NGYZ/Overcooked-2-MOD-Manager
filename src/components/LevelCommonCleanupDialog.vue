<script setup lang="ts">
import { computed, shallowRef } from 'vue'
import { useRouter } from 'vue-router'
import { NAlert, NButton } from 'naive-ui'
import { t } from '../i18n'
import { backendMessageOf } from '../locale/backend'
import { api } from '../services/tauri'
import type { LevelCommonCleanupPreview, LevelCommonCleanupResult } from '../types'
import AppModal from './AppModal.vue'

const { preview, unavailable } = defineProps<{ preview: LevelCommonCleanupPreview; unavailable: boolean }>()
const emit = defineEmits<{ close: []; retry: [] }>()
const router = useRouter()
const show = shallowRef(true)
const working = shallowRef(false)
const retry = shallowRef(false)
const error = shallowRef('')
const result = shallowRef<LevelCommonCleanupResult | null>(null)
const canConfirm = computed(() => !preview.game_running && !unavailable && !working.value && !error.value && !result.value)

function close(open = false) {
  if (!open && !working.value) show.value = false
}

function afterLeave() {
  if (retry.value) emit('retry')
  else emit('close')
}

function repair() {
  void router.push('/tools')
  close()
}

async function confirm() {
  if (!canConfirm.value) return
  working.value = true
  try {
    result.value = await api.applyLevelCommonCleanup(preview.revision)
  } catch (reason) {
    error.value = backendMessageOf(reason)
  } finally {
    working.value = false
  }
}
</script>

<template>
  <AppModal :show="show" :title="t('levelPreview.commonTitle')" max-width="min(680px, 92vw)" :closable="!working"
    :mask-closable="false" card-class="level-common-dialog" @update:show="close" @after-leave="afterLeave">
    <NAlert v-if="error" type="error" class="common-message" data-testid="level-common-error">{{ error }}</NAlert>
    <NAlert v-else-if="result" type="success" data-testid="level-common-success">{{ t('levelPreview.commonRemoved', { count: result.removed }) }}</NAlert>
    <NAlert v-else-if="preview.game_running" type="warning">{{ t('game.running') }}</NAlert>
    <div v-if="result" class="common-backup">
      <strong>{{ t('tools.diyBackupPath') }}</strong>
      <code>{{ result.backup_path }}</code>
    </div>
    <ul v-else class="common-pairs">
      <li v-for="pair in preview.pairs" :key="pair.misplaced">
        <strong>{{ t(pair.duplicate ? 'levelPreview.commonDuplicate' : 'levelPreview.commonUnpaired') }}</strong>
        <code>{{ pair.misplaced }}</code>
        <small>{{ t('levelPreview.commonExpected') }}</small>
        <code>{{ pair.canonical }}</code>
      </li>
    </ul>
    <template #footer>
      <div class="common-actions">
        <NButton :disabled="working" @click="close()">{{ t(!result && !error ? 'recycle.cancel' : 'nav.close') }}</NButton>
        <NButton v-if="error || result" :disabled="working" secondary @click="repair">{{ t('levelPreview.commonRepair') }}</NButton>
        <NButton v-if="error" :disabled="unavailable" @click="retry = true; close()">{{ t('levelPreview.retry') }}</NButton>
        <NButton v-else-if="!result" type="warning" :loading="working" :disabled="!canConfirm"
          data-testid="level-common-confirm" @click="confirm">{{ t('levelPreview.commonConfirm') }}</NButton>
      </div>
    </template>
  </AppModal>
</template>

<style scoped>
.common-pairs { list-style: none; margin: 0; padding: 0; }
.common-pairs li { display: grid; gap: 4px; padding: 10px 0; border-top: 1px solid var(--oc2-row-line); }
.common-pairs li:last-child { border-bottom: 1px solid var(--oc2-row-line); }
.common-backup { display: grid; gap: 4px; }
.common-pairs code, .common-backup code, .common-message { overflow-wrap: anywhere; }
.common-pairs small { color: var(--oc2-text-3); }
.common-actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 8px; min-width: 0; }
.common-actions :deep(.n-button) { max-width: 100%; white-space: normal; height: auto; min-height: 34px; }
</style>
