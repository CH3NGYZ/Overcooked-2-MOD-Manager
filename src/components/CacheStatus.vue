<script setup lang="ts">
import { computed, onMounted, onUnmounted, shallowRef, watch } from 'vue'
import { NButton } from 'naive-ui'
import { ServerOutline } from '@vicons/ionicons5'
import { downloadTaskState } from '../downloadTask'
import { t } from '../i18n'
import { backendMessageOf } from '../locale/backend'
import { useModChanges } from '../modChanges/store'
import { formatFileSize } from '../repositoryAssets'
import { isTauri } from '../runtime'
import { api, type CacheUsage } from '../services/tauri'
import { demoActive } from '../tutorial/demo'
import TitleBarStatusPopover from './TitleBarStatusPopover.vue'

const open = shallowRef(false)
const usage = shallowRef<CacheUsage>()
const reading = shallowRef(false)
const clearing = shallowRef(false)
const readError = shallowRef<unknown>()
const clearError = shallowRef<unknown>()
const cleared = shallowRef(false)
const { busy: changingMods } = useModChanges()
const available = isTauri()
const busy = computed(() => !!downloadTaskState.running || changingMods.value)
const overLimit = computed(() => (usage.value?.bytes ?? 0) > 1024 ** 3)
const size = computed(() => usage.value?.bytes === 0 ? '0 B' : formatFileSize(usage.value?.bytes))
const canClear = computed(() => !!usage.value?.clearable && !reading.value && !clearing.value && !busy.value)
let refreshTimer: number | undefined

async function refresh() {
  if (!available || demoActive.value || reading.value || clearing.value) return
  reading.value = true
  try {
    usage.value = await api.cacheUsage()
    readError.value = undefined
  } catch (error) {
    usage.value = undefined
    readError.value = error
  } finally {
    reading.value = false
  }
}

async function clear() {
  if (!canClear.value || demoActive.value) return
  clearing.value = true
  clearError.value = undefined
  cleared.value = false
  try {
    usage.value = await api.clearCache()
    cleared.value = true
  } catch (error) {
    clearError.value = error
  } finally {
    clearing.value = false
  }
  // A failed clear may still have removed some of the contents.
  if (clearError.value) void refresh()
}

watch(open, show => {
  if (!show) return
  clearError.value = undefined
  cleared.value = false
  void refresh()
})
watch(busy, running => { if (!running) void refresh() })
watch(demoActive, active => { if (!active) void refresh() })
onMounted(() => {
  if (!available) return
  void refresh()
  refreshTimer = window.setInterval(() => { if (!document.hidden) void refresh() }, 60_000)
})
onUnmounted(() => window.clearInterval(refreshTimer))
</script>

<template>
  <TitleBarStatusPopover v-if="available && !demoActive" v-model:open="open"
    :label="t('cache.title')" :title="t(overLimit ? 'cache.overLimit' : 'cache.title')"
    :tone="overLimit ? 'warning' : undefined" data-testid="cache-status">
    <template #icon><ServerOutline width="17" height="17" aria-hidden="true" /></template>
    <div class="cache-panel" :aria-busy="reading || clearing">
      <div class="cache-line">
        <strong>{{ t('cache.title') }}</strong>
        <span class="cache-size" data-testid="cache-size" aria-live="polite">{{ size }}</span>
      </div>
      <p v-if="clearError || readError" class="cache-error" role="alert">{{ backendMessageOf(clearError || readError) }}</p>
      <p v-else-if="busy && usage?.clearable" class="cache-note">{{ t('cache.busy') }}</p>
      <p v-else-if="overLimit" class="cache-note">{{ t('cache.overLimit') }}</p>
      <p class="cache-note">{{ t('cache.keepsRecovery') }}</p>
      <div class="cache-line">
        <span class="cache-note" aria-live="polite">{{ cleared ? t('cache.cleared') : '' }}</span>
        <n-button size="small" secondary :disabled="!canClear" @click="clear">{{ t('cache.clear') }}</n-button>
      </div>
    </div>
  </TitleBarStatusPopover>
</template>

<style scoped>
.cache-panel { display: flex; flex-direction: column; gap: 10px; }
.cache-line { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
.cache-size { color: var(--oc2-text-3); font-size: 12px; font-variant-numeric: tabular-nums; white-space: nowrap; }
.cache-note, .cache-error { margin: 0; font-size: 12px; line-height: 1.5; overflow-wrap: anywhere; }
.cache-note { color: var(--oc2-text-3); }
.cache-error { color: var(--oc2-danger, #ef4444); }
</style>
