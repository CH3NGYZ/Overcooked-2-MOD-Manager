import assert from 'node:assert/strict'
import test from 'node:test'
import { registerHooks } from 'node:module'
import { readFileSync } from 'node:fs'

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
      source: `export const api = new Proxy({}, {get: (_, key) => async (...args) => key === 'rebindLocalMods' && !globalThis.__loadingApi[key] ? args[0] : globalThis.__loadingApi[key](...args)})
        export const watchGameState = async () => () => {}
        export const watchLevelSetCompression = async callback => { globalThis.__compressionEvent = callback; return () => {} }
        export const watchLevelSetScan = async () => () => {}`,
    }
    if (url.endsWith('/src/locale/backend.ts')) return {
      format: 'module', shortCircuit: true, source: 'export const backendMessageOf = String; export const translateBackendMessage = String',
    }
    if (url.endsWith('/src/useNotify.ts')) return {
      format: 'module', shortCircuit: true, source: 'export const useNotify = () => ({error: () => {}})',
    }
    if (url.endsWith('/src/i18n.ts')) return {
      format: 'module', shortCircuit: true,
      source: "export const pickI18n = (messages, fallback) => messages?.['zh-CN'] || fallback",
    }
    return next(url, context)
  },
})


const { useDashboard } = await import('../src/composables/useDashboardStore.ts')
const { useMapSources } = await import('../src/composables/useMapSources.ts')
const { useModRepositoryRefresh } = await import('../src/composables/useModRepositoryRefresh.ts')
const { runtimeModStatus } = await import('../src/modRuntimeStatus.ts')
const { levelSetCardTags } = await import('../src/levelSetStatus.ts')
const { setRefreshSchedulingPaused } = await import('../src/refreshState.ts')
const { createSourceTreeState } = await import('../src/sourceTreeState.ts')
const { buildSourceGroupTree } = await import('../src/composables/useSourceGroupTree.ts')
const { onlineMapReleaseHistory, sameMapRefreshTarget } = await import('../src/onlineReleaseHistory.ts')
const tick = () => new Promise(resolve => setTimeout(resolve, 0))
function deferred() { let resolve, reject; const promise = new Promise((a,b) => { resolve=a; reject=b }); return {promise,resolve,reject} }
const node = (id, parent_id, status = 'pending', error = null) => ({id,parent_id,label:id,url:id+'.toml',status,error})
const repo = (id, source_id) => ({id,source_id,provider:'github',username:'u',repository:id,name:id,enabled:true,download_mode:'release',cached_releases:[]})
const mapTree = (nodes, maps = [], excluded_map_identities = []) => ({ nodes, maps, excluded_map_identities })

test('shared source state clears only descendants and keeps failed empty declarations retryable', () => {
  const state = createSourceTreeState()
  state.declare([node('root'),node('child','root'),node('grandchild','child'),node('sibling','root')])
  assert.deepEqual([...state.begin('child')], ['child','grandchild'])
  assert.deepEqual(state.nodes.value.map(n=>n.id), ['root','child','sibling'])
  state.settle('child','offline')
  assert.equal(state.nodes.value[1].status,'error')
  state.begin('child')
  assert.equal(state.nodes.value[1].error,null)
  const tree = buildSourceGroupTree([{sourceId:'sibling',group:'',item:repo('map','sibling')}], {
    order: state.nodes.value.map(n=>({id:n.id,parentId:n.parent_id,label:n.label,status:n.status})),
    ungrouped:{id:'none',label:'none'},
  })
  assert.equal(tree.find(n=>n.id==='root').count,1)
  assert.equal(tree.find(n=>n.id==='child').groups.length,0)
})

test('source redeclaration replaces metadata and removes deleted notes while preserving loading and error state', () => {
  const state = createSourceTreeState()
  state.declare([{ ...node('same'), label: 'Old', note_i18n: { en: 'Old note' } }])
  state.begin('same')
  state.declare([{ ...node('same'), label: 'New', url: 'new.toml', note_i18n: { en: 'New note' } }])
  assert.deepEqual(state.nodes.value[0], { ...node('same', undefined, 'loading'), label: 'New', url: 'new.toml', note_i18n: { en: 'New note' } })
  state.settle('same', 'offline')
  state.declare([{ ...node('same'), label: 'Without note' }])
  assert.equal(state.nodes.value[0].note_i18n, undefined)
  assert.equal(state.nodes.value[0].label, 'Without note')
  assert.equal(state.nodes.value[0].status, 'error')
  assert.equal(state.nodes.value[0].error, 'offline')
})

test('MOD engine publishes root and pending child titles, waits for every TOML, hides discovery, then refreshes installed first', async () => {
  const root = deferred(), child = deferred(), failed = deferred()
  const source = (id,parent_id) => ({id,parent_id,nickname:id,nickname_i18n:{},note_i18n:{en:id+' source note'},url:id+'.toml',enabled:true})
  let config = {repositories:[],repository_sources:[source('root')],region:'international',platform:'windows'}
  const calls=[]
  let retry=false
  globalThis.__loadingApi = {
    dashboard:async()=>({config:structuredClone(config),game:{kitchen_running:false}}),
    localMods:async()=>({generation:1,mods:[{dll_file:'bound.dll',repository_id:'bound',labels:[],enabled:true}]}),
    modUpdates:async()=>[],config:async()=>structuredClone(config),
    clearRepositorySourceCache:async()=>structuredClone(config),
    importRepositorySource:async(id)=>{
      calls.push('toml:'+id)
      if(id==='root') { await root.promise; config={...config,repositories:[repo('ordinary','root')],repository_sources:[source('root'),source('child','root'),source('failed','root')]} }
      if(id==='child') { await child.promise; config.repositories.push(repo('bound','child')) }
      if(id==='failed') { if(!retry) await failed.promise; else config.repositories.push(repo('recovered','failed')) }
      return {access_error:null}
    },
    refreshModRepository:async(id,force)=>{calls.push(['api',id,force]);return{cached_releases:[],release_prerelease_metadata:{}}},
    discoverCommunityRepositories:async()=>{throw Error('discovery must stay paused')},
    syncDependencySnapshots:async()=>{},
  }
  const d=useDashboard(), e=useModRepositoryRefresh()
  await d.load(); const pending=e.refreshEverything()
  await tick(); assert.deepEqual(calls,['toml:root'])
  root.resolve(); await tick(); await tick()
  assert.equal(d.config.value.repositories[0].id,'ordinary')
  assert.equal(e.sourceNodes.value.find(n=>n.id==='child').status,'loading')
  assert.deepEqual(e.sourceNodes.value.find(n=>n.id==='child').note_i18n,{en:'child source note'})
  assert.equal(e.sourceNodes.value.find(n=>n.id==='failed').status,'pending')
  assert.ok(!calls.some(Array.isArray))
  child.resolve(); await tick(); await tick()
  assert.ok(d.config.value.repositories.some(r=>r.id==='bound'))
  assert.ok(!calls.some(Array.isArray))
  failed.reject(Error('offline')); const errors=await pending
  assert.equal(errors.length,1)
  assert.equal(e.sourceNodes.value.find(n=>n.id==='failed').status,'error')
  assert.deepEqual(calls.filter(Array.isArray),[['api','bound',false],['api','ordinary',false]])
  retry=true;calls.length=0
  await e.refreshSource('failed')
  assert.deepEqual(calls,['toml:failed',['api','recovered',false]])
  assert.equal(d.config.value.repositories.length,3)
})

test('MOD absence needs all current catalog documents and a matching local rebind', async () => {
  const root = 'catalog-root', child = 'catalog-child'
  const source = (id, parent_id) => ({ id, parent_id, nickname: id, url: id + '.toml' })
  let config = { repositories: [], repository_sources: [source(root)], region: 'global', platform: 'windows' }
  const local = { dll_file: 'BepInEx/plugins/local.dll', guid: 'known.local', enabled: true,
    status: 'unbound', labels: ['unlisted'], update_available: false }
  const slowRebind = deferred(), rebindStarted = deferred(), childStarted = deferred(), failedRead = deferred()
  const applied = { ...repo('catalog-other', child), download_mode: 'repository_file' }
  let fail = true
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    config: async () => structuredClone(config),
    localMods: async () => ({ generation: 41, mods: [local] }), modUpdates: async () => [],
    rebindLocalMods: async mods => {
      if (config.repositories.includes(applied)) { rebindStarted.resolve(); await slowRebind.promise }
      return mods
    },
    importRepositorySource: async id => {
      if (id === root) config = { ...config, repository_sources: [source(root), source(child, root)] }
      if (id === child) {
        if (fail) { childStarted.resolve(); return failedRead.promise }
        config = { ...config, repositories: [applied] }
      }
      return { access_error: null }
    },
    syncDependencySnapshots: async () => {},
  }
  const d = useDashboard(), e = useModRepositoryRefresh()
  const label = () => runtimeModStatus(d.mods.value[0], d.mods.value, d.config.value.repositories, e.runtimeState.value).mod.labels[0]
  await d.load()
  assert.equal(d.modBindingCurrent.value, true)
  assert.equal(label(), 'unbound', 'a config snapshot alone never proves absence')
  const first = e.refreshEverything()
  await childStarted.promise
  assert.equal(label(), 'unbound', 'reading the parent does not establish its child')
  failedRead.resolve({ access_error: 'catalog child offline' })
  assert.match((await first)[0], /catalog child offline/)
  assert.equal(label(), 'unbound', 'a failed child cannot prove absence')

  fail = false
  assert.deepEqual(await e.refreshSource(child), [])
  await rebindStarted.promise
  assert.equal(e.sourceNodes.value.find(row => row.id === child).status, 'ready')
  assert.equal(e.anyRefreshing.value, false)
  assert.equal(d.modBindingCurrent.value, false)
  assert.equal(label(), 'unbound', 'an applied catalog still needs its matching local rebind')
  slowRebind.resolve()
  await tick()
  assert.equal(label(), 'unlisted')

  e.invalidateRefresh()
  assert.equal(label(), 'unbound', 'changing source generation revokes earlier document evidence')
  assert.deepEqual(await e.refreshEverything(), [])
  assert.equal(label(), 'unlisted')
  config = { ...config, repository_sources: [source(root), { ...source(child, root), url: 'changed-child.toml' }] }
  await d.reloadConfig()
  assert.equal(d.modBindingCurrent.value, true)
  assert.equal(label(), 'unbound', 'an edited URL cannot inherit proof from the old declaration')
  assert.deepEqual(await e.refreshSource(child), [])
  assert.equal(label(), 'unlisted')
})

