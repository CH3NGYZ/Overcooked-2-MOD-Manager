import type { MapInfo } from './types'

export type MapSortMode = 'name' | 'upload-time'

export function sortMapTreeEntries<T extends { sourceId: string; group: string; groupLabel: string; item: MapInfo }>(
  entries: readonly T[],
  mapName: (map: MapInfo) => string,
): T[] {
  const sourceOrder = new Map<string, number>()
  const groupOrder = new Map<string, number>()
  const sortable = entries.map((entry, index) => {
    const sourceId = entry.sourceId
    if (!sourceOrder.has(sourceId)) sourceOrder.set(sourceId, sourceOrder.size)

    const groupKey = JSON.stringify([sourceId, entry.group.trim().toLowerCase()])
    if (!groupOrder.has(groupKey)) groupOrder.set(groupKey, index)
    return { entry, index, sourceId, groupKey }
  })

  return sortable
    .sort((left, right) => {
      const sourceOrderDifference = sourceOrder.get(left.sourceId)! - sourceOrder.get(right.sourceId)!
      if (sourceOrderDifference !== 0) return sourceOrderDifference

      if (left.groupKey !== right.groupKey) {
        const groupLabelOrder = left.entry.groupLabel.localeCompare(right.entry.groupLabel, undefined, { numeric: true, sensitivity: 'base' })
        if (groupLabelOrder !== 0) return groupLabelOrder
        const rawGroupOrder = left.entry.group.localeCompare(right.entry.group, undefined, { numeric: true, sensitivity: 'base' })
        return rawGroupOrder || groupOrder.get(left.groupKey)! - groupOrder.get(right.groupKey)!
      }

      const nameOrder = mapName(left.entry.item).localeCompare(mapName(right.entry.item), undefined, { numeric: true, sensitivity: 'base' })
      return nameOrder || left.index - right.index
    })
    .map(({ entry }) => entry)
}
