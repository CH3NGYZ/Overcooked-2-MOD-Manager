<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { NAlert, NButton, NEmpty, NInput, NPopconfirm, NSelect, NSwitch } from 'naive-ui'
import { useDeveloperSources } from '../composables/useDeveloperSources'
import { t } from '../i18n'
import { api } from '../services/tauri'
import { backendMessageOf } from '../locale/backend'
import type { DeveloperSource } from '../types'
import AppModal from './AppModal.vue'

const props = defineProps<{ page: 'maps' | 'mods' }>()
const show = defineModel<boolean>('show', { required: true })
const { sources, save, remove, probe, refresh } = useDeveloperSources()
const visibleSources = computed(() => sources.value.filter(source =>
  props.page === 'mods' ? source.kind === 'mod' : source.kind !== 'mod',
))
const mapTypes = computed(() => [
  { value: 'local', label: t('source.localMap') },
  { value: 'repository', label: t('source.mapRepository') },
  { value: 'document', label: t('source.mapDocument') },
])
const draft = ref<DeveloperSource>()
const result = ref<Awaited<ReturnType<typeof probe>>>()
const error = ref('')
const pending = ref('')
const busy = computed(() => !!pending.value)
const urlLabel = computed(() => {
  switch (draft.value?.kind) {
    case 'local': return t('source.metadataUrl')
    case 'repository': return t('source.repositoryUrl')
    case 'document': return t('source.mapTomlUrl')
    default: return t('source.modTomlUrl')
  }
})

function edit(source?: DeveloperSource) {
  draft.value = source ? { ...source } : {
    id: '', name: '', kind: props.page === 'maps' ? 'local' : 'mod', url: '', asset_base: '', enabled: true,
  }
}

function reset() {
  draft.value = undefined
  error.value = ''
  result.value = undefined
}

watch(draft, () => {
  error.value = ''
  result.value = undefined
}, { deep: true })

