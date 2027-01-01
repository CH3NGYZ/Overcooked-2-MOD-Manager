import { levelSetForMap, type LevelSetTone } from './levelSetStatus.ts'
import { aggregateLevelSetVersion, exactMapSourceMatches, isMapSourceSwitch } from './mapVersion.ts'
import { parseVersion, versionDisplay, type VersionDisplay } from './modStatus.ts'
import type { LevelSetInfo, MapInfo } from './types'

/** Each source card describes its own actual install target. */
export type MapCardState = 'not_installed' | 'installed' | 'update_available' | 'latest' | 'ahead' | 'unknown' | 'cannot_check' | 'not_refreshed'
export const MAP_CARD_STATE_TAGS: Record<MapCardState, string> = {
  not_installed: 'overview.notInstalled', installed: 'modsLocal.installed',
  update_available: 'tools.update', latest: 'mapVersion.sameVersion',
  ahead: 'mapVersion.localNewer', unknown: 'mapVersion.incomparable',
  cannot_check: 'levelSet.cannotCheckUpdate', not_refreshed: 'modsOnline.notRefreshed',
}
export const MAP_CARD_STATE_TONES: Record<MapCardState, LevelSetTone> = {
  not_installed: 'muted', installed: 'accent', update_available: 'moderate',
  latest: 'accent', ahead: 'accent', unknown: 'muted', cannot_check: 'moderate', not_refreshed: 'muted',
}
export function mapCardState(map: MapInfo, sets: readonly LevelSetInfo[], maps: readonly MapInfo[] = [map]): MapCardState {
  if (map.last_error) return 'cannot_check'
  if (map.release_history_only) return 'not_refreshed'
  const set = levelSetForMap(map, sets)
  if (!map.latest_tag) return set ? 'installed' : 'not_refreshed'
  if (!set) return 'not_installed'
  return aggregateLevelSetVersion(set, maps).candidates.find(candidate => candidate.mapId === map.id)?.order ?? 'unknown'
}
export interface MapCardStatus { key: MapCardState; text: string; tone: LevelSetTone }
export function mapCardVersion(map: MapInfo): VersionDisplay {
  const release = map.latest_release
  const value = release?.tag_name || release?.version
  const hasTagSuffix = !!parseVersion(value)?.prereleaseLabel
  const showPrereleaseBadge = release?.apiPrerelease ?? (release?.prerelease && !hasTagSuffix) ?? false
  return versionDisplay(value, release?.prerelease, showPrereleaseBadge)
}
export function mapCardStatus(map: MapInfo, sets: readonly LevelSetInfo[], maps: readonly MapInfo[] = [map]): MapCardStatus {
  const key = mapCardState(map, sets, maps)
  return { key, text: MAP_CARD_STATE_TAGS[key], tone: MAP_CARD_STATE_TONES[key] }
}
export function mapCardSwitchTarget(map: MapInfo, sets: readonly LevelSetInfo[]): LevelSetInfo | undefined {
  if (map.enabled === false || map.release_history_only) return undefined
  return sets.find(set => !set.error && isMapSourceSwitch(set, map) && exactMapSourceMatches(set, map))
}

export type MapCardAction = 'install' | 'reinstall' | 'update' | 'refresh'
export function mapCardAction(map: MapInfo, sets: readonly LevelSetInfo[], maps: readonly MapInfo[] = [map]): MapCardAction {
  if (map.release_history_only || map.last_error || !map.latest_tag) return 'refresh'
  const state = mapCardState(map, sets, maps)
  return state === 'update_available' ? 'update' : state === 'latest' ? 'reinstall' : 'install'
}
export function mapCardActionLabel(map: MapInfo, sets: readonly LevelSetInfo[], maps: readonly MapInfo[] = [map]): string {
  if (map.latest_tag && !map.last_error && mapCardSwitchTarget(map, sets)) return 'mapVersion.switchSource'
  const state = mapCardState(map, sets, maps)
  if (state === 'ahead') return 'mapVersion.installThisVersion'
  if (state === 'unknown') return 'mapVersion.chooseThisVersion'
  const action = mapCardAction(map, sets, maps)
  return { install: 'common.action.install', reinstall: 'common.action.reinstall', update: 'common.action.update', refresh: 'common.action.refresh' }[action]
}
