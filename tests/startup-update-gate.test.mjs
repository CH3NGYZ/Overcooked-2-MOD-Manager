import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { compileScript, parse } from '@vue/compiler-sfc'
import { createRenderer, nextTick, ref } from 'vue'

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')
const appSource = read('src/App.vue')
const services = read('src/services/tauri.ts')
const updates = read('src/composables/useAppUpdates.ts')
const commands = read('src-tauri/src/app_update/cache.rs')
const boundary = globalThis.__startupGate = { calls: [], language: false, locale: ref('en'), blocked: ref(true), route: ref('overview') }

// Exercise the actual root setup, including its lifecycle and watchers. No business IPC is allowed
// before the updater grants access, even if the user's first check or first retry is offline.
registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.endsWith('/src/App.vue') && specifier !== 'vue') {
      return { url: `startup-test:${specifier}`, shortCircuit: true }
    }
    return next(specifier, context)
  },
  load(url, context, next) {
    if (url.endsWith('/src/App.vue')) {
      const { descriptor, errors } = parse(appSource)
      assert.deepEqual(errors, [])
      return { format: 'module-typescript', shortCircuit: true, source: compileScript(descriptor, { id: 'startup-test' }).content }
    }
    if (!url.startsWith('startup-test:')) return next(url, context)
    const fake = source => ({ format: 'module', shortCircuit: true, source: `const b=globalThis.__startupGate; const call=(v)=>b.calls.push(v); ${source}` })
    const specifier = url.slice('startup-test:'.length)
    if (specifier.endsWith('.vue')) return fake('export default {}')
    return fake({
      'naive-ui': 'export const NConfigProvider={},NDialogProvider={},NMessageProvider={},NScrollbar={}',
      '@tauri-apps/api/app': 'export const getVersion=async()=>"1.0.0"',
      'vue-router': 'export const useRoute=()=>({get name(){return b.route.value},query:{},meta:{}})',
      '@vicons/ionicons5': 'export const CloudUploadOutline={}',
      './runtime': 'export const isTauri=()=>true',
      './locale/state': 'export const hasStoredLocale=()=>b.language',
      './appUpdateState': 'export const appUpdateBlocksOperations=()=>b.blocked.value, appUpdateState={recoveryPending:null}',
      './composables/useAppUpdates': 'export const initializeAppUpdates=()=>call("update")',
      './composables/useStartupPreflight': 'export const startupPreflightState={},useStartupPreflight=()=>({start:()=>call("probe")})',
      './composables/useDashboardStore': 'export const useDashboard=()=>({}),startGameWatch=()=>call("game")',
      './composables/useMapSources': 'export const requestMapSourcesStartupRefresh=()=>call("maps")',
      './composables/useModRepositoryRefresh': 'export const useModRepositoryRefresh=()=>({requestStartupRefresh:()=>call("mods")})',
      './composables/useUiZoom': 'export const restoreUiZoom=()=>call("zoom")',
      './services/tauri': 'export const api={config:async()=>{call("config");return b.config ?? {}},announcements:()=>{},setRepositoryApiFocus:async prefer=>b.focus?.push(prefer)},watchDataProvider=async()=>{call("watch");return ()=>{}}',
      './announcements/state': 'export const loadAnnouncements=language=>call("news:"+language)',
      './tutorial/engine': 'export const setTutorialProgressSink=()=>{},onTutorialSettled=fn=>fn(),startTutorialIfFirstRun=()=>call("tutorial")',
      './i18n': 'export const locale=b.locale,naiveDateLocale={},naiveLocale={},t=String',
      './theme': 'export const naiveTheme={},themeOverrides={}',
      './dropAccept': 'export const acceptLabel=String',
      './composables/useFileDrop': 'export const dragActive={},dropAcceptTypes={},dropHintSource={}',
      './pageTransition': 'export const endNavigation=()=>{},expectPageScroll=()=>{},pageAnimation={}',
      './pageHeader': 'export const pageTitleOverride={},resetPageHeader=()=>{}',
    }[specifier])
  },
})
const { default: App } = await import('../src/App.vue')
const renderer = createRenderer({
  patchProp() {}, insert() {}, remove() {}, createElement: () => ({}), createText: () => ({}),
  createComment: () => ({}), setText() {}, setElementText() {}, parentNode: () => null, nextSibling: () => null,
})
const tick = async () => { await nextTick(); await new Promise(resolve => setImmediate(resolve)) }

