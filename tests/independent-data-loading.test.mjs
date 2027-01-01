import assert from 'node:assert/strict'
import test from 'node:test'
import { registerHooks } from 'node:module'
import { readFileSync } from 'node:fs'
import { createRenderer } from 'vue'

// Execute the production stores. Only IPC and notification/translation adapters
// are replaced; delays belong to those external boundaries, not copied logic.
registerHooks({
  resolve(specifier, context, next) {
    if (specifier.startsWith('.') && !/\.[cm]?[jt]s$/.test(specifier)) {
      try { return next(`${specifier}.ts`, context) } catch { /* directory below */ }
      try { return next(`${specifier}/index.ts`, context) } catch { /* normal error below */ }
    }
    return next(specifier, context)
  },
  load(url, context, next) {
    if (url.endsWith('/src/services/tauri.ts')) return {
      format: 'module', shortCircuit: true,
      source: `export const api = new Proxy({}, {get: (_, key) => (...args) => key === 'rebindLocalMods' && !globalThis.__loadingApi[key] ? Promise.resolve(args[0]) : globalThis.__loadingApi[key](...args)})
        export const watchGameState = async callback => { globalThis.__gameStateEvent = callback; return () => {} }
        export const watchLevelSetCompression = async callback => { globalThis.__compressionEvent = callback; return () => {} }
        export const watchLocalModsChanged = callback => globalThis.__loadingApi.listen('mods', callback)
        export const watchLevelSetsChanged = callback => globalThis.__loadingApi.listen('levels', callback)
        export const watchLevelSetScan = async () => () => {}`,
    }
    if (url.endsWith('/src/locale/backend.ts')) return {
      format: 'module', shortCircuit: true, source: 'export const backendMessageOf = String; export const translateBackendMessage = String',
    }
    if (url.endsWith('/src/useNotify.ts')) return {
      format: 'module', shortCircuit: true, source: 'export const useNotify = () => ({error: () => {}})',
    }
    return next(url, context)
  },
})

const { useDashboard, startGameWatch } = await import('../src/composables/useDashboardStore.ts')
const { useMapSources } = await import('../src/composables/useMapSources.ts')
const { useLevelSetScan } = await import('../src/composables/useLevelSetScan.ts')
const { useModChangesLifecycle } = await import('../src/modChanges/useModChangesLifecycle.ts')
const { useModChanges } = await import('../src/modChanges/store.ts')
const { levelSetCardAction, levelSetIsRefreshing } = await import('../src/levelSetStatus.ts')
const { aggregateLevelSetVersion } = await import('../src/mapVersion.ts')
const { createRefreshState } = await import('../src/refreshState.ts')
const tick = () => new Promise(resolve => setTimeout(resolve, 0))
function deferred() { let resolve, reject; const promise = new Promise((r, j) => { resolve = r; reject = j }); return { promise, resolve, reject } }
function mapSnapshot(map, tag) {
  const releases = tag ? [{ tag_name: tag, name: tag, body: '', prerelease: false, draft: false, assets: [] }] : []
  return { name: map.id, provider: 'github', username: 'u', repository: map.id, enabled: true, builtin: false,
    ...map, cached_releases: releases, latest_release: releases[0] ?? null, latest_tag: tag ?? null,
    cached_release_count: releases.length, cached_at: 123, last_error: null }
}

test('online MOD/map results publish while local scans remain pending; local scans single-flight', async () => {
  const mods = deferred(), sets = deferred()
  let modScans = 0, setScans = 0
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: { repositories: [{ id: 'online-mod' }] }, game: { kitchen_running: false } }),
    localMods: () => { modScans++; return mods.promise },
    maps: async () => [{ id: 'online-map' }],
    levelSets: () => { setScans++; return sets.promise },
  }
  const dashboard = useDashboard(), maps = useMapSources(), local = useLevelSetScan()
  const first = dashboard.ensureLoaded(), second = dashboard.ensureLoaded()
  const scan = local.scanLevelSets(), duplicate = local.scanLevelSets()
  await Promise.all([first, second, maps.loadMaps()])
  assert.equal(dashboard.config.value.repositories.length, 1)
  assert.equal(maps.maps.value.length, 1)
  assert.equal(dashboard.modsLoading.value, true)
  assert.equal(local.scanning.value, true)
  assert.equal(modScans, 1)
  assert.equal(setScans, 0, 'maps wait for the DLL scan that selects the DIYLevel root')
  assert.strictEqual(scan, duplicate)
  mods.resolve({ generation: 1, mods: [{ dll_file: 'local.dll', version: '1.0' }] })
  await tick()
  assert.equal(setScans, 1)
  sets.resolve([{ dir_name: 'local-map', name: 'Fast', author: 'A', enabled: true, version: '1.0' }])
  await scan
  await tick()
  assert.equal(dashboard.mods.value.length, 1)
  assert.equal(local.levelSets.value.length, 1)
})

test('local MOD results publish without waiting for a slow summary; a failed online map read preserves local results', async () => {
  const base = deferred()
  globalThis.__loadingApi.dashboard = () => base.promise
  globalThis.__loadingApi.localMods = async () => ({ generation: 2, mods: [{ dll_file: 'new.dll', version: '3.0' }] })
  globalThis.__loadingApi.maps = async () => { throw new Error('offline') }
  const dashboard = useDashboard(), maps = useMapSources(), local = useLevelSetScan()
  const reload = dashboard.load()
  await tick()
  assert.equal(dashboard.mods.value[0].dll_file, 'new.dll')
  assert.equal(dashboard.backgroundLoading.value, 1)
  await maps.loadMaps()
  assert.equal(local.levelSets.value.length, 1)
  base.resolve({ config: { repositories: [] }, game: { kitchen_running: false } })
  await reload
})

