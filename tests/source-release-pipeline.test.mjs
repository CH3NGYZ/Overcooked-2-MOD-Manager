import assert from 'node:assert/strict'
import test from 'node:test'
import { createRefreshState } from '../src/refreshState.ts'
import { runSourceReleaseRefresh, runReleaseBatch, refreshReleaseItem } from '../src/releaseRefresh.ts'
import { runtimeModStatus } from '../src/modRuntimeStatus.ts'

const deferred = () => {
  let resolve
  const promise = new Promise(r => { resolve = r })
  return { promise, resolve }
}
const tick = () => new Promise(resolve => setTimeout(resolve, 0))

test('installation joins an active refresh and promotes only the required queued repo', async () => {
  const state = createRefreshState(1), first = deferred(), required = deferred(), unrelated = deferred()
  const calls = []
  const items = ['first', 'unrelated', 'required'].map(id => ({ id }))
  const spec = {
    fetch: ({ id }) => { calls.push(id); return { first, required, unrelated }[id].promise },
    errorText: (_, reason) => reason.message,
  }
  const batch = runReleaseBatch({ state, items, trigger: 'partial', ...spec })
  await tick()
  const joined = refreshReleaseItem(state, items[0], spec, { priority: true })
  const promoted = refreshReleaseItem(state, items[2], spec, { priority: true })
  first.resolve([])
  try {
    await tick()
    assert.deepEqual(calls, ['first', 'required'])
    assert.equal(await joined, null)
    required.resolve([])
    assert.equal(await promoted, null, 'installation does not wait for unrelated Release')
  } finally {
    required.resolve([])
    unrelated.resolve([])
    await batch
  }
  assert.deepEqual(calls, ['first', 'required', 'unrelated'])
})

test('installation joins the failure of the same in-flight repo instead of reporting success', async () => {
  const state = createRefreshState(1), gate = deferred(), item = { id: 'required' }
  let count = 0
  const spec = {
    fetch: async () => { count++; await gate.promise; throw Error('release failed') },
    errorText: (_, reason) => reason.message,
  }
  const batch = runReleaseBatch({ state, items: [item], trigger: 'partial', ...spec })
  await tick()
  const joined = refreshReleaseItem(state, item, spec, { priority: true })
  gate.resolve()
  assert.equal(await joined, 'release failed')
  assert.equal((await batch).refreshed, 1)
  assert.equal(count, 1)
})

test('keyed batches share platform limits, deduplicate and return errors in input order', async () => {
  const state = createRefreshState(4), gate = deferred()
  const calls = [], active = {}, peak = {}
  const items = ['github', 'github', 'github', 'github', 'gitee', 'github', 'gitcode']
    .map((provider, i) => ({ id: `item-${i}`, provider }))
  const options = {
    state, concurrencyKey: item => item.provider, trigger: 'partial',
    fetch: async item => {
      calls.push(item.id)
      active[item.provider] = (active[item.provider] ?? 0) + 1
      peak[item.provider] = Math.max(peak[item.provider] ?? 0, active[item.provider])
      try {
        if (item.provider === 'github') await gate.promise
        throw Error(item.id)
      } finally { active[item.provider]-- }
    },
    errorText: (_, error) => error.message,
  }
  const first = runReleaseBatch({ ...options, items })
  const second = runReleaseBatch({ ...options, items: [items[0], items[5], { id: 'other-github', provider: 'github' }] })
  try {
    await tick()
    assert.deepEqual(calls, ['item-0', 'item-1', 'item-2', 'item-3', 'item-4', 'item-6'])
    assert.equal(state.queued.value['item-5'], true)
    assert.equal(state.queued.value['other-github'], true)
  } finally {
    gate.resolve()
  }
  const [firstResult, secondResult] = await Promise.all([first, second])
  assert.deepEqual(firstResult.errors, items.map(item => item.id))
  assert.deepEqual(secondResult.errors, ['other-github'])
  assert.equal(firstResult.refreshed, 7)
  assert.equal(secondResult.refreshed, 1)
  assert.deepEqual(peak, { github: 4, gitee: 1, gitcode: 1 })
  assert.equal(calls.filter(id => id === 'item-0').length, 1)
  assert.deepEqual(state.queued.value, {})
  assert.equal(state.anyRefreshing.value, false)
})

