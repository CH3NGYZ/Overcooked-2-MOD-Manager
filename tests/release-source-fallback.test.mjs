import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { mockIPC } from '@tauri-apps/api/mocks'
import { computed, effectScope, nextTick, ref } from 'vue'
import { mapCardAction } from '../src/mapCardStatus.ts'
import { onlineMapGroups, onlineModGroups } from '../src/onlineSourceGroups.ts'
import { createReleaseSourceFallback, refreshReleaseItem } from '../src/releaseRefresh.ts'
import { modReleaseBinding } from '../src/onlineReleaseHistory.ts'
import { createRefreshState } from '../src/refreshState.ts'

const tick = () => new Promise(resolve => setImmediate(resolve))
const deferred = () => Promise.withResolvers()
const offline = message => ({ message, release_source_failed: true })
const text = (_item, reason) => reason?.message ?? String(reason)

// Exercise the shipped stable Arcade declaration, not a hardcoded provider order.
const arcadeSource = readFileSync(new URL('../src-tauri/resources/mods/mods-azhe-hostutilities.toml', import.meta.url), 'utf8')
const arcadeRepositories = [...arcadeSource.matchAll(/\[\[mods\.repositories\]\]\r?\nprovider = "([^"]+)"\r?\nusername = "([^"]+)"\r?\nrepository = "(Overcooked-2-HostUtilities-Stable)"\r?\nregion = "([^"]+)"/g)]
  .map(([, provider, username, repository, region]) => ({ id: provider, provider, username, repository, region,
    enabled: true, source_id: 'arcade', plugin_guid: 'com.ch3ngyz.plugin.HostUtilities',
    repository_group: 'arcade-stable', channel: 'all', download_mode: 'release', name: repository, cached_releases: [] }))

function setup(groups, binding = item => JSON.stringify([item.id, item.repository]), providerSlots = false) {
  const state = createRefreshState(1), scope = ref('cn'), available = ref(groups)
  const chain = createReleaseSourceFallback(state, { groups: () => available.value, scope: () => scope.value,
    binding, concurrencyKey: providerSlots ? item => item.provider : undefined })
  return { state, chain, scope, available }
}

test('shipped mainland Arcade routes: Gitee first, GitHub page one wins without waiting for page two', async () => {
  assert.deepEqual(arcadeRepositories.map(repo => repo.provider), ['gitee', 'github'])
  const [gitee, github] = arcadeRepositories
  const config = { repositories: arcadeRepositories, repository_sources: [{ id: 'arcade', enabled: true }], region: 'cn' }
  const [group] = onlineModGroups([gitee], config, [])
  assert.deepEqual(group.refreshOrder.map(repo => repo.id), ['gitee', 'github'])
  const { state, chain } = setup([group], modReleaseBinding)
  const giteeDone = deferred(), githubDone = deferred(), calls = [], results = new Map()
  const firstPage = [{ tag_name: 'v2.4.0', body: 'Fixed the timer', assets: ['github.zip'] }]
  const spec = {
    fetch: async (repo, onPage) => {
      calls.push(repo.id)
      if (repo === gitee || repo.id === gitee.id) return giteeDone.promise
      results.set(repo.id, firstPage)
      onPage()
      return githubDone.promise
    },
    apply: (repo, releases) => results.set(repo.id, releases), errorText: text,
  }
  const refresh = chain.refreshOne(gitee, spec)
  const attempt = chain.pendingAttempt(group)
  assert.ok(attempt > 0)
  assert.deepEqual(calls, ['gitee'])
  assert.equal(await chain.refreshOne(github, spec), null, 'the exact group is already refreshing')
  giteeDone.reject(offline('Gitee routes: 403, 429, timeout'))
  await tick()
  assert.deepEqual(calls, ['gitee', 'github'])
  assert.deepEqual(chain.selection(group), { id: 'github', failedIds: ['gitee'], attempt })
  assert.deepEqual(results.get(chain.selection(group).id), firstPage)
  assert.equal(results.has('gitee'), false)
  assert.equal(chain.active(gitee), true)
  assert.equal(state.anyRefreshing.value, true)
  githubDone.resolve([...firstPage, { tag_name: 'v2.3.0' }])
  assert.equal(await refresh, null)
  assert.equal(chain.active(gitee), false)
  assert.equal(state.anyRefreshing.value, false)
})

