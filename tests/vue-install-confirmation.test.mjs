import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { createRenderer, effectScope } from 'vue'

// Keep the shipped caller, store and workflow real. Synthetic host replies
// avoid installs/scans and make every unexpected IPC fail the test.
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'vue-router') return { url: 'vue-install:router', shortCircuit: true }
    if (specifier === 'naive-ui' && context.parentURL?.endsWith('/useLevelSetImport.ts')) {
      return { url: 'vue-install:selector', shortCircuit: true }
    }
    if (specifier.startsWith('.') && !/\.[cm]?[jt]s$/.test(specifier)) {
      try { return next(`${specifier}.ts`, context) } catch {}
    }
    return next(specifier, context)
  },
  load(url, context, next) {
    const modules = {
      'vue-install:router': 'export const useRouter=()=>({push:route=>globalThis.__vueInstall.navigate(route)})',
      'vue-install:selector': `export const NSelect='mock-select';
        export const useDialog=()=>({info:options=>globalThis.__vueInstall.selection=options})`,
      '/src/services/tauri.ts': `export const watchLevelSetZipProgress=async()=>()=>{};
        export const api=new Proxy({}, {get:(_,key)=>(...args)=>globalThis.__vueInstall.ipc(key,args)})`,
      '/src/composables/useDashboardStore.ts': 'export const useDashboard=()=>({modsStatus:{value:"ready"},mods:{value:[]},game:{value:null}})',
      '/src/composables/useMapSources.ts': 'export const useMapSources=()=>({onlineMaps:{value:globalThis.__vueInstall.maps}})',
      '/src/composables/useLevelSetScan.ts': 'export const useLevelSetScan=()=>({hasCurrentResult:{value:false},levelSets:{value:[]}})',
      '/src/useNotify.ts': 'export const useNotify=()=>({success:()=>{},warning:()=>{},error:error=>globalThis.__vueInstall.errors.push(error)})',
    }
    for (const [suffix, source] of Object.entries(modules)) {
      if (url.endsWith(suffix)) return { format: 'module', shortCircuit: true, source }
    }
    return next(url, context)
  },
})

const { useModRepositoryPreview } = await import('../src/composables/useModRepositoryPreview.ts')
const { useModChanges } = await import('../src/modChanges/store.ts')
const { useModInstallFlow } = await import('../src/composables/useModInstallFlow.ts')
const { useLevelSetImport } = await import('../src/composables/useLevelSetImport.ts')
const { takePendingDrop } = await import('../src/composables/useDropRouting.ts')
const { dependencyNavigationOpen, useDependencyNavigation } = await import('../src/composables/useDependencyNavigation.ts')
await import('../src/modChanges/requests.ts')
const { transactionRecoveries } = await import('../src/modChanges/transactionRecovery.ts')
const { beginAppUpdateCheck, finishAppUpdateCheck } = await import('../src/appUpdateState.ts')
beginAppUpdateCheck()
finishAppUpdateCheck({ distribution: 'standalone', all_failed: false, update: null })

const tick = () => new Promise(resolve => setImmediate(resolve))
const root = { node_id: 'mod:online', candidate_id: 'release:online:v2', enabled: true }
const installedPlan = (plan_id, prepared) => ({
  plan_id, prepared, status: 'ready', nodes: [], roots: [root], evaluations: [], blockers: [], impacts: [], install_notes: [],
  actions: [{ node_id: root.node_id, kind: 'install', to_candidate_id: root.candidate_id }],
})
const online = { id: 'online', name: 'Online MOD', cached_releases: [{ tag_name: 'v2', body: 'Changes' }] }