test('bound checks follow a deliberately installed regional repository, not a matching GUID or a stale package ID', async () => {
  const source = { id: 'regional', nickname: 'Author', url: 'author.toml', enabled: true }
  const common = { repository_group: 'fixture', plugin_guid: 'oc2.web', channel: 'all', install_target: 'BepInEx/plugins' }
  const original = { ...repo('author', source.id), ...common, region: 'global' }
  const mirror = { ...repo('mirror', source.id), ...common, region: 'cn', provider: 'gitee' }
  const local = { dll_file: 'Web.dll', version: '1.0', guid: common.plugin_guid, labels: [], enabled: true,
    repository_id: original.id, package_id: original.id,
    repository_binding: { provider: 'github', owner: 'u', repository: original.repository, channel: 'all', tag: 'v1.0' } }
  const config = { repositories: [original, mirror], repository_sources: [source], region: 'cn', platform: 'windows' }
  const calls = []
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    config: async () => structuredClone(config),
    localMods: async () => ({ generation: 41, mods: [structuredClone(local)] }),
    modUpdates: async () => [], importRepositorySource: async () => ({ access_error: null }),
    rebindLocalMods: async mods => mods,
    refreshModRepository: async id => { calls.push(id); return { cached_releases: [], release_prerelease_metadata: {} } },
  }
  const dashboard = useDashboard(), engine = useModRepositoryRefresh()
  await dashboard.load()
  assert.equal((await engine.refreshBoundRepositories()).targets, 1)
  assert.deepEqual(calls, ['author'])
  local.package_id = 'stale'
  await dashboard.load()
  assert.equal((await engine.refreshBoundRepositories()).targets, 0)
  local.package_id = original.id
  original.cross_region_for = 'global'
  await dashboard.load()
  assert.equal((await engine.refreshBoundRepositories()).targets, 0)
  delete original.cross_region_for
  mirror.enabled = false
  await dashboard.load()
  assert.equal((await engine.refreshBoundRepositories()).targets, 0)
  assert.deepEqual(calls, ['author'])
})

test('first bound check refreshes the replacement after catalog import and local rebind', async () => {
  const source = { id: 'moves', nickname: 'Moves', url: 'moves.toml' }
  const old = { ...repo('old', source.id), provider: 'gitee' }
  const next = { ...repo('new', source.id), channel: 'all', asset_rules: [{ type: 'glob', value: '*.zip' }] }
  const local = { dll_file: 'BepInEx/plugins/Local.dll', repository_id: old.id, version: '1.0.0', labels: [],
    repository_binding: { provider: old.provider, owner: old.username, repository: old.repository, channel: 'all', tag: 'v1.0.0' } }
  let config = { repositories: [old], repository_sources: [source], region: 'international', platform: 'windows' }
  const rebindStarted = deferred(), rebindDone = deferred()
  const calls = []
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    config: async () => structuredClone(config),
    localMods: async () => ({ generation: 42, mods: [local] }), modUpdates: async () => [],
    importRepositorySource: async id => {
      calls.push(`catalog:${id}`)
      config = { ...config, repositories: [repo('unrelated', source.id), next] }
      return { access_error: null }
    },
    rebindLocalMods: async mods => {
      if (!config.repositories.includes(next)) return mods
      calls.push('rebind')
      rebindStarted.resolve()
      await rebindDone.promise
      return mods.map(mod => ({ ...mod, replacement_repository_id: next.id }))
    },
    refreshModRepository: async id => {
      calls.push(`release:${id}`)
      return { cached_releases: [{ tag_name: 'v2.0.0', version: '2.0.0', draft: false,
        assets: [{ name: 'Mod.zip', download_url: 'https://example.invalid/Mod.zip' }] }], release_prerelease_metadata: {} }
    },
  }
  const dashboard = useDashboard(), engine = useModRepositoryRefresh()
  await dashboard.load()
  const result = engine.refreshBoundRepositories()
  await rebindStarted.promise
  assert.deepEqual(calls, ['catalog:moves', 'rebind'])
  rebindDone.resolve()
  assert.deepEqual(await result, { refreshed: 1, updated: 1, targets: 1, errors: [] })
  assert.deepEqual(calls, ['catalog:moves', 'rebind', 'release:new'])
  assert.deepEqual(dashboard.mods.value[0], { ...local, replacement_repository_id: next.id })
})

test('failed built-in source reapply removes the old replacement even with unchanged config', async () => {
  const source = { id: 'official', nickname: 'Official', url: 'official.toml', builtin: true }
  const target = { ...repo('new', source.id), channel: 'all' }
  const local = { dll_file: 'BepInEx/plugins/Mod.dll', repository_id: 'old', replacement_repository_id: target.id,
    repository_binding: { provider: 'gitee', owner: 'u', repository: 'old', channel: 'all', tag: 'v1.0.0' },
    status: 'update_available', update_available: true, labels: ['update_available'] }
  const config = { repositories: [target], repository_sources: [source], region: 'international', platform: 'windows' }
  let applied = true
  const calls = []
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    config: async () => structuredClone(config),
    localMods: async () => ({ generation: 43, mods: [local] }), modUpdates: async () => [],
    importRepositorySource: async () => {
      calls.push('reapply failed')
      applied = false
      return { access_error: 'offline' }
    },
    rebindLocalMods: async mods => {
      calls.push('rebind')
      return applied ? mods : mods.map(mod => ({ ...mod, replacement_repository_id: null,
        status: 'bound_repository_missing', update_available: false, labels: ['bound_repository_missing'] }))
    },
    refreshModRepository: async () => { calls.push('release') },
  }
  const dashboard = useDashboard(), engine = useModRepositoryRefresh()
  await dashboard.load()
  calls.length = 0
  const result = await engine.refreshBoundRepositories()
  assert.deepEqual(calls, ['reapply failed', 'rebind'])
  assert.deepEqual(result, { refreshed: 0, updated: 0, targets: 0, errors: ['Official: offline'] })
  assert.deepEqual(dashboard.config.value, config)
  assert.equal(dashboard.mods.value[0].replacement_repository_id, null)
})

test('cached maps reconstruct source titles and notes before an incremental tree arrives', async () => {
  const e = useMapSources()
  const cached = [
    { ...repo('cached-a', 'cached-source'), source_name: 'Cached source', source_name_i18n: { en: 'English source' },
      source_note_i18n: { en: 'Source instructions' }, note_i18n: { en: 'Map instructions' } },
    { ...repo('cached-b', 'cached-source'), source_note_i18n: { en: 'Source instructions' } },
    { ...repo('cached-c', 'plain-source'), note_i18n: { en: 'Must not become a source note' } },
  ]
  globalThis.__loadingApi = { maps: async () => cached }
  await e.loadMaps()
  assert.deepEqual(e.sourceNodes.value.map(node => node.id), ['cached-source', 'plain-source'])
  assert.equal(e.sourceNodes.value[0].label, 'Cached source')
  assert.deepEqual(e.sourceNodes.value[0].label_i18n, { en: 'English source' })
  assert.deepEqual(e.sourceNodes.value[0].note_i18n, { en: 'Source instructions' })
  assert.equal(e.sourceNodes.value[1].note_i18n, undefined)
  assert.equal(e.refreshingHint.value.catalog.ready, false, 'cached ready titles do not prove a catalog read')
})

test('map engine publishes channel snapshots immediately, keeps successful siblings after failure and scopes retry to the requested branch', async () => {
  const source=deferred(), requests=[];let progress
  const e=useMapSources()
  const first={...repo('root-map','root'),level_set_name:'Root',author:'A'}
  const nested={...repo('nested-map','child'),level_set_name:'Nested',author:'A'}
  const nodes=[{...node('root',null,'ready'),note_i18n:{en:'Root source'}},{...node('child','root','loading'),note_i18n:{ja:'子ソース'}},node('failed','root')]
  globalThis.__loadingApi={
    refreshMapSources:async(pass,force,onProgress,id)=>{requests.push(['toml',force,id]);progress=onProgress;await source.promise;return mapTree(nodes,[first,nested])},
    refreshMapReleases:async(id,force)=>{requests.push(['api',id,force]);return{...[first,nested].find(map=>map.id===id),builtin:false,latest_release:null,latest_tag:null,cached_release_count:0,cached_at:123,last_error:null}},
    syncDependencySnapshots:async()=>{},maps:async()=>e.maps.value,
  }
  const pending=e.refreshAll();await tick()
  progress(mapTree(nodes,[first]));await tick()
  assert.deepEqual(e.maps.value.map(m=>m.id),['root-map'])
  assert.equal(e.sourceNodes.value[1].status,'loading')
  assert.deepEqual(e.sourceNodes.value[1].note_i18n,{ja:'子ソース'})
  assert.equal(requests.length,2, 'the ordinary map starts its Release check from the first source snapshot')
  assert.deepEqual(requests[1], ['api', first.id, false])
  nodes[1].status='ready';nodes[2].status='error';nodes[2].error='offline'
  progress(mapTree(nodes,[first,nested]));source.resolve();await pending
  assert.equal(e.maps.value.length,2,'one failed source cannot restore or erase successful cards')
  globalThis.__loadingApi.refreshMapSources=async(pass,force,onProgress,id)=>{
    requests.push(['retry',force,id]);
    assert.deepEqual(e.maps.value.map(m=>m.id),['root-map'],'branch cards are removed before HTTP')
    const result = mapTree(nodes.map(n=>n.id==='child'?{...n,status:'ready'}:n),[first,nested])
    onProgress(result)
    return result
  }
  requests.length=0;await e.refreshSource({id:'child'})
  assert.deepEqual(requests,[['retry',false,'child'],['api','nested-map',false]])
})

