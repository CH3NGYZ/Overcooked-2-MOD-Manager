import { mapIdentityKey } from './relationTarget.ts'
import type { MapInfo } from './types'

function identityParts(map: MapInfo) {
  return [map.author, map.level_set_name, map.level_set_name_zh].map(value =>
    value?.trim().replace(/[A-Z]/g, ch => ch.toLowerCase()) ?? '')
}

function legacyKey(parts: string[]) {
  return parts.every(Boolean) ? `triple:${JSON.stringify(parts)}` : undefined
}

/** Adding an ID-bearing mirror must not discard the browse choice of a legacy anchor. */
export function mapSourceCardKey(anchor: MapInfo, key: string) {
  return key.startsWith('id:') && !mapIdentityKey(anchor.mapid) ? legacyKey(identityParts(anchor)) ?? key : key
}

/** Only a unique, complete triple may attach a legacy entry to a declared ID. */
export function mapSourceKeys(enabled: readonly MapInfo[]) {
  const identities = new Map<string, string[]>()
  const conflicts = new Set<string>()
  const idsForTriple = new Map<string, Set<string>>()
  const records = new Map<MapInfo, { id?: string; triple?: string }>()
  for (const map of enabled) {
    const parts = identityParts(map)
    const triple = legacyKey(parts)
    const id = mapIdentityKey(map.mapid)
    records.set(map, { id, triple })
    if (!id) continue
    const previous = identities.get(id) ?? []
    for (const [index, part] of parts.entries()) {
      if (!part) continue
      if (previous[index] && previous[index] !== part) conflicts.add(id)
      previous[index] = part
    }
    identities.set(id, previous)
    if (triple) {
      const ids = idsForTriple.get(triple) ?? new Set<string>()
      ids.add(id)
      idsForTriple.set(triple, ids)
    }
  }
  function keyOf(map: MapInfo) {
    const { id, triple } = records.get(map)!
    if (id) return conflicts.has(id) ? undefined : `id:${id}`
    if (!triple) return
    const ids = idsForTriple.get(triple)
    if (!ids) return triple
    const [target] = ids
    if (ids.size === 1 && !conflicts.has(target)) return `id:${target}`
  }
  return keyOf
}
