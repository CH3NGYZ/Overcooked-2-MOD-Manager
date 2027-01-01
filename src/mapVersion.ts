import { compareVersions } from './modStatus.ts'
import { cachedInstallRelease, matchedReleaseAssets } from './repositoryAssets.ts'
import { mapIdentityKey } from './relationTarget.ts'
import type { AssetVersionEntry, LevelSetInfo, MapInfo } from './types'

export type MapVersionOrder = 'latest' | 'update_available' | 'ahead' | 'unknown'
export type MapVersionEvidence = 'table' | 'info' | 'release' | 'unknown'
export interface MapVersionRef {
  tag: string
  assetVersions?: readonly AssetVersionEntry[]
  levelSetName: string
  nameZh?: string
  author: string
}
export interface MapRefreshHint {
  entryStateUnavailable?: boolean
  maps: ReadonlySet<string>
  queued?: ReadonlySet<string>
  sources: ReadonlySet<string>
  sourceOrder?: readonly string[]
}
export type MapIdentity = { name: string; author: string; nameZh?: string | null }

type MapSourceIdentity = Pick<MapInfo, 'level_set_name' | 'level_set_name_zh' | 'author'> & { mapid?: string | null }

export function compatibleMapIds(set: { mapid?: string | null }, map: { mapid?: string | null }): boolean {
  const left = mapIdentityKey(set.mapid)
  const right = mapIdentityKey(map.mapid)
  return !left || !right || left === right
}

/** Match the backend's installed-map identity, including an empty Chinese name. */
export function exactMapSourceMatches(
  set: Pick<LevelSetInfo, 'name' | 'author' | 'name_zh' | 'mapid'>,
  map: MapSourceIdentity,
): boolean {
  const normalize = (value?: string | null) => (value ?? '').trim().replace(/[A-Z]/g, ch => ch.toLowerCase())
  if (!compatibleMapIds(set, map)) return false
  return !!set.name.trim() && normalize(set.name) === normalize(map.level_set_name)
    && normalize(set.author) === normalize(map.author) && normalize(set.name_zh) === normalize(map.level_set_name_zh)
}

/** Includes only enabled source choices for the installed map. */
export function exactMapSourcesForLevelSet(set: LevelSetInfo, maps: readonly MapInfo[]): MapInfo[] {
  return maps.filter(map => !set.error && map.enabled !== false && exactMapSourceMatches(set, map))
}

export function boundMapSourceId(set: Pick<LevelSetInfo, 'installed_repository_id' | 'map_id'>) {
  return set.installed_repository_id || set.map_id || undefined
}

export function isMapSourceSwitch(set: LevelSetInfo, map: Pick<MapInfo, 'id'>): boolean {
  const bound = boundMapSourceId(set)
  return bound !== undefined && bound !== map.id
}

export function mapSourcesForInstalledMap(set: LevelSetInfo, maps: readonly MapInfo[]): MapInfo[] {
  return mapsForLevelSet(set, maps).filter(map => map.enabled !== false
    && (!isMapSourceSwitch(set, map) || exactMapSourceMatches(set, map)))
}

function mapHasDownloadableRelease(map: MapInfo, tag?: string | null): boolean {
  if (map.enabled === false || map.release_history_only || map.last_error || !tag) return false
  const release = cachedInstallRelease(map.cached_releases ?? [], tag)
  if (!release || release.draft) return false
  return map.shared_release_notes ? !!release.assets[0]?.download_url
    : matchedReleaseAssets(release, map.asset_rules ?? []).length > 0
}

export function mapCatalogSelectionReady(map: MapInfo, tag: string): boolean {
  return !map.release_history_only && (!map.pending_catalog_commit || !!map.preview_installable_tags?.includes(tag))
}

export function mapSourceCanDownload(map: MapInfo, tag = map.latest_tag): boolean {
  return (!map.pending_catalog_commit || mapHasCompleteVersionEvidence(map, tag)) && mapHasDownloadableRelease(map, tag)
}