test('a map refresh tries configured eligible variants, independent of cached version ranking', async () => {
  const map = (id, provider, extra = {}) => ({ id, provider, repository: id, enabled: true, name: id,
    mapid: 'shared-map', author: 'Author', level_set_name: 'Kitchen', level_set_name_zh: '厨房',
    cached_releases: [], ...extra })
  const a = map('repository-a', 'gitee')
  const b = map('repository-b', 'github', { latest_tag: 'v8.0' })
  const c = map('repository-c', 'gitcode', { region_alternative: true })
  const disabled = map('unavailable', 'github', { enabled: false })
  const [group] = onlineMapGroups([a, b, disabled, c], [])
  assert.deepEqual(group.refreshOrder.map(map => map.id), [a.id, b.id, c.id])
  const { chain } = setup([group], undefined, true)
  const calls = [], committed = new Map()
  const releases = [{ tag_name: 'map-v9', body: 'Map update notes', assets: ['map.zip'] }]
  const result = await chain.runBatch({ items: [b, a], trigger: 'full',
    fetch: async item => { calls.push(item.id); if (item.id !== c.id) throw offline('API offline'); return releases },
    apply: (item, snapshot) => committed.set(item.id, snapshot), errorText: text })
  assert.deepEqual(calls, [a.id, b.id, c.id])
  assert.deepEqual(result.errors, [])
  assert.equal(result.refreshed, 1)
  assert.equal(chain.selection(group)?.id, c.id)
  assert.deepEqual(chain.selection(group)?.failedIds, [a.id, b.id])
  assert.deepEqual([...committed], [[c.id, releases]])
})

test('successful empty listing, projection error, and exact install refresh never fall through', async () => {
  const [a, b] = arcadeRepositories
  const { state, chain } = setup([{ key: 'stable', refreshOrder: [a, b] }])
  let calls = []
  const run = result => ({ fetch: async item => { calls.push(item.id); return result() }, errorText: text })
  assert.equal(await chain.refreshOne(a, run(() => [])), null)
  assert.equal(await chain.refreshOne(a, run(() => { throw 'mapSource.mapMissing' })), 'mapSource.mapMissing')
  assert.equal(await refreshReleaseItem(state, a, run(() => { throw offline('network') })), 'network')
  assert.deepEqual(calls, [a.id, a.id, a.id])
})

test('stale scope and changed group binding prevent probing or publishing a previous source', async () => {
  const [a, b] = arcadeRepositories
  const group = { key: 'stable', refreshOrder: [a, b] }
  const { chain, scope, available } = setup([group])
  for (const invalidate of [() => { scope.value = 'global' }, () => {
    available.value = [{ ...group, refreshOrder: [a, { ...b, repository: 'new-binding' }] }]
  }]) {
    const pending = deferred(), calls = []
    const result = chain.refreshOne(a, { fetch: item => { calls.push(item.id); return pending.promise }, errorText: text })
    invalidate()
    pending.reject(offline('network'))
    await result
    assert.deepEqual(calls, [a.id])
    assert.equal(chain.selection(group), undefined)
  }
})

test('fallback uses the next provider slot, continues with the next sibling and stops at success', async () => {
  const gitee = { id: 'a', provider: 'gitee' }, github = { id: 'b', provider: 'github' }
  const anotherGitee = { id: 'c', provider: 'gitee' }, gitcode = { id: 'd', provider: 'gitcode' }
  const groups = [{ key: 'first', refreshOrder: [gitee, github, gitcode] }, { key: 'second', refreshOrder: [anotherGitee] }]
  const { chain } = setup(groups, undefined, true)
  const anotherDone = deferred(), githubDone = deferred(), calls = []
  const result = chain.runBatch({ items: [gitee, anotherGitee], trigger: 'full', errorText: text,
    fetch: ({ id }) => {
      calls.push(id)
      if (id === 'a') return Promise.reject(offline('offline'))
      return id === 'b' ? githubDone.promise : anotherDone.promise
    },
  })
  await tick()
  assert.deepEqual(calls, ['a', 'c', 'b'])
  githubDone.resolve([])
  anotherDone.resolve([])
  assert.deepEqual((await result).errors, [])
  assert.deepEqual(calls, ['a', 'c', 'b'])
})

