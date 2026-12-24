import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { compileScript, parse } from '@vue/compiler-sfc'
import { createRenderer, h } from 'vue'
import { i18n } from '../src/locale/index.ts'
import { locale } from '../src/locale/state.ts'
import { LOCALE_CODES } from '../src/locale/types.ts'

// Render all three production templates and use the real service, formatter and locale catalog.
// Replace native transport, visual leaves (portal/progress/icon) and the DOM renderer.
registerHooks({
  resolve(specifier, context, next) {
    if ((specifier === 'naive-ui' || specifier === '@vicons/ionicons5') && context.parentURL?.endsWith('.vue')) {
      return { url: 'preferred-ip:visuals', shortCircuit: true }
    }
    if (context.parentURL === 'preferred-ip:visuals') return next(specifier, { ...context, parentURL: import.meta.url })
    if (specifier.startsWith('.') && !/\.(?:[cm]?[jt]s|vue)$/.test(specifier)) {
      try { return next(`${specifier}.ts`, context) } catch { /* regular resolution */ }
    }
    return next(specifier, context)
  },
  load(url, context, next) {
    if (url === 'preferred-ip:visuals') return { format: 'module', shortCircuit: true, source: `
      import { h } from 'vue'
      export const NPopover = (props, { slots }) => [slots.trigger(), props.show ? slots.default() : null]
      export const NButton = (props, { slots }) => h('button', props, slots.default())
      export const NProgress = props => h('progress', props)
      export const SpeedometerOutline = props => h('svg', props)
    ` }
    if (/\/src\/components\/(PreferredIpStatus|TitleBarStatusPopover|TitleBarProgressTable)\.vue$/.test(url)) {
      const { descriptor } = parse(readFileSync(new URL(url), 'utf8'), { filename: url })
      return { format: 'module-typescript', shortCircuit: true,
        source: compileScript(descriptor, { id: url, inlineTemplate: true }).content }
    }
    return next(url, context)
  },
})

const { default: PreferredIpStatus } = await import('../src/components/PreferredIpStatus.vue')
const renderer = createRenderer({
  createElement: tag => ({ tag, props: {}, children: [], focus() {} }),
  createText: text => ({ text }), createComment: () => ({}),
  patchProp: (node, key, _, value) => { node.props[key] = value },
  insert(node, parent, anchor) {
    if (node.parent) node.parent.children.splice(node.parent.children.indexOf(node), 1)
    node.parent = parent
    const index = parent.children.indexOf(anchor)
    parent.children.splice(index < 0 ? parent.children.length : index, 0, node)
  },
  remove(node) { node.parent.children.splice(node.parent.children.indexOf(node), 1) },
  setText: (node, text) => { node.text = text },
  setElementText(node, text) { node.text = text; node.children = [] },
  parentNode: node => node.parent,
  nextSibling: node => node.parent?.children[node.parent.children.indexOf(node) + 1] ?? null,
})
const collect = (node, predicate) => [
  ...(predicate(node) ? [node] : []), ...(node.children?.flatMap(child => collect(child, predicate)) ?? []),
]
const text = node => node.text ?? node.children?.map(text).join('') ?? ''
const settle = () => new Promise(resolve => setImmediate(resolve))
const snapshot = (generation, patch = {}) => ({
  generation, configured: true, canRestart: true, running: false, completed: 0, total: 0, speeds: [], ...patch,
})
const listenCall = ['plugin:event|listen', 'preferred-ip-status']
const fetchCall = ['get_preferred_ip_status', undefined]
const restartCall = ['restart_preferred_ip_benchmark', undefined]
const failureCall = ['record_ipc_failure', undefined]
const unlistenCall = ['plugin:event|unlisten', 'preferred-ip-status']