export function isSameLevelSet(left: MapIdentity, right: MapIdentity): boolean {
  const norm = (value: string) => value.trim().toLowerCase()
  if (norm(left.name) !== norm(right.name) || norm(left.author) !== norm(right.author)) return false
  const leftZh = norm(left.nameZh ?? '')
  const rightZh = norm(right.nameZh ?? '')
  return !leftZh || !rightZh || leftZh === rightZh
}
export function mapsForLevelSet<T extends MapSourceIdentity>(
  set: Pick<LevelSetInfo, 'name' | 'author' | 'name_zh' | 'mapid'>,
  maps: readonly T[],
): T[] {
  if (!set.name.trim()) return []
  // Every candidate is anchored to the local identity. A missing Chinese name
  // cannot bridge two distinct GAODA maps through a third online declaration.
  return maps.filter(map => compatibleMapIds(set, map) && isSameLevelSet(
    { name: set.name, author: set.author, nameZh: set.name_zh },
    { name: map.level_set_name, author: map.author, nameZh: map.level_set_name_zh },
  ))
}

/** Exact trimmed asset spelling wins; a semantic alias must locate one row. */
export function assetVersionIndex(table: readonly AssetVersionEntry[], value?: string | null): number | undefined {
  const text = value?.trim()
  if (!text) return undefined
  const exact = table.flatMap((row, i) => row.mapset_version.trim() === text ? [i] : [])
  if (exact.length) return exact.length === 1 ? exact[0] : undefined
  const aliases = table.flatMap((row, i) =>
    compareVersions(row.mapset_version.trim().toLowerCase(), text.toLowerCase()) === 0 ? [i] : [])
  return aliases.length === 1 ? aliases[0] : undefined
}
const infoEqual = (left?: string | null, right?: string | null) =>
  !!left?.trim() && !!right?.trim() && compareVersions(left, right) === 0
const orderOf = (order: number | null): MapVersionOrder =>
  order === null ? 'unknown' : order < 0 ? 'update_available' : order > 0 ? 'ahead' : 'latest'

/** The actual install tag, never a legacy scalar or a cache-derived history. */
export function mapVersionRef(map: Pick<MapInfo, 'latest_tag' | 'asset_versions'>): Pick<MapVersionRef, 'tag' | 'assetVersions'> {
  const tag = map.latest_tag?.trim() ?? ''
  return map.asset_versions?.length ? { tag, assetVersions: map.asset_versions } : { tag }
}

function targetRow({ tag, assetVersions = [] }: Pick<MapVersionRef, 'tag' | 'assetVersions'>) {
  const tail = assetVersions.at(-1)
  if (!tail?.mapset_version.trim() || !tail.info_version.trim()) return undefined
  const index = assetVersionIndex(assetVersions, tag)
  return index === undefined ? undefined : assetVersions[index]
}

/** A release-tags page is usable as soon as its own complete version table identifies the target. */
export function mapHasCompleteVersionEvidence(map: Pick<MapInfo, 'release_derived' | 'latest_tag' | 'asset_versions'>, tag = map.latest_tag): boolean {
  return !!map.release_derived && !!targetRow({ tag: tag?.trim() ?? '', assetVersions: map.asset_versions })
}

/** Reject conflicting complete tables, without ever stitching separate tables. */
function trustedTables(tables: readonly (readonly AssetVersionEntry[])[]): readonly (readonly AssetVersionEntry[])[] {
  const rejected = new Set<number>()
  for (let a = 0; a < tables.length; a++) {
    for (let b = a + 1; b < tables.length; b++) {
      const pairs = tables[a]!.flatMap((row, i) => {
        const j = assetVersionIndex(tables[b]!, row.mapset_version)
        return j === undefined ? [] : [{ i, j, left: row, right: tables[b]![j]! }]
      })
      const mappingConflict = pairs.some(pair => pair.left.info_version.trim() && pair.right.info_version.trim()
        && !infoEqual(pair.left.info_version, pair.right.info_version))
      const orderConflict = pairs.some((pair, i) => pairs.slice(i + 1).some(next => next.j <= pair.j))
      if (mappingConflict || orderConflict) { rejected.add(a); rejected.add(b) }
    }
  }
  return tables.filter((_, i) => !rejected.has(i))
}