// Keep real engine singletons and the Tauri service Channel in the module graph.
registerHooks({
  resolve(specifier, context, next) {
    if (specifier.startsWith('.') && !/\.[cm]?[jt]s$/.test(specifier)) {
      try { return next(`${specifier}.ts`, context) } catch { /* try directory */ }
      try { return next(`${specifier}/index.ts`, context) } catch { /* normal error */ }
    }
    return next(specifier, context)
  },
  load(url, context, next) {
    if (url.endsWith('/src/i18n.ts')) return { format: 'module', shortCircuit: true,
      source: 'export const t = key => key; export const locale = { value: "en" }; export const pickI18n = (_values, fallback) => fallback' }
    if (url.endsWith('/src/useNotify.ts')) return { format: 'module', shortCircuit: true,
      source: 'export const useNotify = () => ({ error() {}, info() {} })' }
    return next(url, context)
  },
})

const { useMapSources } = await import('../src/composables/useMapSources.ts')
const { useOnlineSourceCards } = await import('../src/composables/useOnlineSourceCards.ts')
const { useDashboard } = await import('../src/composables/useDashboardStore.ts')
const { useModRepositoryRefresh } = await import('../src/composables/useModRepositoryRefresh.ts')
const mapRow = (id, props = {}) => ({ id, source_id: 'map-branch', mapid: 'fixture.kitchen', map_identity: 'kitchen',
  provider: 'gitee', username: 'author', repository: id, release_history_binding: id,
  enabled: true, name: 'Kitchen', level_set_name: 'Kitchen', level_set_name_zh: '厨房', author: 'Author', cached_releases: [], ...props })
const anchorMap = mapRow('anchor')
const peerMap = mapRow('peer', { provider: 'github', region_alternative: true, source_id: 'maps-global' })
const historyMap = (map, props = {}) => ({ ...map, release_history_only: true, cached_at: null, ...props })
const pageMap = (map, tag = 'v2') => {
  const release = { tag_name: tag, body: `Notes for ${tag}`, assets: [{ name: 'kitchen.zip', download_url: 'https://example.test/kitchen.zip' }] }
  return historyMap(map, { latest_tag: tag, latest_release: release, cached_releases: [release] })
}
const tree = (maps, props = {}) => ({ nodes: [{ id: 'map-branch', label: 'Maps', status: 'ready' }],
  maps, data_provider: 'builtin', excluded_map_identities: [], ...props })
const send = (channel, index, message) => window.__TAURI_INTERNALS__.runCallback(channel.id, { index, message })

async function engineFixture(commands, { maps = [anchorMap], repositories = [], repository_sources = [] } = {}) {
  const config = { data_provider: 'builtin', region: 'cn', platform: 'windows', repositories, repository_sources }
  const engine = useMapSources(), mods = useModRepositoryRefresh(), calls = []
  globalThis.window = { crypto: globalThis.crypto }
  mockIPC((command, args) => {
    calls.push([command, args])
    if (Object.hasOwn(commands, command)) return commands[command](args)
    if (command === 'get_maps') return maps
    if (command === 'get_dashboard') return { config, game: {} }
    if (command === 'get_config') return config
    if (command === 'record_ipc_failure' || command === 'sync_dependency_snapshots') return null
    throw new Error(`Unexpected command in release fixture: ${command}`)
  }, { shouldMockEvents: true })
  engine.invalidateRefresh()
  mods.invalidateRefresh()
  await useDashboard().loadBase()
  await engine.loadMaps()
  return { engine, mods, calls }
}

const releaseCalls = calls => calls.filter(([command]) => command === 'refresh_map_releases').map(([, args]) => args)
const displayedGroup = engine => onlineMapGroups(engine.displayMaps.value, [])[0]