function mounted(t) {
  const listening = Promise.withResolvers()
  const reading = Promise.withResolvers()
  const calls = []
  const restarts = []
  const previousLocale = locale.value
  locale.value = 'en'
  let callback
  const window = globalThis.window = {
    __TAURI_INTERNALS__: {
      metadata: {},
      transformCallback(handler) { callback = handler; return 7 },
      invoke(command, args) {
        calls.push([command, args?.event])
        if (command === listenCall[0]) return listening.promise
        if (command === fetchCall[0]) return reading.promise
        if (command === restartCall[0]) {
          assert.deepEqual(args, {})
          const request = Promise.withResolvers()
          restarts.push(request)
          return request.promise
        }
        if (command === failureCall[0]) return Promise.resolve()
        if (command === unlistenCall[0]) assert.equal(args.eventId, 42)
        else assert.fail(`Unexpected IPC: ${command}`)
        return Promise.resolve()
      },
    },
    __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener() {} },
  }
  const root = { children: [] }
  const app = renderer.createApp({ render: () => h(PreferredIpStatus) })
  app.mount(root)
  let active = true
  function unmount() {
    if (active) app.unmount()
    active = false
  }
  t.after(() => { unmount(); locale.value = previousLocale; if (globalThis.window === window) delete globalThis.window })
  return {
    root, calls, restarts, unmount,
    button: () => collect(root, node => node.props?.['data-testid'] === 'preferred-ip-status')[0],
    restartButton: () => collect(root, node => node.tag === 'button' && node.props['data-testid'] === 'preferred-ip-restart')[0],
    rows: () => collect(root, node => node.tag === 'tr').slice(0, 2).map(row => row.children.map(text)),
    speeds: () => collect(root, node => node.tag === 'li').map(text),
    percent: () => collect(root, node => node.props?.role === 'progressbar')[0]?.props['aria-valuenow'],
    registered: () => listening.resolve(42), resolve: reading.resolve,
    emit: payload => callback({ event: 'preferred-ip-status', id: 42, payload }),
  }
}

test('real benchmark popover shows up to ten anonymous, descending speed rows and ignores stale updates', async t => {
  const ui = mounted(t)
  assert.equal(ui.button(), undefined)
  assert.deepEqual(ui.calls, [listenCall])
  ui.registered()
  await settle()
  assert.deepEqual(ui.calls, [listenCall, fetchCall])

  const speeds = [...Array.from({ length: 12 }, (_, index) => (index + 1) * 1024), '192.0.2.80']
  ui.emit(snapshot(2, { running: true, completed: 2, total: 5, speeds, ip: '192.0.2.80', host: 'hidden.example.test' }))
  ui.resolve(snapshot(1, { configured: false }))
  await settle()
  const button = ui.button()
  assert.equal(button.props['aria-label'], 'Proxy speed test')
  assert.match(button.props.class, /\bactivity\b/)
  assert.equal(text(button), '')
  await button.props.onClick()
  assert.deepEqual(ui.rows(), [['Status', 'Testing'], ['Progress', '2/5']])
  assert.deepEqual(ui.speeds(), Array.from({ length: 10 }, (_, index) => `${12 - index} KB/s`))
  assert.equal(ui.percent(), 40)
  assert.equal(speeds[0], 1024)
  assert.doesNotMatch(text(ui.root), /192\.0\.2\.80|hidden\.example\.test/)

  ui.emit(snapshot(1, { configured: false }))
  await settle()
  assert.equal(ui.percent(), 40)
  ui.emit(snapshot(3, { completed: 5, total: 5, speeds: [1024] }))
  await settle()
  assert.deepEqual(ui.rows(), [['Status', 'Complete'], ['Progress', '5/5']])
  assert.deepEqual(ui.speeds(), ['1 KB/s'])
  assert.equal(ui.percent(), 100)
  locale.value = 'zh-CN'
  await settle()
  assert.equal(ui.button().props['aria-label'], '代理测速')
  assert.equal(text(ui.restartButton()), '重新测速')
  assert.deepEqual(ui.rows()[0], ['状态', '测速完成'])

  ui.emit(snapshot(4, { configured: false }))
  await settle()
  assert.equal(ui.button(), undefined)
  assert.deepEqual(ui.rows(), [])
  ui.unmount()
  assert.deepEqual(ui.calls, [listenCall, fetchCall, unlistenCall])
})

