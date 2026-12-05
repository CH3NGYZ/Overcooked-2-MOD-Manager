import type { MapInfo } from './types'
import { assetMatches } from './repositoryAssets.ts'

export type MapSortMode = 'name' | 'upload-time'

export function latestMapZipUploadTime(map: Pick<MapInfo, 'cached_releases' | 'asset_rules'>): number | null {
  let latest: number | null = null

  for (const release of map.cached_releases ?? []) {
    for (const asset of release.assets) {
      if (!asset.name.toLocaleLowerCase().endsWith('.zip')) continue
      if (map.asset_rules?.length && !map.asset_rules.some(rule => assetMatches(asset.name, rule))) continue
      if (!asset.created_at) continue

      const timestamp = Date.parse(asset.created_at)
      if (!Number.isFinite(timestamp)) continue
      latest = latest === null ? timestamp : Math.max(latest, timestamp)
    }
  }

  return latest
}

export function sortMapTreeEntries<T extends { sourceId: string; group: string; groupLabel: string; item: MapInfo }>(
  entries: readonly T[],
  mode: MapSortMode,
  mapName: (map: MapInfo) => string,
): T[] {
  const sourceOrder = new Map<string, number>()
  const groups = new Map<string, { firstIndex: number; uploadTime: number | null }>()
  const sortable = entries.map((entry, index) => {
    const sourceId = entry.sourceId
    if (!sourceOrder.has(sourceId)) sourceOrder.set(sourceId, sourceOrder.size)

    const groupKey = JSON.stringify([sourceId, entry.group.trim().toLowerCase()])
    let group = groups.get(groupKey)
    if (!group) {
      group = { firstIndex: index, uploadTime: null }
      groups.set(groupKey, group)
    }

    const uploadTime = latestMapZipUploadTime(entry.item)
    if (uploadTime !== null) {
      group.uploadTime = group.uploadTime === null ? uploadTime : Math.max(group.uploadTime, uploadTime)
    }

    return { entry, index, sourceId, groupKey, uploadTime }
  })

  return sortable
    .sort((left, right) => {
      const sourceOrderDifference = sourceOrder.get(left.sourceId)! - sourceOrder.get(right.sourceId)!
      if (sourceOrderDifference !== 0) return sourceOrderDifference

      if (left.groupKey !== right.groupKey) {
        if (mode === 'upload-time') {
          const leftTime = groups.get(left.groupKey)!.uploadTime
          const rightTime = groups.get(right.groupKey)!.uploadTime
          if (leftTime === null && rightTime !== null) return 1
          if (rightTime === null && leftTime !== null) return -1
          if (leftTime !== null && rightTime !== null && leftTime !== rightTime) return rightTime - leftTime
        } else {
          const groupLabelOrder = left.entry.groupLabel.localeCompare(right.entry.groupLabel, undefined, { numeric: true, sensitivity: 'base' })
          if (groupLabelOrder !== 0) return groupLabelOrder
          const groupOrder = left.entry.group.localeCompare(right.entry.group, undefined, { numeric: true, sensitivity: 'base' })
          if (groupOrder !== 0) return groupOrder
        }

        return groups.get(left.groupKey)!.firstIndex - groups.get(right.groupKey)!.firstIndex
      }

      if (mode === 'upload-time' && left.uploadTime !== right.uploadTime) {
        if (left.uploadTime === null) return 1
        if (right.uploadTime === null) return -1
        return right.uploadTime - left.uploadTime
      }

      if (mode === 'name') {
        const nameOrder = mapName(left.entry.item).localeCompare(mapName(right.entry.item), undefined, { numeric: true, sensitivity: 'base' })
        if (nameOrder !== 0) return nameOrder
      }

      return left.index - right.index
    })
    .map(({ entry }) => entry)
}
