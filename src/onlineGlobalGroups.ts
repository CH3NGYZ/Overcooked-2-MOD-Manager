import type { SourceGroupSource } from './composables/useSourceGroupTree'
import { compareVersionTimes, type OnlineVersionTime } from './onlineReleaseTime.ts'

export interface OnlineGlobalGroup<T> {
  sourceId: string
  sourceLabel: string
  flat: boolean
  key: string
  label: string
  items: T[]
  time: OnlineVersionTime | null
  order: number
}

/** Flatten source buckets only for the time-sorted view; source identity remains on each group. */
export function sortSourceGroupsByTime<T>(
  tree: readonly SourceGroupSource<T>[],
  itemTime: (item: T) => OnlineVersionTime | null,
): OnlineGlobalGroup<T>[] {
  let order = 0
  return tree.flatMap(node => node.groups.map(group => {
    const timeByItem = group.items.map(item => ({ item, time: itemTime(item) }))
    const time = timeByItem.reduce<OnlineVersionTime | null>((latest, current) => {
      if (current.time && (!latest || current.time.timestamp > latest.timestamp)) return current.time
      return latest
    }, null)
    return {
      sourceId: node.id,
      sourceLabel: node.label,
      flat: node.flat,
      key: group.key,
      label: group.label,
      items: timeByItem.sort((left, right) => compareVersionTimes(left.time, right.time))
        .map(({ item }) => item),
      time,
      order: order++,
    }
  })).sort((left, right) => compareVersionTimes(left.time, right.time) || left.order - right.order)
}
