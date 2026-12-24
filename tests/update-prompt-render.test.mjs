import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { compileScript, parse } from '@vue/compiler-sfc'
import { createRenderer, h, nextTick, ref } from 'vue'
import { i18n } from '../src/locale/index.ts'
import { locale } from '../src/locale/state.ts'
import * as updates from '../src/appUpdateState.ts'

// Render the production gate, modal, actions, translations and update notes. Only replace
// the native transport, unrelated stores, Markdown renderer and Naive UI leaves.
const fixture = globalThis.__prompt = { plan: ref(null), calls: [], i18n, locale }
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === '@vicons/ionicons5') return { url: 'update-prompt:icons', shortCircuit: true }
    if (specifier === 'naive-ui') return { url: 'update-prompt:naive', shortCircuit: true }
    if (context.parentURL === 'update-prompt:naive') return next(specifier, { ...context, parentURL: import.meta.url })
    if (specifier.startsWith('.') && !/\.(?:[cm]?[jt]s|vue)$/.test(specifier)) {
      try { return next(`${specifier}.ts`, context) } catch { /* normal resolution */ }
    }
    return next(specifier, context)
  },
  load(url, context, next) {
    const fake = source => ({ format: 'module', shortCircuit: true, source })
    if (url === 'update-prompt:icons') return fake('export const WarningOutline={}, RefreshOutline={}')
    if (url === 'update-prompt:naive') return fake(`import { h } from 'vue'
      export const NButton=(p,{slots})=>h('button',p,slots.default?.()), NProgress=p=>h('progress',p),
        NAlert=(p,{slots})=>h('alert',p,slots.default()), NTooltip=(_, {slots})=>slots.trigger(),
        useDialog=()=>({warning:options=>{globalThis.__prompt.confirmation=options;return {}}}),
        NModal=(p,{slots})=>p.show?h('modal',p,slots.default()):null`)
    if (/\/components\/(?:UpdatePrompt|AppModal|AppUpdateNotes)\.vue$|\/modChanges\/ChangeRecoveryPanel\.vue$/.test(url)) {
      const { descriptor } = parse(readFileSync(new URL(url), 'utf8'))
      return { format: 'module-typescript', shortCircuit: true,
        source: compileScript(descriptor, { id: 'update-prompt', inlineTemplate: true }).content }
    }
    if (url.endsWith('/components/MarkdownBody.vue')) return fake('export default p=>p.source')
    if (url.endsWith('/src/services/tauri.ts')) return fake(`const b=globalThis.__prompt; export const api={
      refreshUserRegion:async()=>b.region ?? 'global',
      checkAppUpdate:async(force,manifest,region)=>{b.calls.push(force);b.checkManifest=manifest;return b.onCheck?b.onCheck(force,manifest,region):b.result},
      stageAppUpdate:async(channel,progress,manifest)=>{b.calls.push(channel);b.progress=progress;b.stageManifest=manifest;return b.staged},
      levelCompressionRecoveries:async()=>[{id:'map',source_path:'fixture.map',backup_path:'fixture.bak'}],
      retryLevelCompressionRecovery:async id=>{b.calls.push(['recover',id]);return []},
      ignoreLevelCompressionRecovery:async id=>{b.calls.push(['ignore',id]);return []}}`)
    if (url.endsWith('/src/modChanges/store.ts')) return fake('export const useModChanges=()=>({state:globalThis.__prompt.plan})')
    if (url.endsWith('/src/tutorial/demo.ts')) return fake('export const demoActive={value:false}')
    if (url.endsWith('/src/useNotify.ts')) return fake('export const useNotify=()=>({success(){},warning(){},error:reason=>{throw Error(reason)}})')
    if (url.endsWith('/src/i18n.ts')) return fake('export const {locale,i18n}=globalThis.__prompt, t=(key,args)=>i18n.global.t(key,args)')
    return next(url, context)
  },
})
const { default: Prompt } = await import('../src/components/UpdatePrompt.vue')
const renderer = createRenderer({
  createElement: tag => ({ tag, props: {}, children: [] }), createText: text => ({ text }), createComment: () => ({}),
  patchProp(node, key, _, value) { node.props[key] = value },
  insert(node, parent, anchor) {
    node.parent = parent
    const index = parent.children.indexOf(anchor)
    parent.children.splice(index < 0 ? parent.children.length : index, 0, node)
  },
  remove(node) { node.parent.children.splice(node.parent.children.indexOf(node), 1) },
  setText(node, text) { node.text = text }, setElementText(node, text) { node.text = text; node.children = [] },
  parentNode: node => node.parent, nextSibling: node => node.parent?.children[node.parent.children.indexOf(node) + 1],
})
const text = node => node.text ?? node.children?.map(text).join('') ?? ''
const root = { children: [] }
const nodes = (tag, node = root) => [...(node.tag === tag ? [node] : []), ...(node.children?.flatMap(n => nodes(tag, n)) ?? [])]
const actions = () => nodes('button').filter(node => !node.props['data-testid']?.startsWith('app-update-region-')).map(text)
const press = label => nodes('button').find(node => text(node) === label).props.onClick()