test('the cached map card and open drawer wait for the first live fallback page', async t => {
  const primary = { ...pageMap(anchorMap, 'v1.2.0'), release_history_only: false, cached_at: 1000 }
  const peer = { ...pageMap(peerMap, 'v1.1.0'), release_history_only: false, cached_at: 1000 }
  const started = deferred(), finish = deferred()
  const { engine, calls } = await engineFixture({
    refresh_map_releases: ({ mapId, onUpdate }) => {
      if (mapId === primary.id) throw { ...offline('Gitee unavailable'), map_candidates: [historyMap(peer)] }
      started.resolve(onUpdate)
      return finish.promise
    },
  }, { maps: [primary, peer] })
  const scope = effectScope()
  t.after(() => scope.stop())
  const detailId = ref(primary.id)
  const cards = scope.run(() => {
    const groups = computed(() => onlineMapGroups(engine.displayMaps.value, []))
    const cards = useOnlineSourceCards(groups, () => true, map => map.name, map => map.latest_tag,
      engine.fallbackSelection, engine.fallbackAttempt)
    cards.followFallback(detailId, id => { detailId.value = id })
    return cards
  })
  const card = () => cards.visible.value[0]
  assert.equal(card().id, primary.id)
  const action = engine.refreshReleases([card()], { trigger: 'single' })
  try {
    await tick()
    const [first, second] = releaseCalls(calls)
    assert.ok(first.passId)
    assert.deepEqual([second.mapId, second.passId, second.fallbackFrom], [peer.id, first.passId, primary.id])
    const channel = await started.promise
    assert.equal(card().id, primary.id, 'cached peer must not win before the Channel sends a live map')
    assert.equal(detailId.value, primary.id)
    assert.equal(card().latest_release.body, 'Notes for v1.2.0')
    assert.equal(card().last_error, 'Gitee unavailable')
    assert.equal(card().release_history_only, true)
    assert.equal(card().cached_at, null)
    assert.equal(mapCardAction(card(), []), 'refresh')
    assert.deepEqual(engine.maps.value.find(map => map.id === primary.id).cached_releases, [])

    const live = pageMap(peer, 'v2.0.0')
    send(channel, 0, { map: null, history: live })
    await nextTick()
    assert.equal(card().id, primary.id)
    assert.equal(detailId.value, primary.id)
    send(channel, 1, { map: live, history: null })
    await nextTick()
    assert.equal(card().id, peer.id)
    assert.equal(card().latest_tag, 'v2.0.0')
    assert.equal(detailId.value, peer.id)
    assert.equal(mapCardAction(card(), []), 'refresh')
    assert.equal(engine.anyRefreshing.value, true)
  } finally { finish.resolve(pageMap(peer, 'v2.0.0')); await action }
  assert.deepEqual((await action).errors, [])
})

test('when neither map source returns a live page, the saved primary remains browsable but cannot install', async () => {
  const primary = { ...pageMap(anchorMap, 'v2.0.0'), release_history_only: false, cached_at: 1000,
    asset_rules: [{ type: 'exact', value: 'kitchen.zip' }], catalog_release_ready: true, preview_installable_tags: ['v2.0.0'] }
  const peer = { ...pageMap(peerMap, 'v1.0.0'), release_history_only: false, cached_at: 1000 }
  const { engine, calls } = await engineFixture({
    refresh_map_releases: ({ mapId, onUpdate }) => {
      if (mapId === primary.id) throw { ...offline('Gitee unavailable'), map_candidates: [historyMap(peer)] }
      send(onUpdate, 0, { map: null, history: pageMap(peer, 'v3.0.0') })
      throw offline('GitHub unavailable')
    },
  }, { maps: [primary, peer] })
  assert.equal(mapCardAction(displayedGroup(engine).preferred, []), 'install')
  const result = await engine.refreshReleases([primary], { trigger: 'single' })
  assert.deepEqual(result.errors, ['GitHub unavailable'])
  assert.deepEqual(releaseCalls(calls).map(call => call.mapId), [primary.id, peer.id])
  const group = displayedGroup(engine)
  assert.equal(engine.fallbackSelection(group), undefined)
  assert.equal(group.preferred.id, primary.id)
  assert.equal(group.preferred.latest_release.body, 'Notes for v2.0.0')
  assert.equal(group.preferred.last_error, 'Gitee unavailable')
  assert.equal(group.preferred.release_history_only, true)
  assert.equal(group.preferred.cached_at, null)
  assert.equal(group.preferred.catalog_release_ready, false)
  assert.equal(group.preferred.preview_installable_tags, undefined)
  assert.equal(mapCardAction(group.preferred, []), 'refresh')
  const trusted = engine.onlineMaps.value.find(map => map.id === primary.id)
  assert.deepEqual(trusted.cached_releases, [])
  assert.equal(trusted.latest_tag, null)
  assert.equal(trusted.cached_at, null)
})

