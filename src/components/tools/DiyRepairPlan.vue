<script setup lang="ts">
import { computed } from 'vue'
import type { DiyMaintenancePreview, DiyRepairActivity, DiyRepairAmount, DiyRepairProgress, DiyRepairStep } from '../../diyMaintenanceTypes'
import { downloadAmount } from '../../downloadPresentation'
import { t } from '../../i18n'
import ChangeRowStatus from '../../modChanges/ChangeRowStatus.vue'
import type { ChangePreparationItem, ChangeRowStage } from '../../modChanges/types'

const { preview, progress, skipSaves, skipLevels } = defineProps<{
  preview: DiyMaintenancePreview; progress: DiyRepairProgress | null; skipSaves: boolean; skipLevels: boolean
}>()

const rows = computed((): { key: DiyRepairStep; title: string; path?: string | null; skipped?: boolean }[] => [
  { key: 'backup', title: 'tools.diyRepairBackupStep', path: preview.plugins_directory },
  { key: 'download', title: 'tools.diyRepairDownloadStep' },
  { key: 'prepare', title: 'tools.diyRepairPrepareStep' },
  { key: 'remove', title: 'tools.diyRepairRemoveStep' },
  { key: 'install', title: 'tools.diyRepairInstallStep' },
  { key: 'saves', title: 'tools.diyRepairSavesStep', path: preview.diy_level?.savefiles_path, skipped: !preview.diy_level?.savefiles_path && skipSaves },
  { key: 'levels', title: 'tools.diyRepairLevelsStep', path: preview.diy_level?.levels_path, skipped: !preview.diy_level?.levels_path && skipLevels },
  { key: 'finalize', title: 'tools.diyRepairFinalizeStep' },
])
const packages = computed(() => progress?.packages.length ? progress.packages : preview.repair_packages ?? [])
const activity = computed(() => progress?.activity)
const activityLabels: Record<DiyRepairActivity['phase'], string> = {
  stage_packages: 'tools.diyRepairActivityStagePackages',
  restore_data: 'tools.diyRepairActivityRestoreData',
  prepare_transaction: 'tools.diyRepairActivityPrepareTransaction',
  commit: 'tools.diyRepairActivityCommit',
  cleanup: 'tools.diyRepairActivityCleanup',
}

function stepStage(key: DiyRepairStep, skipped?: boolean): ChangeRowStage {
  return skipped ? 'not_applied' : progress?.steps[key] ?? 'queued'
}

function packageStage(item: ChangePreparationItem): ChangeRowStage {
  if (item.stage === 'ready') return 'prepared'
  return item.stage === 'failed' ? 'preparationFailed' : item.stage
}

function stepAmount(amount: DiyRepairAmount | undefined) {
  if (!amount) return '—'
  if (amount.unit === 'bytes') {
    return amount.total ? downloadAmount({ downloaded: amount.completed, total: amount.total }) : '0 B / 0 B'
  }
  return `${amount.completed} / ${amount.total}`
}

function keepAmountUnits(text: string) {
  return text.replace(/(\d) (?=\p{Letter})/gu, '$1\u00a0')
}
</script>

<template>
  <div class="diy-plan-scroll oc2-table-scroll">
    <table class="diy-plan oc2-detail-table" :aria-label="t('tools.diyRepair')" data-testid="diy-repair-plan">
      <thead>
        <tr>
          <th scope="col">{{ t('modChanges.column.operation') }}</th>
          <th scope="col" class="oc2-table-fit">{{ t('modChanges.column.status') }}</th>
          <th scope="col" class="oc2-table-fit">{{ t('tools.diyRepairProgressColumn') }}</th>
          <th scope="col">{{ t('modChanges.column.item') }}</th>
        </tr>
      </thead>
      <tbody>
        <template v-for="(row, index) in rows" :key="row.key">
          <tr :data-diy-step="row.key">
            <th scope="row"><span class="diy-step-number" aria-hidden="true">{{ index + 1 }}.</span> {{ t(row.title) }}</th>
            <td><ChangeRowStatus class="diy-plan-metric" :stage="stepStage(row.key, row.skipped)" :label="row.skipped ? t('tools.diyRepairSkipped') : undefined" show-label /></td>
            <td class="diy-plan-progress mono" data-diy-progress>
              <span class="diy-plan-metric diy-plan-amount">{{ keepAmountUnits(stepAmount(progress?.amounts[row.key])) }}</span>
            </td>
            <td>
              <span v-if="activity?.step === row.key" class="diy-plan-activity" :data-diy-activity="activity.phase">
                {{ t(activityLabels[activity.phase]) }}
              </span>
              <span v-else-if="row.path" class="mono diy-plan-path" :title="row.path">{{ row.path }}</span>
            </td>
          </tr>
          <tr v-for="item in row.key === 'download' ? packages : []" :key="item.node_id" class="diy-package" :data-diy-package="item.node_id">
            <th scope="row">{{ item.label }} <span v-if="item.tag" class="mono">{{ item.tag }}</span></th>
            <td><ChangeRowStatus class="diy-plan-metric" :stage="packageStage(item)"
              :label="item.stage === 'ready' ? t('tools.diyRepairPackageVerified') : undefined" show-label /></td>
            <td class="diy-plan-progress mono" data-diy-progress>
              <span class="diy-plan-metric diy-plan-amount">{{ item.download ? keepAmountUnits(downloadAmount(item.download)) : '—' }}</span>
            </td>
            <td></td>
          </tr>
        </template>
      </tbody>
    </table>
  </div>
</template>

<style scoped>
.diy-plan-scroll { --oc2-table-surface: var(--oc2-row); --oc2-table-cell-padding: 7px 10px; }
.diy-plan { color: var(--oc2-text-1); font-size: 13px; line-height: 1.4; }
.diy-plan thead th:first-child { inline-size: 30%; }
.diy-plan thead th:not(.oc2-table-fit) { white-space: normal; }
.diy-plan :is(th, td) { overflow-wrap: anywhere; }
.diy-plan tbody th { text-align: start; font-weight: 600; }
.diy-plan-metric { inline-size: max-content; max-inline-size: min(9rem, 14vw); }
.diy-plan-amount { display: inline-block; overflow-wrap: normal; }
.diy-plan-path {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow: hidden;
  color: var(--oc2-text-2);
  user-select: text;
}
.diy-plan-progress { color: var(--oc2-text-2); text-align: center; font-variant-numeric: tabular-nums; word-break: normal; }
.diy-plan-activity { color: var(--oc2-text-2); }
.diy-step-number { color: var(--oc2-text-2); font-variant-numeric: tabular-nums; }
.diy-package :is(th, td) { color: var(--oc2-text-2); font-size: 12px; padding-block: 4px; }
.diy-package th { padding-inline-start: 24px; font-weight: 400; }
</style>