test('locked prompt renders live progress, translated failures, retry, plan completion and the verified offer', async t => {
  const confirming = ref(false), exits = []
  locale.value = 'zh-CN'
  const app = renderer.createApp({ render: () => h(Prompt, { confirmingClose: confirming.value, onUpdateExit: value => exits.push(value) }) })
  app.mount(root)
  t.after(() => app.unmount())
  const modal = nodes('modal')[0].props
  assert.equal(modal.closable, false)
  assert.equal(modal['mask-closable'], false)
  assert.equal(modal['close-on-esc'], false)
  assert.ok(Number(modal['z-index']) > 4000 && Number(modal['z-index']) < 5000, 'language dropdown must stay above the gate')
  assert.deepEqual(actions(), ['退出'])
  assert.equal(nodes('progress').length, 1)
  updates.beginAppUpdateCheck()
  updates.setAppUpdateManifestSource('GitHub')
  updates.finishAppUpdateCheck(undefined, 'update.manifestOlder?minimum=2.6.4')
  await nextTick()
  assert.match(text(root), /所需版本 v2\.6\.4/)
  assert.doesNotMatch(text(root), /GitHub|格式无效/)
  assert.equal(updates.appUpdateBlocksOperations(), true)
  updates.beginAppUpdateCheck()
  updates.finishAppUpdateCheck(undefined, 'update.signatureInvalid')
  await nextTick()
  assert.deepEqual(actions(), ['退出', '去官网下载', '联网重试'])
  assert.match(text(root), /签名校验失败/)
  press('去官网下载')
  press('退出')
  locale.value = 'en'
  await nextTick()
  assert.match(text(root), /signature/i)
  assert.deepEqual(actions(), ['Quit', 'Download from website', 'Retry online'])
  const update = { version: '3.1.0', current_version: '3.0.0', install_mode: 'administrator', source_channel: 'mirror',
    installer_url: 'https://example.invalid/app.msi', installer_signature: 'signed', body: 'Release note fixture' }
  let checked, finish
  fixture.result = new Promise(resolve => { checked = resolve })
  fixture.staged = new Promise(resolve => { finish = resolve })
  const retry = press('Retry online')
  const channelLabel = () => text(nodes('div').find(node => node.props['data-testid'] === 'app-update-manifest-attempt'))
  fixture.checkManifest('Gitee')
  await nextTick()
  assert.equal(channelLabel(), 'Gitee')
  assert.doesNotMatch(text(root), /latest\.json/)
  fixture.checkManifest('EdgeOne')
  await nextTick()
  assert.equal(channelLabel(), 'EdgeOne')
  assert.doesNotMatch(text(root), /latest\.json/)
  checked({ distribution: 'standalone', update, all_failed: false })
  await retry
  assert.deepEqual(fixture.calls, [true, 'mirror'])
  fixture.stageManifest('EdgeOne')
  fixture.progress({ phase: 'downloading', total: 1024, downloaded: 512, speed_bytes: 256 })
  await nextTick()
  assert.equal(nodes('progress')[0].props.percentage, 50)
  assert.equal(channelLabel(), 'EdgeOne')
  assert.doesNotMatch(text(root), /latest\.json/)
  assert.deepEqual(actions(), ['Quit'])
  fixture.plan.value = { phase: 'executing' }
  finish(update)
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(nodes('modal').length, 0)
  fixture.plan.value = { phase: 'failed' }
  await nextTick()
  assert.deepEqual(actions(), ['Quit', 'Install now'])
  assert.match(text(root), /Release note fixture/)
  assert.match(text(root), /will not restart automatically/)
  assert.equal(nodes('progress').length, 0)
  press('Install now')
  assert.deepEqual(exits, ['website', 'quit', 'apply'])
  confirming.value = true
  await nextTick()
  assert.equal(nodes('modal').length, 0)
  confirming.value = false
  await nextTick()
  assert.deepEqual(actions(), ['Quit', 'Install now'])
  for (const action of ['recover', 'ignore']) {
    updates.beginAppUpdateExit('apply')
    updates.finishAppUpdateExit('ready', 'assetBundle.recoveryPending')
    await new Promise(resolve => setImmediate(resolve))
    assert.match(text(root), /fixture\.bak/)
    assert.doesNotMatch(text(root), /Release note fixture/, 'recovery must not be buried under the changelog')
    const buttons = nodes('button').filter(node => node.props['aria-label'])
    if (action === 'recover') await buttons[0].props.onClick()
    else {
      buttons[1].props.onClick()
      assert.ok(fixture.confirmation.zIndex > modal['z-index'])
      assert.notEqual(fixture.calls.at(-1)[0], 'ignore', 'never ignore without explicit approval')
      await fixture.confirmation.onPositiveClick()
    }
    await nextTick()
    assert.deepEqual(fixture.calls.at(-1), [action, 'map'])
    assert.equal(updates.appUpdateState.stage, 'ready')
    assert.deepEqual(actions(), ['Quit', 'Install now'], 'resolving map recovery does not auto-apply or retry a MOD plan')
  }
  updates.beginAppUpdateExit('apply')
  updates.finishAppUpdateExit('ready', 'modChanges.recoveryRequired')
  await nextTick()
  assert.doesNotMatch(text(root), /Release note fixture/)
  assert.match(text(root), /previous change requires recovery/i)
  assert.ok(actions().includes('Download from website'))
  updates.clearExitRecovery('transaction')
  await nextTick()
  assert.match(text(root), /Release note fixture/)
  assert.deepEqual(actions(), ['Quit', 'Install now'])
  updates.beginAppUpdateExit('apply')
  updates.finishAppUpdateExit('ready', 'update.rebootRequired')
  await nextTick()
  assert.deepEqual(actions(), ['Quit', 'Retry online'])
  fixture.result = { distribution: 'standalone', update: null, all_failed: false }
  await press('Retry online')
  await nextTick()
  assert.equal(nodes('modal').length, 0)
  assert.equal(updates.appUpdateBlocksOperations(), false)
})

