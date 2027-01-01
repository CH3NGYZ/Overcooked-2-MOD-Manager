import type { MapInfo, ModRepository, PublicConfig } from './types'

export function releaseDisplayScope(generation: number, config?: Pick<PublicConfig, 'region' | 'data_provider'> | null,
  provider = config?.data_provider,
) {
  return JSON.stringify([generation, config?.region, provider])
}

export function modReleaseBinding(repo: ModRepository) {
  return JSON.stringify([repo.id, repo.source_id, repo.repository_group, repo.plugin_guid,
    repo.provider, repo.username, repo.repository, repo.region, repo.platform, repo.channel,
    repo.download_mode, repo.max_release_count, repo.network_plan, repo.github_token_set, repo.gitee_token_set])
}

export function sameMapRefreshTarget(a: MapInfo, b: MapInfo) {
  return a.id === b.id && a.source_id === b.source_id && a.map_identity === b.map_identity
    && a.provider === b.provider && a.username === b.username && a.repository === b.repository
    && a.release_history_binding === b.release_history_binding
}

/** Complete and live maps own their evidence. Cached tails supply display rows only. */
export function onlineMapReleaseHistory(
  authoritative: readonly MapInfo[],
  catalogHistory: readonly MapInfo[],
  cardHistory: ReadonlyMap<string, MapInfo>,
) {
  const present = new Set(authoritative.map(map => map.id))
  return [...authoritative.map(map => {
    const history = cardHistory.get(map.id)
    if (!history || map.enabled === false || !sameMapRefreshTarget(map, history)
      || (!map.pending_catalog_commit && !map.last_error && map.cached_at != null)) return map
    if (map.pending_catalog_commit && !map.last_error && map.cached_releases.length) {
      // Keep the latest and the exact installable tags from the active request.
      return { ...map, cached_releases: history.cached_releases, cached_release_count: history.cached_release_count }
    }
    return { ...history, last_error: map.last_error ?? history.last_error }
  }), ...catalogHistory.filter(map => !present.has(map.id))]
}
