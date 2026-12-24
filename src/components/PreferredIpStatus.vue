<script setup lang="ts">
import { computed, onMounted, onUnmounted, shallowRef } from 'vue'
import { SpeedometerOutline } from '@vicons/ionicons5'
import { formatTransferRate } from '../downloadPresentation'
import { t } from '../i18n'
import { safeTauri } from '../runtime'
import { api, watchPreferredIpStatus, type PreferredIpStatus } from '../services/tauri'
import TitleBarProgressTable from './TitleBarProgressTable.vue'
import TitleBarStatusPopover from './TitleBarStatusPopover.vue'

const status = shallowRef<PreferredIpStatus>()
const label = computed(() => t('proxy.benchmark.title'))
let active = true
let unlisten: (() => void) | undefined

function accept(next: PreferredIpStatus) {
  if (active && (!status.value || next.generation > status.value.generation)) status.value = next
}

onMounted(() => {
  void safeTauri(async () => {
    const stop = await watchPreferredIpStatus(accept)
    if (!active) {
      stop()
      return
    }
    unlisten = stop
    accept(await api.preferredIpStatus())
  })
})

onUnmounted(() => {
  active = false
  unlisten?.()
})

const detail = computed(() => {
  if (!status.value?.configured) return
  const { running, completed, total, speeds } = status.value
  const state = running ? 'proxy.benchmark.running'
    : total > 0 && completed >= total ? 'proxy.benchmark.complete' : 'proxy.benchmark.idle'
  const top = speeds.filter(speed => Number.isFinite(speed) && speed >= 0)
    .sort((a, b) => b - a).slice(0, 3).map(formatTransferRate)
  return {
    running,
    progress: total ? Math.min(100, Math.round(completed / total * 100)) : 0,
    rows: [
      { label: t('proxy.benchmark.state'), value: t(state) },
      { label: t('proxy.benchmark.progress'), value: `${completed}/${total}` },
      { label: t('proxy.benchmark.topSpeeds'), value: top.join(', ') || '—' },
    ],
  }
})
</script>

<template>
  <TitleBarStatusPopover v-if="detail" :label="label" :title="label" :heading="label"
    :tone="detail.running ? 'activity' : undefined" data-testid="preferred-ip-status">
    <template #icon><SpeedometerOutline width="17" height="17" aria-hidden="true" /></template>
    <TitleBarProgressTable :label="label" :rows="detail.rows" :progress="detail.progress" />
  </TitleBarStatusPopover>
</template>
