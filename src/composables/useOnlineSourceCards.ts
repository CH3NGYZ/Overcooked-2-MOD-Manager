import { computed, shallowRef, watch, type Ref } from 'vue'
import { t } from '../i18n'
import { providerLabel } from '../providers'
import { selectedSource, type OnlineGroup } from '../onlineSourceGroups'
import type { ReleaseSourceSelection } from '../releaseRefresh'
import type { Provider } from '../types'

export interface OnlineSourceChoice {
  id: string
  options: { value: string; label: string }[]
}

/** Browse state is scoped to this view. Only the explicit install path may write a binding. */
export function useOnlineSourceCards<T extends { id: string; provider: Provider; username: string; repository: string }>(
  groups: Ref<OnlineGroup<T>[]>, matches: (item: T) => boolean,
  name: (item: T) => string, version: (item: T) => string | undefined | null,
  fallbackSelection?: (group: OnlineGroup<T>) => ReleaseSourceSelection | undefined,
  fallbackAttempt?: (group: OnlineGroup<T>) => number | undefined,
) {
  const choices = shallowRef(new Map<string, { id: string; ignoredThrough: number }>())
  const byId = computed(() => {
    const index = new Map<string, OnlineGroup<T>>()
    for (const group of groups.value) for (const item of group.members) index.set(item.id, group)
    return index
  })
  function groupFallback(group: OnlineGroup<T>) {
    const result = fallbackSelection?.(group)
    const choice = choices.value.get(group.key)
    if (!result || result.attempt <= (choice?.ignoredThrough ?? 0) || !group.members.some(member => member.id === result.id)) return
    if (choice && choice.id !== result.id && !result.failedIds.includes(choice.id)
      && group.members.some(member => member.id === choice.id)) return
    return result
  }
  const selected = computed(() => groups.value.map(group =>
    selectedSource(group, groupFallback(group)?.id ?? choices.value.get(group.key)?.id)))
  // Search still matches any member, but cards and status filters describe the selected source.
  const visible = computed(() => selected.value.filter(item => groupOf(item).members.some(matches)))
  function groupOf(item: T) { return byId.value.get(item.id)! }
  function selectedFallback(id: string | null | undefined) {
    const group = id ? byId.value.get(id) : undefined
    return group && groupFallback(group)
  }
  function selectSource(id: string) {
    const group = byId.value.get(id)
    if (!group) return
    const previous = choices.value.get(group.key)
    // A manual choice supersedes both the pending chain and any previous result.
    const ignoredThrough = Math.max(fallbackAttempt?.(group) ?? 0, fallbackSelection?.(group)?.attempt ?? 0)
    if (previous?.id !== id || previous.ignoredThrough !== ignoredThrough) {
      choices.value = new Map(choices.value).set(group.key, { id, ignoredThrough })
    }
    return group.members.find(item => item.id === id)
  }
  function sourceChoice(item: T): OnlineSourceChoice | undefined {
    const group = groupOf(item)
    if (group.members.length < 2) return
    const options = group.members.map(member => {
      const installed = group.installed.includes(member) ? t('modsOnline.installedSource') : ''
      const label = [providerLabel(member.provider), installed, version(member) || '—', name(member),
        `${member.username}/${member.repository}`].filter(Boolean).join(' · ')
      return { value: member.id, label }
    })
    return { id: item.id, options }
  }
  /** A link can arrive before the catalog. Consume it once, without refreshing or overriding later manual choices. */
  function followFocus(highlight: Ref<string | null>, reveal: (item: T) => void) {
    let consumed: string | undefined
    watch([highlight, byId], ([id]) => {
      if (!id) { consumed = undefined; return }
      if (consumed === id) return
      const item = selectSource(id)
      if (item) { consumed = id; reveal(item) }
    }, { immediate: true })
  }
  /** Follow only a new result for the failed source shown in the drawer. */
  function followFallback(detailId: Ref<string | null | undefined>, reveal: (id: string) => void) {
    watch(() => {
      const id = detailId.value
      const result = selectedFallback(id)
      return id && result?.failedIds.includes(id) ? result : undefined
    }, result => { if (result) reveal(result.id) })
  }
  return { selected, visible, groupOf, selectSource, sourceChoice, followFocus, selectedFallback, followFallback }
}
