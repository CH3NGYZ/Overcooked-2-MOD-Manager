import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'

// Execute the real selection/composables; only UI and service boundaries are replaced.
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'naive-ui') return { url: 'fixture:download-dialog', shortCircuit: true }
    if (specifier.startsWith('.') && !/\.[cm]?[jt]s$/.test(specifier)) {
      try { return next(`${specifier}.ts`, context) } catch { /* directory below */ }
      try { return next(`${specifier}/index.ts`, context) } catch { /* original error below */ }
    }
    return next(specifier, context)
  },
  load(url, context, next) {
    const fixture = (source) => ({ format: 'module', shortCircuit: true, source })
    if (url === 'fixture:download-dialog') return fixture(`
      export const useDialog = () => ({warning: options => {
        globalThis.__cachedDownload.dialogs.push(options)
        options.onPositiveClick()
      }})`)
    if (url.endsWith('/src/modChanges/store.ts')) return fixture(`export const useModChanges=()=>({
      reviewPackage: (release, loadNote) => globalThis.__cachedDownload.review(release, loadNote),
      run: async (request, reviewed) => {
        globalThis.__cachedDownload.plans.push(request)
        globalThis.__cachedDownload.acknowledged.push(reviewed)
        return {ok:true,message:''}
      },
    })`)
    if (url.endsWith('/src/composables/useDropRouting.ts')) return fixture(`
      export const useDropRouting = () => ({ acceptDrop: () => { throw new Error('Online releases do not enter local package routing') } })`)
    if (url.endsWith('/src/services/tauri.ts')) return fixture(`
      export const watchLevelSetZipProgress = async () => () => {}
      export const api = new Proxy({}, {get: (_, key) => (...args) => {
        const state = globalThis.__cachedDownload
        state.calls.push([key, ...args])
        if (key === 'stageMapRelease') return state.stage(...args)
        if (key === 'discardMapSource') return Promise.resolve()
        if (key === 'previewModInstallNote') return Promise.resolve(state.note)
        throw new Error('Unexpected API: ' + key)
      }})`)
    if (url.endsWith('/src/useNotify.ts')) return fixture(`
      export const useNotify = () => ({error: text => globalThis.__cachedDownload.errors.push(text),
        warning: () => {}, success: () => {}, loading: (text, options) => {
          globalThis.__cachedDownload.waitNotices.push([text, options])
          return { destroy: () => {} }
        }})`)
    if (url.endsWith('/src/i18n.ts')) return fixture(`
      export const t = key => key
      export const pickI18n = (messages, fallback) => messages?.['zh-CN'] || fallback`)
    if (url.endsWith('/src/locale/backend.ts')) return fixture(`
      export const backendMessageOf = String
      export const translateBackendMessage = String`)
    if (url.endsWith('/src/composables/useDashboardStore.ts')) return fixture(`
      export const useDashboard = () => ({modsStatus:{value:'ready'},mods:{get value(){return globalThis.__cachedDownload.mods}}})`)
    if (url.endsWith('/src/composables/useMapSources.ts')) return fixture(`
      export const useMapSources = () => ({
        maps: { get value(){ return globalThis.__cachedDownload.maps.filter(m => !m.source_id?.startsWith('dev-')) } },
        onlineMaps: { get value(){ return globalThis.__cachedDownload.maps } },
        waitForInstallRelease: (...args) => globalThis.__cachedDownload.wait(...args),
      })`)
    if (url.endsWith('/src/composables/useLevelSetScan.ts')) return fixture(`
      export const useLevelSetScan = () => ({hasCurrentResult:{value:true},levelSets:{get value(){return globalThis.__cachedDownload.sets}}})`)
    return next(url, context)
  },
})

