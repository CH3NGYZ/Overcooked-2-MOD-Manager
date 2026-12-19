<script setup lang="ts">
import { computed, useTemplateRef, type DeepReadonly } from 'vue'
import { NTag } from 'naive-ui'
import { useHorizontalOverflow } from '../composables/useHorizontalOverflow'
import { locale, t } from '../i18n'
import { DEPENDENCY_ISSUE_TEXT, filenameRelationReason } from '../modRelations'
import { relationTarget } from '../relationTarget'
import { formatVersionSpec } from '../versionSpec'
import ChangeRowStatus from './ChangeRowStatus.vue'
import { changeReasonText } from './messages'
import { changePlanDetails, type ChangePlanNames } from './presentation'
import type { ChangeExecutionStage, ChangePlan, ChangePreparationProgress, ChangeRowStage, DiagnosticStep } from './types'

const { plan, progress, execution, names, preparationComplete } = defineProps<{
  plan: DeepReadonly<ChangePlan>
  progress: DeepReadonly<ChangePreparationProgress> | null
  execution: ReadonlyMap<string, ChangeExecutionStage>
  names: ChangePlanNames
  preparationComplete: boolean
}>()

const details = computed(() => changePlanDetails(plan, progress, names))
const fileChanges = computed(() => plan.file_changes ?? [])
const overflowing = useHorizontalOverflow(useTemplateRef('scroll'), useTemplateRef('table'))
const listFormat = computed(() => new Intl.ListFormat(locale.value, { style: 'short', type: 'conjunction' }))
type Row = ReturnType<typeof changePlanDetails>['rows'][number]
type Reason = NonNullable<Row['reasons']>[number]
type Edge = NonNullable<NonNullable<Row['diagnostic']>['edge']>
const rows = computed(() => details.value.rows.map(row => {
  const terminal = row.diagnostic?.terminal
  if (terminal) {
    const reason = diagnosticReason(terminal)
    return { ...row, terminalReason: reason, stage: 'blocked' as const }
  }
  if (plan.status !== 'ready' || (!row.statusKey && !row.preparationStage)) return { ...row, terminalReason: undefined, stage: undefined }
  const applying = row.statusKey ? execution.get(row.statusKey) : undefined
  const prepared = row.preparationStage
  const stage: ChangeRowStage = applying ?? (preparationComplete && row.waitsForPackage ? 'prepared'
    : prepared === 'failed' ? 'preparationFailed' : prepared === 'ready' ? 'prepared' : prepared ?? 'queued')
  return { ...row, terminalReason: undefined, stage }
}))

function diagnosticReason({ state, reason, relation }: DeepReadonly<DiagnosticStep>) {
  if (reason === 'candidate_relations_unknown') return changeReasonText(reason)
  if (reason === 'duplicate_enabled_providers') return t('modChanges.diagnostic.duplicateProviders')
  if (reason === 'modChanges.multipleInstalledCopies') return t('modChanges.multipleInstalledCopies')
  const fileReason = relation && relationTarget(relation) === 'filename' ? filenameRelationReason(state) : undefined
  if (fileReason) return t(fileReason)
  switch (state) {
    case 'missing':
    case 'disabled':
    case 'version_mismatch': return t(DEPENDENCY_ISSUE_TEXT[state])
    case 'conflict': return t(relation?.kind === 'compatible' ? 'modsOnline.incompatible' : 'modsOnline.conflict')
    default: return t('modChanges.relation.unknown')
  }
}

function diagnosticRelation({ step, ownerLabel }: Edge) {
  const label = ownerLabel || t('modChanges.unnamedItem')
  const names = step.owner_version ? `${label} (${step.owner_version})` : label
  const kind = step.relation?.kind
  return t(kind === 'conflicts' ? 'modChanges.cause.conflicts_with' : kind === 'compatible'
    ? 'modChanges.diagnostic.compatibleWith' : 'modChanges.cause.required_by', { names })
}