test('ordinary map releases start other platforms while four GitHub calls are pending', async () => {
  const e = useMapSources(), gate = deferred()
  const entries = ['github', 'github', 'github', 'github', 'github', 'gitee', 'gitcode']
    .map((provider, i) => ({ ...repo(`platform-${i}`, 'platform-root'), provider }))
  const card = { ...repo('platform-card', 'platform-root'), provider: 'gitee' }
  const catalog = [...entries, card], calls = []
  globalThis.__loadingApi = {
    maps: async () => catalog,
    refreshMapReleases: async (id, force, pass) => {
      const map = catalog.find(entry => entry.id === id)
      calls.push({ id, force, pass })
      if (map.provider === 'github') await gate.promise
      return { ...map, latest_tag: 'v2' }
    },
    syncDependencySnapshots: async () => {},
  }
  await e.loadMaps({ force: true })
  const pending = e.refreshReleases(entries)
  try {
    await tick()
    assert.deepEqual(calls.map(call => call.id), ['platform-0', 'platform-1', 'platform-2', 'platform-3', 'platform-5', 'platform-6'])
    assert.equal(e.maps.value[5].latest_tag, 'v2')
    assert.equal(e.maps.value[6].latest_tag, 'v2')
    assert.equal((await e.refreshReleases([entries[4]], { trigger: 'single' })).refreshed, 0, 'queued map is already selected')
    assert.equal((await e.refreshReleases([card], { trigger: 'single' })).refreshed, 1)
    assert.equal(e.maps.value[7].latest_tag, 'v2')
    assert.notEqual(calls.at(-1).pass, calls[0].pass, 'single-card action owns its pass')
    assert.ok(calls.every(call => call.force === false))
  } finally {
    gate.resolve()
    await pending
  }
})

test('map progress batches share four GitHub workers and let other platforms finish before catalog commit', async () => {
  const e = useMapSources(), catalog = deferred(), gate = deferred()
  const nodes = [node('queue-root', null, 'ready'), node('queue-slow', 'queue-root', 'loading')]
  const entries = Array.from({ length: 9 }, (_, i) => ({ ...repo(`queue-${i}`, 'queue-root'), pending_catalog_commit: true,
    provider: i === 7 ? 'gitee' : i === 8 ? 'gitcode' : 'github' }))
  const calls = []
  let publish, passId, active = 0, peak = 0, syncs = 0
  globalThis.__loadingApi = {
    config: async () => useDashboard().config.value,
    refreshMapSources: async (pass, _force, onProgress) => {
      passId = pass; publish = onProgress
      await catalog.promise
      return mapTree(nodes.map(entry => ({ ...entry, status: 'ready' })), entries.map(entry => ({ ...entry, pending_catalog_commit: false })))
    },
    refreshMapReleases: async (id, force, pass) => {
      calls.push({ id, force, pass })
      const entry = entries.find(map => map.id === id)
      if (entry.provider === 'github') {
        peak = Math.max(peak, ++active)
        if (id !== entries[0].id) await gate.promise
        active--
      }
      return { ...entry, latest_tag: 'v2' }
    },
    syncDependencySnapshots: async () => { syncs++ },
  }
  const refresh = e.refreshAll()
  try {
    await tick()
    publish(mapTree(nodes, entries.slice(0, 4)))
    publish(mapTree(nodes, entries))
    await tick()
    assert.equal(peak, 4)
    assert.equal(active, 4)
    assert.ok(e.maps.value.slice(7).every(entry => entry.latest_tag === 'v2'), 'later platforms finish while GitHub and catalog are pending')
    assert.equal(e.maps.value[0].latest_tag, 'v2', 'a busy sibling and pending catalog cannot delay the result')
    assert.equal(e.maps.value[0].pending_catalog_commit, true)
    assert.equal(syncs, 0)
    catalog.resolve()
    await tick()
    assert.equal(e.maps.value[0].latest_tag, 'v2')
    assert.equal(e.maps.value[0].pending_catalog_commit, false)
  } finally {
    gate.resolve(); catalog.resolve(); await refresh
  }
  assert.deepEqual(calls.map(call => call.id).sort(), entries.map(entry => entry.id))
  assert.ok(calls.every(call => call.pass === passId && !call.force))
  assert.ok(e.maps.value.every(entry => entry.latest_tag === 'v2' && !entry.pending_catalog_commit))
  assert.equal(syncs, 1)
})

test('map source save failure restores trusted cards and ignores late ordinary Release results', async () => {
  const e = useMapSources(), catalog = deferred(), release = deferred()
  const old = { ...repo('save-rebound', 'save-root'), repository: 'old', latest_tag: 'v1' }
  const next = { ...old, repository: 'new', latest_tag: null, pending_catalog_commit: true }
  const nodes = [node('save-root', null, 'ready')]
  let requested = 0
  globalThis.__loadingApi = {
    maps: async () => [old], config: async () => useDashboard().config.value,
    refreshMapSources: async (_pass, _force, publish) => {
      publish(mapTree(nodes, [next]))
      await catalog.promise
      throw Error('catalog save failed')
    },
    refreshMapReleases: () => { requested++; return release.promise },
    syncDependencySnapshots: async () => {},
  }
  await e.loadMaps({ force: true })
  const refresh = e.refreshAll()
  await tick()
  assert.equal(requested, 1)
  assert.equal(e.maps.value[0].repository, 'new')
  catalog.resolve()
  await tick()
  release.resolve({ ...next, latest_tag: 'v2' })
  await refresh
  assert.deepEqual(e.maps.value, [old])
  assert.equal(e.refreshingHint.value.catalog.ready, false)
  globalThis.__loadingApi.refreshMapSources = async () => mapTree(nodes, [{ ...next, pending_catalog_commit: false }])
  globalThis.__loadingApi.refreshMapReleases = async () => ({ ...next, latest_tag: 'v2', pending_catalog_commit: false })
  await e.refreshAll()
  assert.equal(e.maps.value[0].latest_tag, 'v2')
  assert.equal(e.maps.value[0].repository, 'new')
})

for (const ending of ['save failure', 'invalidation', 'child failure', 'success']) {
  test(`map single-source refresh restores or commits its trusted snapshot on ${ending}`, async () => {
    const e = useMapSources(), catalog = deferred(), release = deferred()
    const root = node('rollback-root', null, 'ready')
    const branch = node('rollback-branch', root.id, 'ready')
    const child = node('rollback-child', branch.id, 'ready')
    const sibling = node('rollback-sibling', root.id, 'ready')
    const added = node('rollback-added', branch.id, 'ready')
    const old = { ...repo('rollback-map', branch.id), latest_tag: 'v1' }
    const oldChild = repo('rollback-child-map', child.id)
    const untouched = repo('rollback-other', sibling.id)
    const next = { ...old, latest_tag: null, pending_catalog_commit: true }
    const nextChild = repo('rollback-added-map', added.id)
    const nodes = [root, branch, child, sibling]
    let publish, calls = [], passId
    globalThis.__loadingApi = {
      config: async () => useDashboard().config.value,
      refreshMapSources: async () => mapTree(nodes, [old, oldChild, untouched]),
      refreshMapReleases: async id => [old, oldChild, untouched].find(map => map.id === id),
      syncDependencySnapshots: async () => {},
    }
    await e.refreshAll()
    const beforeMaps = e.maps.value, beforeNodes = e.sourceNodes.value
    globalThis.__loadingApi.refreshMapSources = async (pass, force, callback, sourceId) => {
      passId = pass; publish = callback
      assert.equal(sourceId, branch.id)
      assert.equal(force, false)
      assert.deepEqual(e.maps.value.map(map => map.id), [untouched.id])
      callback(mapTree([root, branch, sibling, added], [next, nextChild, { ...untouched, latest_tag: 'stale' }]))
      await catalog.promise
      if (ending === 'save failure') throw Error('catalog save failed')
      if (ending === 'child failure') return mapTree(
        [root, branch, { ...child, status: 'error', error: 'child offline' }, sibling],
        [{ ...next, pending_catalog_commit: false }, untouched],
      )
      return mapTree([root, branch, sibling, added], [
        { ...next, pending_catalog_commit: false }, nextChild, untouched,
      ])
    }
    globalThis.__loadingApi.refreshMapReleases = async (id, force, pass) => {
      calls.push({ id, force, pass })
      await release.promise
      return { ...(id === old.id ? next : nextChild), latest_tag: 'v2', pending_catalog_commit: true }
    }
    const refresh = e.refreshSource(branch)
    try {
      await tick()
      assert.equal(e.maps.value.find(map => map.id === untouched.id), beforeMaps.find(map => map.id === untouched.id))
      assert.equal(e.sourceNodes.value.find(node => node.id === sibling.id), beforeNodes.find(node => node.id === sibling.id))
      if (ending === 'invalidation') e.invalidateRefresh()
      catalog.resolve()
      await tick()
      release.resolve()
      await refresh
      publish(mapTree([], []))
      if (ending === 'save failure' || ending === 'invalidation') {
        assert.deepEqual(e.maps.value, beforeMaps)
        assert.deepEqual(e.sourceNodes.value, beforeNodes)
      } else {
        assert.equal(e.maps.value.find(map => map.id === old.id).latest_tag, 'v2')
        assert.equal(e.maps.value.find(map => map.id === old.id).pending_catalog_commit, false)
        assert.ok(e.maps.value.every(map => map.id !== oldChild.id))
        assert.equal(e.sourceNodes.value.find(node => node.id === sibling.id), beforeNodes.find(node => node.id === sibling.id))
        if (ending === 'child failure') {
          assert.equal(e.sourceNodes.value.find(node => node.id === child.id).error, 'child offline')
          assert.ok(e.maps.value.every(map => map.id !== nextChild.id))
        } else assert.equal(e.maps.value.find(map => map.id === nextChild.id).latest_tag, 'v2')
      }
      assert.deepEqual(calls.map(call => call.id).sort(), [old.id, nextChild.id].sort())
      assert.ok(calls.every(call => call.pass === passId && call.force === false))
    } finally {
      catalog.resolve(); release.resolve(); await refresh
      await e.whenIdle()
    }
  })
}