test('map engine honors cache on cards/checks, forces only full refresh, and updates fast cards before slow ones', async () => {
  const engine = useMapSources()
  const singleMap = { id: 'fast', level_set_name: 'Fast', author: 'A' }
  const slowMap = { id: 'slow', level_set_name: 'Slow', author: 'B' }
  // Bound refresh uses installed maps from the current local scan. Do not
  // borrow a previous test's result, which a changed game identity clears.
  globalThis.__loadingApi.levelSets = async () => [{ name: 'Fast', author: 'A' }]
  await useLevelSetScan().scanLevelSets()
  const slow = deferred()
  const source = deferred()
  const requests = []
  const fastSnapshot = { ...mapSnapshot(singleMap, 'v2'), asset_versions: [{ mapset_version: '2', info_version: '2.0' }], note: 'Refreshed declaration' }
  globalThis.__loadingApi = {
    refreshMapSources: async (pass, force) => { requests.push(['source', force, pass]); await source.promise; return { nodes: [], maps: [singleMap, slowMap], excluded_map_identities: [] } },
    refreshMapReleases: async (id, force, pass) => {
      requests.push([id, force, pass])
      return id === 'slow' ? slow.promise : fastSnapshot
    },
    syncDependencySnapshots: async () => {},
    maps: async () => engine.maps.value,
  }
  const refresh = engine.refreshAll({ force: true })
  await tick()
  assert.deepEqual(requests.map(r => r[0]), ['source'])
  source.resolve()
  await tick()
  assert.equal(engine.maps.value[0].latest_tag, 'v2')
  assert.equal(engine.maps.value[0].asset_versions.at(-1).info_version, '2.0')
  assert.equal(engine.maps.value[0].note, 'Refreshed declaration')
  assert.equal(engine.maps.value[0].cached_at, 123, 'the backend snapshot owns the cache timestamp')
  assert.equal(engine.refreshingAll.value, true)
  assert.equal(levelSetIsRefreshing({ name: 'Fast', author: 'A' }, engine.maps.value, engine.refreshingHint.value), false)
  assert.equal(levelSetIsRefreshing({ name: 'Slow', author: 'B' }, engine.maps.value, engine.refreshingHint.value), true)
  assert.equal(engine.refreshing.value.slow, true)
  assert.ok(requests.every(r => r[1] === true))
  assert.equal(new Set(requests.map(r => r[2])).size, 1)
  slow.resolve(mapSnapshot(slowMap))
  await refresh
  requests.length = 0
  await engine.refreshReleases([engine.displayMaps.value.find(map => map.id === singleMap.id)], { trigger: 'single' })
  assert.deepEqual(requests.map(r => r.slice(0, 2)), [['fast', false]])
  requests.length = 0
  await engine.refreshBoundMaps()
  assert.deepEqual(requests.map(r => r.slice(0, 2)), [['source', false], ['fast', false]])
})

test('bound checks run other platforms while GitHub is pending and preserve pass and cache options', async () => {
  const engine = useMapSources(), gate = deferred(), calls = []
  const items = ['github', 'github', 'github', 'github', 'github', 'gitee', 'gitcode']
    .map((provider, i) => ({ id: `bound-platform-${i}`, provider, level_set_name: `Bound ${i}`, author: 'A', enabled: true }))
  globalThis.__loadingApi = {
    localMods: async () => ({ generation: 7, mods: [], diy_level_target: 'fixture' }),
    levelSets: async () => items.map(item => ({ name: item.level_set_name, author: item.author })),
    refreshMapSources: async (pass, force, publish) => {
      calls.push({ source: true, pass, force })
      const tree = { nodes: [{ id: 'bound-root', status: 'ready' }], maps: items, excluded_map_identities: [] }
      publish(tree)
      return tree
    },
    refreshMapReleases: async (id, force, pass) => {
      calls.push({ id, force, pass })
      const item = items.find(entry => entry.id === id)
      if (item.provider === 'github') await gate.promise
      return mapSnapshot(item, 'v2')
    },
    config: async () => useDashboard().config.value,
    syncDependencySnapshots: async () => {},
  }
  await useLevelSetScan().scanLevelSets()
  const pending = engine.refreshBoundMaps()
  try {
    await tick()
    assert.deepEqual(calls.filter(call => call.id).map(call => call.id),
      ['bound-platform-0', 'bound-platform-1', 'bound-platform-2', 'bound-platform-3', 'bound-platform-5', 'bound-platform-6'])
    assert.equal(engine.maps.value.find(item => item.id === 'bound-platform-5').latest_tag, 'v2')
  } finally { gate.resolve() }
  const result = await pending
  assert.equal(result.refreshed, 7)
  assert.ok(calls.every(call => call.force === false && call.pass === calls[0].pass))
})

test('bound map refresh checks only the selected region alternative and never a merely browsed peer', async () => {
  const engine = useMapSources()
  const local = { name: 'Map', name_zh: '地图', author: 'Author', installed_repository_id: 'chosen', mapid: 'selected' }
  const target = { id: 'chosen', level_set_name: local.name, level_set_name_zh: local.name_zh, author: local.author,
    mapid: local.mapid, enabled: true, region_alternative: true, release_derived: true, cached_releases: [] }
  const items = [{ ...target, id: 'cn', region_alternative: false }, target, { ...target, id: 'other' }]
  const calls = []
  globalThis.__loadingApi = {
    localMods: async () => ({ generation: 7, mods: [], diy_level_target: 'fixture' }),
    config: async () => ({ repositories: [], repository_sources: [] }),
    levelSets: async () => [local],
    refreshMapSources: async () => ({ nodes: [], maps: items, excluded_map_identities: [] }),
    refreshMapReleases: async id => { calls.push(id); return { ...target } },
    syncDependencySnapshots: async () => {},
  }
  await useLevelSetScan().scanLevelSets()
  await engine.refreshBoundMaps()
  assert.deepEqual(calls, ['chosen'])
  calls.length = 0
  await engine.refreshAll()
  assert.deepEqual(calls, [])
})

test('checking updates discovers exact mirrors even when no source is currently bound', async () => {
  const engine = useMapSources()
  const local = { name: 'Missing', name_zh: '关卡甲', author: 'Author', installed_repository_id: 'missing-cn' }
  globalThis.__loadingApi.levelSets = async () => [local]
  await useLevelSetScan().scanLevelSets()
  const calls = []
  const mirror = { id: 'mirror-global', level_set_name: 'Missing', level_set_name_zh: '关卡甲', author: 'Author' }
  globalThis.__loadingApi = {
    refreshMapSources: async () => ({ nodes: [], maps: [mirror,
      { ...mirror, id: 'disabled', enabled: false },
      { ...mirror, id: 'other-map', level_set_name_zh: '关卡乙' },
      { ...mirror, id: 'legacy-no-zh', level_set_name_zh: '' },
    ], excluded_map_identities: [] }),
    refreshMapReleases: async id => { calls.push(id); return mapSnapshot(mirror, 'v2') },
    syncDependencySnapshots: async () => {},
  }
  await engine.refreshBoundMaps()
  assert.deepEqual(calls, ['mirror-global'])
  assert.equal(engine.maps.value.find(map => map.id === mirror.id).latest_tag, 'v2')
  assert.equal(local.installed_repository_id, 'missing-cn', 'refresh only supplies candidates for manual review')
})