test('single map uses exact same-pass candidates, history cannot win, and an exact install stays on the anchor', async () => {
  const finish = deferred(), winner = deferred()
  let candidates = []
  const { engine, calls } = await engineFixture({
    refresh_map_releases: args => {
      if (args.mapId === anchorMap.id) throw { ...offline('primary API offline'), map_candidates: candidates }
      winner.resolve(args.onUpdate)
      return finish.promise
    },
  }, { maps: [anchorMap, peerMap] })
  assert.deepEqual((await engine.refreshReleases([anchorMap], { trigger: 'single' })).errors, ['primary API offline'])
  assert.deepEqual(releaseCalls(calls).map(call => call.mapId), [anchorMap.id])
  candidates = [historyMap(peerMap)]
  const action = engine.refreshReleases([anchorMap], { trigger: 'single' })
  try {
    await tick()
    assert.deepEqual(releaseCalls(calls).slice(1).map(call => [call.mapId, call.fallbackFrom]),
      [[anchorMap.id, undefined], [peerMap.id, anchorMap.id]])
    const [, first, second] = releaseCalls(calls)
    assert.ok(first.passId)
    assert.equal(second.passId, first.passId)
    assert.equal(second.force, false)
    const channel = await winner.promise
    send(channel, 0, { map: null, history: pageMap(peerMap, 'v1') })
    send(channel, 1, { map: pageMap({ ...peerMap, release_history_binding: 'wrong-binding' }, 'v9'), history: null })
    assert.deepEqual(engine.displayMaps.value.find(map => map.id === peerMap.id), peerMap)
    assert.equal(engine.fallbackSelection(displayedGroup(engine)), undefined)
    send(channel, 2, { map: pageMap(peerMap), history: null })
    assert.equal(engine.fallbackSelection(displayedGroup(engine))?.id, peerMap.id)
    const page = engine.displayMaps.value.find(map => map.id === peerMap.id)
    assert.equal(page.latest_tag, 'v2')
    assert.equal(page.cached_releases[0].body, 'Notes for v2')
    assert.equal(page.release_history_only, true)
    assert.equal(page.preview_installable_tags, undefined)
    assert.deepEqual(engine.maps.value.find(map => map.id === peerMap.id), peerMap)
    assert.equal(engine.anyRefreshing.value, true)
  } finally { finish.reject({ message: 'page two failed', release_source_failed: false }); await action }
  assert.deepEqual((await action).errors, ['page two failed'])
  assert.equal(engine.displayMaps.value.find(map => map.id === peerMap.id)?.latest_tag, 'v2')
  await assert.rejects(engine.waitForInstallRelease(anchorMap, () => false, new AbortController().signal), /primary API offline/)
  assert.deepEqual(releaseCalls(calls).slice(3).map(call => [call.mapId, call.passId, call.fallbackFrom]),
    [[anchorMap.id, undefined, undefined]])
})

