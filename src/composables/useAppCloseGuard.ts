import { onBeforeUnmount, onMounted, shallowRef } from 'vue'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  appUpdateBlocksOperations, appUpdateExitInProgress, appUpdateState, beginAppUpdateExit, canExitForAppUpdate,
  finishAppUpdateExit, recordExitRecovery, type UpdateExitAction,
} from '../appUpdateState'
import { useModChanges } from '../modChanges/store'
import { isChangePlanLocked } from '../modChanges/workflow'
import { backendMessageOf, backendPayloadOf } from '../locale/backend'
import { locale } from '../i18n'
import { isTauri } from '../runtime'
import { api } from '../services/tauri'
import { useNotify } from '../useNotify'

interface PageCloseGuard {
  requestLeave: (exitingApp?: boolean) => Promise<boolean>
  blocked: (exitingApp?: boolean) => boolean
}

const pageGuards: PageCloseGuard[] = []

// Closing the entire application is never a bypass back to the outdated UI.
export const appCloseBlocked = (exitingApp = false) => (exitingApp ? appUpdateExitInProgress() : appUpdateBlocksOperations())
  || isChangePlanLocked(useModChanges().state.value?.phase)

/** Route transitions can briefly overlap page lifetimes. The newest mounted
 * page owns confirmation; removing an older registration must not remove it. */
export function registerPageLeaveGuard(guard: PageCloseGuard): () => void {
  pageGuards.push(guard)
  return () => {
    const index = pageGuards.indexOf(guard)
    if (index >= 0) pageGuards.splice(index, 1)
  }
}

/** App owns the only native close listener, including routes without a draft.
 * Native exit restores pending map files; failure keeps this listener alive. */
export function useAppCloseGuard() {
  const message = useNotify()
  const confirmingClose = shallowRef(false)
  let disposed = false
  let closing = false
  const unlisten: (() => void)[] = []

  function registerUnlisten(stop: () => void) {
    if (disposed) stop()
    else unlisten.push(stop)
  }

  async function requestExit(action: UpdateExitAction = 'quit') {
    if (disposed || closing || appCloseBlocked(true)) return
    if (action !== 'quit' && !canExitForAppUpdate(action)) return
    const previousStage = appUpdateState.stage
    const chosenUpdate = appUpdateState.update
    const guard = pageGuards.at(-1)
    if (guard?.blocked(true)) return
    closing = true
    let started = false
    try {
      if (guard) {
        confirmingClose.value = true
        if (!await guard.requestLeave(true)) return
      }
      confirmingClose.value = false
      // A route change, save or transaction may start during confirmation.
      if (disposed || appCloseBlocked(true) || guard !== pageGuards.at(-1) || guard?.blocked(true)) return
      if (action === 'quit') {
        await api.exitApp()
        return
      }
      if (previousStage !== appUpdateState.stage || chosenUpdate !== appUpdateState.update || !beginAppUpdateExit(action)) return
      started = true
      if (action === 'website') await api.openAppUpdateWebsiteAndExit()
      else await api.applyStagedAppUpdate(locale.value)
      finishAppUpdateExit(previousStage)
    } catch (reason) {
      if (started) {
        const failure = reason || (action === 'apply' ? 'update.installFailed' : 'update.pageOpenFailed')
        finishAppUpdateExit(previousStage, failure, backendPayloadOf(failure)?.tag)
      } else if (!disposed) {
        if (action === 'quit' && recordExitRecovery(reason, backendPayloadOf(reason)?.tag)) return
        message.error(backendMessageOf(reason))
      }
    } finally {
      confirmingClose.value = false
      closing = false
    }
  }

  async function updateExit(action: UpdateExitAction) {
    if (isTauri()) await requestExit(action)
  }

  async function listenForClose() {
    if (!isTauri()) return
    try {
      await Promise.all([
        getCurrentWindow().onCloseRequested(async event => {
          event.preventDefault()
          await requestExit()
        }).then(registerUnlisten),
        listen('app-quit-requested', () => { void requestExit() }).then(registerUnlisten),
      ])
    } catch (reason) {
      if (!disposed) message.error(backendMessageOf(reason))
    }
  }

  onMounted(() => { void listenForClose() })
  onBeforeUnmount(() => {
    disposed = true
    unlisten.splice(0).forEach(stop => stop())
  })
  return { updateExit, confirmingClose }
}
