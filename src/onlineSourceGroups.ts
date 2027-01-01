import { mapSourceCardKey, mapSourceKeys } from './mapSourceIdentity.ts'
import { boundMapSourceId, exactMapSourceMatches, mapVersionRef } from './mapVersion.ts'
import { compareVersions, matchesRepositoryIdentity, parseVersion } from './modStatus.ts'
import { allowsCrossRegionChoice, modRepositoryIsAvailable, repositoryGroupKey } from './repositoryAvailability.ts'
import { mapVersionTime, modVersionTime, onlineModRelease, type OnlineVersionTime } from './onlineReleaseTime.ts'
import type { InstalledMod, LevelSetInfo, MapInfo, ModRepository, Provider, PublicConfig } from './types'

export interface OnlineGroup<T> {
  key: string
  anchor: T
  preferred: T
  members: T[]
  /** Current-region candidates first, then configured alternatives; not the display ranking. */
  refreshOrder: T[]
  installed: T[]
  time: OnlineVersionTime | null
}

type OnlineSource = { id: string; provider: Provider; source_id?: string | null }
const providerRank: Record<Provider, number> = { gitcode: 0, gitee: 1, github: 2 }
const communitySources = new Set([
  'community-maps',
  'gitcode-community', 'gitee-community', 'github-community',
  'gitcode-map-community', 'gitee-map-community', 'github-map-community',
])

/** An anchor owns the directory position. Selection never changes the group or its sort key. */
function groupsFor<T extends OnlineSource>(items: readonly T[], keyOf: (item: T) => string | undefined,
  current: (item: T) => boolean, installed: (item: T) => boolean, timeOf: (item: T) => OnlineVersionTime | null,
  versionOf: (item: T) => string | undefined) {
  const buckets = new Map<string, T[]>()
  for (const item of items) {
    const key = keyOf(item) ?? `single:${item.id}`
    const members = buckets.get(key)
    if (members) members.push(item)
    else buckets.set(key, [item])
  }
  const groups: OnlineGroup<T>[] = []
  for (const [key, members] of buckets) {
    const anchor = members.find(current)
    if (!anchor) continue
    let time: OnlineVersionTime | null = null
    for (const member of members) {
      const candidate = timeOf(member)
      if (candidate && (!time || candidate.timestamp > time.timestamp)) time = candidate
    }
    const ranked = members.map(member => {
      const version = versionOf(member)
      return { member, version: parseVersion(version) ? version : undefined }
    }).sort((left, right) => {
      if (!left.version || !right.version) return Number(!!right.version) - Number(!!left.version)
      return (compareVersions(right.version, left.version) ?? 0)
        || providerRank[left.member.provider] - providerRank[right.member.provider]
        || Number(communitySources.has(left.member.source_id ?? '')) - Number(communitySources.has(right.member.source_id ?? ''))
    })
    groups.push({ key, anchor, preferred: ranked[0]?.version ? ranked[0].member : anchor,
      members: ranked.map(({ member }) => member), refreshOrder: [...members.filter(current), ...members.filter(member => !current(member))],
      installed: members.filter(installed), time })
  }
  return groups
}

export function selectedSource<T extends { id: string }>(group: OnlineGroup<T>, selectedId?: string): T {
  return group.members.find(member => member.id === selectedId) ?? group.preferred
}

export function onlineModGroups(visible: readonly ModRepository[], config: Pick<PublicConfig, 'repositories' | 'repository_sources' | 'platform' | 'region'> | null | undefined,
  mods: readonly InstalledMod[]) {
  const current = new Set(visible.map(repo => repo.id))
  const unique = (list: readonly { id: string }[]) => {
    const seen = new Set<string>()
    const duplicates = new Set<string>()
    for (const { id } of list) {
      if (seen.has(id)) duplicates.add(id)
      seen.add(id)
    }
    return (id: string) => seen.has(id) && !duplicates.has(id)
  }
  const uniqueRepo = unique(config?.repositories ?? visible)
  const uniqueSource = unique(config?.repository_sources ?? [])
  const keys = new Set(visible.filter(repo => uniqueRepo(repo.id)).map(repositoryGroupKey).filter(Boolean))
  const extra = config?.repositories.filter(repo => {
    const key = repositoryGroupKey(repo)
    return key && keys.has(key) && !current.has(repo.id) && uniqueRepo(repo.id) && uniqueSource(repo.source_id!)
      && allowsCrossRegionChoice(repo, config.region)
      && modRepositoryIsAvailable(repo, config.repository_sources, repo.region, config.platform)
  }) ?? []
  const installed = (repo: ModRepository) => mods.some(mod => !mod.is_dependency && !mod.release_companion &&
    (mod.repository_binding ? matchesRepositoryIdentity(repo, mod.repository_binding) : mod.repository_id === repo.id))
  return groupsFor([...visible, ...extra], repositoryGroupKey, repo => current.has(repo.id), installed, modVersionTime,
    repo => {
      const release = onlineModRelease(repo)
      return parseVersion(release?.tag_name) ? release?.tag_name : release?.version
    })
}

/** Explicit IDs stay separate; legacy sources join only unambiguous identities. */
export function onlineMapGroups(maps: readonly MapInfo[], sets: readonly LevelSetInfo[]) {
  const enabled = maps.filter(map => map.enabled !== false)
  const keyOf = mapSourceKeys(enabled)
  const installed = (map: MapInfo) => sets.some(set => !set.error && boundMapSourceId(set) === map.id
    && exactMapSourceMatches(set, map))
  const groups = groupsFor(enabled, keyOf, map => !map.region_alternative, installed, mapVersionTime, map => {
    const tag = mapVersionRef(map).tag
    return parseVersion(tag) ? tag : map.asset_versions?.at(-1)?.mapset_version || tag
  })
  for (const group of groups) group.key = mapSourceCardKey(group.anchor, group.key)
  return groups
}