test('a live map fallback cannot select an unrelated declaration reusing the peer ID', async () => {
  const entered = deferred(), finish = deferred()
  let maps = [anchorMap, peerMap]
  const { engine } = await engineFixture({
    get_maps: () => maps,
    refresh_map_releases: ({ mapId, onUpdate }) => {
      if (mapId === anchorMap.id) throw { ...offline('primary API offline'), map_candidates: [historyMap(peerMap)] }
      entered.resolve(onUpdate)
      return finish.promise
    },
  })
  const action = engine.refreshReleases([anchorMap], { trigger: 'single' })
  try {
    await tick()
    assert.equal(engine.fallbackActive(anchorMap), true)
    const channel = await entered.promise
    send(channel, 0, { map: pageMap(peerMap), history: null })
    assert.equal(engine.fallbackSelection(displayedGroup(engine))?.id, peerMap.id)
    const replacement = { ...peerMap, repository: 'replacement', release_history_binding: 'new-declaration' }
    maps = [anchorMap, replacement]
    await engine.loadMaps({ force: true })
    assert.equal(engine.fallbackSelection(displayedGroup(engine)), undefined)
    send(channel, 1, { map: pageMap(peerMap, 'v3'), history: null })
    assert.equal(engine.fallbackSelection(displayedGroup(engine)), undefined)
    assert.deepEqual(engine.displayMaps.value.find(item => item.id === peerMap.id), replacement)
  } finally { finish.resolve(pageMap(peerMap)); await action }
  assert.deepEqual((await action).errors, ['primary API offline'])
})

test('a provisional catalog failure uses committed peers before the provider reread returns', async () => {
  const commit = deferred(), readConfig = deferred(), finish = deferred()
  const unrelated = mapRow('unproved', { provider: 'gitcode' })
  const saved = (map, tag) => ({ ...pageMap(map, tag), release_history_only: false, cached_at: 1000 })
  const primary = saved(anchorMap, 'v2.0.0'), peer = saved(peerMap, 'v1.0.0')
  const { engine, calls } = await engineFixture({
    refresh_map_sources: ({ onUpdate }) => {
      send(onUpdate, 0, tree([{ ...anchorMap, pending_catalog_commit: true }]))
      return commit.promise
    },
    refresh_map_releases: ({ mapId }) => {
      if (mapId === anchorMap.id) throw { ...offline('primary API offline'), map_candidates: [] }
      return finish.promise
    },
    get_config: () => readConfig.promise,
  }, { maps: [primary, peer] })
  assert.equal(displayedGroup(engine).preferred.id, primary.id)
  const action = engine.refreshAll({ force: true })
  try {
    await tick()
    assert.deepEqual(releaseCalls(calls).map(call => call.mapId), [anchorMap.id])
    commit.resolve(tree([{ ...anchorMap, last_error: 'primary API offline' }, peer], { release_fallbacks: [{
      source_id: anchorMap.source_id, map_id: anchorMap.id, anchor: historyMap(anchorMap),
      candidate_ids: [peerMap.id], candidates: [historyMap(peerMap), historyMap(unrelated)],
    }] }))
    await tick()
    const source = calls.find(([command]) => command === 'refresh_map_sources')[1]
    assert.ok(source.passId)
    assert.deepEqual(releaseCalls(calls).map(({ mapId, passId, force, fallbackFrom }) => [mapId, passId, force, fallbackFrom]),
      [[anchorMap.id, source.passId, true, undefined], [peerMap.id, source.passId, true, anchorMap.id]])
    assert.equal(engine.fallbackSelection(displayedGroup(engine)), undefined)
    assert.equal(displayedGroup(engine).preferred.id, primary.id, 'catalog commit must not promote an old peer cache')
    assert.equal(displayedGroup(engine).preferred.latest_tag, primary.latest_tag)
    assert.equal(mapCardAction(displayedGroup(engine).preferred, []), 'refresh')
    finish.resolve(pageMap(peerMap, 'v3.0.0'))
    await tick()
    assert.equal(engine.fallbackSelection(displayedGroup(engine))?.id, peerMap.id)
    assert.equal(engine.refreshingAll.value, true)
  } finally {
    commit.resolve(tree([anchorMap]))
    finish.resolve(pageMap(peerMap, 'v3.0.0'))
    readConfig.resolve(useDashboard().config.value)
    await action
  }
  assert.deepEqual(engine.outcome.value.errors, [])
})