function fixture(replies = {}) {
  const calls = [], errors = [], routes = []
  globalThis.__vueInstall = { errors, maps: [], navigate(route) { routes.push(route) }, async ipc(key, args) {
    calls.push([key, ...args])
    if (Object.hasOwn(replies, key)) return typeof replies[key] === 'function' ? replies[key](...args) : replies[key]
    switch (key) {
      case 'planModChanges': return installedPlan('draft', false)
      case 'prepareModChanges': return installedPlan('verified', true)
      case 'executeModChanges': return { ok: true, message: '' }
      case 'cancelModChanges': return
      default: assert.fail(`Unexpected IPC: ${key}`)
    }
  } }
  return { calls, errors, routes, store: useModChanges() }
}

function mountMapImport(t) {
  let flow
  const renderer = createRenderer({ createComment: () => ({}), insert() {}, remove() {} })
  const app = renderer.createApp({ setup: () => { flow = useLevelSetImport(); return () => null } })
  app.mount({})
  t.after(() => app.unmount())
  return flow
}

const commands = calls => calls.map(([name]) => name)

function dependencyRepair(t, row, navigate = () => assert.fail('repair must not navigate')) {
  const scope = effectScope()
  t.after(() => scope.stop())
  scope.run(() => useDependencyNavigation(navigate).request(() => row))
}

const missingDependency = { key: 'missing:library', kind: 'missing', jump: { id: 'library', repair: { node_id: 'map:installed' } } }
function dependencyPlan(kind, prepared) {
  const plan = installedPlan(prepared ? 'repair-verified' : 'repair-draft', prepared)
  return { ...plan, roots: [{ node_id: 'map:installed' }], impacts: ['mod:library'], actions: [{
    node_id: 'mod:library', kind, to_candidate_id: 'release:library:v1',
    ...(kind === 'enable' ? { from_candidate_id: 'release:library:v1' } : {}),
    reason_details: [{ kind: 'required_by', related_node_ids: ['map:installed'] }],
  }] }
}

test('Resolve on an installed map with a missing dependency prepares but requires one final confirmation', async t => {
  const { calls, store } = fixture({ planModChanges: dependencyPlan('install', false), prepareModChanges: dependencyPlan('install', true) })
  dependencyRepair(t, missingDependency)
  await tick()
  assert.deepEqual(commands(calls), ['planModChanges', 'prepareModChanges'])
  assert.deepEqual(calls[0][1], { repair_dependencies_of: 'map:installed' })
  assert.equal(dependencyNavigationOpen.value, false)
  assert.equal(store.state.value.plan.plan_id, 'repair-verified')
  await Promise.all([store.confirm('repair-verified'), store.confirm('repair-verified')])
  assert.deepEqual(commands(calls), ['planModChanges', 'prepareModChanges', 'executeModChanges'])
  assert.equal(calls[2][3], undefined)
})

test('Resolve still applies an enable-only repair, and a navigation-only row only navigates', async t => {
  const { calls, store } = fixture({ planModChanges: dependencyPlan('enable', false), prepareModChanges: dependencyPlan('enable', true) })
  const row = { key: 'navigate', jump: { id: 'library' } }
  const navigated = []
  dependencyRepair(t, row, selected => navigated.push(selected))
  assert.deepEqual(navigated, [row])
  assert.deepEqual(calls, [])
  dependencyRepair(t, missingDependency)
  await tick()
  assert.deepEqual(commands(calls), ['planModChanges', 'prepareModChanges', 'executeModChanges'])
  assert.equal(store.state.value, null)
})

test('shipped online MOD caller never applies a routine package without confirmation of the verified plan', async () => {
  const { calls, errors, store } = fixture()
  const result = useModRepositoryPreview().previewModRepository(online, 'v2', 'exact.zip')
  await tick()
  assert.equal(store.packageReview.value, null, 'release history must not gate preparation')
  assert.deepEqual(calls.map(([name]) => name), ['planModChanges', 'prepareModChanges'])
  assert.deepEqual(calls[0][1], { roots: [{ ...root, asset_name: 'exact.zip' }] })
  assert.equal(store.state.value.plan.plan_id, 'verified')
  assert.equal(store.installRelease.value.releases[0].tag, 'v2')
  await store.confirm()
  await store.confirm('draft')
  assert.equal(calls.length, 2)
  await Promise.all([store.confirm('verified'), store.confirm('verified')])
  await result
  assert.deepEqual(calls.map(([name]) => name), ['planModChanges', 'prepareModChanges', 'executeModChanges'])
  assert.equal(calls[2][1], 'verified')
  assert.equal(calls[2][3], undefined, 'ordinary install never carries a recovery proof')
  assert.deepEqual(errors, [])
})

