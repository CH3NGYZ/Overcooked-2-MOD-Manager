<script setup lang="ts">
import { computed } from 'vue'
import { NButton, NInput, NTable } from 'naive-ui'
import { t } from '../../i18n'
import { RELATION_KINDS, type RelationTables, type RelationRow } from '../../mapPublishRelations'
import type { MapFileConflict, RelationKind } from '../../types'
const props = defineProps<{ tables: RelationTables; prefix: string; disabled: boolean }>()
const emit = defineEmits<{ update: [kind: RelationKind, rows: RelationRow[]]; files: [rows: MapFileConflict[]] }>()
const kinds = computed(() => RELATION_KINDS.map(id => ({ id, label:
  id === 'requires' ? t('mapPublish.requires') : id === 'compatible' ? t('mapPublish.compatible') : t('mapPublish.conflicts') })))
const fileFields = [
  { key: 'filename', label: 'mapPublish.conflictFilename' },
  { key: 'filepath', label: 'mapPublish.conflictFilepath' },
  { key: 'hash', label: 'mapPublish.conflictHash' },
] as const
function update(kind: RelationKind, index: number, field: 'guid' | 'range' | 'location', value: string) {
  emit('update', kind, props.tables[kind].map((row, i) => i === index ? { ...row, [field]: value } : row))
}
function updateFile(index: number, field: keyof MapFileConflict, value: string) {
  emit('files', props.tables.fileConflicts.map((row, i) => i === index ? { ...row, [field]: value } : row))
}
</script>
<template>
  <section v-for="kind in kinds" :key="kind.id" class="relation-table-group" :data-relation-kind="kind.id" :aria-label="kind.label">
    <div class="relation-table-head">
      <h4>{{ kind.label }} <span class="section-count">{{ tables[kind.id].length }}</span></h4>
      <n-button size="small" secondary :disabled="disabled" @click="emit('update', kind.id, [...tables[kind.id], { guid: '', range: '' }])">{{ t('mapPublish.relationAddRow') }}</n-button>
    </div>
    <div class="publish-table-scroll">
      <n-table class="metadata-table relations-table" size="small" :single-line="false" :aria-label="kind.label">
        <thead><tr><th scope="col">GUID</th><th scope="col">{{ t('mapPublish.versionRangeColumn') }}</th>
          <th v-if="kind.id === 'conflicts'" scope="col">{{ t('mapPublish.conflictLocation') }}</th>
          <th scope="col">{{ t('mapPublish.actionsColumn') }}</th></tr></thead>
        <tbody>
          <tr v-for="(row, index) in tables[kind.id]" :key="index">
            <td><div :data-validation-field="`${prefix}-${kind.id}-${index}-guid`">
              <n-input :value="row.guid" size="small" :input-props="{ 'aria-label': `${kind.label} · GUID` }"
                :placeholder="t('mapPublish.relationGuidPlaceholder')" :disabled="disabled" @update:value="update(kind.id, index, 'guid', $event)" />
            </div></td>
            <td><div :data-validation-field="`${prefix}-${kind.id}-${index}-range`">
              <n-input :value="row.range" size="small" :input-props="{ 'aria-label': `${kind.label} · ${t('mapPublish.versionRangeColumn')}` }"
                :placeholder="t('mapPublish.relationRangePlaceholder')" :disabled="disabled" @update:value="update(kind.id, index, 'range', $event)" />
            </div></td>
            <td v-if="kind.id === 'conflicts'"><div :data-validation-field="`${prefix}-conflicts-${index}-location`">
              <n-input :value="row.location ?? ''" size="small" :input-props="{ 'aria-label': t('mapPublish.conflictLocation') }"
                placeholder="BepInEx/plugins" :disabled="disabled" @update:value="update('conflicts', index, 'location', $event)" />
            </div></td>
            <td><n-button size="small" quaternary type="error" :disabled="disabled" @click="emit('update', kind.id, tables[kind.id].filter((_, i) => i !== index))">{{ t('common.action.delete') }}</n-button></td>
          </tr>
          <tr v-if="!tables[kind.id].length"><td :colspan="kind.id === 'conflicts' ? 4 : 3" class="muted">{{ t('mapPublish.relationEmpty') }}</td></tr>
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