const { cachedInstallRelease } = await import('../src/repositoryAssets.ts')
const { useModRepositoryPreview } = await import('../src/composables/useModRepositoryPreview.ts')
const { useLevelSetImport } = await import('../src/composables/useLevelSetImport.ts')
const { downloadTaskState } = await import('../src/downloadTask.ts')
const asset = (name) => ({ name, size: 1, download_url: `https://example.com/${name}`, digest: null })
const release = (tag_name, overrides = {}) => ({
  tag_name, version: tag_name.replace(/^v/, ''), name: tag_name, body: '',
  prerelease: false, draft: false, assets: [asset('package.zip')], ...overrides,
})
const repo = (overrides = {}) => ({
  id: 'mod', name: 'MOD', download_mode: 'release', cached_releases: [release('v2.0')], ...overrides,
})
const map = (overrides = {}) => ({
  id: 'map', name: 'Map', latest_tag: 'v2.0', asset_rules: [{ type: 'glob', value: '*.zip' }],
  cached_releases: [release('v2.0')], ...overrides,
})
function reset() {
  globalThis.__cachedDownload = {
    calls: [], plans: [], errors: [], dialogs: [], maps: [], mods: [], sets: [], reviews: [], acknowledged: [], note: null,
    waitNotices: [],
    wait: async () => { throw 'mapSource.releaseMissing' },
    async review(release, loadNote) { this.reviews.push(release); await loadNote?.(); return [] },
    stage: async () => ({ staged: false, path: 'fixture.zip', sets: [] }),
  }
  downloadTaskState.running = null
  downloadTaskState.failure = null
  return globalThis.__cachedDownload
}

test('cached selection follows explicit tag, pinned tag/version, then first snapshot; no missing fallback', () => {
  const releases = [release('v2.0'), release('v1.0')]
  assert.equal(cachedInstallRelease(releases), releases[0])
  assert.equal(cachedInstallRelease(releases, 'v1.0', 'v2.0'), releases[1])
  assert.equal(cachedInstallRelease(releases, undefined, '1.0'), releases[1])
  assert.equal(cachedInstallRelease(releases, undefined, 'v1.0'), releases[1])
  for (const tag of ['', 'missing', '1.0']) assert.equal(cachedInstallRelease(releases, tag), undefined)
  for (const pin of ['', 'missing']) assert.equal(cachedInstallRelease(releases, undefined, pin), undefined)
  assert.equal(cachedInstallRelease([], 'v2.0'), undefined)
})

test('MOD default skips a metadata-only mirrored tag but explicit and pinned tags stay exact', () => {
  const releases = [release('v4.2.0', { assets: [] }), release('4.2.0')]
  const rules = [{ type: 'glob', value: '*.zip' }]
  assert.equal(cachedInstallRelease(releases, undefined, undefined, rules), releases[1])
  assert.equal(cachedInstallRelease(releases, undefined, '4.2.0', rules), releases[1])
  assert.equal(cachedInstallRelease(releases, 'v4.2.0', undefined, rules), releases[0])
  assert.equal(cachedInstallRelease(releases, undefined, 'v4.2.0', rules), releases[0])
})

test('unset Rust Option values select the latest snapshot instead of a null-version release', () => {
  const releases = [release('v2.0'), release('custom-tag', { version: null })]
  assert.equal(cachedInstallRelease(releases, null, null), releases[0])
  assert.equal(cachedInstallRelease(releases, undefined, null), releases[0])
  assert.equal(cachedInstallRelease(releases, null, 'custom-tag'), releases[1])
  assert.equal(cachedInstallRelease(releases, '', null), undefined)
  assert.equal(cachedInstallRelease(releases, null, ''), undefined)
})

test('MOD empty/missing snapshots stop before dialogs, dependency handling, busy state or IPC', async () => {
  for (const [source, tag] of [
    [repo({ cached_releases: [] }), undefined],
    [repo(), 'missing'],
    [repo({ pinned_version: 'missing' }), undefined],
  ]) {
    const state = reset()
    let sideEffects = 0
    const flow = useModRepositoryPreview({
      onBusyChange: () => { sideEffects++ },
    })
    await flow.previewModRepository(source, tag)
    assert.equal(sideEffects, 0)
    assert.deepEqual(state.calls, [])
    assert.deepEqual(state.dialogs, [])
    assert.deepEqual(state.errors, ['source.noInstallableRelease'])
    assert.equal(downloadTaskState.running, null)
  }
})

