import { ref, watch } from 'vue'

type OnlineSortMode = 'time' | 'name'

// Bump this version when a release should reset both pages to their default.
const SORT_PREFERENCE_VERSION = 1

export function useOnlineSortMode(page: 'maps' | 'mods') {
  const key = `oc2-online-sort-${page}-v${SORT_PREFERENCE_VERSION}`
  const mode = ref<OnlineSortMode>('time')
  try {
    if (globalThis.localStorage?.getItem(key) === 'name') mode.value = 'name'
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