for (const [kind, entry, value] of [['local', 'picker', 'demo.dll'], ['local', 'drop', 'demo.zip'], ['url', 'picker', 'https://example.test/demo.zip']]) {
  test(`manual MOD ${kind}/${entry} stages, reviews and cleans its preview when cancelled`, async () => {
    const { calls, errors, store } = fixture({ classifyDropSource: { kind: 'mod' }, analyzeModSource: { preview_id: 'asset' }, cancelModPreview: null })
    const pending = useModInstallFlow().handleSourceSelect({ kind, value }, entry)
    await tick()
    assert.deepEqual(commands(calls), [...(kind === 'local' ? ['classifyDropSource'] : []), 'analyzeModSource', 'planModChanges', 'prepareModChanges'])
    assert.deepEqual(calls.find(([name]) => name === 'planModChanges')[1], { roots: [{ node_id: 'preview:asset', enabled: true }] })
    assert.equal(store.state.value.plan.plan_id, 'verified')
    await store.cancel()
    await store.confirm('verified')
    await pending
    assert.deepEqual(calls.slice(-2), [['cancelModChanges', 'verified'], ['cancelModPreview', 'asset']])
    assert.deepEqual(errors, [])
  })
}

function stagedMap(sets = [{ dir_name: 'A', name: 'A' }]) {
  return { path: 'cache.zip', staged: true, download_id: 'receipt', sets, origin: null }
}

test('a wrong-page drop is classified once and sent to the real map caller; local ZIP is preserved', async t => {
  const { calls, routes, store } = fixture({ classifyDropSource: { kind: 'map' }, stageMapSource: { ...stagedMap(), path: 'mine.zip', staged: false, download_id: undefined } })
  const map = mountMapImport(t)
  await useModInstallFlow().handleSourceSelect({ kind: 'local', value: 'mine.zip' }, 'drop')
  assert.deepEqual(routes, [{ name: 'maps-online' }])
  const path = takePendingDrop('map')
  assert.equal(path, 'mine.zip')
  assert.equal(takePendingDrop('map'), null)
  const pending = map.importSource({ kind: 'local', value: path }, 'routed')
  await tick()
  assert.deepEqual(commands(calls), ['classifyDropSource', 'stageMapSource', 'planModChanges', 'prepareModChanges'])
  await store.confirm('verified')
  await pending
  assert.deepEqual(commands(calls), ['classifyDropSource', 'stageMapSource', 'planModChanges', 'prepareModChanges', 'executeModChanges'])
})

test('a direct map archive with several maps waits for a real selection, then reviews exactly that subset', async t => {
  const { calls, store } = fixture({ stageMapSource: stagedMap([{ dir_name: 'A', name: 'A' }, { dir_name: 'B', name: 'B' }]), discardMapSource: null })
  const pending = mountMapImport(t).importSource({ kind: 'url', value: 'https://example.test/maps.zip' })
  await tick()
  assert.deepEqual(commands(calls), ['stageMapSource'])
  const choice = globalThis.__vueInstall.selection
  assert.equal(choice.onPositiveClick(), false, 'empty selection cannot plan')
  choice.content().props['onUpdate:value'](['B'])
  choice.onPositiveClick()
  await tick()
  assert.deepEqual(commands(calls), ['stageMapSource', 'planModChanges', 'prepareModChanges'])
  assert.deepEqual(calls[1][1].map_import, { zip_path: 'cache.zip', selected: ['B'], download_id: 'receipt', origin: null })
  await store.confirm('verified')
  await pending
  assert.deepEqual(calls[4], ['discardMapSource', 'cache.zip'])
})