function describeReason(reason: Reason) {
  return t(`modChanges.cause.${reason.kind}`, { names: listFormat.value.format(reason.related) })
}

function conditionParts(requirement: string | null | undefined, prerelease: boolean | null | undefined, conflict: boolean) {
  const parts: string[] = []
  if (requirement) parts.push(t(conflict ? 'modChanges.cause.conflictRange' : 'modChanges.cause.requiredRange', { range: requirement }))
  if (prerelease != null) parts.push(t(prerelease ? 'modChanges.cause.prereleaseOnly' : 'modChanges.cause.stableOnly'))
  return parts.join(' · ')
}

function diagnosticCondition({ step: { relation } }: Edge) {
  return conditionParts(formatVersionSpec(relation?.version), relation?.prerelease, relation?.kind === 'conflicts')
}

function describeCondition(reason: Reason) {
  const rule = conditionParts(reason.requirement, reason.prerelease, reason.kind === 'conflicts_with')
  if (!rule || (reason.kind !== 'conflicts_with' && reason.kind !== 'incompatible_with')) return rule
  const subject = reason.conditionOnRelated ? listFormat.value.format(reason.related) : t('modChanges.cause.thisItem')
  return t('modChanges.cause.condition', { subject, rule })
}
</script>

<template>
  <div class="change-details">
    <details v-if="fileChanges.length" class="file-changes" data-file-changes>
      <summary>{{ t('modChanges.fileChanges.title', { count: fileChanges.length }) }}</summary>
      <ul>
        <li v-for="(change, index) in fileChanges" :key="`${change.node_id}:${change.kind}:${change.path}:${index}`">
          <NTag size="small" :type="change.kind === 'removed' ? 'error' : change.kind === 'replaced' ? 'warning' : 'info'">
            {{ t(`modChanges.fileChanges.${change.kind}`) }}
          </NTag>
          <span class="file-change-owner">{{ names.nodes.get(change.node_id) || change.node_id }}</span>
          <code>{{ change.from_path ? `${change.from_path} → ${change.path}` : change.path }}</code>
        </li>
      </ul>
    </details>
    <div v-if="rows.length" ref="scroll" class="details-scroll oc2-table-scroll" :tabindex="overflowing ? 0 : undefined"
      :role="overflowing ? 'region' : undefined" :aria-label="overflowing ? t('modChanges.detailsTable') : undefined">
      <table ref="table" class="details-table oc2-detail-table" :aria-label="t('modChanges.detailsTable')">
        <thead>
          <tr>
            <th scope="col" class="details-operation oc2-table-fit">{{ t('modChanges.column.operation') }}</th>
            <th scope="col" class="details-category oc2-table-fit">{{ t('modChanges.column.category') }}</th>
            <th scope="col" class="plan-row-status oc2-table-fit">{{ t('modChanges.column.status') }}</th>
            <th scope="col">{{ t('modChanges.column.item') }}</th>
            <th scope="col" class="oc2-table-fit">{{ t('modChanges.column.version') }}</th>
            <th scope="col">{{ t('modChanges.column.reason') }}</th>
          </tr>
        </thead>
        <tbody v-for="row in rows" :key="row.key">
          <tr :class="{ 'is-child': row.bundled || row.retired, 'diagnostic-start': row.diagnostic?.start }"
            :data-diagnostic-path="row.diagnostic?.path" :data-diagnostic-depth="row.diagnostic?.depth"
            :data-change-node="row.bundled || row.retired ? undefined : row.nodeId"
            :data-change-parent="row.bundled || row.retired ? row.nodeId : undefined"
            :data-change-bundled-parent="row.bundled ? row.bundledParentId : undefined"
            :data-change-bundled-node="row.bundled ? row.nodeId : undefined" :data-change-retired="row.retired">
            <td class="details-operation">
              <NTag v-if="row.kind" size="small" :type="row.kind === 'retire' || row.kind === 'recycle_file' ? 'error' : row.kind === 'disable' ? 'warning' : 'info'">{{ t(`modChanges.action.${row.kind}`) }}</NTag>
            </td>
            <td class="details-category" :data-change-category="row.category">
              <span v-if="row.category" class="details-category-label">{{ t(`modChanges.category.${row.category}`) }}</span>
            </td>
            <td class="plan-row-status">
              <ChangeRowStatus v-if="row.stage" :stage="row.stage"
                :label="row.terminalReason && t('modChanges.diagnostic.blocked', { reason: row.terminalReason })" />
            </td>
            <th scope="row" class="details-item" :style="row.diagnostic?.depth ? { '--diagnostic-indent': `${Math.min(row.diagnostic.depth, 4) * 9}px` } : undefined">
              <span v-if="row.retired" class="details-member">{{ row.label || t('modChanges.unnamedItem') }}</span>
              <strong v-else-if="!row.bundled">{{ row.label || t('modChanges.unnamedItem') }}</strong>
              <span v-if="row.memberOnly || row.bundled" class="details-member" :title="row.member?.path">{{ row.member?.name || t('modChanges.unnamedPlugin') }}</span>
            </th>
            <td class="details-version oc2-table-version">{{ row.version ? `${row.version.from ? `${row.version.from} → ` : ''}${row.version.to || '—'}` : row.diagnostic?.edge && !row.diagnostic.providers?.length ? '—' : '' }}</td>
            <td class="details-reason">
              <span v-if="row.fileConflictWith">{{ t('modChanges.cause.conflicts_with', { names: row.fileConflictWith }) }}</span>
              <span v-if="row.mapName" class="map-name-tags">
                <NTag size="small" :bordered="false">{{ row.mapName }}</NTag>
              </span>
              <template v-if="row.diagnostic">
                <strong v-if="row.diagnostic.path" class="diagnostic-path">{{ t('modChanges.diagnostic.path', { number: row.diagnostic.path }) }}<template v-if="row.selected"> · {{ t('modChanges.detailsSelection') }}</template></strong>
                <template v-if="row.diagnostic.edge">
                  {{ diagnosticRelation(row.diagnostic.edge) }}
                  <span v-if="diagnosticCondition(row.diagnostic.edge)" class="reason-condition"> · {{ diagnosticCondition(row.diagnostic.edge) }}</span>
                </template>
                <ul v-if="row.diagnostic.providers && row.diagnostic.providers.length > 1" class="reason-list details-secondary">
                  <li v-for="(provider, index) in row.diagnostic.providers" :key="index">
                    {{ provider.label }} · {{ provider.version || '—' }}<template v-if="!provider.enabled"> · {{ t('common.state.disabled') }}</template>
                  </li>
                </ul>
                <span v-else-if="row.diagnostic.providers?.[0]?.enabled === false && row.diagnostic.terminal?.state !== 'disabled'" class="details-secondary">{{ t('common.state.disabled') }}</span>
                <strong v-if="row.terminalReason" class="diagnostic-blocked">{{ row.terminalReason }}</strong>
              </template>
              <ul v-else-if="row.reasons?.length" class="reason-list">
                <li v-for="reason in row.reasons" :key="reason.key">
                  {{ describeReason(reason) }}
                  <span v-if="reason.requirement || reason.prerelease != null" class="reason-condition"> · {{ describeCondition(reason) }}</span>
                </li>
              </ul>
              <span v-else-if="row.retired && !row.fileConflictWith">{{ t('modChanges.retireReason') }}</span>
              <span v-else-if="row.bundleReason">{{ t(`modChanges.bundle.${row.bundleReason}`) }}</span>
              <span v-else-if="row.selected">{{ t('modChanges.detailsSelection') }}</span>
              <template v-else>
                <span v-if="row.reason">{{ changeReasonText(row.reason) }}</span>
                <span v-if="row.causes?.length" class="details-secondary">{{ t('modChanges.causedBy', { names: listFormat.format(row.causes) }) }}</span>
              </template>
              <span v-if="row.remainsDisabled" class="details-secondary">{{ t('modChanges.remainsDisabled') }}</span>
            </td>
          </tr>
          <tr v-if="row.paths?.length" class="details-path-row">
            <td colspan="6">
              <ul class="details-paths details-secondary">
                <li v-for="path in row.paths" :key="path"><code>{{ path }}</code></li>
              </ul>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <p v-else-if="plan.status === 'ready' && !fileChanges.length" class="details-empty">{{ t('modChanges.noChanges') }}</p>
  </div>