function isLoopback(value: string) {
  // URL 会把 127.1 等非标准写法归一化，先检查用户输入的主机名。
  const url = value.trim()
  if (!/^https?:\/\/(?:localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?:[/?#]|$)/i.test(url)) return false
  try { return !!new URL(url).hostname } catch { return false }
}

const ready = computed(() => {
  const source = draft.value
  if (!source?.url.trim()) return false
  return source.kind !== 'local' || (isLoopback(source.url) && isLoopback(source.asset_base))
})

async function run(action: string, task: () => Promise<unknown>) {
  if (busy.value) return
  pending.value = action
  error.value = ''
  result.value = undefined
  try { await task() }
  catch (reason) { error.value = backendMessageOf(reason) }
  finally { pending.value = '' }
}

function browseAssets() {
  return run('browse', async () => {
    const folder = await api.chooseAssetDirectory()
    if (folder && draft.value) draft.value.watch_directory = folder
  })
}

function submit(action: 'save' | 'probe') {
  if (!ready.value || !draft.value) return
  const source = { ...draft.value }
  source.name = source.name.trim()
  source.url = source.url.trim()
  source.asset_base = source.kind === 'local' ? source.asset_base.trim() : ''
  if (source.kind !== 'local' || !source.watch_directory?.trim()) delete source.watch_directory
  else source.watch_directory = source.watch_directory.trim()
  return run(action, async () => {
    if (action === 'probe') {
      result.value = await probe(source)
      return
    }
    const previous = sources.value
    try {
      await save(source)
      reset()
    } catch (reason) {
      // 保存后刷新也可能抛错。已经写入的源应按原 ID 重试，避免再次新增。
      if (!source.id) {
        const saved = sources.value.find(item => item.kind === source.kind && !previous.some(old => old.id === item.id)
          && item.url === new URL(source.url).href)
        if (saved) draft.value = { ...saved }
      }
      throw reason
    }
  })
}
</script>

<template>
  <AppModal v-model:show="show" :title="page === 'maps' ? t('source.mapSources') : t('source.modSources')"
    max-width="min(760px, 95%)" :closable="!busy" @after-leave="reset">
    <div class="developer-sources">
      <div v-if="draft" class="source-form">
        <label v-if="page === 'maps'">
          {{ t('source.sourceType') }}
          <n-select v-model:value="draft.kind" :options="mapTypes" :disabled="busy || !!draft.id"
            :input-props="{ 'aria-label': t('source.sourceType') }" />
        </label>
        <label>
          {{ t('source.displayName') }}
          <n-input v-model:value="draft.name" :disabled="busy" :placeholder="t('source.displayName')" />
        </label>
        <label>
          {{ urlLabel }}
          <n-input v-model:value="draft.url" :disabled="busy" :placeholder="draft.kind === 'local' ? 'http://127.0.0.1:8080/oc2-map.toml' : 'https://'" />
        </label>
        <template v-if="draft.kind === 'local'">
          <label>
            {{ t('source.assetBaseUrl') }}
            <n-input v-model:value="draft.asset_base" :disabled="busy" placeholder="http://127.0.0.1:8080/assets/" />
          </label>
          <span class="muted">{{ t('source.localHint') }} (127.0.0.1, [::1], localhost)</span>
          <div class="watch-folder">
            <n-input v-model:value="draft.watch_directory" clearable :disabled="busy"
              :input-props="{ 'aria-label': t('source.watchDirectory') }" :placeholder="t('source.watchDirectory')" />
            <n-button :disabled="busy" @click="browseAssets">{{ t('source.selectFolder') }}</n-button>
          </div>
        </template>
        <n-alert v-if="result" type="success" role="status">
          <strong v-if="result.name">{{ result.name }}</strong>
          <div>
            {{ draft.kind === 'local' ? t('source.versionCount', { count: result.count }) : t('source.entryCount', { count: result.count }) }}
            · {{ t('dialogs.latestVersion') }} {{ result.latest || '—' }}
          </div>
        </n-alert>
      </div>
      <n-empty v-else-if="!visibleSources.length" :description="t('source.noCustomSources')" />
      <template v-else>
        <div v-for="source in visibleSources" :key="source.id" class="source-row">
          <div class="source-info">
            <strong>{{ source.name || source.url }}</strong>
            <div v-if="source.name" class="muted">{{ source.url }}</div>
          </div>
          <div class="source-actions">
            <n-switch size="small" :value="source.enabled" :disabled="busy" :aria-label="source.name || source.url"
              @update:value="(enabled: boolean) => run(source.id, () => save({ ...source, enabled }))" />
            <n-button size="small" :disabled="busy || !source.enabled" :loading="pending === `refresh:${source.id}`"
              @click="run(`refresh:${source.id}`, () => refresh(source.id))">{{ t('common.action.refresh') }}</n-button>
            <n-button size="small" :disabled="busy" @click="edit(source)">{{ t('source.editSource') }}</n-button>
            <n-popconfirm :disabled="busy" :positive-text="t('common.action.delete')" :negative-text="t('common.action.cancel')"
              @positive-click="run(source.id, () => remove(source.id))">
              <template #trigger>
                <n-button size="small" quaternary type="error" :disabled="busy">{{ t('common.action.delete') }}</n-button>
              </template>
              {{ t('source.removeSource') }}
            </n-popconfirm>
          </div>
        </div>
      </template>
      <n-alert v-if="error" type="error" role="alert">{{ error }}</n-alert>
    </div>
    <template #footer>
      <div v-if="draft" class="source-actions">
        <n-button :disabled="busy" @click="reset">{{ t('common.action.cancel') }}</n-button>
        <n-button :loading="pending === 'probe'" :disabled="busy || !ready" @click="submit('probe')">{{ t('source.testConnection') }}</n-button>
        <n-button type="primary" :loading="pending === 'save'" :disabled="busy || !ready" @click="submit('save')">{{ t('common.action.save') }}</n-button>
      </div>
      <n-button v-else type="primary" :disabled="busy" @click="edit()">{{ t('source.addSource') }}</n-button>
    </template>
  </AppModal>
</template>

<style scoped>
.developer-sources { width: min(660px, 78vw); max-width: 100%; overflow-wrap: anywhere; }
.source-form, .source-form label { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; }
.source-form { gap: 12px; }
.watch-folder { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 8px; }
.source-row, .source-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
.source-row { padding: 10px 0; }
.source-row + .source-row { border-top: 1px solid var(--oc2-row-line); }
.source-info { flex: 1 1 230px; min-width: 0; }
.source-actions { justify-content: flex-end; margin-left: auto; }
.muted { font-size: 12px; }
</style>
