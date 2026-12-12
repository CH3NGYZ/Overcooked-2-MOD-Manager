<script setup lang="ts">
import { computed } from 'vue'
import { NButton, NInput, NSelect, NTable } from 'naive-ui'
import { t } from '../../i18n'
import { RELATION_KINDS, allowsLocation, allowsTarget, type RelationTables, type RelationRow } from '../../mapPublishRelations'
import { PLUGIN_DIRECTORY, RELATION_TARGETS, relationTarget, type RelationTarget } from '../../relationTarget'
import type { MapFileConflict, RelationKind } from '../../types'
const props = defineProps<{ tables: RelationTables; prefix: string; disabled: boolean }>()
const emit = defineEmits<{ update: [kind: RelationKind, rows: RelationRow[]]; files: [rows: MapFileConflict[]] }>()
const targetLabels = computed(() => ({
  guid: 'MOD GUID', map_id: t('mapPublish.relationMapId'), filename: t('mapPublish.conflictFilename'),
}))
const targetPlaceholders = computed(() => ({
  guid: t('mapPublish.relationGuidPlaceholder'),
  map_id: t('mapPublish.relationMapIdPlaceholder', { separator: '|' }),
  filename: 'Example.dll',
}))
const kinds = computed(() => RELATION_KINDS.map(id => ({
  id, label: t(`mapPublish.${id}`), showLocation: id !== 'compatible',
  targets: RELATION_TARGETS.filter(target => allowsTarget(id, target))
    .map(value => ({ value, label: targetLabels.value[value] })),
})))
const fileFields = [
  { key: 'filename', label: 'mapPublish.conflictFilename' },
  { key: 'filepath', label: 'mapPublish.conflictFilepath' },
  { key: 'hash', label: 'mapPublish.conflictHash' },
] as const
function setRow(kind: RelationKind, index: number, row: RelationRow) {
  emit('update', kind, props.tables[kind].map((current, i) => i === index ? row : current))
}
function update(kind: RelationKind, index: number, field: RelationTarget | 'range' | 'location' | 'hash', value: string) {
  const next = field === 'location' ? (value ? value.split('\n') : undefined) : value
  setRow(kind, index, { ...props.tables[kind][index]!, [field]: next })
}
function switchTarget(kind: RelationKind, index: number, target: RelationTarget) {
  const row = props.tables[kind][index]!
  if (target === relationTarget(row)) return
  setRow(kind, index, { [target]: '', range: target === 'filename' ? '' : row.range,
    prerelease: target === 'filename' ? undefined : row.prerelease, optional: row.optional,
    location: allowsLocation(kind, target) ? row.location : undefined })
}
function updateFile(index: number, field: keyof MapFileConflict, value: string) {
  emit('files', props.tables.fileConflicts.map((row, i) => i === index ? { ...row, [field]: value } : row))
}
</script>
<template>
  <p class="hint no-top">{{ t('mapPublish.relationHint', { mapId: targetPlaceholders.map_id, directory: PLUGIN_DIRECTORY }) }}</p>
  <section v-for="kind in kinds" :key="kind.id" class="relation-table-group" :data-relation-kind="kind.id" :aria-label="kind.label">
    <div class="relation-table-head">
      <h4>{{ kind.label }} <span class="section-count">{{ tables[kind.id].length }}</span></h4>
      <n-button size="small" secondary :disabled="disabled" @click="emit('update', kind.id, [...tables[kind.id], { guid: '', range: '' }])">{{ t('mapPublish.relationAddRow') }}</n-button>
    </div>
    <div class="publish-table-scroll">
      <n-table class="metadata-table relations-table" size="small" :single-line="false" :aria-label="kind.label">
        <thead><tr><th scope="col">{{ t('tools.relationTarget') }}</th><th scope="col">{{ t('mapPublish.versionRangeColumn') }}</th>
          <th v-if="kind.showLocation" scope="col">{{ t('mapPublish.conflictLocation') }}</th>
          <th scope="col">{{ t('mapPublish.actionsColumn') }}</th></tr></thead>
        <tbody>
          <tr v-for="(row, index) in tables[kind.id]" :key="index">
            <td><div class="publish-relation-target">
              <n-select size="small" :value="relationTarget(row)" :options="kind.targets" :disabled="disabled"
                :aria-label="`${kind.label} · ${t('mapPublish.relationTargetType')}`"
                @update:value="switchTarget(kind.id, index, $event)" />
              <div :data-validation-field="`${prefix}-${kind.id}-${index}-${relationTarget(row)}`">
                <n-input :value="row[relationTarget(row)] ?? ''" size="small"
                  :input-props="{ 'aria-label': `${kind.label} · ${targetLabels[relationTarget(row)]}` }"
                  :placeholder="targetPlaceholders[relationTarget(row)]" :disabled="disabled"
                  @update:value="update(kind.id, index, relationTarget(row), $event)" />
              </div>
            </div></td>
            <td><div v-if="relationTarget(row) !== 'filename'" :data-validation-field="`${prefix}-${kind.id}-${index}-range`">
              <n-input :value="row.range" size="small" :input-props="{ 'aria-label': `${kind.label} · ${t('mapPublish.versionRangeColumn')}` }"
                :placeholder="t('mapPublish.relationRangePlaceholder')" :disabled="disabled" @update:value="update(kind.id, index, 'range', $event)" />
            </div><div v-else :data-validation-field="`${prefix}-${kind.id}-${index}-hash`">
              <n-input :value="row.hash ?? ''" size="small" :disabled="disabled"
                :input-props="{ 'aria-label': t('mapPublish.conflictHash') }" :placeholder="t('mapPublish.conflictHash')"
                @update:value="update(kind.id, index, 'hash', $event)" />
            </div></td>
            <td v-if="kind.showLocation">
              <div v-if="allowsLocation(kind.id, relationTarget(row))" :data-validation-field="`${prefix}-${kind.id}-${index}-location`">
                <n-input :value="row.location?.join('\n') ?? ''" size="small" type="textarea" :autosize="{ minRows: 1, maxRows: 4 }"
                  :input-props="{ 'aria-label': t('mapPublish.conflictLocation') }" :disabled="disabled"
                  :placeholder="relationTarget(row) === 'filename' ? PLUGIN_DIRECTORY : t('mapPublish.relationLocationPlaceholder')"
                  @update:value="update(kind.id, index, 'location', $event)" />
              </div><span v-else class="muted">—</span>
            </td>
            <td><n-button size="small" quaternary type="error" :disabled="disabled" @click="emit('update', kind.id, tables[kind.id].filter((_, i) => i !== index))">{{ t('common.action.delete') }}</n-button></td>
          </tr>
          <tr v-if="!tables[kind.id].length"><td :colspan="kind.showLocation ? 4 : 3" class="muted">{{ t('mapPublish.relationEmpty') }}</td></tr>
        </tbody>
      </n-table>
    </div>
  </section>
  <section class="relation-table-group" data-relation-kind="file-conflicts" :aria-label="t('mapPublish.fileConflicts')">
    <div class="relation-table-head">
      <h4>{{ t('mapPublish.fileConflicts') }} <span class="section-count">{{ tables.fileConflicts.length }}</span></h4>
      <n-button size="small" secondary :disabled="disabled"
        @click="emit('files', [...tables.fileConflicts, { filename: '', filepath: '' }])">{{ t('mapPublish.relationAddRow') }}</n-button>
    </div>
    <div class="publish-table-scroll">
      <n-table class="metadata-table relations-table" size="small" :single-line="false" :aria-label="t('mapPublish.fileConflicts')">
        <thead><tr>
          <th v-for="field in fileFields" :key="field.key" scope="col">{{ t(field.label) }}</th>
          <th scope="col">{{ t('mapPublish.actionsColumn') }}</th>
        </tr></thead>
        <tbody>
          <tr v-for="(row, index) in tables.fileConflicts" :key="index">
            <td v-for="field in fileFields" :key="field.key">
              <div :data-validation-field="`${prefix}-file-conflicts-${index}-${field.key}`">
                <n-input :value="row[field.key] ?? ''" size="small" :disabled="disabled"
                  :input-props="{ 'aria-label': t(field.label) }" @update:value="updateFile(index, field.key, $event)" />
              </div>
            </td>
            <td><n-button size="small" quaternary type="error" :disabled="disabled"
              @click="emit('files', tables.fileConflicts.filter((_, i) => i !== index))">{{ t('common.action.delete') }}</n-button></td>
          </tr>
          <tr v-if="!tables.fileConflicts.length"><td colspan="4" class="muted">{{ t('mapPublish.relationEmpty') }}</td></tr>
        </tbody>
      </n-table>
    </div>
  </section>
</template>

<style scoped>
.publish-relation-target { display: grid; gap: 4px; }
</style>