test('a late initial map snapshot cannot overwrite a newer source/Release result', async () => {
  const engine = useMapSources()
  const stale = deferred()
  globalThis.__loadingApi.maps = () => stale.promise
  const initial = engine.loadMaps()
  const newMap = { id: 'new-map', level_set_name: 'New', author: 'A' }
  globalThis.__loadingApi.refreshMapSources = async () => ({ nodes: [], maps: [newMap], excluded_map_identities: [] })
  globalThis.__loadingApi.refreshMapReleases = async () => mapSnapshot(newMap, 'v3')
  globalThis.__loadingApi.maps = async () => engine.maps.value
  await engine.refreshAll()
  stale.resolve([{ id: 'stale-map' }])
  await initial
  assert.equal(engine.maps.value[0].id, 'new-map')
  assert.equal(engine.maps.value[0].latest_tag, 'v3')
})

test('late configuration reads cannot roll back a newer per-repository result or a newer read', async () => {
  const dashboard = useDashboard()
  const stale = deferred(), latest = deferred()
  globalThis.__loadingApi.config = () => stale.promise
  const first = dashboard.reloadConfig()
  globalThis.__loadingApi.config = () => latest.promise
  const second = dashboard.reloadConfig()
  latest.resolve({ repositories: [{ id: 'latest' }] })
  await second
  stale.resolve({ repositories: [{ id: 'stale' }] })
  await first
  assert.equal(dashboard.config.value.repositories[0].id, 'latest')
  const beforePatch = deferred()
  globalThis.__loadingApi.config = () => beforePatch.promise
  const pending = dashboard.reloadConfig()
  dashboard.applyConfigSnapshot({ repositories: [{ id: 'patched' }] })
  beforePatch.resolve({ repositories: [{ id: 'old-api-snapshot' }] })
  await pending
  assert.equal(dashboard.config.value.repositories[0].id, 'patched')
})