test('MOD source config read failure keeps the trusted config and attaches the source error', async () => {
  const config={repositories:[repo('before','snapshot-failure')],repository_sources:[{id:'snapshot-failure',nickname:'snapshot-failure',url:'child.toml'}],region:'international',platform:'windows'}
  let fail=false
  globalThis.__loadingApi={
    dashboard:async()=>({config:structuredClone(config),game:{kitchen_running:false}}),
    localMods:async()=>({generation:2,mods:[]}),modUpdates:async()=>[],
    config:async()=>{if(fail)throw Error('snapshot read failed');return structuredClone(config)},
    importRepositorySource:async()=>{fail=true;return {access_error:null}},
  }
  const d=useDashboard(),e=useModRepositoryRefresh()
  await d.load()
  const errors=await e.refreshSourceChain('snapshot-failure')
  assert.ok(errors.some(text=>text.includes('snapshot read failed')))
  const source=e.sourceNodes.value.find(n=>n.id==='snapshot-failure')
  assert.equal(source.status,'error')
  assert.match(source.error,/snapshot read failed/)
  assert.equal(d.config.value.repositories[0].id,'before')
})

test('MOD full refresh failure retains exact platform verdicts and never clears backend source snapshots', async () => {
  const trusted = { ...repo('promoted', 'trusted-source'), cached_releases: [],
    release_prerelease_metadata: { 'v1.0.0-beta': false }, releases_cached_at: 123 }
  const manual = repo('manual-without-source')
  const config = { repositories: [trusted, manual], repository_sources: [
    { id: 'trusted-source', nickname: 'Trusted', url: 'trusted.toml' },
  ], region: 'international', platform: 'windows' }
  const requests = []
  let clears = 0, scans = 0
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    localMods: async () => { scans++; return { generation: 10, mods: [] } },
    modUpdates: async () => [], config: async () => structuredClone(config),
    clearRepositorySourceCache: async () => { clears++; config.repositories = []; return structuredClone(config) },
    importRepositorySource: async () => {
      assert.deepEqual(useDashboard().config.value.repositories, [trusted, manual])
      throw Error('source offline')
    },
    refreshModRepository: async (id, force) => {
      requests.push([id, force]); throw Error('API offline')
    },
    syncDependencySnapshots: async () => {},
  }
  const d = useDashboard(), e = useModRepositoryRefresh()
  await d.load()
  const previousScans = scans
  const errors = await e.refreshEverything({ force: true })
  assert.ok(errors.some(error => error.includes('source offline')))
  assert.ok(!errors.some(error => error.includes('API offline')), 'a failed main file cannot start this pass with stale Release targets')
  assert.equal(clears, 0)
  assert.equal(scans, previousScans, 'source refresh must not rescan DLLs')
  assert.deepEqual(requests, [])
  assert.deepEqual(d.config.value.repositories[0].release_prerelease_metadata, trusted.release_prerelease_metadata)
  assert.equal(d.config.value.repositories[0].releases_cached_at, 123)
  assert.equal(e.sourceNodes.value.find(node => node.id === 'trusted-source').status, 'error')
})

test('MOD source refresh never requests or declares a child whose ancestor excludes the current region', async () => {
  const sources = [
    { id: 'restricted-root', nickname: 'Mainland root', url: 'root.toml', region: 'cn' },
    { id: 'restricted-child', parent_id: 'restricted-root', nickname: 'Child', url: 'child.toml' },
    { id: 'available', nickname: 'Global source', url: 'global.toml', region: 'global', note_i18n: { en: 'Global note' } },
  ]
  const config = { repositories: [], repository_sources: sources, region: 'global', platform: 'windows' }
  const requests = []
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    localMods: async () => ({ generation: 3, mods: [] }), modUpdates: async () => [],
    config: async () => structuredClone(config),
    importRepositorySource: async id => { requests.push(id); return { access_error: null } },
  }
  const d = useDashboard(), e = useModRepositoryRefresh()
  await d.load()
  assert.deepEqual(await e.refreshSourceChain('restricted-child'), [])
  assert.deepEqual(await e.refreshSourceChain('available'), [])
  assert.deepEqual(requests, ['available'])
  assert.deepEqual(e.sourceNodes.value.map(node => node.id), ['available'])
  assert.deepEqual(e.sourceNodes.value[0].note_i18n, { en: 'Global note' })
})

test('map branch progress only publishes its scope, including newly declared descendants', async () => {
  const e = useMapSources(), gate = deferred(), requests = []
  const first = { ...repo('scope-a', 'scope'), level_set_name: 'A', latest_tag: '1' }
  const other = { ...repo('scope-b', 'other-scope'), level_set_name: 'B', latest_tag: '1' }
  const nodes = [node('scope', null, 'ready'), node('other-scope', null, 'ready')]
  globalThis.__loadingApi = {
    refreshMapSources: async (_pass, _force, progress) => { const result = mapTree(nodes, [first, other]); progress(result); return result },
    refreshMapReleases: async id => [first, other].find(map => map.id === id),
    syncDependencySnapshots: async () => {}, config: async () => useDashboard().config.value,
  }
  await e.refreshAll()
  const untouched = e.maps.value.find(map => map.id === other.id)
  const untouchedNode = e.sourceNodes.value.find(node => node.id === 'other-scope')
  const added = { ...repo('scope-child', 'new-scope-child'), level_set_name: 'Child' }
  const updated = { ...first, latest_tag: '2' }
  const staleSibling = { ...other, latest_tag: '999' }
  globalThis.__loadingApi.refreshMapSources = async (_pass, _force, progress, sourceId) => {
    assert.equal(sourceId, 'scope')
    progress(mapTree(nodes, [updated, staleSibling]))
    // The new child is only available in the terminal result.
    await gate.promise
    return mapTree([...nodes, node('new-scope-child', 'scope', 'ready')], [updated, staleSibling, added])
  }
  globalThis.__loadingApi.refreshMapReleases = async id => { requests.push(id); return [updated, added].find(map => map.id === id) }
  const pending = e.refreshSource({ id: 'scope' })
  await tick()
  const evidence = {
    globalBusy: e.preparingSources.value,
    untouched: e.maps.value.find(map => map.id === other.id),
    untouchedNode: e.sourceNodes.value.find(node => node.id === 'other-scope'),
    requests: [...requests],
  }
  gate.resolve(); await pending
  assert.deepEqual(evidence.requests, [first.id], 'branch Release starts while the new child is pending')
  assert.equal(evidence.globalBusy, false, 'unrelated source buttons must not inherit source preparation')
  assert.equal(evidence.untouched, untouched, 'channel snapshots cannot publish another source even when API cache changed')
  assert.equal(evidence.untouchedNode, untouchedNode, 'unrelated declaration/status references stay stable')
  assert.equal(e.maps.value.find(map => map.id === other.id), untouched, 'final snapshot must obey the same projection')
  assert.deepEqual(requests.sort(), ['scope-a', 'scope-child'], 'a new descendant joins only this branch Release queue')
})

test('MOD group Release refresh does not publish unrelated repositories from a final config reread', async () => {
  const a = repo('group-a', 'same-source'), b = { ...repo('group-b', 'same-source'), name: 'Unselected' }
  let config = { repositories: [a, b], repository_sources: [{ id: 'same-source', nickname: 'Source', url: 'source.toml' }], region: 'global', platform: 'windows' }
  const requests = [], d = useDashboard(), e = useModRepositoryRefresh()
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    localMods: async () => ({ generation: 30, mods: [] }), modUpdates: async () => [],
    config: async () => structuredClone(config),
    refreshModRepository: async id => {
      requests.push(id)
      config = { ...config, repositories: [{ ...a, name: 'Refreshed A' }, { ...b, name: 'Backend B changed' }] }
      return { cached_releases: [{ tag_name: '2', assets: [] }], cached_releases_complete: true, release_prerelease_metadata: {} }
    },
  }
  await d.load()
  const untouched = d.config.value.repositories[1]
  assert.deepEqual(await e.refreshMany([d.config.value.repositories[0]]), [])
  assert.deepEqual(requests, ['group-a'])
  assert.equal(d.config.value.repositories[1], untouched, 'group refresh cannot replace an unrelated row at finalize')
  assert.equal(d.config.value.repositories[1].name, 'Unselected')
  assert.equal(d.config.value.repositories[0].cached_releases[0].tag_name, '2')
  assert.equal(d.config.value.repositories[0].cached_releases_complete, true, 'complete pagination survives the immediate config snapshot patch')
})