function compareEvidence(
  localInfo: string | null | undefined, localAsset: string | null | undefined,
  targetInfo: string | null | undefined, targetAsset: string | null | undefined,
  tables: readonly (readonly AssetVersionEntry[])[],
): { order: MapVersionOrder; evidence: MapVersionEvidence } {
  const orders = tables.flatMap(table => {
    const from = assetVersionIndex(table, localAsset)
    const to = assetVersionIndex(table, targetAsset)
    if (from === undefined || to === undefined || !infoEqual(table[from]!.info_version, localInfo)
      || !infoEqual(table[to]!.info_version, targetInfo)) return []
    return [Math.sign(from - to)]
  })
  if (orders.length && orders.every(order => order === orders[0])) {
    return { order: orderOf(orders[0]!), evidence: 'table' }
  }
  const order = localInfo?.trim() && targetInfo?.trim() ? compareVersions(localInfo, targetInfo) : null
  return { order: orderOf(order), evidence: order === null ? 'unknown' : 'info' }
}

/** Package numbers belonging to different publishers are never semver-ranked. */
export function mapUpdateState(
  localVersion: string | null | undefined,
  remote: Pick<MapVersionRef, 'tag' | 'assetVersions'> | null | undefined,
  localAssetVersion?: string | null,
): MapVersionOrder {
  if (!remote?.assetVersions) return 'unknown'
  const target = targetRow(remote)
  if (!target) return 'unknown'
  return compareEvidence(localVersion, localAssetVersion, target.info_version.trim(),
    target.mapset_version.trim(), [remote.assetVersions]).order
}

export interface MapUpdateCandidate {
  map: MapInfo
  mapId: string
  tag: string
  order: MapVersionOrder
  evidence: MapVersionEvidence
  infoVersion: string
  /** Actual target mapset row; release tag may be only a transport key. */
  targetVersion: string
}
export interface LevelSetVersionAggregate {
  order: MapVersionOrder | 'unbound' | 'refreshing'
  evidence: MapVersionEvidence
  candidates: MapUpdateCandidate[]
  updateCandidates: MapUpdateCandidate[]
  primaryTarget?: MapUpdateCandidate
  pending: boolean
  failed: boolean
}
function independentReleaseOrder(set: LevelSetInfo, map: MapInfo): MapVersionOrder {
  const installed = set.installed_mapset_version?.trim()
  const target = map.latest_tag?.trim()
  if (!installed || !target || !set.installed_repository_id || set.installed_repository_id !== map.id
    || map.shared_release_notes || map.release_derived || map.asset_versions?.length) return 'unknown'
  if (installed === target) return 'latest'
  const releaseTime = (tag: string) => {
    const release = map.latest_release?.tag_name === tag ? map.latest_release
      : map.cached_releases?.find(row => row.tag_name === tag)
    return release?.release_published_at
  }
  const from = Date.parse(set.installed_release_published_at || releaseTime(installed) || '')
  const to = Date.parse(releaseTime(target) || '')
  return Number.isFinite(from) && Number.isFinite(to) && from !== to ? orderOf(from - to) : 'unknown'
}