test('overview and local maps have no combined online/local publication barrier; summary contains no DLL scan', () => {
  const read = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')
  const overview = read('src/views/OverviewView.vue')
  const levels = read('src/views/LevelsView.vue')
  assert.doesNotMatch(overview, /Promise\.all\(/)
  assert.doesNotMatch(levels, /Promise\.all\(\[scanLevelSets\(\), loadMaps\(\)\]/)
  assert.match(overview, /void loadOnlineMaps\(\)/)
  assert.match(overview, /levelSets: realLevelSets, hasResult: hasLocalMaps/)
  const dashboard = read('src-tauri/src/commands/dashboard.rs')
  const summary = dashboard.slice(dashboard.indexOf('fn get_dashboard_blocking'), dashboard.indexOf('pub async fn get_local_mods'))
  assert.doesNotMatch(summary, /scan_mods_with_manifests|collect_update_status/)
})

test('ordinary map releases start from source progress and late source pages cannot overwrite them', async () => {
  const engine = useMapSources()
  const ordinary = mapSnapshot({ id: 'ordinary-progress', source_id: 'ordinary-source', level_set_name: 'Ordinary', author: 'A',
    release_history_binding: 'ordinary-source-binding', pending_catalog_commit: true }, 'old')
  const local = { name: 'Ordinary', author: 'A', version: '1.0', installed_repository_id: ordinary.id }
  const source = deferred()
  let publish
  const requests = []
  globalThis.__loadingApi = {
    refreshMapSources: async (_pass, _force, progress) => {
      publish = progress
      return source.promise
    },
    refreshMapReleases: async id => {
      requests.push(id)
      return { ...mapSnapshot(ordinary, 'fresh'), asset_versions: [{ mapset_version: 'fresh', info_version: '2.0' }] }
    },
    syncDependencySnapshots: async () => {},
  }
  const refresh = engine.refreshAll()
  await tick()
  publish({ nodes: [{ id: 'root', status: 'ready' }, { id: ordinary.source_id, parent_id: 'root', status: 'loading' }],
    maps: [ordinary], excluded_map_identities: [] })
  assert.equal(aggregateLevelSetVersion(local, engine.maps.value, engine.refreshingHint.value).order, 'refreshing')
  await tick()
  await tick()
  assert.deepEqual(requests, ['ordinary-progress'])
  assert.equal(engine.maps.value[0].latest_tag, 'fresh')
  assert.equal(engine.maps.value[0].pending_catalog_commit, true)
  assert.equal(aggregateLevelSetVersion(local, engine.maps.value, engine.refreshingHint.value).order, 'update_available')
  assert.equal(levelSetCardAction(local, engine.maps.value, [], false, [], engine.refreshingHint.value), undefined)
  publish({ nodes: [], maps: [{ ...ordinary, latest_tag: 'stale-progress' }], excluded_map_identities: [] })
  assert.equal(engine.maps.value[0].latest_tag, 'fresh')
  source.resolve({ nodes: [], maps: [{ ...ordinary, pending_catalog_commit: false }], excluded_map_identities: [] })
  await refresh
  assert.deepEqual(requests, ['ordinary-progress'], 'the terminal source snapshot must not trigger a duplicate Release request')
  assert.equal(engine.maps.value[0].latest_tag, 'fresh')
  assert.equal(engine.maps.value[0].pending_catalog_commit, false)
})

test('release-tags source results are already update evidence and do not fan out into per-map IPC calls', async () => {
  const engine = useMapSources()
  const derived = { id: 'derived', source_id: 'bundle', release_derived: true, level_set_name: 'Derived', author: 'A', cached_at: Date.now(), cached_releases: [{tag_name:'2.0',assets:[]}], latest_tag:'2.0' }
  const ordinary = { id: 'ordinary', source_id: 'toml', level_set_name: 'Ordinary', author: 'B' }
  const requests = []
  globalThis.__loadingApi = {
    refreshMapSources: async (_pass, force) => {requests.push(['source',force]); return { nodes: [], maps: [derived,ordinary], excluded_map_identities: [] }},
    refreshMapReleases: async (id,force) => {requests.push([id,force]);return mapSnapshot(id === derived.id ? derived : ordinary, '3.0')},
    maps: async () => engine.maps.value,
    syncDependencySnapshots: async () => {},
  }
  await engine.refreshAll({force:true})
  assert.deepEqual(requests,[['source',true],['ordinary',true]])
  assert.equal(engine.maps.value.find(m=>m.id==='derived').latest_tag,'2.0')
  requests.length=0
  await engine.refreshBoundMaps()
  assert.deepEqual(requests,[['source',false]])
  requests.length=0
  await engine.refreshReleases([derived],{trigger:'single'})
  assert.deepEqual(requests,[['derived',false]],'a standalone card still reads the bundle snapshot via the backend')
})

test('local metadata and each arriving source reconcile bindings in both arrival orders without rescanning DLLs', async () => {
  const d=useDashboard(), scan=deferred(); let scans=0, repos=[];const calls=[]
  const missing={dll_file:'bound.dll',guid:'known.guid',version:'1.0',repository_id:null,repository_ids:[],status:'bound_repository_missing',labels:['bound_repository_missing']}
  globalThis.__loadingApi={
    dashboard:async()=>({config:{repositories:repos},game:{}}),
    config:async()=>({repositories:repos}),
    localMods:async()=>{scans++;return scan.promise},
    rebindLocalMods:async(installed)=>{calls.push(installed.map(m=>m.dll_file));return installed.map(m=>({...m,repository_id:repos.length?'arrived':null,repository_ids:repos.length?['arrived']:[],status:repos.length?'unknown':'bound_repository_missing',labels:repos.length?['unknown']:['bound_repository_missing']}))},
  }
  const loading=d.loadLocalMods();scan.resolve({generation:3,mods:[missing]});await loading
  repos=[{id:'arrived',plugin_guid:'known.guid'}]
  await d.reloadConfig()
  assert.equal(d.mods.value[0].repository_id,'arrived','TOML arrival must reconcile the already-scanned local snapshot')
  assert.equal(d.mods.value[0].labels.includes('bound_repository_missing'),false)
  assert.equal(scans,1)
  globalThis.__loadingApi.localMods=async()=>{scans++;return{generation:4,mods:[missing]}}
  await d.loadLocalMods()
  assert.equal(d.mods.value[0].repository_id,'arrived','scan completion must reconcile against repositories that arrived earlier')
  assert.ok(calls.length>=2)
})

test('late binding responses cannot overwrite a newer TOML snapshot and pending rebinds coalesce', async () => {
  const d=useDashboard(), stale=deferred();let calls=0
  globalThis.__loadingApi.rebindLocalMods=async installed=>{
    calls++
    if(calls===1)return stale.promise
    return installed.map(m=>({...m,repository_id:'newest'}))
  }
  globalThis.__loadingApi.config=async()=>({repositories:[{id:'first'}]})
  const reload=d.reloadConfig();await tick()
  d.applyConfigSnapshot({repositories:[{id:'second'}]})
  d.applyConfigSnapshot({repositories:[{id:'newest'}]})
  stale.resolve(d.mods.value.map(m=>({...m,repository_id:'stale'})))
  await reload
  assert.equal(d.mods.value[0].repository_id,'newest')
  assert.equal(calls,2,'multiple source changes while in flight need only one latest reconciliation')
})

test('online repository display updates do not rebind DLLs, but installed tag evidence and declaration changes do', async () => {
  const d = useDashboard(), refresh = createRefreshState(1)
  const binding = { provider: 'github', owner: 'Owner', repository: 'Repo', channel: 'all', tag: 'v1.2.3.4' }
  const mod = { dll_file: 'bound.dll', update_version: binding.tag, repository_binding: binding, prerelease: true }
  const repo = { id: 'repo', provider: 'github', username: 'owner', repository: 'repo', download_mode: 'release', plugin_guid: 'guid' }
  let rebinds = 0
  globalThis.__loadingApi = {
    localMods: async () => ({ generation: 19, mods: [mod] }),
    rebindLocalMods: async installed => { rebinds++; return installed },
  }
  const apply = patch => d.applyConfigSnapshot({ repositories: [{ ...repo, ...patch }] })
  apply({})
  await d.loadLocalMods()
  rebinds = 0
  apply({ cached_releases: [{ tag_name: 'v2', apiPrerelease: true }], cached_releases_complete: true,
    release_prerelease_metadata: { v2: true }, etag: 'Fresh', releases_cached_at: 1 })
  await tick()
  assert.equal(rebinds, 0)
  refresh.beginBatch('full')
  try {
    apply({ release_prerelease_metadata: { [binding.tag]: false } })
    await tick()
    assert.equal(rebinds, 0, 'do not rebind while the online batch is publishing')
  } finally { refresh.endBatch('full') }
  await tick()
  assert.equal(rebinds, 1, 'the exact installed tag now explicitly says this is not a prerelease')
  apply({ plugin_guid: 'changed.guid', release_prerelease_metadata: { [binding.tag]: false } })
  await tick()
  assert.equal(rebinds, 2, 'a changed identity declaration must still reconcile')
})

test('conversion status is independent of local scanning and receives queue events', async () => {
  globalThis.__loadingApi.levelCompressionProgress = async () => ({ running: false, done: 0, total: 0 })
  const { useLevelCompression } = await import('../src/composables/useLevelCompression.ts')
  const status = useLevelCompression()
  await tick()
  const event = { running: true, done: 1, total: 3, sets_done: 0, sets_total: 1, files_done: 1, files_total: 3 }
  globalThis.__compressionEvent(event)
  assert.equal(useLevelSetScan().scanning.value, false)
  assert.deepEqual(status.compression.value, event)
})


test('game root/runtime changes reject stale scans, binding responses and their finalizers', async () => {
  const d = useDashboard()
  const config = (path, runtime = 'native') => ({repositories: [], game: {path, runtime}})
  d.applyConfigSnapshot(config('A'))
  globalThis.__loadingApi = {localMods: async () => ({generation: 20, mods: [{dll_file: 'A.dll'}]})}
  await d.loadLocalMods()
  assert.equal(d.modsGeneration.value, 20)
  const old = deferred(), fresh = deferred()
  globalThis.__loadingApi.localMods = () => old.promise
  const oldLoad = d.loadLocalMods()
  d.applyConfigSnapshot(config('B'))
  assert.equal(d.modsGeneration.value, 0)
  assert.equal(d.modsStatus.value, 'idle')
  assert.deepEqual(d.mods.value, [])
  globalThis.__loadingApi.localMods = () => fresh.promise
  const newLoad = d.loadLocalMods()
  old.resolve({generation: 21, mods: [{dll_file: 'stale.dll'}]})
  await oldLoad
  assert.equal(d.modsStatus.value, 'loading')
  assert.equal(d.modsLoading.value, true)
  fresh.resolve({generation: 22, mods: [{dll_file: 'B.dll'}]})
  await newLoad
  assert.equal(d.mods.value[0].dll_file, 'B.dll')
  assert.equal(d.modsGeneration.value, 22)
  d.applyConfigSnapshot({...config('B'), repositories: [{id: 'source-only'}]})
  await tick()
  assert.equal(d.modsGeneration.value, 22, 'source changes retain trusted DLL generation')
  const staleBinding = deferred()
  globalThis.__loadingApi.rebindLocalMods = () => staleBinding.promise
  d.applyConfigSnapshot({...config('B'), repositories: [{id: 'new-source'}]})
  d.applyConfigSnapshot(config('B', 'wine'))
  assert.equal(d.modsGeneration.value, 0, 'runtime changes invalidate even with unchanged path')
  staleBinding.resolve([{dll_file: 'old-binding.dll'}])
  await tick()
  assert.deepEqual(d.mods.value, [])
  assert.equal(d.modsStatus.value, 'idle')
})

test('a game path event rejects an old scan failure and a late base summary cannot roll back a new root', async () => {
  const d = useDashboard(), stale = deferred(), base = deferred()
  startGameWatch()
  globalThis.__gameStateEvent({path: 'B', kitchen_running: false})
  globalThis.__loadingApi = {localMods: () => stale.promise, dashboard: () => base.promise}
  const oldLoad = d.loadLocalMods(), oldBase = d.loadBase()
  d.applyConfigSnapshot({repositories: [], game: {path: 'C', runtime: 'native'}})
  globalThis.__gameStateEvent({path: 'C', kitchen_running: false})
  globalThis.__loadingApi.localMods = async () => ({generation: 30, mods: [{dll_file: 'C.dll'}]})
  await d.loadLocalMods()
  stale.reject(new Error('stale failure'))
  await oldLoad
  base.resolve({config: {repositories: [], game: {path: 'B', runtime: 'wine'}}, game: {path: 'B'}})
  await oldBase
  assert.equal(d.config.value.game.path, 'C')
  assert.equal(d.game.value.path, 'C')
  assert.equal(d.mods.value[0].dll_file, 'C.dll')
  assert.equal(d.modsGeneration.value, 30)
  assert.equal(d.modsError.value, '')
})


test('the first summary after an explicit root change does not invalidate its concurrent fresh scan twice', async () => {
  const d = useDashboard(), scan = deferred(), base = deferred()
  d.applyConfigSnapshot({repositories: [], game: {path: 'D', runtime: 'native'}})
  globalThis.__loadingApi = {localMods: () => scan.promise, dashboard: () => base.promise}
  const reload = d.load()
  base.resolve({config: {repositories: [], game: {path: 'D', runtime: 'native'}}, game: {path: 'D'}})
  await tick()
  assert.equal(d.modsStatus.value, 'loading')
  scan.resolve({generation: 40, mods: [{dll_file: 'D.dll'}]})
  await reload
  assert.equal(d.modsGeneration.value, 40)
  assert.equal(d.mods.value[0].dll_file, 'D.dll')
  assert.equal(d.modsStatus.value, 'ready')
})


test('a refresh discovering a new root resumes a fresh scan after invalidating its parallel request', async () => {
  const d = useDashboard(), old = deferred()
  let scans = 0
  globalThis.__loadingApi = {
    dashboard: async () => ({config: {repositories: [], game: {path: 'E', runtime: 'native'}}, game: {path: 'E'}}),
    localMods: () => ++scans === 1 ? old.promise : Promise.resolve({generation: 42, mods: [{dll_file: 'E.dll'}]}),
  }
  const reload = d.refresh()
  await tick()
  old.resolve({generation: 41, mods: [{dll_file: 'overtaken.dll'}]})
  await reload
  assert.equal(scans, 2)
  assert.equal(d.modsGeneration.value, 42)
  assert.equal(d.mods.value[0].dll_file, 'E.dll')
  assert.equal(d.modsStatus.value, 'ready')
})

test('a failed DLL scan prevents local map reads without blocking online maps; an empty successful scan permits them', async () => {
  const d = useDashboard(), local = useLevelSetScan(), mods = deferred()
  d.applyConfigSnapshot({ repositories: [], game: { path: 'map-scan-failure', runtime: 'native' } })
  let setScans = 0, modScans = 0
  globalThis.__loadingApi = {
    localMods: () => { modScans++; return mods.promise },
    levelSets: async () => { setScans++; return [] },
    maps: async () => [{ id: 'still-online' }],
  }
  const scan = local.scanLevelSets()
  const failure = assert.rejects(scan, /DLL read failed/)
  await useMapSources().loadMaps()
  assert.equal(useMapSources().maps.value[0].id, 'still-online')
  assert.equal(setScans, 0)
  mods.reject(new Error('DLL read failed'))
  await failure
  assert.equal(modScans, 1, 'one failed scan must not retry itself indefinitely')
  assert.equal(local.scanning.value, false)
  assert.equal(setScans, 0)
  globalThis.__loadingApi.localMods = async () => ({ generation: 50, mods: [], diy_level_target: null })
  const empty = await local.scanLevelSets()
  assert.deepEqual(empty, [])
  assert.equal(local.hasResult.value, true)
  assert.strictEqual(await local.scanLevelSets({ reuseCurrentGeneration: true }), empty)
  assert.equal(setScans, 1, 'successfully scanning zero plugins is still a completed scan')
})

test('MOD update comparisons wait for the successful current DLL scan and never use a failed snapshot', async () => {
  const d = useDashboard(), mods = deferred(), comparisons = []
  d.applyConfigSnapshot({ repositories: [], game: { path: 'updates-after-scan', runtime: 'native' } })
  globalThis.__loadingApi = {
    localMods: () => mods.promise,
    modUpdates: async installed => { comparisons.push(installed); return [{ dll_file: 'newest.dll' }] },
  }
  const check = d.checkModUpdates()
  await tick()
  assert.equal(comparisons.length, 0)
  const installed = [{ dll_file: 'newest.dll', version: '2.0' }]
  mods.resolve({ generation: 51, mods: installed })
  await check
  assert.deepEqual(comparisons, [installed])
  assert.equal(d.dashboard.value.updates[0].dll_file, 'newest.dll')
  d.applyConfigSnapshot({ repositories: [], game: { path: 'updates-failure', runtime: 'native' } })
  globalThis.__loadingApi.localMods = async () => { throw new Error('DLL unavailable') }
  await d.checkModUpdates()
  assert.equal(comparisons.length, 1)
  assert.equal(d.modsStatus.value, 'error')
})

test('DLL scan waiters follow a root change instead of accepting or failing on the old request', async () => {
  const d = useDashboard(), old = deferred(), fresh = deferred()
  d.applyConfigSnapshot({ repositories: [], game: { path: 'waiting-old-root', runtime: 'native' } })
  globalThis.__loadingApi = { localMods: () => old.promise }
  let completed = false
  const waiting = d.ensureLocalModsLoaded().then(generation => { completed = true; return generation })
  d.applyConfigSnapshot({ repositories: [], game: { path: 'waiting-fresh-root', runtime: 'native' } })
  globalThis.__loadingApi.localMods = () => fresh.promise
  const freshScan = d.loadLocalMods()
  old.reject(new Error('old root failed'))
  await tick()
  assert.equal(completed, false)
  assert.equal(d.modsStatus.value, 'loading')
  fresh.resolve({ generation: 52, mods: [{ dll_file: 'fresh.dll' }] })
  assert.equal(await waiting, 52)
  await freshScan
})

test('local map results and errors from an overtaken root cannot publish as the current root', async () => {
  const d = useDashboard(), local = useLevelSetScan()
  for (const failOld of [false, true]) {
    const oldMap = deferred(), freshMods = deferred()
    const key = failOld ? 'error' : 'result'
    const generation = failOld ? 56 : 54
    d.applyConfigSnapshot({ repositories: [], game: { path: `map-old-${key}`, runtime: 'native' } })
    let setScans = 0
    globalThis.__loadingApi = {
      localMods: async () => ({ generation, mods: [] }),
      levelSets: () => ++setScans === 1 ? oldMap.promise : Promise.resolve([{ dir_name: `fresh-${key}` }]),
    }
    const scan = local.scanLevelSets()
    await tick()
    assert.equal(setScans, 1)
    d.applyConfigSnapshot({ repositories: [], game: { path: `map-fresh-${key}`, runtime: 'native' } })
    globalThis.__loadingApi.localMods = () => freshMods.promise
    const freshScan = d.loadLocalMods()
    if (failOld) oldMap.reject(new Error('stale root error'))
    else oldMap.resolve([{ dir_name: 'stale-map' }])
    await tick()
    assert.notEqual(local.levelSets.value[0]?.dir_name, 'stale-map')
    assert.equal(setScans, 1, 'the replacement map scan also waits for its DLL root')
    freshMods.resolve({ generation: generation + 1, mods: [] })
    await freshScan
    assert.deepEqual(await scan, [{ dir_name: `fresh-${key}` }])
    assert.equal(setScans, 2)
    assert.equal(local.levelSets.value[0].dir_name, `fresh-${key}`)
  }
})

test('online configuration replacements preserve the local map snapshot; real runtime or DIYLevel changes invalidate it', async () => {
  const d = useDashboard(), local = useLevelSetScan()
  const game = { path: 'retained-map-game-root', runtime: 'native' }
  const sets = [{ dir_name: 'retained-map' }]
  let reads = 0
  d.applyConfigSnapshot({ game, repositories: [] })
  globalThis.__loadingApi = {
    localMods: async () => ({ generation: 57, mods: [], diy_level_target: 'DIYLevel.dll' }),
    levelSets: async () => { reads++; return sets },
  }
  await local.scanLevelSets()
  const revision = local.contextRevision.value
  for (const tag of ['v1', 'v2', 'v3']) {
    d.applyConfigSnapshot({ game: { ...game }, repositories: [{ id: 'latest', cached_releases: [{ tag_name: tag }] }] })
    await tick()
    assert.strictEqual(local.levelSets.value, sets)
    assert.equal(local.contextRevision.value, revision)
  }
  assert.equal(reads, 1)
  globalThis.__loadingApi.localMods = async () => ({ generation: 58, mods: [], diy_level_target: 'NewDIYLevel.dll' })
  await d.loadLocalMods()
  assert.equal(local.contextRevision.value, revision + 1)
  assert.equal(local.hasResult.value, false)
  await local.scanLevelSets()
  const targetRevision = local.contextRevision.value
  d.applyConfigSnapshot({ game: { ...game, runtime: 'wine' }, repositories: [] })
  assert.ok(local.contextRevision.value > targetRevision)
  assert.equal(local.hasResult.value, false)
})

test('DIYLevel summaries retain only the backend-selected DLL token, including disabled highest versions', async () => {
  const d = useDashboard()
  d.applyConfigSnapshot({ repositories: [], game: { path: 'backend-target', runtime: 'native' } })
  const mods = [
    { dll_file: 'old.dll', guid: 'dev.gua.overcooked.diylevel', version: '1.0', enabled: true },
    { dll_file: 'highest.dll', guid: 'dev.gua.overcooked.diylevel', version: '2.0', enabled: false },
  ]
  globalThis.__loadingApi = { localMods: async () => ({ generation: 58, mods, diy_level_target: 'highest.dll' }) }
  await d.loadLocalMods()
  assert.equal(d.diyLevelTarget.value, 'highest.dll')
  assert.equal(d.mods.value.find(mod => mod.dll_file === d.diyLevelTarget.value).enabled, false)
  globalThis.__loadingApi.localMods = async () => ({ generation: 59, mods, diy_level_target: null })
  await d.loadLocalMods()
  assert.equal(d.diyLevelTarget.value, null, 'an ambiguous backend target must not fall back to the first GUID match')
  globalThis.__loadingApi.localMods = async () => ({ generation: 60, mods, diy_level_target: 'highest.dll' })
  await d.loadLocalMods()
  d.applyConfigSnapshot({ repositories: [], game: { path: 'invalidated-target', runtime: 'native' } })
  assert.equal(d.diyLevelTarget.value, null)
})

test('a committed map switch preserves the current list and reuses only a post-commit map scan', async () => {
  const d = useDashboard(), local = useLevelSetScan()
  d.applyConfigSnapshot({ repositories: [], game: { path: 'map-toggle', runtime: 'native' } })
  const oldList = [{ dir_name: 'map', enabled: false }]
  const newList = [{ dir_name: 'map', enabled: true }]
  globalThis.__loadingApi = {
    localMods: async () => ({ generation: 61, mods: [], diy_level_target: 'DIYLevel.dll' }),
    levelSets: async () => oldList,
  }
  await local.scanLevelSets()
  const oldMaps = deferred(), oldMods = deferred(), newMods = deferred(), newMaps = deferred()
  let modScans = 0, setScans = 0
  globalThis.__loadingApi = {
    localMods: () => ++modScans === 1 ? oldMods.promise : newMods.promise,
    levelSets: () => ++setScans === 1 ? oldMaps.promise : newMaps.promise,
  }
  const overlappingMaps = local.scanLevelSets()
  await tick()
  assert.equal(setScans, 1)
  const overlappingMods = d.loadLocalMods()
  const newDllSnapshot = d.loadLocalMods({ afterPending: true })
  oldMaps.resolve([{ dir_name: 'overtaken', enabled: false }])
  oldMods.resolve({ generation: 62, mods: [], diy_level_target: 'overtaken.dll' })
  await overlappingMods
  await tick()
  assert.strictEqual(local.levelSets.value, oldList, 'mounted list remains intact until the replacement is ready')
  assert.equal(d.diyLevelTarget.value, 'DIYLevel.dll', 'the previous DLL read never publishes its target')
  assert.equal(modScans, 2)
  assert.equal(setScans, 1, 'the stale map scan must wait for the DLL generation acquired after commit')
  newMods.resolve({ generation: 63, mods: [], diy_level_target: 'DIYLevel.dll' })
  await newDllSnapshot
  newMaps.resolve(newList)
  assert.strictEqual(await overlappingMaps, newList)
  assert.strictEqual(await local.scanLevelSets({ reuseCurrentGeneration: true }), newList)
  assert.equal(setScans, 2, 'the successful post-commit scan is reused even after it completes')
  await local.scanLevelSets()
  assert.equal(setScans, 3, 'external/manual reads still hit the disk')
})

test('changing game or DIYLevel away and back does not republish old map cards', async () => {
  const d = useDashboard(), local = useLevelSetScan()
  const configure = path => d.applyConfigSnapshot({ repositories: [], game: { path, runtime: 'native' } })
  configure('A')
  let generation = 65
  const localMods = target => async () => ({ generation: generation++, mods: [], diy_level_target: target })
  globalThis.__loadingApi = { localMods: localMods('A.dll'), levelSets: async () => [{ dir_name: 'before' }] }
  await local.scanLevelSets()
  assert.equal(local.hasResult.value, true)
  configure('B'); configure('A')
  assert.equal(local.hasResult.value, false)
  assert.deepEqual(local.levelSets.value, [])
  await local.scanLevelSets()
  assert.equal(local.levelSets.value[0].dir_name, 'before')
  const oldMaps = deferred()
  let setScans = 0
  globalThis.__loadingApi.levelSets = () => ++setScans === 1 ? oldMaps.promise : Promise.resolve([{ dir_name: 'after' }])
  const overlapping = local.scanLevelSets()
  await tick()
  globalThis.__loadingApi.localMods = localMods('B.dll')
  await d.loadLocalMods()
  assert.equal(local.hasResult.value, false)
  globalThis.__loadingApi.localMods = localMods('A.dll')
  await d.loadLocalMods()
  assert.deepEqual(local.levelSets.value, [])
  oldMaps.resolve([{ dir_name: 'overtaken' }])
  assert.deepEqual(await overlapping, [{ dir_name: 'after' }])
  assert.equal(setScans, 2)
})

test('a map edit overtaking a same-generation read keeps the old cards until the replacement arrives', async () => {
  const d = useDashboard(), local = useLevelSetScan()
  const path = 'same-generation-map-edits'
  const installed = [{ dir_name: 'map', version: '1.0' }]
  const stale = deferred(), replacement = deferred()
  let modScans = 0, setScans = 0
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: { repositories: [], game: { path, runtime: 'native' } }, game: { path } }),
    localMods: async () => { modScans++; return { generation: 71, mods: [], diy_level_target: 'DIYLevel.dll' } },
    levelSets: () => [Promise.resolve(installed), stale.promise, replacement.promise][setScans++],
  }
  await d.loadBase()
  await local.scanLevelSets()
  const context = local.contextRevision.value

  local.invalidate()
  const reading = local.scanLevelSets({ reuseCurrentGeneration: true })
  await tick()
  assert.equal(setScans, 2, 'a map edit alone prevents cached reuse')
  assert.equal(local.scanning.value, true)
  assert.strictEqual(local.levelSets.value, installed)

  local.invalidate()
  assert.strictEqual(local.scanLevelSets({ reuseCurrentGeneration: true }), reading)
  stale.resolve([{ dir_name: 'map', version: '2.0' }])
  await tick()
  assert.equal(setScans, 3)
  assert.equal(local.scanning.value, true)
  assert.strictEqual(local.levelSets.value, installed, 'the overtaken result is not published')

  const updated = [{ dir_name: 'map', version: '3.0' }]
  replacement.resolve(updated)
  assert.strictEqual(await reading, updated)
  assert.strictEqual(local.levelSets.value, updated)
  assert.strictEqual(await local.scanLevelSets({ reuseCurrentGeneration: true }), updated)
  assert.equal(local.contextRevision.value, context)
  assert.equal(local.scanning.value, false)
  assert.equal(modScans, 1, 'map-only invalidation does not rescan DLLs')
  assert.equal(setScans, 3)
})

