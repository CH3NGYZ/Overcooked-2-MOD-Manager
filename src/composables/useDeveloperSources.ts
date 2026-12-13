import { computed } from 'vue'
import { api } from '../services/tauri'
import type { DeveloperSource } from '../types'
import { useDashboard } from './useDashboardStore'
import { useModRepositoryRefresh } from './useModRepositoryRefresh'
import { refreshDeveloperMap } from './developerMaps'

export function useDeveloperSources() {
  const dashboard = useDashboard()
  const mods = useModRepositoryRefresh()
  const sources = computed(() => dashboard.config.value?.developer?.sources ?? [])

  async function refresh(id: string) {
    if (sources.value.find(s => s.id === id)?.kind !== 'mod') return refreshDeveloperMap(id)
    await mods.whenIdle({ includePaused: true })
    if (!dashboard.config.value?.developer?.enabled || !sources.value.some(s => s.id === id && s.enabled)) return
    const errors = await mods.refreshSource(id)
    if (errors.length) throw new Error(errors[0])
  }

  async function save(source: DeveloperSource) {
    const before = new Set(sources.value.map(s => s.id))
    const config = await api.changeDeveloperSource(source, null)
    dashboard.applyConfigSnapshot(config)
    const saved = config.developer?.sources.find(s => source.id ? s.id === source.id : !before.has(s.id))
    if (saved?.enabled) await refresh(saved.id)
  }

  async function remove(id: string) {
    dashboard.applyConfigSnapshot(await api.changeDeveloperSource(null, id))
  }
  return { sources, save, remove, refresh, probe: api.probeDeveloperSource }
}
