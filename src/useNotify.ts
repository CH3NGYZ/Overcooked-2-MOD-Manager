/**
 * 全应用统一的通知入口。
 *
 * 直接 `useMessage()` 的话，每条提示都吃 `n-message-provider` 的全局
 * `duration`（3000ms）。带完整路径的错误动辄上百字符，3 秒读不完。
 *
 * 字符串先经过唯一后端翻译链，再按可见文案估算停留时长；长内容自动
 * 加关闭按钮并悬停暂停。VNode/渲染函数原样交给 Naive UI。
 *
 * 用法与 `useMessage()` 完全一致（`notify.success(text)`），所以各组件
 * 只需把 `useMessage` 换成 `useNotify`。显式传 `{ duration }` 时以调用方
 * 为准 —— 少数需要「不自动消失」的场景仍可覆盖。
 */
import { useMessage } from 'naive-ui'
import type { MessageApi, MessageOptions, MessageReactive } from 'naive-ui'
import { messageDuration, messageNeedsCloseButton } from './notifyDuration'
import { gameOperationNotice } from './composables/useGameOperationGate'
import { translateBackendMessage } from './locale/backend'
import { isTauri } from './runtime'
import { invoke } from './services/invoke'

type Content = Parameters<MessageApi['success']>[0]
type Submission = 'accepted' | 'unavailable' | 'failed' | 'indeterminate'
type OrdinaryKind = 'info' | 'success' | 'warning' | 'error'
type OrdinaryMessage = (content: Content, options?: MessageOptions) => MessageReactive | undefined

/** 把内容与调用方选项合成为最终的 Naive 选项。 */
function withReadableDuration(content: Content, options?: MessageOptions): MessageOptions {
  const duration = options?.duration ?? messageDuration(content)
  return {
    // 长提示悬停暂停：用户读到一半把鼠标放上去，倒计时就停住
    keepAliveOnHover: true,
    ...options,
    // closable 只在调用方没显式指定时才按长度推断
    closable: options?.closable ?? messageNeedsCloseButton(content),
    ...(duration === undefined ? {} : { duration }),
  }
}

export interface Notify {
  create: (content: Content, options?: MessageOptions) => MessageReactive
  info: OrdinaryMessage
  success: OrdinaryMessage
  warning: OrdinaryMessage
  error: OrdinaryMessage
  loading: (content: Content, options?: MessageOptions) => MessageReactive
  destroyAll: () => void
}

/**
 * 取统一通知入口。
 *
 * 必须仍从 `useMessage()` 取底层 API：它依赖 `n-message-provider`
 * 的注入，脱离组件上下文（setup 之外）调用会失败。
 */
export function useNotify(): Notify {
  const message = useMessage()
  function show(kind: 'create' | 'loading', content: Content, options?: MessageOptions): MessageReactive
  function show(kind: OrdinaryKind, content: Content, options?: MessageOptions): MessageReactive | undefined
  function show(kind: OrdinaryKind | 'create' | 'loading', content: Content, options?: MessageOptions): MessageReactive | undefined {
    const text = typeof content === 'string' ? translateBackendMessage(content) : content
    // A process can start after the click check, even in a contextualized error.
    if (kind === 'error' && typeof text === 'string'
      && text.includes(translateBackendMessage('game.running'))) gameOperationNotice.value = true
    const showInApp = () => message[kind](text, kind === 'loading'
      ? { duration: 0, ...options } : withReadableDuration(text, options))
    if (kind === 'create' || kind === 'loading' || options || typeof text !== 'string' || !isTauri()) {
      return showInApp()
    }
    void invoke<Submission>('show_system_notification', { body: text }).then(
      result => {
        if (result === 'unavailable' || result === 'failed') showInApp()
      },
      // A rejected IPC does not prove the system never accepted the notification.
      () => console.warn('System notification result unavailable'),
    )
  }
  /*
   * loading 不按长度算时长：它表示「进行中」，由调用方拿返回的句柄
   * 自己 destroy。传了 duration 反而会中途消失。
   */
  return {
    create: (content, options) => show('create', content, options),
    info: (content, options) => show('info', content, options),
    success: (content, options) => show('success', content, options),
    warning: (content, options) => show('warning', content, options),
    error: (content, options) => show('error', content, options),
    loading: (content, options) => show('loading', content, options),
    destroyAll: () => message.destroyAll(),
  }
}
