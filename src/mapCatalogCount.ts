import type { MapInfo } from './types'
import { mapSourceKeys } from './mapSourceIdentity.ts'

export function mapCatalogCount(
  maps: readonly MapInfo[],
  verified: boolean,
) {
  const available = maps.filter(map => map.enabled !== false)
  const keyOf = mapSourceKeys(available)
  const identities = new Set<string>()
  const failures = new Set<string>()
  let complete = verified
  for (const map of available) {
    if (map.region_alternative) continue
    if (!map.map_identity) {
      complete = false
      continue
    }
    // Old snapshots may contain only the backend identity, not the name fields.
    const key = keyOf(map) ?? (map.level_set_name ? 'single:' + map.id : map.map_identity)
    identities.add(key)
    if (map.last_error) failures.add(key)
  }
  return { count: identities.size || (complete ? 0 : null), failed: failures.size, complete }
}
