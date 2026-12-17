import { ref, watch } from 'vue'

type OnlineSortMode = 'time' | 'name'

// Bump this version when a release should reset both pages to their default.
const SORT_PREFERENCE_VERSION = 2

export function useOnlineSortMode(page: 'maps' | 'mods') {
  const key = `oc2-online-sort-${page}-v${SORT_PREFERENCE_VERSION}`
  const mode = ref<OnlineSortMode>(page === 'mods' ? 'name' : 'time')
  try {
    const saved = globalThis.localStorage?.getItem(key)
    if (saved === 'name' || saved === 'time') mode.value = saved
  } catch {
    // Unavailable storage must not prevent opening the page.
  }
  watch(mode, (value) => {
    try {
      globalThis.localStorage?.setItem(key, value)
    } catch {
      // Keep the selection for this visit even if it cannot be saved.
    }
  }, { flush: 'sync' })
  return mode
}
