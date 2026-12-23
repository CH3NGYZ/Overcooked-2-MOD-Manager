import { computed, shallowRef, watch, type Ref } from 'vue'
import { t } from '../i18n'
import { providerLabel } from '../providers'
import { selectedSource, type OnlineGroup } from '../onlineSourceGroups'
import type { Provider } from '../types'

export interface OnlineSourceChoice {
  id: string
  options: { value: string; label: string }[]
}

/** Browse state is scoped to this view. Only the explicit install path may write a binding. */
export function useOnlineSourceCards<T extends { id: string; provider: Provider; username: string; repository: string }>(
  groups: Ref<OnlineGroup<T>[]>, matches: (item: T) => boolean,
  name: (item: T) => string, version: (item: T) => string | undefined | null,
) {
  const choices = shallowRef(new Map<string, string>())
  const byId = computed(() => {
    const index = new Map<string, OnlineGroup<T>>()
    for (const group of groups.value) for (const item of group.members) index.set(item.id, group)
    return index
  })
  const selected = computed(() => groups.value.map(group => selectedSource(group, choices.value.get(group.key))))
  // Search still matches any member, but cards and status filters describe the selected source.
  const visible = computed(() => selected.value.filter(item => groupOf(item).members.some(matches)))
  function groupOf(item: T) { return byId.value.get(item.id)! }
  function selectSource(id: string) {
    const group = byId.value.get(id)
    if (!group) return
    if (choices.value.get(group.key) !== id) choices.value = new Map(choices.value).set(group.key, id)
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
  return { selected, visible, groupOf, selectSource, sourceChoice, followFocus }
}