test('online map automatically stages an exact version and asset and prepares without a release prompt', async t => {
  const { calls, store } = fixture({ stageMapRelease: stagedMap(), discardMapSource: null })
  globalThis.__vueInstall.maps = [{ ...online, latest_tag: 'v2' }]
  const pending = mountMapImport(t).installRelease('online', 'v2', 'map.zip')
  await tick()
  assert.deepEqual(calls[0].slice(0, 4), ['stageMapRelease', 'online', 'v2', 'map.zip'])
  assert.deepEqual(commands(calls), ['stageMapRelease', 'planModChanges', 'prepareModChanges'])
  assert.equal(store.packageReview.value, null)
  assert.equal(store.installRelease.value.releases[0].tag, 'v2')
  await store.cancel()
  assert.equal(await pending, false)
  assert.deepEqual(calls.slice(-2), [['cancelModChanges', 'verified'], ['discardMapSource', 'cache.zip']])
})

test('failed and expired installation plans never reuse a previous approval', async () => {
  let generation = 0
  const { calls, store } = fixture({
    planModChanges: () => ({ ...installedPlan(`draft-${++generation}`, false), replan_scope: 'same' }),
    prepareModChanges: () => {
      if (generation === 1) throw new Error('modChanges.payloadChanged')
      return { ...installedPlan(`verified-${generation}`, true), replan_scope: 'same' }
    },
    executeModChanges: id => id === 'verified-2' ? { ok: false, message: 'modChanges.inventoryChanged', replan_available: true } : { ok: true, message: '' },
  })
  const pending = useModRepositoryPreview().previewModRepository(online)
  await tick()
  assert.equal(store.state.value.phase, 'failed')
  await store.confirm('draft-1')
  assert.equal(commands(calls).includes('executeModChanges'), false)
  await store.retry()
  await store.confirm('verified-2')
  assert.equal(store.state.value.plan.plan_id, 'verified-3')
  await store.confirm('verified-2')
  assert.deepEqual(calls.filter(([name]) => name === 'executeModChanges').map(call => call[1]), ['verified-2'])
  await store.confirm('verified-3')
  await pending
  assert.deepEqual(calls.filter(([name]) => name === 'executeModChanges').map(call => call[1]), ['verified-2', 'verified-3'])
})

test('recovery blockers and recovery proofs cannot authorize an ordinary installation', async () => {
  let recovery = 'blocked'
  const { calls, store } = fixture({
    planModChanges: () => recovery === 'blocked' ? { ...installedPlan('blocked', false), status: 'unsatisfiable', blockers: [{ code: 'modChanges.recoveryRequired' }] } : installedPlan('draft', false),
    prepareModChanges: () => recovery === 'conflict' ? {
      ...installedPlan('recovery-conflict', true), recovery_approval: 'old-proof', recovery_conflicts: [{ transaction_id: 'pending', paths: ['old.dll'] }],
    } : installedPlan('fresh', true),
  })
  const pending = useModRepositoryPreview().previewModRepository(online)
  await tick()
  assert.deepEqual(commands(calls), ['planModChanges'])
  assert.equal(store.state.value.plan.blockers[0].code, 'modChanges.recoveryRequired')
  recovery = 'conflict'
  await store.retry()
  await store.confirm('recovery-conflict')
  await store.confirmRecovery('recovery-conflict', 'old-proof')
  assert.equal(commands(calls).includes('executeModChanges'), false)
  recovery = 'cleared'
  await store.retry()
  await store.confirm('recovery-conflict')
  await store.confirmRecovery('fresh', 'old-proof')
  assert.equal(commands(calls).includes('executeModChanges'), false)
  await store.confirm('fresh')
  await pending
  assert.deepEqual(calls.filter(([name]) => name === 'executeModChanges').map(([, id, , proof]) => [id, proof]), [['fresh', undefined]])
})