test('MOD local source reload applies new children without replacing unrelated source data or marking it pending', async () => {
  const source = (id, parent_id) => ({ id, parent_id, nickname: id, url: id + '.toml' })
  let config = { repositories: [repo('local-a', 'local-source'), { ...repo('local-b', 'unselected-source'), name: 'Trusted B' }],
    repository_sources: [source('local-source'), source('unselected-source')], region: 'global', platform: 'windows' }
  const d = useDashboard(), e = useModRepositoryRefresh(), requests = []
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    localMods: async () => ({ generation: 31, mods: [] }), modUpdates: async () => [],
    config: async () => structuredClone(config),
    importRepositorySource: async id => {
      requests.push('source:' + id)
      if (id === 'local-source') config = { ...config,
        repository_sources: [source('local-source'), source('unselected-source'), source('local-child', 'local-source')],
        repositories: [repo('local-a', 'local-source'), { ...repo('local-b', 'unselected-source'), name: 'Backend B changed' }, repo('child-map', 'local-child')],
      }
      return { access_error: null }
    },
    refreshModRepository: async id => { requests.push(id); return { cached_releases: [], release_prerelease_metadata: {} } },
  }
  await d.load()
  const untouched = d.config.value.repositories[1], untouchedSource = d.config.value.repository_sources[1]
  assert.deepEqual(await e.refreshSource('local-source'), [])
  assert.equal(d.config.value.repositories.find(repo => repo.id === 'local-b'), untouched)
  assert.equal(d.config.value.repository_sources.find(source => source.id === 'unselected-source'), untouchedSource)
  assert.equal(e.sourceNodes.value.find(node => node.id === 'unselected-source').status, 'ready', 'an untouched declared source is never scheduled as pending')
  assert.deepEqual(requests, ['source:local-source', 'source:local-child', 'local-a', 'child-map'])
})

test('MOD full pass rebuilds only the online projection after main success, hiding stale grandchildren until their parent commits', async () => {
  const root = deferred(), child = deferred(), leaf = deferred(), release = deferred(), calls = []
  const source = (id, parent_id) => ({ id, parent_id, nickname: id, url: id + '.toml' })
  const oldChild = repo('projection-old-child', 'projection-child'), oldGrand = repo('projection-old-grand', 'projection-old-grand-source')
  const main = repo('projection-main', 'projection-root'), nextChild = repo('projection-new-child', 'projection-child')
  let config = { repositories: [oldChild, oldGrand], repository_sources: [source('projection-root'), source('projection-child', 'projection-root'), source('projection-old-grand-source', 'projection-child')], region: 'global', platform: 'windows' }
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    localMods: async () => ({ generation: 32, mods: [] }), modUpdates: async () => [], config: async () => structuredClone(config),
    importRepositorySource: async id => {
      calls.push('source:' + id)
      if (id === 'projection-root') { await root.promise; config = { ...config, repositories: [main, oldChild, oldGrand] } }
      if (id === 'projection-child') { await child.promise; config = { ...config, repositories: [main, nextChild], repository_sources: [source('projection-root'), source('projection-child', 'projection-root'), source('projection-leaf', 'projection-child')] } }
      if (id === 'projection-leaf') await leaf.promise
      return { access_error: null }
    },
    refreshModRepository: async id => { calls.push('api:' + id); await release.promise; return { cached_releases: [], release_prerelease_metadata: {} } },
    syncDependencySnapshots: async () => {},
  }
  const d = useDashboard(), e = useModRepositoryRefresh()
  await d.load()
  const before = e.visibleRepositories.value
  const pending = e.refreshEverything()
  await tick()
  assert.equal(e.repositoriesLoading.value, true, 'full batch remains busy while reading the main document')
  assert.deepEqual(e.visibleRepositories.value, before, 'pending main cannot clear trusted old online cards')
  root.resolve(); await tick(); await tick()
  assert.deepEqual(e.visibleRepositories.value.map(row => row.id), [main.id])
  assert.deepEqual(e.visibleSources.value.map(row => row.id), ['projection-root', 'projection-child'])
  assert.ok(!e.sourceNodes.value.some(row => row.id === 'projection-old-grand-source'), 'old deep headings cannot appear before their parent document succeeds')
  assert.ok(d.config.value.repositories.some(row => row.id === oldChild.id), 'online clearing must preserve global trusted bindings')
  assert.ok(d.config.value.repositories.some(row => row.id === oldGrand.id))
  assert.ok(!calls.some(call => call.startsWith('api:')))
  child.resolve(); await tick(); await tick()
  assert.deepEqual(e.visibleRepositories.value.map(row => row.id), [main.id, nextChild.id])
  assert.deepEqual(e.visibleSources.value.map(row => row.id), ['projection-root', 'projection-child', 'projection-leaf'])
  assert.ok(!calls.some(call => call.startsWith('api:')))
  leaf.reject(Error('leaf offline')); await tick(); await tick()
  assert.equal(e.sourceNodes.value.find(row => row.id === 'projection-leaf').status, 'error')
  assert.equal(e.repositoriesLoading.value, true, 'full spinner covers the final Release queue too')
  assert.deepEqual(calls.filter(call => call.startsWith('api:')).sort(), ['api:' + main.id, 'api:' + nextChild.id].sort())
  release.resolve(); const errors = await pending
  assert.equal(errors.length, 1)
  assert.equal(e.repositoriesLoading.value, false)
  assert.equal(e.anyRefreshing.value, false)
})

test('map main failure preserves the old tree/cards and starts zero ordinary Release calls or unrelated MOD publication', async () => {
  const e = useMapSources(), d = useDashboard(), gate = deferred(), calls = []
  const old = { ...repo('failure-map', 'failure-map-child'), level_set_name: 'Old' }
  const nodes = [node('failure-map-root', null, 'ready'), node('failure-map-child', 'failure-map-root', 'ready')]
  let progress
  const trustedConfig = { repositories: [repo('do-not-publish', 'other-mod-source')], repository_sources: [{ id: 'other-mod-source', nickname: 'Other', url: 'other.toml' }], region: 'global', platform: 'windows', data_provider: 'github' }
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(trustedConfig), game: { kitchen_running: false } }),
    localMods: async () => ({ generation: 33, mods: [] }), modUpdates: async () => [],
    config: async () => ({ ...structuredClone(trustedConfig), data_provider: 'cloudflare', repositories: [{ ...trustedConfig.repositories[0], name: 'Unexpected changed MOD' }] }),
    maps: async () => [old], syncDependencySnapshots: async () => {},
    refreshMapSources: async (_pass, _force, callback) => { const result = mapTree(nodes, [old]); callback(result); return result },
    refreshMapReleases: async id => { calls.push(id); return old },
  }
  await d.load(); await e.refreshAll()
  const trustedMod = d.config.value.repositories[0], oldMap = e.maps.value[0], oldChild = e.sourceNodes.value[1]
  calls.length = 0
  globalThis.__loadingApi.refreshMapSources = async (_pass, _force, callback) => {
    progress = callback
    callback(mapTree([node('failure-map-root', null, 'loading')]))
    await gate.promise
    callback(mapTree([node('failure-map-root', null, 'error', 'main offline')]))
    throw Error('main offline')
  }
  const pending = e.refreshAll(); await tick()
  assert.equal(e.refreshingAll.value, true)
  assert.equal(e.maps.value[0], oldMap)
  assert.equal(e.sourceNodes.value.find(row => row.id === oldChild.id), oldChild)
  gate.resolve(); await pending
  assert.deepEqual(calls, [], 'preserved old cards are not this failed pass\'s Release targets')
  assert.equal(e.maps.value[0], oldMap)
  assert.equal(e.sourceNodes.value.find(row => row.id === oldChild.id), oldChild)
  assert.equal(d.config.value.repositories[0], trustedMod, 'provider reread cannot replace unrelated MOD objects')
  assert.equal(d.config.value.data_provider, 'cloudflare')
  assert.equal(e.anyRefreshing.value, false)
  progress(mapTree(nodes, [{ ...old, latest_tag: 'stale-after-failure' }]))
  assert.equal(e.maps.value[0], oldMap, 'a closed source pass rejects late Channel callbacks')
})

