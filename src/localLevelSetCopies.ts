import { compareVersions } from './modStatus.ts'
import { mapIdentityKey } from './relationTarget.ts'
import type { LevelSetInfo, LocalDuplicatePaths } from './types'

// Match the installed-map snapshot's exact, ASCII-case-insensitive identity.
// In particular an absent Chinese name cannot bridge two different maps.
const identityPart = (value?: string | null) => (value ?? '').trim().replace(/[A-Z]/g, ch => ch.toLowerCase())

function directoryKey(path: string) {
  const parts = path.trim().replaceAll('\\', '/').toLowerCase().split('/').filter(part => part && part !== '.')
  return parts.includes('..') ? '' : parts.join('/')
}

function versionKind(left: LevelSetInfo, right: LevelSetInfo): keyof LocalDuplicatePaths | undefined {
  // An install marker can be shared by an entire identity. A matching marker
  // cannot make two different on-disk Info versions the same installation.
  const info = compareVersions(left.version, right.version)
  if (info === null) return
  if (info !== 0) return 'other_version_paths'
  const a = left.installed_mapset_version?.trim()
  const b = right.installed_mapset_version?.trim()
  if (!a && !b) return 'same_version_paths'
  if (!a || !b) return
  const release = compareVersions(a, b)
  if (release === null) return
  return release === 0 ? 'same_version_paths' : 'other_version_paths'
}

/** A display-only index over the entire scan, before search and status filters. */
export function localLevelSetCopies(sets: readonly LevelSetInfo[]): Map<LevelSetInfo, LocalDuplicatePaths> {
  const groups = new Map<string, Map<string, LevelSetInfo>>()
  for (const set of sets) {
    if (set.error || !set.name.trim() || !set.path?.trim() || compareVersions(set.version, set.version) === null) continue
    const path = directoryKey(set.path)
    if (!path) continue
    const key = JSON.stringify([set.name, set.name_zh, set.author].map(identityPart))
    const group = groups.get(key) ?? new Map<string, LevelSetInfo>()
    if (!group.has(path)) group.set(path, set)
    groups.set(key, group)
  }

  const result = new Map<LevelSetInfo, LocalDuplicatePaths>()
  for (const group of groups.values()) {
    if (group.size < 2) continue
    const entries = [...group.values()]
    const ids = new Set(entries.map(set => mapIdentityKey(set.mapid)).filter(Boolean))
    for (const set of entries) {
      const id = mapIdentityKey(set.mapid)
      if (!id && (ids.size > 1 || !set.author.trim())) continue
      const paths: LocalDuplicatePaths = {}
      for (const peer of entries) {
        if (peer === set) continue
        const peerId = mapIdentityKey(peer.mapid)
        if (id !== peerId && (ids.size > 1 || !set.author.trim())) continue
        const kind = versionKind(set, peer)
        if (kind) (paths[kind] ??= []).push(peer.path)
      }
      if (paths.other_version_paths || paths.same_version_paths) result.set(set, paths)
    }
  }
  return result
}