test('a paused recovery overlap needs its own approval and then one separate install confirmation', async t => {
  const conflict = (id, proof) => ({ ...installedPlan(id, true), recovery_approval: proof,
    recovery_conflicts: [{ transaction_id: 'paused', paths: ['old.dll'] }],
  })
  let prepared = conflict('first', 'first-proof')
  const { calls, store } = fixture({ prepareModChanges: () => prepared })
  transactionRecoveries.value = [{ id: 'paused', revision: 'before', state: 'paused' }]
  t.after(() => { transactionRecoveries.value = [] })
  const pending = useModRepositoryPreview().previewModRepository(online)
  await tick()
  await store.confirm('first')
  await store.confirmRecovery('first', 'wrong-proof')
  assert.equal(store.state.value.installationRecoveryApproved, false)
  await store.confirmRecovery('first', 'first-proof')
  assert.equal(store.state.value.installationRecoveryApproved, true)
  assert.deepEqual(commands(calls), ['planModChanges', 'prepareModChanges'])
  transactionRecoveries.value = [{ id: 'paused', revision: 'after', state: 'paused' }]
  assert.equal(store.state.value.phase, 'failed')
  await store.confirm('first')
  assert.equal(commands(calls).includes('executeModChanges'), false)
  prepared = conflict('fresh', 'fresh-proof')
  await store.retry()
  await store.confirmRecovery('first', 'first-proof')
  await store.confirmRecovery('fresh', 'first-proof')
  await store.confirm('fresh')
  assert.equal(commands(calls).includes('executeModChanges'), false)
  await store.confirmRecovery('fresh', 'fresh-proof')
  assert.equal(commands(calls).includes('executeModChanges'), false)
  await Promise.all([store.confirm('fresh'), store.confirm('fresh')])
  await pending
  assert.deepEqual(calls.filter(([name]) => name === 'executeModChanges').map(([, id, , proof]) => [id, proof]), [['fresh', 'fresh-proof']])
})

test('a recovery proof with no visible path scope cannot authorize installation', async () => {
  const { calls, store } = fixture({ prepareModChanges: {
    ...installedPlan('unscoped', true), recovery_approval: 'proof-without-scope', recovery_conflicts: [{ transaction_id: 'unknown', paths: [] }],
  } })
  const pending = useModRepositoryPreview().previewModRepository(online)
  await tick()
  await store.confirmRecovery('unscoped', 'proof-without-scope')
  await store.confirm('unscoped')
  assert.equal(store.state.value.installationRecoveryApproved, false)
  assert.deepEqual(commands(calls), ['planModChanges', 'prepareModChanges'])
  await store.cancel()
  await pending
})

test('starting another direct import does not stage before the old transaction cancel ACK', async t => {
  let finishA, acknowledge
  const { calls, store } = fixture({
    prepareModChanges: (id, emit) => new Promise(resolve => {
      finishA = resolve
      const item = { node_id: 'mod:online', stage: 'downloading', download: { downloaded: 1, finished: false } }
      emit({ plan_id: id, stage: 'downloading', active_node_id: item.node_id, items: [item] })
    }),
    cancelDownload: () => new Promise(resolve => { acknowledge = resolve }),
  })
  const map = mountMapImport(t)
  const pending = useModRepositoryPreview().previewModRepository(online)
  await tick()
  const cancelling = store.cancelPreparationDownload()
  finishA(installedPlan('old-ready', true))
  await pending
  await map.importSource({ kind: 'url', value: 'https://example.test/next.zip' })
  await useModInstallFlow().handleSourceSelect({ kind: 'url', value: 'https://example.test/next.zip' })
  assert.deepEqual(commands(calls), ['planModChanges', 'prepareModChanges', 'cancelDownload', 'cancelModChanges'])
  acknowledge()
  await cancelling
  assert.equal(store.busy.value, false)
})