test('map full pass switches at root ready, fills successful children and rejects late source snapshots after Release publication', async () => {
  const e = useMapSources(), treeGate = deferred(), releaseGate = deferred(), calls = []
  const main = { ...repo('timed-main', 'timed-root'), level_set_name: 'Main' }
  const nested = { ...repo('timed-child-map', 'timed-child'), level_set_name: 'Child' }
  const fresh = { ...main, latest_tag: 'new-release' }
  const nodes = [node('timed-root', null, 'ready'), node('timed-child', 'timed-root', 'loading'), node('timed-failure', 'timed-root', 'pending')]
  let progress
  globalThis.__loadingApi = {
    config: async () => useDashboard().config.value,
    refreshMapSources: async (_pass, _force, callback) => { progress = callback; callback(mapTree([node('timed-root', null, 'loading')])); await treeGate.promise; return mapTree(nodes, [main, nested]) },
    refreshMapReleases: async id => { calls.push(id); await releaseGate.promise; return id === main.id ? fresh : nested },
    syncDependencySnapshots: async () => {},
  }
  const before = e.maps.value, pending = e.refreshAll(); await tick()
  assert.equal(e.maps.value, before)
  progress(mapTree(nodes, [main])); await tick()
  assert.deepEqual(e.maps.value.map(row => row.id), [main.id])
  assert.deepEqual(e.sourceNodes.value.map(row => row.id), nodes.map(row => row.id))
  assert.deepEqual(calls, [main.id], 'a ready root card begins its Release check before children settle')
  nodes[1] = node('timed-child', 'timed-root', 'ready'); nodes[2] = node('timed-failure', 'timed-root', 'error', 'child offline')
  progress(mapTree(nodes, [main, nested])); await tick()
  assert.deepEqual(e.maps.value.map(row => row.id), [main.id, nested.id])
  assert.deepEqual(calls, [main.id, nested.id], 'a ready child joins the same pass without rerunning the root')
  treeGate.resolve(); await tick(); await tick()
  assert.deepEqual(calls, [main.id, nested.id])
  assert.equal(e.refreshingAll.value, true)
  releaseGate.resolve(); await pending
  assert.equal(e.maps.value.find(row => row.id === main.id).latest_tag, 'new-release')
  progress(mapTree(nodes, [main]))
  assert.deepEqual(e.maps.value.map(row => row.id), [main.id, nested.id])
  assert.equal(e.maps.value.find(row => row.id === main.id).latest_tag, 'new-release', 'late source snapshot cannot roll back a fresher Release result')
  assert.equal(e.refreshingAll.value, false)
})

test('map provider reread cannot supersede a pending MOD source projection and lose newly declared children', async () => {
  const firstRead = deferred(), secondRead = deferred(), requests = []
  const source = (id, parent_id) => ({ id, parent_id, nickname: id, url: id + '.toml' })
  const initial = { repositories: [repo('cross-old', 'cross-root')], repository_sources: [source('cross-root')], region: 'global', platform: 'windows', data_provider: 'github' }
  const next = { ...initial, data_provider: 'cloudflare', repositories: [repo('cross-fresh', 'cross-root'), repo('cross-child-repo', 'cross-child')], repository_sources: [source('cross-root'), source('cross-child', 'cross-root')] }
  let reads = 0
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(initial), game: { kitchen_running: false } }),
    localMods: async () => ({ generation: 34, mods: [] }), modUpdates: async () => [],
    config: async () => { reads++; if (reads === 1) return firstRead.promise; if (reads === 2) return secondRead.promise; return structuredClone(next) },
    importRepositorySource: async id => { requests.push('source:' + id); return { access_error: null } },
    refreshMapSources: async () => mapTree([]), syncDependencySnapshots: async () => {},
    refreshModRepository: async id => { requests.push('api:' + id); return { cached_releases: [], release_prerelease_metadata: {} } },
  }
  const d = useDashboard(), e = useModRepositoryRefresh()
  await d.load()
  const mod = e.refreshSource('cross-root'); await tick()
  assert.equal(reads, 1)
  const map = useMapSources().refreshAll(); await tick()
  firstRead.resolve(structuredClone(next)); await tick(); await tick()
  secondRead.resolve(structuredClone(next)); await Promise.all([mod, map])
  assert.ok(requests.includes('source:cross-child'), 'the source must apply its own successful config read before descending')
  assert.deepEqual(requests.filter(id => id.startsWith('api:')).sort(), ['api:cross-child-repo', 'api:cross-fresh'])
  assert.deepEqual(d.config.value.repository_sources.map(row => row.id), ['cross-root', 'cross-child'])
  assert.equal(d.config.value.data_provider, 'cloudflare')
})

test('map catalog coverage waits for the committed tree and repairs only the retried branch', async () => {
  const e = useMapSources(), gate = deferred()
  const root = node('catalog-root', null, 'ready')
  const branch = node('catalog-branch', root.id, 'ready')
  const child = node('catalog-obsolete-child', branch.id, 'ready')
  const side = node('catalog-sibling', root.id, 'ready')
  const good = [root, branch, child, side]
  const failed = [root, branch, child, { ...side, status: 'error', error: 'offline' }]
  const identity = (level_set_name, source_id) => ({ level_set_name, author: 'Author', source_id })
  const oldEntry = identity('Old child map', child.id), rootEntry = identity('Root map', root.id)
  const hidden = identity('New child map', branch.id)
  const key = name => levelSetCardTags({ name, author: 'Author', enabled: true }, e.maps.value, [], true, [], e.refreshingHint.value).at(-1).text
  const notListed = 'modsLocal.unlisted', unconfirmed = 'modsLocal.sourceUnconfirmed'
  const ready = () => e.refreshingHint.value.catalog.ready
  let progress
  e.invalidateRefresh()
  globalThis.__loadingApi = {
    config: async () => useDashboard().config.value, syncDependencySnapshots: async () => {}, maps: async () => [],
    refreshMapSources: async (_pass, _force, callback) => {
      progress = callback
      callback(mapTree(good))
      await gate.promise
      return mapTree(failed, [], [oldEntry, rootEntry])
    },
  }
  const pending = e.refreshAll()
  await tick()
  assert.equal(key('Local only'), 'tools.refreshing')
  assert.equal(ready(), false, 'a ready-looking progress tree is not a committed read')
  gate.resolve(); await pending
  assert.equal(key('Local only'), unconfirmed)
  progress(mapTree(good))
  assert.equal(ready(), false, 'a late progress snapshot cannot replace the failed terminal node')

  globalThis.__loadingApi.refreshMapSources = async (_pass, _force, _progress, scope) => {
    assert.equal(scope, side.id)
    return mapTree(good)
  }
  await e.refreshSource(side)
  assert.equal(key('Local only'), notListed)
  assert.equal(key('Old child map'), unconfirmed)

  globalThis.__loadingApi.refreshMapSources = async (_pass, _force, callback, scope) => {
    assert.equal(scope, branch.id)
    callback(mapTree([root, branch, side]))
    throw Error('configuration save failed')
  }
  await e.refreshSource(branch)
  assert.deepEqual(e.sourceNodes.value, good, 'a failed save restores the trusted source nodes')
  assert.equal(key('Local only'), unconfirmed, 'ready progress followed by a failed save revokes absence')
  globalThis.__loadingApi.refreshMapSources = async () => mapTree([root, branch, side], [], [hidden])
  await e.refreshSource(branch)
  assert.deepEqual(e.refreshingHint.value.catalog.excluded, [rootEntry, hidden])
  assert.equal(key('Old child map'), notListed, 'removed descendants lose their excluded evidence on parent retry')
  assert.equal(key('New child map'), unconfirmed)
  assert.equal(key('Root map'), unconfirmed)

  setRefreshSchedulingPaused(true)
  try { assert.equal(key('Local only'), unconfirmed) } finally { setRefreshSchedulingPaused(false) }
  assert.equal(ready(), true)
  e.invalidateRefresh()
  await e.refreshSource(branch)
  assert.equal(key('Local only'), unconfirmed, 'a lone successful branch cannot establish a root read in a new generation')
  const stale = deferred()
  globalThis.__loadingApi.refreshMapSources = async () => { await stale.promise; return mapTree(good) }
  const outstanding = e.refreshAll()
  await tick(); e.invalidateRefresh(); stale.resolve(); await outstanding
  assert.equal(key('Local only'), unconfirmed, 'invalidated in-flight invoke does not bring back absence evidence')

  globalThis.__loadingApi.refreshMapSources = async () => mapTree(good)
  await e.refreshAll()
  assert.equal(ready(), true)
  globalThis.__loadingApi.maps = async () => { throw Error('map cache read failed') }
  await e.loadMaps()
  assert.equal(ready(), false)
})

test('a failed MOD root keeps its child status when another root succeeds, and a successful root still refreshes manual repositories', async () => {
  const otherRoot = deferred()
  const source = (id, parent_id) => ({ id, parent_id, nickname: id, url: id + '.toml' })
  const config = { repositories: [repo('multi-a-card', 'multi-a-child'), repo('multi-b-card', 'multi-b'), repo('multi-manual')],
    repository_sources: [source('multi-a'), source('multi-a-child', 'multi-a'), source('multi-b')], region: 'global', platform: 'windows' }
  let fail = false
  const requests = []
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    localMods: async () => ({ generation: 35, mods: [] }), modUpdates: async () => [], config: async () => structuredClone(config),
    importRepositorySource: async id => { requests.push('source:' + id); if (fail && id === 'multi-a') throw Error('root A offline'); if (fail && id === 'multi-b') await otherRoot.promise; return { access_error: null } },
    refreshModRepository: async id => { requests.push('api:' + id); return { cached_releases: [], release_prerelease_metadata: {} } },
    syncDependencySnapshots: async () => {},
  }
  const d = useDashboard(), e = useModRepositoryRefresh()
  await d.load(); await e.refreshSourceChain('multi-a'); await e.refreshSourceChain('multi-b')
  const oldChild = e.sourceNodes.value.find(row => row.id === 'multi-a-child')
  assert.equal(oldChild.status, 'ready')
  fail = true; requests.length = 0
  const pending = e.refreshEverything(); await tick()
  const failedBranchChild = e.sourceNodes.value.find(row => row.id === oldChild.id)
  assert.deepEqual(failedBranchChild, oldChild)
  otherRoot.resolve(); const errors = await pending
  assert.equal(errors.length, 1)
  assert.equal(e.sourceNodes.value.find(row => row.id === oldChild.id), failedBranchChild, 'another root cannot redeclare an unscheduled stale child as pending')
  assert.equal(e.anyRefreshing.value, false)
  assert.deepEqual(requests, ['source:multi-a', 'source:multi-b', 'api:multi-b-card', 'api:multi-manual'])
})