test('a failed batch cannot clear or start a replacement batch’s queued item', async () => {
  const state = createRefreshState(1), slow = deferred(), blockerGate = deferred(), calls = []
  const item = (id, provider) => ({ id, provider })
  const batch = (items, worker) => state.runBatch({
    items, idOf: entry => entry.id, concurrencyKey: entry => entry.provider, trigger: 'partial', worker,
  })
  const failed = batch([item('slow', 'github'), item('stale', 'github'), item('fail', 'gitee')], async entry => {
    calls.push(entry.id)
    if (entry.id === 'slow') await slow.promise
    if (entry.id === 'fail') throw Error('failed')
    return null
  })
  await assert.rejects(failed, /failed/)
  const blocker = batch([item('blocker', 'github')], async () => { await blockerGate.promise; return null })
  const replacement = batch([item('stale', 'github')], async entry => { calls.push(`new-${entry.id}`); return null })
  slow.resolve()
  await tick()
  assert.equal(state.queued.value.stale, true)
  assert.ok(!calls.includes('stale'))
  blockerGate.resolve()
  await Promise.all([blocker, replacement])
  assert.deepEqual(calls, ['slow', 'fail', 'new-stale'])
  assert.equal(state.anyRefreshing.value, false)
})

test('a finished keyed item can be queued again while its previous batch is still running', async () => {
  const state = createRefreshState(1), slow = deferred(), retry = deferred(), other = deferred()
  const batch = (items, fetch) => runReleaseBatch({
    state, items, trigger: 'partial', concurrencyKey: item => item.provider, fetch, errorText: String,
  })
  const first = batch([{ id: 'finished', provider: 'gitee' }, { id: 'slow', provider: 'github' }],
    item => item.id === 'slow' ? slow.promise : Promise.resolve())
  await tick()
  const blocker = batch([{ id: 'blocker', provider: 'gitee' }], () => other.promise)
  const second = batch([{ id: 'finished', provider: 'gitee' }], () => retry.promise)
  await tick()
  assert.equal(state.queued.value.finished, true)
  slow.resolve()
  await first
  assert.equal(state.queued.value.finished, true, 'the old batch cannot clear the new batch queue flag')
  other.resolve()
  await tick()
  retry.resolve()
  await Promise.all([blocker, second])
})

test('invalidation cancels keyed queued jobs and suppresses stale results', async () => {
  const state = createRefreshState(4), gate = deferred(), calls = [], applied = []
  const items = Array.from({ length: 6 }, (_, i) => ({ id: `stale-${i}`, provider: 'github' }))
  const pending = runReleaseBatch({
    state, items, trigger: 'partial', concurrencyKey: item => item.provider,
    fetch: async item => { calls.push(item.id); await gate.promise; return item.id },
    apply: item => applied.push(item.id), errorText: String,
  })
  await tick()
  assert.equal(calls.length, 4)
  state.invalidate()
  gate.resolve()
  assert.equal((await pending).refreshed, 0)
  assert.equal(calls.length, 4)
  assert.deepEqual(applied, [])
  assert.deepEqual(state.queued.value, {})
  assert.equal(state.outcome.value, null)
})

test('unkeyed batches retain their shared concurrency limit', async () => {
  const state = createRefreshState(2), gate = deferred(), calls = []
  const options = { state, trigger: 'partial', fetch: async item => { calls.push(item.id); await gate.promise }, errorText: String }
  const first = runReleaseBatch({ ...options, items: [{ id: 'a' }, { id: 'b' }] })
  const second = runReleaseBatch({ ...options, items: [{ id: 'c' }] })
  try {
    await tick()
    assert.deepEqual(calls, ['a', 'b'])
  } finally { gate.resolve(); await Promise.all([first, second]) }
  assert.deepEqual(calls, ['a', 'b', 'c'])
})