export function aggregateLevelSetVersion(set: LevelSetInfo, maps: readonly MapInfo[], refreshing?: MapRefreshHint): LevelSetVersionAggregate {
  const matching = mapSourcesForInstalledMap(set, maps).filter(map => !map.release_history_only)
  const sourceOrder = new Map((refreshing?.sourceOrder ?? []).map((id, i) => [id, i]))
  const ordered = [...matching].sort((left, right) =>
    (sourceOrder.get(left.source_id ?? '') ?? Number.MAX_SAFE_INTEGER) - (sourceOrder.get(right.source_id ?? '') ?? Number.MAX_SAFE_INTEGER)
    || left.id.localeCompare(right.id))
  const isPending = (map: MapInfo) => {
    if (refreshing?.maps.has(map.id) || refreshing?.queued?.has(map.id)) return true
    if (map.pending_catalog_commit && (map.catalog_release_ready || mapHasCompleteVersionEvidence(map))) return false
    return !!map.pending_catalog_commit || (!!map.source_id && !!refreshing?.sources.has(map.source_id))
  }
  const normalizedChineseNames = new Set(matching.map(map => map.level_set_name_zh?.trim().toLowerCase()).filter(Boolean))
  const ambiguousIdentity = !set.name_zh?.trim() && normalizedChineseNames.size > 1
  const completed = matching.filter(map => !map.last_error && !isPending(map))
  const tables = ambiguousIdentity ? [] : trustedTables(completed.map(map => map.asset_versions ?? [])
    .filter(table => !!table.at(-1)?.mapset_version.trim() && !!table.at(-1)?.info_version.trim()))
  const pending = (!matching.length && !!refreshing?.entryStateUnavailable)
    || matching.some(map => isPending(map))
  const failed = matching.some(map => !!map.last_error)
  const candidates = ordered.map(map => {
    const ref = mapVersionRef(map)
    const target = targetRow(ref)
    const infoVersion = target?.info_version.trim() ?? ''
    const targetVersion = target?.mapset_version.trim() || ref.tag
    const canSwitch = !isMapSourceSwitch(set, map) || mapSourceCanDownload(map, ref.tag)
      || (map.catalog_release_ready && mapHasDownloadableRelease(map, ref.tag))
    const ready = !ambiguousIdentity && canSwitch && !set.error && ref.tag && !map.last_error
      && !isPending(map)
    const order = ready && !infoVersion ? independentReleaseOrder(set, map) : 'unknown'
    const result = ready && infoVersion
      ? compareEvidence(set.version, set.installed_mapset_version, infoVersion, targetVersion, tables)
      : { order, evidence: order === 'unknown' ? 'unknown' as const : 'release' as const }
    return { map, mapId: map.id, tag: ref.tag, infoVersion, targetVersion, ...result }
  })
  // A choice in the online catalog is not an installation. Keep the bound
  // source as the default while it is usable; alternatives stay selectable.
  const bound = boundMapSourceId(set)
  const active = bound && candidates.find(item => item.mapId === bound)
  const defaults = active && (isPending(active.map) || mapSourceCanDownload(active.map)
    || active.evidence === 'release' || (active.map.catalog_release_ready && active.order !== 'unknown'))
    ? [active] : candidates.filter(item => !item.map.region_alternative || item.mapId === bound)
  const updates = defaults.filter(candidate => candidate.order === 'update_available')
  // A partial order is not a sort comparator. Keep all maximal targets, then
  // apply the deterministic source/id preference only to incomparable maxima.
  const maxima = updates.filter(candidate => !updates.some(other => other !== candidate
    && compareEvidence(candidate.infoVersion, candidate.targetVersion, other.infoVersion, other.targetVersion, tables).order === 'update_available'))
  const primaryTarget = maxima[0]
  // A nonempty finite partial order has a maximal item. None means conflicting
  // global evidence, even when every pair of complete tables looked consistent.
  const order = primaryTarget ? 'update_available' : updates.length ? 'unknown'
    : !matching.length ? pending ? 'refreshing' : 'unbound'
      : defaults.some(candidate => candidate.order === 'latest') ? 'latest'
        : defaults.some(candidate => candidate.order === 'ahead') ? 'ahead'
          : pending ? 'refreshing' : 'unknown'
  return { order, evidence: primaryTarget?.evidence ?? (defaults.find(candidate => candidate.order === order)?.evidence ?? 'unknown'),
    candidates, updateCandidates: updates, primaryTarget, pending, failed }
}