</template>

<style scoped>
.details-scroll {
  --oc2-table-surface: var(--oc2-row);
  --oc2-table-cell-padding: 7px 12px;
}
.file-changes { margin-bottom: 10px; border: 1px solid var(--oc2-row-line); border-radius: 6px; }
.file-changes summary { cursor: pointer; padding: 7px 10px; color: var(--oc2-text-1); font-weight: 600; }
.file-changes ul { display: grid; gap: 6px; list-style: none; margin: 0; padding: 0 10px 10px; }
.file-changes li { display: grid; grid-template-columns: auto minmax(80px, 0.6fr) minmax(0, 2fr); align-items: center; gap: 8px; }
.file-change-owner { color: var(--oc2-text-2); overflow-wrap: anywhere; }
.file-changes code { overflow-wrap: anywhere; }
@media (max-width: 600px) {
  .file-changes li { grid-template-columns: auto minmax(0, 1fr); }
  .file-changes code { grid-column: 1 / -1; }
}
.details-table { color: var(--oc2-text-1); font-size: 13px; line-height: 1.4; }
.details-table tbody th { font-weight: 600; }
.details-item, .details-reason { overflow-wrap: anywhere; }
.details-item { text-align: start; }
.details-table :is(.details-operation, .details-category, .plan-row-status) { white-space: nowrap; text-align: center; padding-inline: 8px; }
.details-category-label { color: var(--oc2-text-2); font-size: 12px; }
.details-version { color: var(--oc2-text-2); }
.map-name-tags { display: inline-flex; flex-wrap: wrap; gap: 4px; margin-inline-end: 6px; vertical-align: middle; }
.details-member { color: var(--oc2-text-2); font-weight: 400; }
.details-item strong + .details-member { margin-inline-start: 8px; }
.details-table .is-child .details-item { padding-inline-start: 24px; }
.details-table .is-child :is(.details-operation, .details-category, .plan-row-status, .details-item, .details-version, .details-reason) { padding-block: 3px; }
.is-child .details-item, .is-child .details-reason { color: var(--oc2-text-2); }
.diagnostic-blocked { display: block; margin-top: 3px; color: var(--oc2-danger, #e5484d); }
.diagnostic-start th, .diagnostic-start td { background: var(--oc2-sunken); }
.diagnostic-path { display: block; }
.details-table:has(.diagnostic-start) :is(th, td) { padding-block: 5px; }
.details-table [data-diagnostic-depth] .details-item { padding-inline-start: calc(12px + var(--diagnostic-indent)); }
.details-secondary, .reason-condition { color: var(--oc2-text-2); }
.details-secondary { display: block; font-size: 12px; }
.reason-list, .details-paths { list-style: none; padding: 0; margin: 0; }
.details-table .details-path-row td { border-block-start: 0; padding-block: 0 4px; padding-inline-start: 24px; }
.details-paths { overflow-wrap: anywhere; }
@media (max-width: 700px) {
  .details-scroll:has(.details-path-row) { --oc2-table-cell-padding: 4px 6px; }
  .details-table:has(.details-path-row) :is(.details-category, .plan-row-status) { padding-inline: 5px; }
  .details-table:has(.details-path-row) .is-child .details-item { padding-inline-start: 12px; }
  .details-table:has(.details-path-row) thead th:last-child { inline-size: 24%; }
}
.details-empty { margin: 0; }
.reason-list li + li { margin-top: 4px; }
</style>