test('source TOMLs are the barrier; a bound MOD concludes before unrelated API finishes', async () => {
  const state = createRefreshState(2)
  const source = deferred(), bound = deferred(), slow = deferred()
  const calls = []
  const local = { dll_file: 'A.dll', version: '1.0.0', repository_id: 'bound', labels: ['latest'], enabled: true }
  const repos = ['bound', 'slow'].map(id => ({
    id, provider: 'github', username: 'u', repository: id, enabled: true,
    download_mode: 'release', cached_releases: [], asset_rules: [{ type: 'exact', value: 'Mod.zip' }],
  }))
  const pipeline = runSourceReleaseRefresh({
    state, trigger: 'full',
    prepare: () => source.promise,
    refresh: () => runReleaseBatch({
      state, items: repos, trigger: 'single',
      fetch: item => { calls.push(item.id); return item.id === 'bound' ? bound.promise : slow.promise },
      apply: (item, releases) => { item.cached_releases = releases },
      errorText: () => 'failed',
    }),
  })
  await tick()
  assert.equal(state.preparingSources.value, true)
  assert.deepEqual(calls, [], 'no API before all source TOMLs settle')
  source.resolve([])
  await tick()
  assert.equal(state.preparingSources.value, false)
  assert.deepEqual(calls, ['bound', 'slow'])
  bound.resolve([{ tag_name: 'v2.0.0', version: '2.0.0', assets: [{ name: 'Mod.zip', download_url: 'https://example.invalid/Mod.zip' }] }])
  await tick()
  const verdict = runtimeModStatus(local, [local], repos, {
    refreshing: state.refreshing.value, queued: state.queued.value,
    sourceRefreshing: {}, entryStateUnavailable: state.preparingSources.value,
  })
  assert.equal(state.refreshingAll.value, true, 'slow unrelated API is still running')
  assert.equal(verdict.mod.update_available, true, 'completed bound result is already usable')
  slow.resolve([])
  assert.equal((await pipeline).refreshed, 2)
  assert.equal(state.anyRefreshing.value, false)
})

test('card refresh waits for active source preparation, without starting another source pass', async () => {
  const state = createRefreshState(1)
  const source = deferred()
  let calls = 0
  const pipeline = runSourceReleaseRefresh({
    state, trigger: 'full', prepare: () => source.promise,
    refresh: () => runReleaseBatch({ state, items: [], trigger: 'single', fetch: async () => [], errorText: () => '' }),
  })
  const card = refreshReleaseItem(state, { id: 'card' }, {
    fetch: async () => { calls++; return [] }, errorText: () => '',
  })
  await tick()
  assert.equal(calls, 0)
  source.resolve([])
  await Promise.all([pipeline, card])
  assert.equal(calls, 1)
})

test('source failure releases phase and batch flags so the next refresh can retry', async () => {
  const state = createRefreshState(1)
  await assert.rejects(runSourceReleaseRefresh({
    state, trigger: 'bound', prepare: async () => { throw new Error('bad source') },
    refresh: async () => { throw new Error('must not refresh') },
  }), /bad source/)
  assert.equal(state.preparingSources.value, false)
  assert.equal(state.anyRefreshing.value, false)
})

test('a partial source preparation keeps the API barrier without making every card busy', async () => {
  const state = createRefreshState(1), source = deferred()
  const pending = runSourceReleaseRefresh({
    state, trigger: 'partial',
    prepare: () => state.runSource('chosen', () => source.promise),
    refresh: () => runReleaseBatch({ state, items: [], trigger: 'single', fetch: async () => [], errorText: String }),
  })
  try {
    assert.equal(state.preparingSources.value, true, 'source preparation still blocks API admission')
    assert.equal(state.preparingAllSources?.value, false, 'partial preparation cannot mark every source busy')
    assert.deepEqual(state.refreshingSources.value, { chosen: true })
  } finally {
    source.resolve([])
    await pending
  }
  assert.equal(state.anyRefreshing.value, false)
})
