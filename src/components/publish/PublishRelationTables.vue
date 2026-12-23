<script setup lang="ts">
import { computed, onMounted } from 'vue'
import { NAutoComplete, NButton, NCheckbox, NInput, NSelect, NTable } from 'naive-ui'
import { pickI18n, t } from '../../i18n'
import { useDashboard } from '../../composables/useDashboardStore'
import { RELATION_KINDS, allowsDependencyGroup, allowsLocation, allowsTarget, type RelationTables, type RelationRow } from '../../mapPublishRelations'
import { PLUGIN_DIRECTORY, RELATION_TARGETS, relationTarget, relationTargetKey, type RelationTarget } from '../../relationTarget'
import type { MapFileConflict, RelationKind } from '../../types'
const props = defineProps<{ tables: RelationTables; prefix: string; disabled: boolean }>()
const emit = defineEmits<{ update: [kind: RelationKind, rows: RelationRow[]]; files: [rows: MapFileConflict[]] }>()
const { config, mods, ensureLoaded } = useDashboard()
onMounted(ensureLoaded)
const guidOptions = computed(() => {
  const entries = new Map<string, { value: string; label: string }>()
  function add(guid: string | undefined, name: string, suffix = '') {
    const value = guid?.trim()
    const key = relationTargetKey({ guid: value })
    if (!value || entries.has(key)) return
    const label = [name !== value ? name : '', value, suffix].filter(Boolean).join(' · ')
    entries.set(key, { value, label })
  }
  for (const repo of config.value?.repositories ?? []) add(repo.plugin_guid, pickI18n(repo.name_i18n, repo.name))
  for (const mod of mods.value) {
    add(mod.guid, mod.plugin_name || mod.title || mod.name, mod.labels?.includes('unlisted') ? t('modsLocal.unlisted') : '')
  }
  return [...entries.values()]
})
function guidSuggestions(value = '') {
  const query = value.trim().toLowerCase()
  return query ? guidOptions.value.filter(option => option.label.toLowerCase().includes(query)).slice(0, 12) : []
}
const targetPlaceholders = computed(() => ({
  guid: t('mapPublish.relationGuidPlaceholder'),
  mapid: t('mapPublish.relationMapIdPlaceholder'),
  filename: 'Example.dll',
}))
const kinds = computed(() => RELATION_KINDS.map(id => ({
  id, label: t(`mapPublish.${id}`), showOptions: id !== 'compatible',
  targets: RELATION_TARGETS.filter(target => allowsTarget(id, target))
    .map(value => ({ value, label: value })),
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
function setGroup(index: number, group: string) {
  const row = props.tables.requires[index]!
  setRow('requires', index, { ...row, group, install_by_default: group.trim() ? row.install_by_default : undefined })
}
function setGroupFlag(index: number, field: 'optional' | 'install_by_default', checked: boolean) {
  const group = props.tables.requires[index]?.group?.trim()
  if (!group) return
  emit('update', 'requires', props.tables.requires.map((row, i) => {
    if (row.group?.trim() !== group || !allowsDependencyGroup('requires', relationTarget(row))) return row
    if (field === 'optional') return { ...row, optional: checked }
    if (i === index || (checked && row.install_by_default)) return { ...row, install_by_default: i === index && checked }
    return row
  }))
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
  <p class="hint no-top">{{ t('mapPublish.relationHint', { mapId: targetPlaceholders.mapid, directory: PLUGIN_DIRECTORY }) }}</p>
  <section v-for="kind in kinds" :key="kind.id" class="relation-table-group" :data-relation-kind="kind.id" :aria-label="kind.label">
    <div class="relation-table-head">
      <h4>{{ kind.label }} <span class="section-count">{{ tables[kind.id].length }}</span></h4>
      <n-button size="small" secondary :disabled="disabled" @click="emit('update', kind.id, [...tables[kind.id], { guid: '', range: '' }])">{{ t('mapPublish.relationAddRow') }}</n-button>
    </div>
    <p v-if="kind.id === 'requires' && tables.requires.length" class="hint">{{ t('mapPublish.dependencyGroupHint') }}</p>
    <div class="publish-table-scroll">
      <n-table class="metadata-table relations-table" size="small" :single-line="false" :aria-label="kind.label">
        <thead><tr><th scope="col">{{ t('tools.relationTarget') }}</th><th scope="col">{{ t('mapPublish.versionRangeColumn') }}</th>
          <th v-if="kind.showOptions" scope="col">{{ t(kind.id === 'requires' ? 'mapPublish.dependencyOptions' : 'mapPublish.conflictLocation') }}</th>
          <th scope="col">{{ t('mapPublish.actionsColumn') }}</th></tr></thead>
        <tbody>
          <tr v-for="(row, index) in tables[kind.id]" :key="index">
            <td><div class="publish-relation-target">
              <n-select size="small" :value="relationTarget(row)" :options="kind.targets" :disabled="disabled"
                :aria-label="`${kind.label} · ${t('mapPublish.relationTargetType')}`"
                @update:value="switchTarget(kind.id, index, $event)" />
              <div :data-validation-field="`${prefix}-${kind.id}-${index}-${relationTarget(row)}`">
                <n-auto-complete v-if="relationTarget(row) === 'guid'" :value="row.guid ?? ''" size="small"
                  :input-props="{ 'aria-label': `${kind.label} · GUID` }" :options="guidSuggestions(row.guid)"
                  :placeholder="targetPlaceholders.guid" :disabled="disabled"
                  @update:value="update(kind.id, index, 'guid', $event)" />
                <n-input v-else :value="row[relationTarget(row)] ?? ''" size="small"
                  :input-props="{ 'aria-label': `${kind.label} · ${relationTarget(row)}` }"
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
            <td v-if="kind.showOptions">
              <div v-if="allowsDependencyGroup(kind.id, relationTarget(row))" class="publish-relation-target"
                :data-validation-field="`${prefix}-${kind.id}-${index}-group`">
                <n-input :value="row.group ?? ''" size="small" :disabled="disabled"
                  :input-props="{ 'aria-label': t('mapPublish.dependencyGroup') }"
                  :placeholder="t('mapPublish.dependencyGroup')" @update:value="setGroup(index, $event)" />
                <template v-if="row.group?.trim()">
                  <n-checkbox size="small" :checked="!!row.install_by_default" :disabled="disabled"
                    @update:checked="setGroupFlag(index, 'install_by_default', $event)">{{ t('mapPublish.installByDefault') }}</n-checkbox>
                  <n-checkbox size="small" :checked="!!row.optional" :disabled="disabled"
                    @update:checked="setGroupFlag(index, 'optional', $event)">{{ t('mapPublish.optionalDependencyGroup') }}</n-checkbox>
                </template>
              </div>
              <div v-else-if="allowsLocation(kind.id, relationTarget(row))" :data-validation-field="`${prefix}-${kind.id}-${index}-location`">
                <n-input :value="row.location?.join('\n') ?? ''" size="small" type="textarea" :autosize="{ minRows: 1, maxRows: 4 }"
                  :input-props="{ 'aria-label': t('mapPublish.conflictLocation') }" :disabled="disabled"
                  :placeholder="relationTarget(row) === 'filename' ? PLUGIN_DIRECTORY : t('mapPublish.relationLocationPlaceholder')"
                  @update:value="update(kind.id, index, 'location', $event)" />
              </div><span v-else class="muted">—</span>
            </td>
            <td><n-button size="small" quaternary type="error" :disabled="disabled" @click="emit('update', kind.id, tables[kind.id].filter((_, i) => i !== index))">{{ t('common.action.delete') }}</n-button></td>
          </tr>
          <tr v-if="!tables[kind.id].length"><td :colspan="kind.showOptions ? 4 : 3" class="muted">{{ t('mapPublish.relationEmpty') }}</td></tr>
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