test('a current map read failure preserves the last list and a retry can replace it', async () => {
  const d = useDashboard(), local = useLevelSetScan()
  const path = 'retryable-map-read'
  const installed = [{ dir_name: 'map', version: '1.0' }]
  const failure = new Error('map read failed')
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: { repositories: [], game: { path, runtime: 'native' } }, game: { path } }),
    localMods: async () => ({ generation: 72, mods: [], diy_level_target: 'DIYLevel.dll' }),
    levelSets: async () => installed,
  }
  await d.loadBase()
  await local.scanLevelSets()
  local.invalidate()
  globalThis.__loadingApi.levelSets = async () => { throw failure }
  await assert.rejects(local.scanLevelSets({ reuseCurrentGeneration: true }), reason => reason === failure)
  assert.strictEqual(local.levelSets.value, installed)
  assert.strictEqual(local.error.value, failure)
  assert.equal(local.hasResult.value, true)
  assert.equal(local.scanning.value, false)

  const updated = [{ dir_name: 'map', version: '2.0' }]
  globalThis.__loadingApi.levelSets = async () => updated
  assert.strictEqual(await local.scanLevelSets({ reuseCurrentGeneration: true }), updated)
  assert.strictEqual(local.levelSets.value, updated)
  assert.equal(local.error.value, null)
})