test('changing region during a pending check starts over and ignores late attempts and success', async t => {
  locale.value = 'zh-CN'
  updates.beginAppUpdateCheck()
  updates.finishAppUpdateCheck(undefined, 'update.checkTimeout')
  const app = renderer.createApp({ render: () => h(Prompt, { confirmingClose: false }) })
  const pending = []
  fixture.onCheck = (force, attempt, region) => new Promise(resolve => pending.push({ force, attempt, region, resolve }))
  t.after(() => { app.unmount(); delete fixture.onCheck })
  app.mount(root)
  await new Promise(resolve => setImmediate(resolve))
  const button = region => nodes('button').find(node => node.props['data-testid'] === `app-update-region-${region}`)
  assert.equal(button('global')?.props['aria-pressed'], true)
  const original = press('联网重试')
  assert.equal(pending[0].region, undefined)
  pending[0].attempt('GitHub')
  await nextTick()
  const replacement = button('cn').props.onClick()
  assert.equal(pending[1].region, 'cn')
  assert.equal(pending[1].force, true)
  assert.equal(updates.appUpdateState.manifestSource, null)
  pending[1].attempt('Gitee')
  pending[0].attempt('Cloudflare')
  pending[0].resolve({ distribution: 'standalone', update: null, all_failed: false })
  await original
  assert.equal(updates.appUpdateState.manifestSource, 'Gitee')
  assert.equal(updates.appUpdateState.stage, 'checking')
  assert.equal(updates.appUpdateBlocksOperations(), true)
  fixture.region = 'cn'
  pending[1].resolve({ distribution: 'standalone', update: null, all_failed: false, region: 'cn' })
  await replacement
  await nextTick()
  assert.equal(nodes('modal').length, 0)
  assert.equal(updates.appUpdateBlocksOperations(), false)
})
