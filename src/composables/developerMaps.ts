import { computed, shallowRef, watch } from 'vue'
import { api } from '../services/tauri'
import { backendMessageOf } from '../locale/backend'
import { demoActive } from '../tutorial/demo'
import type { MapInfo, SourceNode } from '../types'
import { useDashboard } from './useDashboardStore'

// Keep test maps outside the installed-map catalog and the automatic update queue.
const { config } = useDashboard()
const active = computed(() => {
  const settings = config.value?.developer
  return !demoActive.value && settings?.enabled ? settings.sources.filter(s => s.enabled && s.kind !== 'mod') : []
})
const results = shallowRef<Record<string, { maps: MapInfo[]; error?: string }>>({})
const pending = new Map<string, Promise<void>>()
const lastKey = new Map<string, string>()
const changedDuringRefresh = new Set<string>()
export const developerBusy = shallowRef<Record<string, boolean>>({})
export const developerMaps = computed(() => active.value.flatMap(s => results.value[s.id]?.maps ?? []))
export const developerNodes = computed<SourceNode[]>(() => active.value.map(source => {
  const result = results.value[source.id]
  return {
    id: source.id, label: source.name || result?.maps[0]?.source_name || source.url,
    url: source.url, error: result?.error,
    status: developerBusy.value[source.id] ? 'loading' : result?.error ? 'error' : result ? 'ready' : 'pending',
  }
}))

export function refreshDeveloperMap(id: string): Promise<void> {
  const existing = pending.get(id)
  if (existing) return existing
  if (!active.value.some(s => s.id === id)) return Promise.reject(new Error('source.sourceMissing'))
  developerBusy.value = { ...developerBusy.value, [id]: true }
  const request = api.refreshDeveloperSource(id).then(maps => {
    if (pending.get(id) === request) results.value = { ...results.value, [id]: { maps } }
  }).catch(reason => {
    if (pending.get(id) === request) {
      results.value = { ...results.value, [id]: { maps: [], error: backendMessageOf(reason) } }
      throw reason
    }
  }).finally(() => {
    if (pending.get(id) === request) {
      pending.delete(id)
      if (changedDuringRefresh.delete(id)) {
        void refreshDeveloperMap(id).catch(() => { /* shown on the source node */ })
        return
      }
      const busy = { ...developerBusy.value }
      delete busy[id]
      developerBusy.value = busy
    }
  })
  pending.set(id, request)
  return request
}

export async function refreshDeveloperMaps() {
  await Promise.allSettled(active.value.map(source => refreshDeveloperMap(source.id)))
}

watch(() => active.value.some(source => source.kind === 'local' && source.watch_directory), (enabled, _, cleanup) => {
  if (!enabled) return
  const listener = api.watchDeveloperAssets(ids => {
    for (const id of ids) {
      if (!active.value.some(source => source.id === id && source.kind === 'local' && source.watch_directory)) continue
      if (pending.has(id)) changedDuringRefresh.add(id)
      else void refreshDeveloperMap(id).catch(() => { /* shown on the source node */ })
    }
  }).catch(error => console.warn('developer-assets-changed', error))
  cleanup(() => { void listener.then(stop => stop?.()) })
}, { flush: 'sync', immediate: true })

// A dashboard snapshot is replaced on every repository refresh. Only re-read a
// source when its actual declaration or the selected data region changed.
watch(() => JSON.stringify([config.value?.region, config.value?.data_provider, active.value]), () => {
  const sources = active.value
  const keys = new Map(sources.map(source => [source.id, JSON.stringify([config.value?.region, config.value?.data_provider, source])]))
  // Invalidate the old card and any late response before starting the replacement request.
  for (const [id, key] of lastKey) {
    if (keys.get(id) === key) continue
    lastKey.delete(id)
    pending.delete(id)
    changedDuringRefresh.delete(id)
  }
  results.value = Object.fromEntries(Object.entries(results.value).filter(([id]) => lastKey.has(id)))
  developerBusy.value = Object.fromEntries(Object.entries(developerBusy.value).filter(([id]) => pending.has(id)))
  for (const [id, key] of keys) {
    if (lastKey.has(id)) continue
    lastKey.set(id, key)
    void refreshDeveloperMap(id).catch(() => { /* shown on the source node */ })
  }
}, { flush: 'sync', immediate: true })
