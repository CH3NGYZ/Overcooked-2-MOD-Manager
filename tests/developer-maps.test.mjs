import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { ref } from 'vue'

const config = ref(null)
const requests = []
globalThis.__developerMapTest = {
  config,
  refreshDeveloperSource(id) {
    return new Promise((resolve, reject) => requests.push({ id, resolve, reject }))
  },
}
const stubs = {
  '../services/tauri': 'export const api = globalThis.__developerMapTest',
  '../locale/backend': 'export const backendMessageOf = error => error.message',
  '../tutorial/demo': 'export const demoActive = { value: false }',
  './useDashboardStore': 'export const useDashboard = () => globalThis.__developerMapTest',
}
registerHooks({
  resolve(specifier, context, next) {
    if (Object.hasOwn(stubs, specifier)) return { shortCircuit: true, url: `dev-map:${specifier}` }
    return next(specifier, context)
  },
  load(url, context, next) {
    if (url.startsWith('dev-map:')) return { format: 'module', shortCircuit: true, source: stubs[url.slice(8)] }
    return next(url, context)
  },
})
const { developerBusy, developerMaps, developerNodes, refreshDeveloperMap } = await import('../src/composables/developerMaps.ts')

test('editing, disabling and reopening a source isolates late responses and restores one fresh card', async () => {
  const id = 'dev-local-sample'
  const source = { id, kind: 'local', enabled: true, url: 'http://localhost/a.txt' }
  const settings = enabled => ({ developer: { enabled, sources: [source, { kind: 'mod', id: 'dev-mod-1', enabled: true }] } })
  config.value = settings(false)
  assert.equal(requests.length, 0)
  config.value = settings(true)
  const initial = refreshDeveloperMap(id)
  config.value = settings(true)
  assert.equal(requests.length, 1)
  requests[0].resolve([{ id: 'first' }])
  await initial
  assert.deepEqual(developerMaps.value, [{ id: 'first' }])
  const late = refreshDeveloperMap(id)
  config.value.developer.sources[0].url = 'http://localhost/b.txt'
  assert.deepEqual(developerMaps.value, [])
  const edited = refreshDeveloperMap(id)
  requests[2].resolve([{ id: 'edited' }])
  await edited
  requests[1].resolve([{ id: 'old' }])
  await late
  assert.deepEqual(developerMaps.value, [{ id: 'edited' }])
  const pending = refreshDeveloperMap(id)
  config.value.developer.enabled = false
  assert.deepEqual(developerBusy.value, {})
  assert.deepEqual(developerNodes.value, [])
  assert.deepEqual(developerMaps.value, [])
  assert.equal(requests.length, 4)
  config.value.developer.enabled = true
  const reopened = refreshDeveloperMap(id)
  requests[3].reject(new Error('stale failure'))
  await pending
  assert.equal(developerNodes.value[0].status, 'loading')
  requests[4].resolve([{ id: 'fresh' }])
  await reopened
  assert.equal(requests.length, 5)
  assert.deepEqual(developerMaps.value, [{ id: 'fresh' }])
  assert.deepEqual(developerBusy.value, {})
  const failed = refreshDeveloperMap(id)
  requests[5].reject(new Error('offline'))
  await assert.rejects(failed, /offline/)
  assert.equal(developerNodes.value[0].error, 'offline')
  assert.deepEqual(developerMaps.value, [])
})
