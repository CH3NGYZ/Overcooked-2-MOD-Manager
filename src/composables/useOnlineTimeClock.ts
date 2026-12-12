import { onMounted, onUnmounted, readonly, ref } from 'vue'

const now = ref(Date.now())
let users = 0
let timer: ReturnType<typeof setInterval> | undefined

function syncClock() {
  now.value = Date.now()
}

function onVisibilityChange() {
  if (document.visibilityState === 'visible') syncClock()
}

export function useOnlineTimeClock() {
  onMounted(() => {
    users += 1
    if (users !== 1) return
    syncClock()
    timer = setInterval(syncClock, 60_000)
    document.addEventListener('visibilitychange', onVisibilityChange)
  })

  onUnmounted(() => {
    users = Math.max(0, users - 1)
    if (users !== 0) return
    if (timer) clearInterval(timer)
    timer = undefined
    document.removeEventListener('visibilitychange', onVisibilityChange)
  })

  return readonly(now)
}
