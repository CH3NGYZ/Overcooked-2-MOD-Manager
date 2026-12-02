import type { MapInfo } from './types'

export function matchesOnlineMap(map: MapInfo, query: string, displayName: string): boolean {
  const needle = query.trim().toLowerCase()
  if (!needle) return true
  const haystack = [
    displayName,
    map.name,
    ...Object.values(map.name_i18n ?? {}),
    map.group ?? '',
    ...Object.values(map.group_i18n ?? {}),
    map.author,
    map.level_set_name,
    map.level_set_name_zh ?? '',
    map.username,
    map.repository,
    map.provider,
    map.note ?? '',
    ...Object.values(map.note_i18n ?? {}),
    ...(map.level_names ?? []).flatMap(level => [level.name, level.name_zh ?? '']),
  ].join(' ').toLowerCase()
  return haystack.includes(needle)
}