test('map empty/missing selected snapshots stop before starting a download or calling IPC', async () => {
  for (const source of [map({ cached_releases: [] }), map({ latest_tag: 'missing' })]) {
    const state = reset()
    state.maps = [source]
    assert.equal(await useLevelSetImport().installRelease('map'), false)
    assert.deepEqual(state.calls, [])
    assert.deepEqual(state.errors, ['mapSource.releaseMissing'])
    assert.equal(downloadTaskState.running, null)
  }
})

test('an ordinary ready map stages its exact selection and enters the plan without waiting for catalog save', async () => {
  const state = reset()
  state.maps = [map({ pending_catalog_commit: true })]
  const flow = useLevelSetImport()
  assert.equal(await flow.installRelease('map', 'v2.0', 'package.zip'), false)
  assert.deepEqual(state.calls, [])
  assert.equal(state.waitNotices[0][0], 'levelSet.waitingReleaseRefresh')
  state.errors.length = 0
  state.maps[0].preview_installable_tags = ['v2.0']
  state.wait = () => assert.fail('an exact ready asset must not refresh')
  const origin = { repository_id: 'map', mapset_version: 'v2.0' }
  state.stage = async () => ({ staged: true, path: 'fixture.zip', sets: [{ dir_name: 'Map' }], download_id: 'receipt', origin })
  assert.equal(await flow.installRelease('map', 'v2.0', 'package.zip'), true)
  assert.deepEqual(state.calls[0].slice(0, 4), ['stageMapRelease', 'map', 'v2.0', 'package.zip'])
  assert.equal(state.calls[0][5], true)
  assert.deepEqual(state.plans, [{ roots: [], map_import: { zip_path: 'fixture.zip', selected: ['Map'], origin, download_id: 'receipt' } }])
  assert.deepEqual(state.calls.at(-1), ['discardMapSource', 'fixture.zip'])
  assert.deepEqual(state.errors, [])
})

test('explicit developer map install can stage a release absent from the automatic update catalog', async () => {
  const state = reset()
  const id = 'dev-local-demo::map'
  state.maps = [map({ id, source_id: 'dev-local-demo' })]
  await useLevelSetImport().installRelease(id, 'v2.0', 'package.zip')
  assert.deepEqual(state.calls[0].slice(0, 4), ['stageMapRelease', id, 'v2.0', 'package.zip'])
  assert.deepEqual(state.errors, [])
})

test('map explicit versions and assets are forwarded directly from the cached snapshot', async () => {
  const state = reset()
  state.maps = [map({ cached_releases: [release('v2.0'), release('v1.0', { assets: [asset('chosen.zip')] })] })]
  await useLevelSetImport().installRelease('map', 'v1.0', 'chosen.zip')
  const [[command, mapId, tag, assetName, onProgress]] = state.calls
  assert.equal(state.calls.length, 1)
  assert.deepEqual([command, mapId, tag, assetName], ['stageMapRelease', 'map', 'v1.0', 'chosen.zip'])
  assert.equal(typeof onProgress, 'function')
  assert.deepEqual(state.errors, [])
})

test('source switch forwards the verified origin and the selected installed directory to shared confirmation', async () => {
  const state = reset()
  const origin = { repository_id: 'map', level_set_name: 'Map', level_set_name_zh: '甲图', author: 'Author', mapset_version: 'v2.0' }
  const installed = { name: 'Map', name_zh: '甲图', author: 'Author', path: 'C:/game/CustomDir', installed_repository_id: 'old' }
  state.maps = [map(origin)]
  state.sets = [installed]
  state.stage = async () => ({ staged: true, path: 'fixture.zip', sets: [{ dir_name: 'DifferentZipDir' }], download_id: 'receipt', origin })
  assert.equal(await useLevelSetImport().installRelease('map', 'v2.0', 'package.zip', undefined, installed), true)
  assert.deepEqual(state.plans, [{ roots: [], map_replacement_path: installed.path, map_import: {
    zip_path: 'fixture.zip', selected: ['DifferentZipDir'], origin, download_id: 'receipt',
  } }])
  assert.deepEqual(state.calls.at(-1), ['discardMapSource', 'fixture.zip'])

  state.plans.length = 0
  state.stage = async () => ({ staged: true, path: 'wrong.zip', sets: [{ dir_name: 'Wrong' }], download_id: 'receipt', origin: { ...origin, level_set_name_zh: '乙图' } })
  assert.equal(await useLevelSetImport().installRelease('map', 'v2.0', 'package.zip', undefined, installed), false)
  assert.deepEqual(state.plans, [])
  assert.match(state.errors.at(-1), /modChanges.targetChanged/)
  assert.deepEqual(state.calls.at(-1), ['discardMapSource', 'wrong.zip'])
})