test('without a game path, an authoritative empty map read settles and is reusable', async () => {
  const d = useDashboard(), local = useLevelSetScan()
  let setScans = 0
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: { repositories: [], game: { path: '', runtime: 'native' } }, game: { game_exists: false } }),
    localMods: async () => ({ generation: 73, mods: [], diy_level_target: null }),
    levelSets: async () => { setScans++; return [] },
  }
  await d.loadBase()
  assert.equal(d.game.value.path, undefined)
  assert.equal(local.hasResult.value, false)
  const empty = await local.scanLevelSets({ reuseCurrentGeneration: true })
  assert.deepEqual(empty, [])
  assert.equal(local.hasResult.value, true)
  assert.strictEqual(await local.scanLevelSets({ reuseCurrentGeneration: true }), empty)
  assert.equal(setScans, 1)
})

test('a DLL notice overtaking a map reply keeps both visible snapshots until a fresh DLL and map read', async t => {
  const dashboard = useDashboard(), local = useLevelSetScan(), changes = useModChanges()
  const path = 'dll-overtakes-map-reply', generation = 74
  const installed = [{ dir_name: 'map', version: '1.0' }]
  const stale = [{ dir_name: 'map', version: '2.0' }]
  const updated = [{ dir_name: 'map', version: '3.0' }]
  const oldReply = deferred(), dllReply = deferred(), newReply = deferred()
  const calls = [], listeners = new Map()
  let dllReads = 0, mapReads = 0, evaluations = 0
  const dllSnapshot = generation => ({ generation, mods: [], diy_level_target: 'DIYLevel.dll' })
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: { repositories: [], game: { path, runtime: 'native' } }, game: { path } }),
    localMods: () => { calls.push('mods'); return ++dllReads === 1 ? Promise.resolve(dllSnapshot(generation)) : dllReply.promise },
    levelSets: () => {
      calls.push(`levels:${dashboard.modsGeneration.value}`)
      return [Promise.resolve(installed), oldReply.promise, newReply.promise][mapReads++]
    },
    evaluateModChanges: async () => { calls.push('evaluate'); return { revision: String(++evaluations), nodes: [], evaluations: [] } },
    listen: async (kind, callback) => { listeners.set(kind, callback); return () => listeners.delete(kind) },
  }
  // Use the real lifecycle, scanner, dashboard and evaluation store. Only the
  // desktop environment and the ordering of actual IPC boundaries are mocked.
  const host = createRenderer({ patchProp() {}, insert() {}, remove() {}, createElement: () => ({}), createText: () => ({}),
    createComment: () => ({}), setText() {}, setElementText() {}, parentNode: () => null, nextSibling: () => null })
  const app = host.createApp({ setup() { useModChangesLifecycle(); return () => null } })
  const window = globalThis.window
  globalThis.window = { __TAURI_INTERNALS__: { metadata: {} } }
  // Establish this game's identity before reusing the module-level stores.
  await dashboard.loadBase()
  app.mount({})
  t.after(() => {
    app.unmount()
    if (window === undefined) delete globalThis.window
    else globalThis.window = window
  })
  await dashboard.ensureLoaded()
  await tick()
  assert.deepEqual(calls, ['mods', `levels:${generation}`, 'evaluate'], 'ordinary startup does not wait on the notification gate')
  assert.strictEqual(local.levelSets.value, installed)
  const visible = changes.evaluation.value

  listeners.get('levels')()
  await tick()
  assert.equal(mapReads, 2)
  listeners.get('mods')()
  oldReply.resolve(stale)
  await tick()
  assert.strictEqual(local.levelSets.value, installed, 'a reply delivered after the DLL notice cannot replace the visible maps')
  assert.equal(dllReads, 2)
  assert.equal(mapReads, 2, 'do not retry on the old DLL generation')
  assert.equal(evaluations, 1)
  assert.strictEqual(changes.evaluation.value, visible)

  dllReply.resolve(dllSnapshot(generation + 1))
  await tick()
  assert.deepEqual(calls, ['mods', `levels:${generation}`, 'evaluate', `levels:${generation}`, 'mods', `levels:${generation + 1}`])
  assert.strictEqual(local.levelSets.value, installed)
  newReply.resolve(updated)
  await tick()
  assert.strictEqual(local.levelSets.value, updated)
  assert.deepEqual(calls.slice(-3), ['mods', `levels:${generation + 1}`, 'evaluate'])
  assert.equal(evaluations, 2)
  assert.equal(local.error.value, null)
  assert.equal(local.scanning.value, false)
})