test('retrying one missing release-tags card uses its branch proof and leaves sibling fallbacks idle', async () => {
  const first = { ...anchorMap, release_derived: true, release_history_binding: undefined }
  const sibling = mapRow('sibling', { mapid: 'fixture.sibling', map_identity: 'sibling', release_derived: true })
  const siblingPeer = { ...sibling, id: 'sibling-peer', provider: 'github', region_alternative: true }
  const proof = (anchor, peer) => ({ source_id: anchor.source_id, map_id: anchor.id, anchor: historyMap(anchor),
    candidate_ids: [peer.id], candidates: [historyMap(peer)] })
  const { engine, calls } = await engineFixture({
    refresh_map_sources: () => tree([], { release_fallbacks: [proof(first, peerMap), proof(sibling, siblingPeer)] }),
    refresh_map_releases: () => pageMap(peerMap),
  }, { maps: [first, sibling] })
  await engine.refreshSource({ id: first.source_id }, new Set([first.id]))
  const source = calls.find(([command]) => command === 'refresh_map_sources')[1]
  assert.equal(source.sourceId, first.source_id)
  assert.ok(source.passId)
  assert.deepEqual(releaseCalls(calls).map(({ mapId, passId, force, fallbackFrom }) => [mapId, passId, force, fallbackFrom]),
    [[peerMap.id, source.passId, false, first.id]])
  const peer = engine.displayMaps.value.find(map => map.id === peerMap.id)
  assert.equal(peer.release_history_only, true)
  assert.equal(engine.retryAnchor(peer).id, first.id)
  assert.deepEqual(engine.maps.value, [])
})

test('the MOD IPC engine publishes its live peer page and drops callbacks from an invalidated generation', async () => {
  const [primary, peer] = arcadeRepositories
  const started = deferred(), finish = deferred()
  const { mods, calls } = await engineFixture({
    refresh_mod_repository: ({ repositoryId, onUpdate }) => {
      if (repositoryId === primary.id) throw offline('Gitee unavailable')
      started.resolve(onUpdate)
      return finish.promise
    },
  }, { repositories: arcadeRepositories, repository_sources: [{ id: 'arcade', enabled: true }] })
  const group = () => onlineModGroups([mods.visibleRepositories.value[0]], mods.onlineConfig.value, [])[0]
  const action = mods.refreshOne(primary, false, { online: true })
  try {
    await tick()
    const requests = calls.filter(([command]) => command === 'refresh_mod_repository')
    assert.deepEqual(requests.map(([, args]) => [args.repositoryId, args.force]), [[primary.id, false], [peer.id, false]])
    const channel = await started.promise
    const page = (index, tag) => {
      const releases = [{ tag_name: tag, assets: [] }]
      send(channel, index, { repository_id: peer.id, page: index, complete: false,
        releases: index ? releases : [], history: releases })
    }
    page(0, 'v1')
    assert.equal(mods.fallbackSelection(group()), undefined)
    page(1, 'v2')
    assert.equal(mods.fallbackSelection(group())?.id, peer.id)
    assert.equal(mods.visibleRepositories.value.find(repo => repo.id === peer.id).cached_releases[0].tag_name, 'v2')
    const trusted = useDashboard().config.value.repositories.find(repo => repo.id === peer.id)
    assert.deepEqual(trusted.cached_releases, [])
    mods.invalidateRefresh()
    page(2, 'v3')
    assert.equal(mods.fallbackSelection(group()), undefined)
    assert.equal(mods.visibleRepositories.value.find(repo => repo.id === peer.id), trusted)
  } finally {
    finish.resolve({ cached_releases: [{ tag_name: 'v3', assets: [] }], cached_releases_complete: true, release_prerelease_metadata: {} })
    await action
  }
  assert.deepEqual(useDashboard().config.value.repositories.find(repo => repo.id === peer.id).cached_releases, [])
  assert.match(await mods.refreshInstallDependency(primary.id, new AbortController().signal), /Gitee unavailable/)
  assert.deepEqual(calls.filter(([command]) => command === 'refresh_mod_repository').map(([, args]) => args.repositoryId),
    [primary.id, peer.id, primary.id])
})