test('the initial configured snapshot shows idle and empty results without an event', async t => {
  const ui = mounted(t)
  ui.registered()
  ui.resolve(snapshot(1))
  await settle()
  await ui.button().props.onClick()
  assert.deepEqual(ui.rows(), [['Status', 'Idle'], ['Progress', '0/0']])
  assert.deepEqual(ui.speeds(), [])
  assert.match(text(ui.root), /Top speeds—/)
  assert.equal(ui.percent(), 0)
})

test('retest replaces a running round through IPC without changing progress before the status event', async t => {
  const ui = mounted(t)
  ui.registered()
  ui.resolve(snapshot(1, { running: true, completed: 2, total: 5, speeds: [1024] }))
  await settle()
  assert.equal(ui.restartButton(), undefined)
  await ui.button().props.onClick()

  const button = ui.restartButton()
  assert.equal(text(button), 'Retest speed')
  assert.equal(button.props.disabled, false)
  const pending = button.props.onClick()
  void button.props.onClick()
  await settle()
  assert.deepEqual(ui.calls, [listenCall, fetchCall, restartCall])
  assert.equal(button.props['aria-disabled'], true)
  assert.equal(button.props.loading, true)
  assert.deepEqual(ui.rows(), [['Status', 'Testing'], ['Progress', '2/5']])
  assert.deepEqual(ui.speeds(), ['1 KB/s'])

  ui.restarts[0].resolve()
  await pending
  await settle()
  assert.equal(button.props['aria-disabled'], undefined)
  assert.equal(button.props.disabled, false)
  assert.equal(ui.percent(), 40)

  ui.emit(snapshot(2, { running: true, total: 5 }))
  await settle()
  assert.deepEqual(ui.rows(), [['Status', 'Testing'], ['Progress', '0/5']])
  assert.deepEqual(ui.speeds(), [])
  assert.equal(ui.percent(), 0)
  assert.deepEqual(ui.calls, [listenCall, fetchCall, restartCall])
})

test('unavailable snapshots block retest and a rejected request lets the user try again', async t => {
  const ui = mounted(t)
  ui.registered()
  ui.resolve(snapshot(1, { canRestart: undefined }))
  await settle()
  await ui.button().props.onClick()
  const button = ui.restartButton()
  assert.equal(button.props.disabled, true)
  void button.props.onClick()

  ui.emit(snapshot(2, { canRestart: false }))
  await settle()
  assert.equal(button.props.disabled, true)
  void button.props.onClick()
  assert.deepEqual(ui.calls, [listenCall, fetchCall])

  ui.emit(snapshot(3))
  await settle()
  assert.equal(button.props.disabled, false)
  const failed = button.props.onClick()
  ui.restarts[0].reject(new Error('restart failed'))
  await failed
  await settle()
  assert.equal(button.props['aria-disabled'], undefined)
  assert.equal(button.props.disabled, false)
  const retry = button.props.onClick()
  ui.restarts[1].resolve()
  await retry
  assert.deepEqual(ui.calls, [listenCall, fetchCall, restartCall, failureCall, restartCall])

  ui.emit(snapshot(4, { configured: false, canRestart: false }))
  await settle()
  assert.equal(ui.restartButton(), undefined)
})

test('unmounting during event registration releases the late listener without fetching', async t => {
  const ui = mounted(t)
  ui.unmount()
  ui.registered()
  ui.emit(snapshot(1))
  await settle()
  assert.deepEqual(ui.calls, [listenCall, unlistenCall])
  assert.equal(ui.button(), undefined)
})

test('the titlebar puts the benchmark between map optimization and recycle bin, with all locale keys', () => {
  const titlebar = readFileSync(new URL('../src/components/AppTitleBar.vue', import.meta.url), 'utf8')
  assert.match(titlebar, /<LevelCompressionStatus\b[^>]*\/>\s*<PreferredIpStatus\s*\/>\s*<RecycleBinStatus\s*\/>/)
  for (const code of LOCALE_CODES) {
    for (const key of ['title', 'state', 'progress', 'topSpeeds', 'idle', 'running', 'complete', 'restart']) {
      assert.ok(i18n.global.te(`proxy.benchmark.${key}`, code), `${code}: ${key}`)
    }
  }
})
