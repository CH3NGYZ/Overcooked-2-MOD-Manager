import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { effectScope, ref } from 'vue'
import { createRefreshState, setRefreshSchedulingPaused } from '../src/refreshState.ts'
import { runSourceReleaseRefresh } from '../src/releaseRefresh.ts'

const boundary = globalThis.__diyReleaseRefreshTest = { api: {} }
registerHooks({
  resolve(specifier, context, next) {
    return next(['../services/tauri', '../modChanges/store', './useModRepositoryRefresh'].includes(specifier) ? `${specifier}.ts` : specifier, context)
  },
  load(url, context, next) {
    if (url.endsWith('/src/services/tauri.ts')) {
      return { format: 'module', shortCircuit: true, source: 'export const api = globalThis.__diyReleaseRefreshTest.api' }
    }
    if (url.endsWith('/src/modChanges/store.ts')) {
      return { format: 'module', shortCircuit: true, source: 'export const markModChangesApplied = () => {}' }
    }
    if (url.endsWith('/src/composables/useModRepositoryRefresh.ts')) {
      return { format: 'module', shortCircuit: true, source: 'export const useModRepositoryRefresh = () => globalThis.__diyReleaseRefreshTest.scheduler' }
    }
    return next(url, context)
  },
})
const { useDiyMaintenance } = await import('../src/composables/useDiyMaintenance.ts')

const missing = 'tools.diyReleaseCacheMissing'
const preview = { revision: 'ready-after-refresh', game_running: false }
const settle = () => new Promise(resolve => setImmediate(resolve))
const deferred = () => Promise.withResolvers()

function mount(suite, responses, refresh = async () => []) {
  const calls = []
  const state = createRefreshState(4)
  boundary.api.inspectDiyMaintenance = async repair => {
    calls.push(['inspect', repair])
    assert.ok(responses.length, 'unexpected inspection')
    const response = responses.shift()
    if (typeof response === 'function') return response()
    if (response === preview) return response
    throw response
  }
  boundary.scheduler = {
    anyRefreshing: state.anyRefreshing,
    whenIdle: state.whenIdle,
    async refreshEverything(options) {
      calls.push(['refresh', options])
      assert.equal(state.anyRefreshing.value, false, 'must reuse in-flight work before throttling another batch')
      return refresh()
    },
  }
  const mode = ref(null)
  const scope = effectScope()
  suite.after(() => scope.stop())
  const dialog = scope.run(() => useDiyMaintenance(mode))
  return { calls, state, mode, dialog, scope }
}

const inspect = ['inspect', true]
const force = ['refresh', { force: true }]

test('an idle scheduler forces one full refresh before retrying a missing Release', async suite => {
  const batch = deferred()
  const finalInspection = deferred()
  const { mode, calls, dialog } = mount(suite, [new Error(`${missing}?repo=DIY`), () => finalInspection.promise], () => batch.promise)
  mode.value = 'repair'
  await settle()
  assert.deepEqual(calls, [inspect, force])
  assert.equal(dialog.inspecting.value, true)
  assert.equal(dialog.refreshingReleases.value, true)
  assert.equal(dialog.error.value, null)
  batch.resolve([])
  await settle()
  assert.deepEqual(calls, [inspect, force, inspect])
  assert.equal(dialog.refreshingReleases.value, true)
  finalInspection.resolve(preview)
  await settle()
  assert.equal(dialog.preview.value, preview)
  assert.equal(dialog.inspecting.value, false)
  assert.equal(dialog.refreshingReleases.value, false)
})

test('an in-flight batch is awaited through source preparation, releases and finalization', async suite => {
  const { calls, state, mode, dialog } = mount(suite, [{ tag: missing }, preview])
  const sources = deferred()
  const release = deferred()
  const finalized = deferred()
  const batch = runSourceReleaseRefresh({
    state, trigger: 'full', prepare: () => sources.promise,
    refresh: () => state.runBatch({
      trigger: 'single', items: ['left'], idOf: id => id,
      worker: () => release.promise, finalize: () => finalized.promise,
    }),
  })
  mode.value = 'repair'
  await settle()
  assert.equal(dialog.refreshingReleases.value, true)
  assert.deepEqual(calls, [inspect])
  sources.resolve([])
  await settle()
  assert.deepEqual(calls, [inspect])
  release.resolve(null)
  await settle()
  assert.deepEqual(calls, [inspect])
  finalized.resolve()
  await batch
  await settle()
  assert.deepEqual(calls, [inspect, inspect])
  assert.equal(dialog.preview.value, preview)
})

