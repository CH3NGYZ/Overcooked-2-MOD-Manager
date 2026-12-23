/**
 * MOD 和地图安装 / 管理页共用的列表可见性状态。
 *
 * 页面提供展示单元的状态；切换、计数、空态、折叠与批量操作共用同一份规则。
 */
import { computed, ref, watch, type ComputedRef, type Ref } from 'vue'
import type { StatusSummary, StatusTag } from '../statusTags.ts'
import {
  nextStatusKey,
  statusKeyMatches,
  visibilityCountLabel,
  visibilityEmptyText,
  type VisibilityTexts,
} from '../listVisibility.ts'

export function useListVisibility(
  query: Ref<string> | ComputedRef<string>,
  texts: VisibilityTexts,
) {
  const activeStatus = ref<string | null>(null)
  const searching = computed(() => query.value.trim().length > 0)
  const filtering = computed(() => searching.value || activeStatus.value !== null)

  function reconcileStatuses(keys: ComputedRef<readonly string[]>) {
    watch(keys, available => {
      if (activeStatus.value && !available.includes(activeStatus.value)) activeStatus.value = null
    })
  }

  function toggleStatus(key: string) {
    activeStatus.value = nextStatusKey(activeStatus.value, key)
  }
  function statusMatches(keys: readonly string[]) {
    return statusKeyMatches(activeStatus.value, keys)
  }

  /** 按卡片实际显示的文案 key 分桶：同为「未安装」的 Release/RAW 状态只显示一个筛选项。 */
  function fromCardTags<T>(cards: ComputedRef<readonly T[]>, tagsOf: (card: T) => readonly StatusTag[]) {
    const projection = computed(() => {
      const keysByCard = new Map<T, string[]>()
      const counts = new Map<string, StatusSummary>()
      for (const card of cards.value) {
        const keys = new Set<string>()
        for (const { text, tone } of tagsOf(card)) {
          if (keys.has(text)) continue
          keys.add(text)
          const entry = counts.get(text)
          if (entry) entry.count++
          else counts.set(text, { key: text, text, tone, count: 1 })
        }
        keysByCard.set(card, [...keys])
      }
      // Keep the same chip order as counts change or the user switches language.
      const summary = [...counts.values()].sort((a, b) => a.key.localeCompare(b.key))
      return { keysByCard, summary }
    })
    const summary = computed(() => projection.value.summary)
    reconcileStatuses(computed(() => summary.value.map(entry => entry.key)))
    const matches = (card: T) => activeStatus.value === null || statusMatches(projection.value.keysByCard.get(card) ?? [])
    return { summary, matches }
  }
  function countLabel(visible: number, total: number) {
    return visibilityCountLabel(filtering.value, visible, total)
  }
  function emptyText(hasItems: boolean, visible: number) {
    return visibilityEmptyText(
      {
        hasItems,
        visible,
        searching: searching.value,
        statusFiltering: activeStatus.value !== null,
      },
      texts,
    )
  }
  /** 筛选时强制全展开：命中项可能落在用户收起的分组里。 */
  const forceExpand = computed(() => filtering.value)
  /** 批量开关作用于全部项，筛选期间收起，避免误当成筛选范围。 */
  function showBulkSwitch(hasItems: boolean) {
    return hasItems && !filtering.value
  }
  /** 折叠事件在筛选期间不落库，清空后用户原本的折叠状态才不会丢。 */
  function ignoringCollapse() {
    return filtering.value
  }
  return {
    reconcileStatuses,
    activeStatus,
    searching,
    filtering,
    forceExpand,
    toggleStatus,
    statusMatches,
    fromCardTags,
    countLabel,
    emptyText,
    showBulkSwitch,
    ignoringCollapse,
  }
}