test('a successful MOD parent resets stale child errors to pending while preserving unrelated source status', async () => {
  const gate = deferred(), nextChild = deferred()
  const source = (id, parent_id) => ({ id, parent_id, nickname: id, url: id + '.toml' })
  const config = { repositories: [], repository_sources: [source('reset-parent'), source('reset-child', 'reset-parent'), source('reset-sibling', 'reset-parent')], region: 'global', platform: 'windows' }
  let round = 0
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    localMods: async () => ({ generation: 36, mods: [] }), modUpdates: async () => [], config: async () => structuredClone(config),
    importRepositorySource: async id => {
      if (!round && id !== 'reset-parent') throw Error('old child error')
      if (round && id === 'reset-parent') await gate.promise
      if (round && id === 'reset-child') await nextChild.promise
      return { access_error: null }
    }, syncDependencySnapshots: async () => {},
  }
  const d = useDashboard(), e = useModRepositoryRefresh()
  await d.load(); await e.refreshSourceChain('reset-parent')
  assert.equal(e.sourceNodes.value.find(row => row.id === 'reset-sibling').status, 'error')
  round = 1
  const pending = e.refreshEverything(); await tick()
  gate.resolve(); await tick(); await tick()
  assert.equal(e.sourceNodes.value.find(row => row.id === 'reset-child').status, 'loading')
  const sibling = e.sourceNodes.value.find(row => row.id === 'reset-sibling')
  assert.equal(sibling.status, 'pending')
  assert.equal(sibling.error, undefined, 'a new parent declaration cannot carry a previous pass\'s child failure')
  nextChild.resolve(); await pending
  assert.equal(e.anyRefreshing.value, false)
})


// Keep the production recursive refresh and projection; observe only the IPC boundary.
async function sourceForceFixture(prefix, includeOther = false) {
  const ids = Object.fromEntries(['root', 'child', 'leaf', 'other'].map(key => [key, `${prefix}-${key}`]))
  const source = (key, parent) => ({ id: ids[key], parent_id: parent && ids[parent], nickname: key, url: `${ids[key]}.toml`, enabled: true })
  const config = {
    repositories: [repo(ids.root + '-repo', ids.root), repo(ids.child + '-repo', ids.child), repo(ids.leaf + '-repo', ids.leaf)],
    repository_sources: [source('root'), source('child', 'root'), source('leaf', 'child')],
    region: 'global', platform: 'windows',
  }
  if (includeOther) {
    config.repositories.push(repo(ids.other + '-repo', ids.other))
    config.repository_sources.push(source('other'))
  }
  const imports = [], releases = [], failed = new Set()
  const fixture = { ids, config, imports, releases, failed, onImport: () => {} }
  globalThis.__loadingApi = {
    dashboard: async () => ({ config: structuredClone(config), game: { kitchen_running: false } }),
    localMods: async () => ({ generation: 37, mods: [] }), modUpdates: async () => [],
    config: async () => structuredClone(config),
    importRepositorySource: async (...args) => {
      imports.push(args)
      if (failed.has(args[0])) throw Error('source offline')
      fixture.onImport(args[0])
      return { access_error: null }
    },
    refreshModRepository: async (...args) => {
      releases.push(args)
      return { cached_releases: [], release_prerelease_metadata: {} }
    },
    syncDependencySnapshots: async () => {},
  }
  fixture.dashboard = useDashboard()
  fixture.engine = useModRepositoryRefresh()
  await fixture.dashboard.load()
  return fixture
}

for (const force of [false, true]) test(`MOD ${force ? 'user-forced' : 'startup'} full refresh forces the package only at the root`, async () => {
  const f = await sourceForceFixture(force ? 'force-user' : 'force-startup')
  const errors = await (force ? f.engine.refreshEverything({ force: true }) : f.engine.refreshEverything())
  assert.deepEqual(errors, [])
  assert.deepEqual(f.imports, [
    [f.ids.root, `${f.ids.root}.toml`, false, force],
    [f.ids.child, `${f.ids.child}.toml`, false, false],
    [f.ids.leaf, `${f.ids.leaf}.toml`, false, false],
  ], 'every document has an explicit fourth argument; descendants always reuse the root package')
  assert.deepEqual(f.releases.map(([id]) => id).sort(), f.config.repositories.map(repo => repo.id).sort())
  assert.ok(f.releases.every(([, requestedForce]) => requestedForce === force))
  assert.equal(f.engine.anyRefreshing.value, false)
})

test('MOD child source refresh reuses its package and isolates unrelated backend config changes', async () => {
  const f = await sourceForceFixture('force-partial', true)
  await f.engine.refreshSourceChain(f.ids.other)
  const untouchedRepo = f.dashboard.config.value.repositories.find(repo => repo.source_id === f.ids.other)
  const untouchedSource = f.dashboard.config.value.repository_sources.find(source => source.id === f.ids.other)
  const untouchedRoot = f.dashboard.config.value.repositories.find(repo => repo.source_id === f.ids.root)
  f.imports.length = 0
  f.onImport = () => {
    f.config.repositories = f.config.repositories.map(repo => [f.ids.root, f.ids.other].includes(repo.source_id) ? { ...repo, name: 'unrelated backend change' } : repo)
    f.config.repository_sources = f.config.repository_sources.map(source => source.id === f.ids.other ? { ...source, nickname: 'unrelated backend source' } : source)
  }
  assert.deepEqual(await f.engine.refreshSource(f.ids.child), [])
  assert.deepEqual(f.imports, [
    [f.ids.child, `${f.ids.child}.toml`, false, false],
    [f.ids.leaf, `${f.ids.leaf}.toml`, false, false],
  ], 'a child group must neither force nor request the official root')
  assert.deepEqual(f.releases.map(([id]) => id).sort(), [f.ids.child + '-repo', f.ids.leaf + '-repo'].sort())
  assert.ok(f.releases.every(([, requestedForce]) => requestedForce === false))
  assert.equal(f.dashboard.config.value.repositories.find(repo => repo.source_id === f.ids.other), untouchedRepo)
  assert.equal(f.dashboard.config.value.repository_sources.find(source => source.id === f.ids.other), untouchedSource)
  assert.equal(f.dashboard.config.value.repositories.find(repo => repo.source_id === f.ids.root), untouchedRoot)
})

test('MOD failed child package read stops descendants and Release checks without disturbing another source', async () => {
  const f = await sourceForceFixture('force-failure', true)
  await f.engine.refreshSourceChain(f.ids.other)
  const untouchedRepo = f.dashboard.config.value.repositories.find(repo => repo.source_id === f.ids.other)
  const untouchedSource = f.dashboard.config.value.repository_sources.find(source => source.id === f.ids.other)
  f.imports.length = 0
  f.failed.add(f.ids.child)
  const errors = await f.engine.refreshSource(f.ids.child)
  assert.equal(errors.length, 1)
  assert.match(errors[0], /source offline/)
  assert.deepEqual(f.imports, [[f.ids.child, `${f.ids.child}.toml`, false, false]])
  assert.deepEqual(f.releases, [], 'a failed scope cannot check stale repositories or unrelated groups')
  assert.equal(f.dashboard.config.value.repositories.find(repo => repo.source_id === f.ids.other), untouchedRepo)
  assert.equal(f.dashboard.config.value.repository_sources.find(source => source.id === f.ids.other), untouchedSource)
  assert.equal(f.engine.sourceNodes.value.find(node => node.id === f.ids.other).status, 'ready')
  assert.equal(f.engine.sourceNodes.value.find(node => node.id === f.ids.child).status, 'error')
  assert.equal(f.engine.anyRefreshing.value, false)
})

test('MOD refreshed declarations reach the displayed tree in TOML order across additions and reversals', async () => {
  const f = await sourceForceFixture('declared-order', true)
  const first = { id: 'new-settings-first', parent_id: f.ids.root, nickname: 'MOD 设置管理器', url: 'settings.toml' }
  let reversed = false
  f.onImport = id => {
    if (id !== f.ids.root) return
    const byId = new Map(f.config.repository_sources.map(source => [source.id, source]))
    const root = byId.get(f.ids.root), child = byId.get(f.ids.child), leaf = byId.get(f.ids.leaf)
    const other = byId.get(f.ids.other)
    f.config.repository_sources = reversed
      ? [root, child, leaf, first, other]
      : [root, first, child, leaf, other]
    if (!f.config.repositories.some(row => row.id === 'settings-repo')) {
      f.config.repositories.push(repo('settings-repo', first.id))
    }
  }
  const displayedOrder = () => buildSourceGroupTree(
    f.dashboard.config.value.repositories.map(item => ({ sourceId: item.source_id, sourceLabel: '', group: '', groupLabel: '', item })),
    { order: f.dashboard.config.value.repository_sources.map(source => ({ id: source.id, parentId: source.parent_id, label: source.nickname })),
      ungrouped: { id: '__none__', label: '未分类' } },
  ).filter(node => node.parentId === f.ids.root).map(node => node.id)

  assert.deepEqual(await f.engine.refreshEverything(), [])
  assert.deepEqual(displayedOrder(), [first.id, f.ids.child], 'new English-leading source stays first')
  assert.deepEqual(f.engine.sourceNodes.value.filter(node => node.parent_id === f.ids.root).map(node => node.id), [first.id, f.ids.child])
  const unrelated = f.dashboard.config.value.repository_sources.find(source => source.id === f.ids.other)
  reversed = true
  assert.deepEqual(await f.engine.refreshSource(f.ids.root), [])
  assert.deepEqual(displayedOrder(), [f.ids.child, first.id], 'existing source order follows the next declaration')
  assert.equal(f.dashboard.config.value.repository_sources.find(source => source.id === f.ids.other), unrelated)
  assert.ok(f.dashboard.config.value.repository_sources.some(source => source.id === f.ids.leaf && source.parent_id === f.ids.child))
})

