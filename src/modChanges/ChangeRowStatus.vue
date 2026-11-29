<script setup lang="ts">
import { ArrowUndoOutline, CheckmarkOutline, CloseOutline, EllipsisHorizontal } from '@vicons/ionicons5'
import { NSpin } from 'naive-ui'
import { computed } from 'vue'
import { t } from '../i18n'
import type { ChangeRowStage } from './types'

const { stage, label, showLabel } = defineProps<{ stage: ChangeRowStage; label?: string; showLabel?: boolean }>()
const stages: Record<ChangeRowStage, readonly [string, string]> = {
  queued: ['modChanges.item.queued', 'dots'], prepared: ['modChanges.item.prepared', 'check'],
  applying: ['modChanges.apply.applying', 'spinner'], processed: ['modChanges.apply.processed', 'check'],
  applied: ['modChanges.apply.applied', 'check'], failed: ['modChanges.apply.failed', 'error'],
  rolled_back: ['modChanges.apply.rolledBack', 'undo'], not_applied: ['modChanges.apply.notApplied', 'dots'],
  downloading: ['modChanges.item.downloading', 'spinner'], verifying: ['modChanges.item.verifying', 'spinner'],
  preparationFailed: ['modChanges.item.failed', 'error'], blocked: ['modChanges.apply.failed', 'error'],
}
const statusText = computed(() => label ?? t(stages[stage][0]))
const icon = computed(() => stages[stage][1])
</script>

<template>
  <span class="row-status-icon" :role="showLabel ? undefined : 'img'" :aria-label="showLabel ? undefined : statusText"
    :title="statusText" :data-change-stage="stage" :data-change-icon="icon">
    <NSpin v-if="icon === 'spinner'" :size="16" aria-hidden="true" />
    <CloseOutline v-else-if="icon === 'error'" width="16" height="16" aria-hidden="true" />
    <CheckmarkOutline v-else-if="icon === 'check'" width="16" height="16" aria-hidden="true" />
    <ArrowUndoOutline v-else-if="icon === 'undo'" width="16" height="16" aria-hidden="true" />
    <EllipsisHorizontal v-else width="16" height="16" aria-hidden="true" />
    <span v-if="showLabel" class="row-status-label">{{ statusText }}</span>
  </span>
</template>

<style scoped>
.row-status-icon { display: inline-flex; align-items: center; gap: 5px; vertical-align: middle; min-height: 16px; color: var(--oc2-accent); }
.row-status-icon > :is(svg, .n-spin) { flex: 0 0 16px; }
.row-status-icon[data-change-icon='error'] { color: var(--oc2-danger, #e5484d); }
.row-status-icon:is([data-change-icon='dots'], [data-change-icon='undo']) { color: var(--oc2-text-2); }
.row-status-label { overflow-wrap: anywhere; }
@media (prefers-reduced-motion: reduce) {
  .row-status-icon :deep(.n-base-loading__container), .row-status-icon :deep(svg *) { animation: none !important; }
}
</style>
