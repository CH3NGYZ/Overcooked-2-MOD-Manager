import type { RelationKind, RepositoryRelation } from './types.ts'

export const RELATION_TARGETS = ['guid', 'mapid', 'filename'] as const
export type RelationTarget = typeof RELATION_TARGETS[number]
type TargetFields = Pick<RepositoryRelation, RelationTarget>

export const PLUGIN_DIRECTORY = 'BepInEx/plugins'

export function relationTarget(relation: TargetFields): RelationTarget {
  if (relation.mapid !== undefined) return 'mapid'
  return relation.filename !== undefined ? 'filename' : 'guid'
}

export function relationTargetValue(relation: TargetFields, target = relationTarget(relation)): string {
  return (relation[target] ?? '').trim()
}

export function normalizeMapId(id: string): string | undefined {
  const value = id.trim()
  return value && !/\p{Cc}/u.test(value) ? value : undefined
}

export function mapIdentityKey(id?: string | null): string | undefined {
  return id && normalizeMapId(id) ? relationTargetKey({ mapid: id }) : undefined
}

export function relationTargetKey(relation: TargetFields, target = relationTarget(relation)): string {
  const value = relationTargetValue(relation, target)
  if (target === 'filename') return value.toLowerCase()
  return (target === 'mapid' ? normalizeMapId(value) ?? value : value).replace(/[A-Z]/g, letter => letter.toLowerCase())
}

export function relationLocations(location?: string | readonly string[]): readonly string[] {
  return typeof location === 'string' ? [location] : location ?? []
}

/** Default directory scopes compare the same as their explicit spelling. */
export function relationLocationKey(kind: RelationKind, target: RelationTarget, location?: string | readonly string[]) {
  const paths = relationLocations(location).map(path => path.trim().replaceAll('\\', '/').toLowerCase()).filter(Boolean)
  if (!paths.length && (target === 'filename' || (kind === 'conflicts' && target === 'guid'))) {
    return [PLUGIN_DIRECTORY.toLowerCase()]
  }
  return [...new Set(paths)].sort()
}