test('a batch ending before the first inspection rejects is still reused', async suite => {
  const firstInspection = deferred()
  const { calls, state, mode, dialog } = mount(suite, [() => firstInspection.promise, preview])
  state.setItemFlag('in-progress', true)
  mode.value = 'repair'
  assert.deepEqual(calls, [inspect])
  state.setItemFlag('in-progress', false)
  firstInspection.reject(missing)
  await settle()
  assert.deepEqual(calls, [inspect, inspect])
  assert.equal(dialog.preview.value, preview)
})

test('if the existing batch did not resolve the missing Release, one force pass is the limit', async suite => {
  const { calls, state, mode, dialog } = mount(suite, [missing, missing, missing])
  state.setItemFlag('in-progress', true)
  mode.value = 'repair'
  await settle()
  assert.deepEqual(calls, [inspect])
  state.setItemFlag('in-progress', false)
  await settle()
  assert.deepEqual(calls, [inspect, inspect, force, inspect])
  assert.equal(dialog.error.value.reason, missing)
  assert.equal(dialog.refreshingReleases.value, false)
})

test('a new external batch during the reinspection is reused before forcing', async suite => {
  const retryInspection = deferred()
  const { calls, state, mode, dialog } = mount(suite, [missing, () => retryInspection.promise, preview])
  state.setItemFlag('first-batch', true)
  mode.value = 'repair'
  await settle()
  state.setItemFlag('first-batch', false)
  await settle()
  assert.deepEqual(calls, [inspect, inspect])
  state.setItemFlag('second-batch', true)
  retryInspection.reject(missing)
  await settle()
  assert.deepEqual(calls, [inspect, inspect])
  state.setItemFlag('second-batch', false)
  await settle()
  assert.deepEqual(calls, [inspect, inspect, inspect])
  assert.equal(dialog.preview.value, preview)
})

test('only a matching repair inspection error may start refresh', async suite => {
  const { calls, mode, dialog } = mount(suite, [missing, 'modChanges.missingMetadata', 'source.noInstallableRelease'])
  mode.value = 'backup'
  await settle()
  assert.equal(dialog.error.value.reason, missing)
  mode.value = 'repair'
  await settle()
  assert.equal(dialog.error.value.reason, 'modChanges.missingMetadata')
  await dialog.inspect()
  assert.equal(dialog.error.value.reason, 'source.noInstallableRelease')
  assert.deepEqual(calls, [['inspect', false], inspect, inspect])
})

test('a non-missing result after the existing batch does not cause a forced refresh', async suite => {
  const { calls, state, mode, dialog } = mount(suite, [missing, 'game.running'])
  state.setItemFlag('in-progress', true)
  mode.value = 'repair'
  await settle()
  state.setItemFlag('in-progress', false)
  await settle()
  assert.deepEqual(calls, [inspect, inspect])
  assert.equal(dialog.error.value.reason, 'game.running')
})

test('closing or changing to backup while waiting cannot start a late forced refresh', async suite => {
  const { calls, state, mode, dialog } = mount(suite, [missing, preview])
  state.setItemFlag('in-progress', true)
  mode.value = 'repair'
  await settle()
  assert.equal(dialog.refreshingReleases.value, true)
  mode.value = null
  assert.equal(dialog.inspecting.value, false)
  assert.equal(dialog.refreshingReleases.value, false)
  mode.value = 'backup'
  state.setItemFlag('in-progress', false)
  await settle()
  assert.deepEqual(calls, [inspect, ['inspect', false]])
  assert.equal(dialog.preview.value, preview)
})

test('disposing the dialog while full refresh is in flight suppresses final inspection', async suite => {
  const batch = deferred()
  const { calls, mode, scope } = mount(suite, [missing], () => batch.promise)
  mode.value = 'repair'
  await settle()
  scope.stop()
  batch.resolve([])
  await settle()
  assert.deepEqual(calls, [inspect, force])
})

test('provider replacement keeps its physical-idle barrier while repair waits for scheduling to resume', async suite => {
  suite.after(() => setRefreshSchedulingPaused(false))
  const { calls, state, mode, dialog } = mount(suite, [missing, preview])
  setRefreshSchedulingPaused(true)
  mode.value = 'repair'
  await state.whenIdle()
  await settle()
  assert.deepEqual(calls, [inspect])
  setRefreshSchedulingPaused(false)
  state.setItemFlag('next-provider-batch', true)
  await settle()
  assert.deepEqual(calls, [inspect])
  state.setItemFlag('next-provider-batch', false)
  await settle()
  assert.deepEqual(calls, [inspect, inspect])
  assert.equal(dialog.preview.value, preview)
})

test('a scheduler rejection still allows one final inspection', async suite => {
  const { calls, mode, dialog } = mount(suite, [missing, preview], async () => { throw new Error('batch rejected') })
  mode.value = 'repair'
  await settle()
  assert.deepEqual(calls, [inspect, force, inspect])
  assert.equal(dialog.preview.value, preview)
})