test('map missing explicit version never downloads the cached latest version instead', async () => {
  const state = reset()
  state.maps = [map()]
  assert.equal(await useLevelSetImport().installRelease('map', 'missing', 'chosen.zip'), false)
  assert.deepEqual(state.calls, [])
  assert.deepEqual(state.errors, ['mapSource.releaseMissing'])
})

test('map installation resumes once for the exact requested asset, not for an unrelated page', async () => {
  const state = reset()
  const original = map({ pending_catalog_commit: true, latest_tag: 'v1.0', cached_releases: [] })
  state.maps = [original]
  let ready, releaseWait
  state.wait = (target, check) => {
    assert.equal(target, original)
    ready = check
    return new Promise(resolve => { releaseWait = resolve })
  }
  const flow = useLevelSetImport()
  const result = flow.installRelease('map', 'v1.0', 'chosen.zip')
  assert.equal(flow.importing.value, true)
  assert.equal(state.waitNotices.length, 1)
  assert.equal(ready(map({ preview_installable_tags: ['v3.0'], cached_releases: [release('v3.0')] })), false)
  assert.equal(ready(map({ preview_installable_tags: ['v1.0'], cached_releases: [release('v1.0')] })), false)
  assert.deepEqual(state.calls, [])
  const exact = map({ pending_catalog_commit: true, latest_tag: 'v3.0', preview_installable_tags: ['v1.0'],
    cached_releases: [release('v3.0'), release('v1.0', { assets: [asset('chosen.zip')] })] })
  assert.equal(ready(exact), true)
  releaseWait(exact)
  await result
  assert.deepEqual(state.calls.map(row => row.slice(0, 4)), [['stageMapRelease', 'map', 'v1.0', 'chosen.zip']])
  assert.equal(flow.importing.value, false)
})

test('closing the map wait notice cancels installation without staging anything', async () => {
  const state = reset()
  state.maps = [map({ cached_releases: [] })]
  state.wait = (_map, _ready, signal) => new Promise((_, reject) => {
    signal.addEventListener('abort', () => reject('download.cancelled'), { once: true })
  })
  const flow = useLevelSetImport()
  const result = flow.installRelease('map', 'v2.0', 'package.zip')
  state.waitNotices[0][1].onClose()
  assert.equal(await result, false)
  assert.deepEqual(state.errors, [])
  assert.deepEqual(state.calls, [])
  assert.equal(flow.importing.value, false)
})

test('map retry keeps its version when the cached latest changes, and refuses a removed version', async () => {
  const state = reset()
  const source = map()
  state.maps = [source]
  state.stage = async () => { throw new Error('download failed') }
  await useLevelSetImport().installRelease('map')
  const retry = downloadTaskState.failure.retry
  source.latest_tag = 'v3.0'
  source.cached_releases.unshift(release('v3.0'))
  retry()
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(state.calls.map(([command, mapId, tag, assetName, onProgress]) => [command, mapId, tag, assetName, typeof onProgress]),
    Array(2).fill(['stageMapRelease', 'map', 'v2.0', undefined, 'function']))
  assert.notEqual(state.calls[0][4], state.calls[1][4], 'each retry owns its progress callback')
  source.cached_releases = [release('v3.0')]
  retry()
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(state.calls.length, 2)
  assert.equal(state.errors.at(-1), 'mapSource.releaseMissing')
})

