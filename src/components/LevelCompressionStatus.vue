<script setup lang="ts">
import { computed, shallowRef, watch } from 'vue'
import { CubeOutline } from '@vicons/ionicons5'
import { NButton, useDialogReactiveList } from 'naive-ui'
import { useAppUpdatePromptOpen } from '../composables/useAppUpdates'
import { useDashboard } from '../composables/useDashboardStore'
import { useLevelCompression } from '../composables/useLevelCompression'
import { appModalOpen } from '../dialogBusy'
import { t } from '../i18n'
import { useModChanges } from '../modChanges/store'
import { api } from '../services/tauri'
import { demoActive } from '../tutorial/demo'
import type { LevelCommonCleanupPreview } from '../types'
import { useNotify } from '../useNotify'
import { backendMessageOf } from '../locale/backend'
import LevelCommonCleanupDialog from './LevelCommonCleanupDialog.vue'
import TitleBarProgressTable from './TitleBarProgressTable.vue'
import TitleBarStatusPopover from './TitleBarStatusPopover.vue'

const { disabled } = defineProps<{ disabled: boolean }>()
const { game, modsGeneration, modsLoading } = useDashboard()
const { busy: changesBusy } = useModChanges()
const dialogs = useDialogReactiveList()
const updatePrompt = useAppUpdatePromptOpen()
const notify = useNotify()
const { compression } = useLevelCompression()
const popoverOpen = shallowRef(false)
const checking = shallowRef(false)
const pending = shallowRef<LevelCommonCleanupPreview | null>(null)
const review = shallowRef<LevelCommonCleanupPreview | null>(null)
const seen = new Set<string>()
const busy = computed(() => !!compression.value?.running)
const paused = computed(() => !!compression.value?.paused)
const scanKey = computed(() => !disabled && !demoActive.value && !game.value?.kitchen_running && !busy.value && !paused.value
  && !modsLoading.value && modsGeneration.value && game.value?.path
  ? JSON.stringify([game.value.path, modsGeneration.value]) : '')
const blocked = computed(() => appModalOpen.value || dialogs.value.length > 0 || updatePrompt.value || changesBusy.value)
let checkId = 0

async function inspect(manual: boolean) {
  const key = scanKey.value
  if (!key) return
  const id = ++checkId
  checking.value = true
  try {
    const overview = await api.inspectLevelCommonCleanup()
    if (id !== checkId || key !== scanKey.value) return
    if (overview.pairs.length && (manual || !seen.has(overview.revision))) pending.value = overview
    else if (manual && !overview.game_running) notify.success(t('levelPreview.commonClear'))
  } catch (reason) {
    if (manual && id === checkId && key === scanKey.value) notify.error(backendMessageOf(reason))
  } finally {
    if (id === checkId) checking.value = false
  }
}

watch(scanKey, (key, _old, onCleanup) => {
  checkId += 1
  checking.value = false
  pending.value = null
  if (!key) return
  const timer = setTimeout(() => { void inspect(false) }, 350)
  onCleanup(() => clearTimeout(timer))
}, { immediate: true })

watch([pending, blocked, scanKey, review], ([candidate, waiting, key, current]) => {
  if (!candidate || waiting || !key || current) return
  seen.add(candidate.revision)
  pending.value = null
  popoverOpen.value = false
  review.value = candidate
}, { flush: 'post' })

const percent = computed(() => {
  const status = compression.value
  return status?.total ? Math.min(100, Math.round(status.done / status.total * 100)) : 0
})
const rows = computed(() => {
  const status = compression.value
  const state = paused.value ? 'levelPreview.conversionPaused' : busy.value ? 'levelPreview.conversionActive' : 'levelPreview.conversionIdle'
  return [
    { label: t('levelPreview.conversionStatus'), value: t(state) },
    { label: t('levelPreview.conversionSets'), value: `${status?.sets_done ?? 0}/${status?.sets_total ?? 0}` },
    { label: t('levelPreview.conversionFiles'), value: `${status?.files_done ?? 0}/${status?.files_total ?? 0}` },
    { label: t('levelPreview.conversionTotal'), value: `${status?.done ?? 0}/${status?.total ?? 0}` },
  ]
})
</script>

<template>
  <TitleBarStatusPopover v-model:open="popoverOpen" :label="t('levelPreview.conversionTitle')" :tone="busy ? 'activity' : undefined"
    :rotating="busy" data-testid="level-compression-status">
    <template #icon><CubeOutline width="17" height="17" aria-hidden="true" /></template>
    <strong>{{ t('levelPreview.conversionTitle') }}</strong>
    <TitleBarProgressTable :label="t('levelPreview.conversionTitle')" :rows="rows" :progress="percent" />
    <small v-if="compression?.failed">{{ t('levelPreview.conversionFailed', { count: compression.failed }) }}</small>
    <NButton size="small" :loading="checking" :disabled="!scanKey || blocked || checking" data-testid="level-common-check"
      @click="inspect(true)">{{ t('levelPreview.commonCheck') }}</NButton>
  </TitleBarStatusPopover>
  <LevelCommonCleanupDialog v-if="review" :preview="review" :unavailable="!scanKey || changesBusy"
    @close="review = null" @retry="review = null; inspect(true)" />
</template>

<style scoped>
small { color: var(--oc2-text-3); }
</style>