test('an early cancel ACK cannot start another install until the old preparation and plan cleanup settle', async t => {
  const preparedA = Promise.withResolvers()
  const cleanupA = Promise.withResolvers()
  let plans = 0
  const { calls, store } = fixture({
    planModChanges: () => installedPlan(++plans === 1 ? 'draft-A' : 'draft-B', false),
    prepareModChanges: (id, emit) => {
      if (id === 'draft-B') return installedPlan('ready-B', true)
      const item = { node_id: root.node_id, stage: 'downloading', download: { downloaded: 1, finished: false } }
      emit({ plan_id: id, stage: 'downloading', active_node_id: item.node_id, items: [item] })
      return preparedA.promise
    },
    cancelDownload: null,
    cancelModChanges: id => id === 'ready-A' ? cleanupA.promise : undefined,
    stageMapRelease: stagedMap(),
    discardMapSource: null,
  })
  globalThis.__vueInstall.maps = [{ ...online, latest_tag: 'v2' }]
  const map = mountMapImport(t)
  const mod = useModRepositoryPreview()
  const direct = { kind: 'url', value: 'https://example.test/next.zip' }
  const startB = () => map.installRelease('online', 'v2', 'map.zip')
  const first = mod.previewModRepository(online)
  await tick()
  const cancelling = store.cancelPreparationDownload()
  await tick() // cancelDownload has returned, but prepare A still holds its lease.
  const beforeCleanup = ['planModChanges', 'prepareModChanges', 'cancelDownload']
  async function checkBlocked(expected) {
    const next = [startB(), mountMapImport(t).importSource(direct),
      useModInstallFlow().handleSourceSelect(direct), mod.previewModRepository(online)]
    await tick()
    assert.deepEqual(commands(calls), expected)
    assert.equal((await Promise.all(next))[0], false)
    assert.equal(store.busy.value, true)
  }
  await checkBlocked(beforeCleanup)
  preparedA.resolve(installedPlan('ready-A', true))
  await tick()
  await store.confirm('ready-A')
  await checkBlocked([...beforeCleanup, 'cancelModChanges'])
  assert.deepEqual(calls.at(-1), ['cancelModChanges', 'ready-A'])
  cleanupA.resolve()
  await Promise.all([first, cancelling])
  assert.equal(store.busy.value, false)
  const second = startB()
  await tick()
  assert.deepEqual(commands(calls).slice(-3), ['stageMapRelease', 'planModChanges', 'prepareModChanges'])
  await store.confirm('ready-A')
  await store.confirm('ready-B')
  assert.equal(await second, true)
  assert.deepEqual(calls.filter(([name]) => name === 'executeModChanges').map(([, id]) => id), ['ready-B'])
})

test('authoritative first-install notes are acknowledged without applying the prepared plan', async () => {
  const notes = [{ id: 'online', name: 'Online MOD', note: 'Read first.', name_i18n: {}, note_i18n: {} }]
  const { calls, store } = fixture({ prepareModChanges: { ...installedPlan('verified-with-note', true), install_notes: notes } })
  const pending = useModRepositoryPreview().previewModRepository(online)
  await tick()
  assert.deepEqual(store.installNotes.value.map(note => note.text), ['Read first.'])
  await store.confirm('verified-with-note')
  store.acceptInstallNotes(store.installNotes.value, 'verified-with-note', true)
  assert.equal(store.installNotes.value.length, 1)
  store.acceptInstallNotes(store.installNotes.value, 'verified-with-note', false)
  assert.deepEqual(store.installNotes.value, [])
  assert.deepEqual(commands(calls), ['planModChanges', 'prepareModChanges'])
  await store.confirm('verified-with-note')
  await pending
  assert.deepEqual(commands(calls), ['planModChanges', 'prepareModChanges', 'executeModChanges'])
})