test('MOD selection freezes the exact cached root version and asset in one batch request', async () => {
  for (const [source, tag, assetName, expected] of [
    [repo({pinned_version:null}), undefined, undefined, 'release:mod:v2.0'],
    [repo({pinned_version:'1.0',cached_releases:[release('v2.0'),release('v1.0',{prerelease:true})]}),undefined,undefined,'release:mod:v1.0'],
    [repo({cached_releases:[release('v2.0'),release('v1.0')]}),'v1.0','chosen.zip','release:mod:v1.0'],
    [repo({download_mode:'repository_file',cached_releases:[]}),undefined,undefined,'raw:mod'],
  ]) {
    const state=reset()
    await useModRepositoryPreview().previewModRepository(source,tag,assetName)
    assert.deepEqual(state.plans,[{roots:[{node_id:'mod:mod',candidate_id:expected,enabled:true,...(assetName?{asset_name:assetName}:{})}]}])
    assert.deepEqual(state.calls,[],'version planning and execution are handled by the backend batch')
    assert.deepEqual(state.errors,[]);assert.deepEqual(state.dialogs,[])
  }
})

test('MOD forwards a reviewed first-install note to the exact plan and rechecks the running-game gate', async () => {
  const state = reset()
  const source = repo({ note: 'Read before installing', cached_releases: [release('v3.0'), release('v2.0', { body: 'Selected notes' })] })
  state.note = { id: source.id, name: source.name, note: source.note }
  const read = [{ id: source.id, name: source.name, text: source.note }]
  const busy = []
  let gameRunning = false
  state.review = async (selected, loadNote) => {
    assert.equal(state.plans.length, 0)
    assert.equal(selected.releases.at(-1).tag, 'v2.0')
    assert.equal(await loadNote(), state.note)
    return read
  }
  const flow = useModRepositoryPreview({ gameBlocked: () => gameRunning, onBusyChange: (id, on) => busy.push([id, on]) })
  await flow.previewModRepository(source, 'v2.0', 'chosen.zip')
  assert.deepEqual(state.acknowledged, [read])
  assert.equal(state.plans[0].roots[0].candidate_id, 'release:mod:v2.0')
  assert.deepEqual(state.calls, [['previewModInstallNote', 'mod']])
  state.review = async () => { gameRunning = true; return read }
  await flow.previewModRepository(source, 'v2.0')
  assert.equal(state.plans.length, 1)
  assert.deepEqual(busy, [['mod', true], ['mod', false], ['mod', true], ['mod', false]])
})

test('cancelling either online review produces no download task, staging or plan', async () => {
  const state = reset()
  let reviewed = 0
  state.review = async () => { reviewed += 1; return null }
  state.maps = [map()]
  await useModRepositoryPreview().previewModRepository(repo())
  const maps = useLevelSetImport()
  assert.equal(await maps.installRelease('map', 'v2.0', 'package.zip'), false)
  assert.equal(maps.importing.value, false)
  assert.equal(reviewed, 2)
  assert.equal(downloadTaskState.running, null)
  assert.equal(downloadTaskState.failure, null)
  assert.deepEqual(state.calls, [])
  assert.deepEqual(state.plans, [])
})

test('both map pages pass the exact target to the shared wait-and-install flow', () => {
  for (const name of ['MapsOnlineView','LevelsView']) {
    const source=readFileSync(new URL(`../src/views/${name}.vue`,import.meta.url),'utf8')
    const start=source.indexOf(name==='MapsOnlineView'?'async function install(':'async function runCardAction(')
    const body=source.slice(start,source.indexOf('\n}',start))
    assert.doesNotMatch(body, /cachedInstallRelease|mapSource\.releaseMissing/)
    assert.match(body, /const targetTag = (?:tag \?\? map\.latest_tag \?\? undefined|action\.tag)/)
    assert.match(body, /installRelease\(map\.id, targetTag,/)

  }
})

test('the shared workflow commits one planId and the UI never executes individual action rows', () => {
  const workflow=readFileSync(new URL('../src/modChanges/workflow.ts',import.meta.url),'utf8')
  const ui=readFileSync(new URL('../src/modChanges/ChangePlanDialog.vue',import.meta.url),'utf8')
  assert.equal([...workflow.matchAll(/backend\.execute\(/g)].length,1)
  assert.match(workflow,/recoveryApproval \? \[plan\.plan_id, recoveryApproval\] : \[plan\.plan_id\]/)
  assert.match(workflow,/backend\.execute\(\.\.\.executionArgs\)/)
  assert.doesNotMatch(ui,/installModRepository|confirmModInstall|uninstallLocalMod|importLevelSets/)
})
