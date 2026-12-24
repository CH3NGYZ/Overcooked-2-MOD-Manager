<script setup lang="ts">
import { computed, onMounted, onUnmounted, shallowRef } from 'vue'
import { NButton } from 'naive-ui'
import { SpeedometerOutline } from '@vicons/ionicons5'
import { formatTransferRate } from '../downloadPresentation'
import { t } from '../i18n'
import { safeTauri } from '../runtime'
import { api, watchPreferredIpStatus, type PreferredIpStatus } from '../services/tauri'
import TitleBarProgressTable from './TitleBarProgressTable.vue'
import TitleBarStatusPopover from './TitleBarStatusPopover.vue'

const status = shallowRef<PreferredIpStatus>()
const label = computed(() => t('proxy.benchmark.title'))
const restarting = shallowRef(false)
const canRestart = computed(() => status.value?.configured === true && status.value.canRestart === true)
let active = true
let unlisten: (() => void) | undefined

async function restart() {
  if (!canRestart.value || restarting.value) return
  restarting.value = true
  try {
    await safeTauri(api.restartPreferredIpBenchmark)
  } finally {
    restarting.value = false
  }
}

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
    .sort((a, b) => b - a).slice(0, 10).map(formatTransferRate)
  return {
    running,
    top,
    progress: total ? Math.min(100, Math.round(completed / total * 100)) : 0,
    rows: [
      { label: t('proxy.benchmark.state'), value: t(state) },
      { label: t('proxy.benchmark.progress'), value: `${completed}/${total}` },
    ],
  }
})
</script>

<template>
  <TitleBarStatusPopover v-if="detail" :label="label" :title="label" :heading="label"
    :tone="detail.running ? 'activity' : undefined" data-testid="preferred-ip-status">
    <template #icon><SpeedometerOutline width="17" height="17" aria-hidden="true" /></template>
    <TitleBarProgressTable :label="label" :rows="detail.rows" :progress="detail.progress" />
    <div class="speed-ranking">
      <div id="preferred-ip-speeds-label" class="speed-label">{{ t('proxy.benchmark.topSpeeds') }}</div>
      <ol v-if="detail.top.length" class="speed-list" aria-labelledby="preferred-ip-speeds-label">
        <li v-for="(speed, index) in detail.top" :key="index">{{ speed }}</li>
      </ol>
      <span v-else class="speed-empty">—</span>
    </div>
    <NButton size="small" secondary :disabled="!canRestart" :loading="restarting"
      :aria-disabled="restarting || undefined" data-testid="preferred-ip-restart" @click="restart">
      {{ t('proxy.benchmark.restart') }}
    </NButton>
  </TitleBarStatusPopover>
</template>

<style scoped>
.speed-ranking { border: 1px solid var(--oc2-row-line); font-size: 12px; }
.speed-label { padding: 5px 10px; background: var(--oc2-sunken); }
.speed-list { margin: 0; padding: 0 10px; list-style-position: inside; font-variant-numeric: tabular-nums; }
.speed-list li { padding-block: 3px; }
.speed-list li + li { border-top: 1px solid var(--oc2-row-line); }
.speed-list li::marker { color: var(--oc2-text-3); }
.speed-empty { display: block; padding: 4px 10px; }
</style>