for (const stored of [false, true]) test(`startup waits for language and access, not config or business APIs (stored language: ${stored})`, async t => {
  boundary.language = stored
  boundary.locale.value = 'en'
  boundary.blocked.value = true
  boundary.calls.length = 0
  const app = renderer.createApp({ ...App, render: () => null })
  app.mount({})
  t.after(() => app.unmount())
  await tick()
  if (!stored) {
    assert.deepEqual(boundary.calls, [])
    app._instance.setupState.finishLanguageSelection()
  }
  boundary.locale.value = 'de'
  await tick()
  assert.deepEqual(boundary.calls, ['update'])
  boundary.blocked.value = false
  await tick()
  for (const operation of ['config', 'game', 'watch', 'tutorial', 'probe', 'news:de']) assert.ok(boundary.calls.includes(operation), operation)
  assert.ok(boundary.calls.indexOf('tutorial') < boundary.calls.indexOf('probe'))
  boundary.blocked.value = true
  await tick()
  boundary.locale.value = 'ko'
  await tick()
  assert.equal(boundary.calls.includes('news:ko'), false)
  boundary.blocked.value = false
  await tick()
  assert.equal(boundary.calls.at(-1), 'news:ko')
  for (const op of ['update', 'config', 'game', 'tutorial', 'probe']) assert.equal(boundary.calls.filter(v => v === op).length, 1, op)
})

test('repository API focus follows MOD pages and defaults to maps after access is granted', async t => {
  boundary.language = true
  boundary.blocked.value = true
  boundary.route.value = 'overview'
  boundary.focus = []
  const app = renderer.createApp({ ...App, render: () => null })
  app.mount({})
  t.after(() => { app.unmount(); delete boundary.focus })
  await tick()
  assert.deepEqual(boundary.focus, [])
  boundary.blocked.value = false
  for (const page of ['mods-online', 'mods-local', 'maps-online', 'levels', 'mods-local', 'settings']) {
    boundary.route.value = page
    await tick()
  }
  assert.deepEqual(boundary.focus, [false, true, false, true, false])
})

test('a recheck during the first config read postpones tutorial and preflight until access returns', async t => {
  boundary.language = true
  boundary.calls.length = 0
  boundary.blocked.value = false
  let finish
  boundary.config = new Promise(resolve => { finish = resolve })
  const app = renderer.createApp({ ...App, render: () => null })
  app.mount({})
  t.after(() => { app.unmount(); delete boundary.config })
  await tick()
  boundary.blocked.value = true
  finish({})
  await tick()
  for (const op of ['tutorial', 'probe']) assert.ok(!boundary.calls.includes(op), op)
  boundary.blocked.value = false
  await tick()
  for (const op of ['config', 'game', 'tutorial', 'probe']) assert.equal(boundary.calls.filter(v => v === op).length, 1, op)
})

test('only explicit development builds bypass the production startup gate, including desktop dev without installer metadata', () => {
  assert.match(read('src/appUpdateState.ts'), /export const updatePreview = import\.meta\.env\?\.DEV === true\r?\n/)
  assert.match(read('src-tauri/src/app_update/staged.rs'), /fn ensure_current\([^]*?if tauri::is_dev\(\)\s*\|\| distribution::current\(\)\? == AppDistribution::MicrosoftStore\s*\|\| self\.is_current\(\)\?/)
})

test('gate prevents initial route mounts and keeps mounted drafts inert on subsequent checks', () => {
  assert.doesNotMatch(appSource, /check_updates_on_start/)
  assert.match(appSource, /<div v-if="applicationStarted" class="app-body" :inert="appUpdateBlocksOperations\(\)"/)
  assert.match(appSource, /<UpdatePrompt v-if="!choosingLanguage"/)
  assert.match(appSource, /<TransactionRecoveryDialog v-if="applicationStarted \|\| appUpdateState\.recoveryPending === 'transaction'"/)
  assert.match(appSource, /<main class="app-main">\r?\n +<header class="page-header">/)
  assert.doesNotMatch(read('src/composables/useUiZoom.ts'), /api\.config\(\)/)
})

test('automatic startup keeps the process cache contract; manual checking and failure retries force online validation', () => {
  assert.match(services, /checkAppUpdate: async \(force = false, onAttempt: UpdateManifestHandler, region\?: UserRegion\)/)
  assert.match(services, /new Channel<string>\(onAttempt\)/)
  assert.match(services, /invoke<AppUpdateCheckResult>\('check_app_update', \{ force, onManifest, region \}\)/)
  assert.match(read('src/views/SettingsView.vue'), /await checkForAppUpdate\(\)/)
  assert.match(updates, /void checkForAppUpdate\(false\)/)
  assert.match(updates, /function checkForAppUpdate\(force = true, region\?: UserRegion\)/)
  assert.match(commands, /const APP_UPDATE_CACHE_TTL_MS: u64 = 5 \* 60 \* 1000;/)
  assert.match(commands, /!result\.all_failed && result\.update\.is_none\(\) && result\.installation_status\.is_none\(\)/)
  assert.match(commands, /fn app_update_cache_get\(/)
  assert.match(commands, /fn app_update_cache_store\(/)
})