const historyRelease = tag_name => ({ tag_name, assets: [], body: `${tag_name} notes` })

test('MOD page history survives a later failure without replacing the trusted snapshot', async () => {
  const d = useDashboard(), engine = useModRepositoryRefresh()
  engine.invalidateRefresh()
  const repository = { ...repo('paged-mod'), cached_releases: [historyRelease('old-front'), historyRelease('old-tail')],
    cached_releases_complete: true, release_prerelease_metadata: { 'old-front': true } }
  let config = { region: 'global', data_provider: 'github', repository_sources: [], repositories: [repository] }
  const gate = deferred(), started = deferred()
  globalThis.__loadingApi = {
    dashboard: async () => ({ config, game: {} }), config: async () => config,
    localMods: async () => ({ generation: 0, mods: [] }), modUpdates: async () => [],
    refreshModRepository: async (_id, _force, send) => { started.resolve(send); return gate.promise },
  }
  await d.load()
  const current = () => d.config.value.repositories[0]
  const displayed = () => engine.visibleRepositories.value[0]
  const tags = row => row.cached_releases.map(release => release.tag_name)
  const pending = engine.refreshOne(current())
  const send = await started.promise
  const first = historyRelease('new-front')
  send({ repository_id: repository.id, page: 1, complete: false, releases: [first], history: [first, historyRelease('old-tail')] })
  assert.deepEqual(tags(displayed()), ['new-front', 'old-tail'])
  assert.deepEqual(tags(current()), ['old-front', 'old-tail'])
  assert.equal(displayed().cached_releases_complete, false)
  assert.equal(current().cached_releases_complete, true)
  gate.reject(new Error('page two offline'))
  assert.match(await pending, /page two offline/)
  assert.deepEqual(tags(displayed()), ['new-front', 'old-tail'])
  assert.equal(Boolean(displayed().release_history_only), true)
  assert.deepEqual(current().release_prerelease_metadata, { 'old-front': true })

  engine.invalidateRefresh()
  config = { ...config, region: 'cn', data_provider: 'gitcode', repositories: [{ ...repository, repository: 'mirror' }] }
  await d.reloadConfig()
  send({ repository_id: repository.id, page: 2, complete: false, releases: [historyRelease('late')] })
  assert.deepEqual(tags(displayed()), ['old-front', 'old-tail'])
  assert.equal(Boolean(displayed().release_history_only), false)
  globalThis.__loadingApi.refreshModRepository = async () => ({ cached_releases: [historyRelease('complete')],
    cached_releases_complete: true, release_prerelease_metadata: {} })
  assert.equal(await engine.refreshOne(current()), null)
  assert.deepEqual(tags(displayed()), ['complete'])
  assert.deepEqual(tags(current()), ['complete'])
})

test('map tree keeps accepted pages visible on failure and removes the old tail after a complete retry', async () => {
  const d = useDashboard(), engine = useMapSources()
  engine.invalidateRefresh()
  const root = 'official-map-index', source = 'page-maps', sibling = 'sibling-maps'
  const row = (id, sourceId, tag) => ({ ...repo(id, sourceId), release_derived: true, map_identity: id,
    latest_tag: tag, cached_releases: [historyRelease(tag)], cached_release_count: 1 })
  const live = { ...row('one', source, 'v2'), pending_catalog_commit: true, preview_installable_tags: ['v2'] }
  const cached = map => ({ ...map, release_history_only: true, preview_installable_tags: [] })
  const tail = cached(row('two', source, 'v1'))
  const other = row('other', sibling, 'v3')
  const gate = deferred(), started = deferred()
  const config = { region: 'global', data_provider: 'github', repository_sources: [], repositories: [] }
  globalThis.__loadingApi = {
    dashboard: async () => ({ config, game: {} }), config: async () => config,
    localMods: async () => ({ generation: 0, mods: [] }), modUpdates: async () => [],
    maps: async () => [row('one', source, 'v1'), tail, other],
    syncDependencySnapshots: async () => {},
    refreshMapSources: async (_passId, _force, send) => { started.resolve(send); return gate.promise },
  }
  await d.load()
  const nodes = status => [node(root, undefined, 'ready'), node(source, root, status), node(sibling, root, 'ready')]
  await engine.loadMaps({ force: true })
  const pending = engine.refreshAll({ force: true })
  const send = await started.promise
  send({ ...mapTree(nodes('loading'), [live, other]), history_maps: [cached(live), tail] })
  assert.equal(engine.displayMaps.value.find(map => map.id === live.id).latest_tag, 'v2')
  assert.deepEqual(engine.onlineMaps.value.find(map => map.id === live.id).preview_installable_tags, ['v2'])
  assert.equal(engine.displayMaps.value.find(map => map.id === tail.id).release_history_only, true)
  assert.equal(engine.onlineMaps.value.some(map => map.id === tail.id), false)
  const failed = nodes('error'); failed[1].error = 'page two offline'
  gate.resolve({ ...mapTree(failed, [other]), history_maps: [cached(live), tail] })
  await pending
  assert.deepEqual(engine.onlineMaps.value.map(map => map.id), ['other'])
  const display = useMapSources().displayMaps.value
  assert.deepEqual(display.find(map => map.id === live.id).preview_installable_tags, [])
  assert.equal(display.find(map => map.id === live.id).last_error, 'page two offline')
  assert.equal(display.find(map => map.id === tail.id).release_history_only, true)

  const retryGate = deferred(), retryStarted = deferred()
  globalThis.__loadingApi.refreshMapSources = async (_passId, _force, publish) => { retryStarted.resolve(publish); return retryGate.promise }
  const retry = engine.refreshSource({ id: source })
  const update = await retryStarted.promise
  update({ ...mapTree(nodes('loading'), [other]), history_maps: [], history_source_ids: [source] })
  assert.deepEqual(engine.displayMaps.value.map(map => map.id), ['other'], 'an accepted empty page removes old cards before the final response')
  retryGate.resolve({ ...mapTree(nodes('ready'), [other]), history_maps: [], history_source_ids: [source] })
  await retry
  send({ ...mapTree(nodes('loading'), [live, other]), history_maps: [cached(live), tail] })
  assert.deepEqual(engine.displayMaps.value.map(map => map.id), ['other'])
})

test('a changed static map release binding rejects old-tag history from the same repository', () => {
  const row = { ...repo('map', 'source'), map_identity: 'unchanged', release_history_binding: 'old-tag' }
  const history = { ...row, latest_tag: 'old', release_history_only: true, cached_releases: [historyRelease('old')] }
  const byId = new Map([[row.id, history]])
  assert.equal(onlineMapReleaseHistory([row], [], byId)[0].latest_tag, 'old')
  const declaration = { ...row, release_history_binding: 'new-tag' }
  assert.equal(sameMapRefreshTarget(declaration, history), false)
  assert.equal(onlineMapReleaseHistory([declaration], [], byId)[0], declaration)
})

test('map history follows the accepted provider when the backend falls back in the same refresh', async () => {
  const d = useDashboard(), engine = useMapSources()
  engine.invalidateRefresh()
  let config = { region: 'cn', data_provider: 'gitcode', repository_sources: [], repositories: [] }
  const nodes = [node('official-map-index', undefined, 'ready'), node('cached', 'official-map-index', 'error', 'page two offline')]
  const oldMap = { ...repo('wrong-provider-tail', 'cached'), release_derived: true, latest_tag: 'v1' }
  const historyMap = { ...repo('fallback-page-map', 'cached'), release_derived: true, release_history_only: true,
    latest_tag: 'v2', cached_releases: [historyRelease('v2')] }
  const progressed = deferred(), finish = deferred()
  const result = { ...mapTree(nodes), data_provider: 'gitee', history_maps: [historyMap] }
  globalThis.__loadingApi = {
    dashboard: async () => ({ config, game: {} }), config: async () => config,
    localMods: async () => ({ generation: 0, mods: [] }), modUpdates: async () => [],
    maps: async () => [oldMap], syncDependencySnapshots: async () => {},
    refreshMapSources: async (_passId, _force, send) => {
      config = { ...config, data_provider: 'gitee' }
      send({ ...result, nodes: [nodes[0], node('cached', 'official-map-index', 'loading')] })
      progressed.resolve()
      return finish.promise
    },
  }
  await d.load()
  await engine.loadMaps({ force: true })
  const refresh = engine.refreshAll()
  await progressed.promise
  assert.equal(d.config.value.data_provider, 'gitcode', 'the config reread has not happened')
  assert.deepEqual(engine.displayMaps.value.map(row => row.id), [historyMap.id], 'only the accepted fallback page is shown immediately')
  finish.resolve(result)
  await refresh
  assert.equal(d.config.value.data_provider, 'gitee')
  assert.equal(engine.displayMaps.value.find(row => row.id === historyMap.id).latest_tag, 'v2')
  assert.equal(engine.onlineMaps.value.some(row => row.id === historyMap.id), false)
})
