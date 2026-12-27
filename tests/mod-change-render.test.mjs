import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { compileScript, parse } from '@vue/compiler-sfc'
import { createRenderer, nextTick, shallowReactive, shallowRef } from 'vue'
import { modChanges } from '../src/locale/modChanges.ts'
import { modChangeEvidence } from '../src/locale/modChangeEvidence.ts'
import { modChangeRecovery } from '../src/locale/modChangeRecovery.ts'
import { common } from '../src/locale/common.ts'
import { dialogs } from '../src/locale/dialogs.ts'
import { modsOnline } from '../src/locale/modsOnline.ts'

const fixture = globalThis.__changeRender = {
  state: shallowRef(null), preparation: shallowRef(null), cancelDownload: shallowRef(false), cancelling: shallowRef(false),
  execution: shallowReactive(new Map()), installNotes: shallowRef([]), installRelease: shallowRef(undefined),
  packageReview: shallowRef(null), packageReviewNotes: shallowRef([]),
  locale: shallowRef('zh-CN'), messages: { modChanges: { ...modChanges, ...modChangeEvidence, ...modChangeRecovery }, common, dialogs, modsOnline }, calls: [],
}
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'naive-ui') return { url: 'change-render:naive', shortCircuit: true }
    if (context.parentURL === 'change-render:naive') return next(specifier, { ...context, parentURL: import.meta.url })
    if (specifier.startsWith('.') && !/\.(?:[cm]?[jt]s|vue)$/.test(specifier)) {
      try { return next(`${specifier}.ts`, context) } catch { /* normal resolution */ }
    }
    return next(specifier, context)
  },
  load(url, context, next) {
    const fake = source => ({ format: 'module', shortCircuit: true, source })
    if (url === 'change-render:naive') return fake(`import{h}from'vue';
      const leaf=tag=>({props:['percentage','showIndicator','processing','disabled','type'],setup:(p,{slots})=>()=>h(tag,{...p},slots.default?.())});
      export const NButton=leaf('button'),NProgress=leaf('progress'),NTag=leaf('tag'),NAlert=leaf('alert'),NSpin=leaf('spin'),NIcon=leaf('i'),NCheckbox=leaf('checkbox'),NCheckboxGroup=leaf('checkbox-group');
      export const NTooltip=(_, { slots }) => slots.trigger?.();export const useDialog=()=>({warning:()=>({})})`)
    if (url.endsWith('/src/useNotify.ts')) return fake('export const useNotify=()=>({success(){},error(){}})')
    if (/\/modChanges\/[^/]+\.vue$|\/components\/(?:MarkdownBody|HeaderIconAction)\.vue$/.test(url)) {
      const { descriptor } = parse(readFileSync(new URL(url), 'utf8'))
      return { format: 'module-typescript', shortCircuit: true,
        source: compileScript(descriptor, { id: 'change-render', inlineTemplate: true }).content }
    }
    if (url.endsWith('/src/modChanges/store.ts')) return fake(`export const useModChanges=()=>{const f=globalThis.__changeRender;
      return{state:f.state,preparation:f.preparation,execution:f.execution,canCancelDownload:f.cancelDownload,cancellingDownload:f.cancelling,
      packageReview:f.packageReview,packageReviewNotes:f.packageReviewNotes,
      closePackageReview:notes=>f.calls.push(['package-close',notes]),finishPackageReview:()=>f.calls.push('package-finish'),
      installNotes:f.installNotes,installRelease:f.installRelease,acceptInstallNotes:(notes,planId,applyOnRead)=>f.calls.push(['note-read',notes,planId,applyOnRead]),
      confirm:id=>f.calls.push(id ? ['confirm',id] : 'confirm'),
      confirmRecovery:(id,proof)=>{f.calls.push(['approve-recovery',id,proof]);f.state.value={...f.state.value,installationRecoveryApproved:true}},
      retry:()=>f.calls.push('retry'),cancel:()=>f.calls.push('cancel'),cancelPreparationDownload:()=>f.calls.push('cancel-download')}}`)
    if (url.endsWith('/src/modChanges/useModChangesLifecycle.ts')) return fake('export const useModChangesLifecycle=()=>{}')
    if (url.endsWith('/src/components/AppModal.vue')) return fake(`import{h,watch,nextTick}from'vue';export default{props:['show','title','cardClass','maxWidth','maxHeight','fill'],emits:['afterLeave'],
      setup:(p,{emit,slots})=>{watch(()=>p.show,(show,previous)=>{if(!show&&previous)void nextTick(()=>emit('afterLeave'))});
      return()=>p.show?h('modal',{title:p.title,class:p.cardClass,maxWidth:p.maxWidth,maxHeight:p.maxHeight,fill:p.fill},[h('header',{},slots['header-extra']?.()),h('scroll-container',{},slots.default?.()),h('footer',{},slots.footer?.())]):null}}`)
    if (url.endsWith('/src/i18n.ts')) return fake(`export const locale=globalThis.__changeRender.locale;
      export const pickI18n=(values,fallback)=>values?.[locale.value]??fallback;
      export const t=(key,args={})=>{const [domain,...path]=key.split('.');let text=globalThis.__changeRender.messages[domain]?.[path.join('.')]?.[locale.value]??key;for(const[k,v]of Object.entries(args))text=text.replaceAll('{'+k+'}',String(v));return text}`)
    return next(url, context)
  },
})
const { default: Dialog } = await import('../src/modChanges/ChangePlanDialog.vue')
const { beginAppUpdateCheck, finishAppUpdateCheck } = await import('../src/appUpdateState.ts')
beginAppUpdateCheck()
finishAppUpdateCheck({ distribution: 'standalone', all_failed: false, update: null })
const { changeStatusKey } = await import('../src/modChanges/presentation.ts')
const host = createRenderer({
  createElement: tag => ({
    tag, props: {}, children: [], focus() {}, querySelectorAll() { return [] },
    closest(selector) {
      if (selector !== '[data-scroll-container]') return null
      for (let node = this.parent; node; node = node.parent) if (node.tag === 'scroll-container') return node
      return null
    },
    ...(tag === 'scroll-container' && {
      clientHeight: 100, scrollHeight: 300, scrollTop: 0,
      addEventListener(type, listener) { if (type === 'scroll') this.onScroll = listener },
      removeEventListener(type, listener) { if (type === 'scroll' && this.onScroll === listener) delete this.onScroll },
    }),
  }),
  createText: text => ({ text }), createComment: () => ({}),
  patchProp: (node, key, _, value) => { node.props[key] = value },
  insert(node, parent, anchor) {
    if (node.parent) node.parent.children.splice(node.parent.children.indexOf(node), 1)
    node.parent = parent; const before = parent.children.indexOf(anchor)
    parent.children.splice(before < 0 ? parent.children.length : before, 0, node)
  },
  remove(node) { if (node.parent) node.parent.children.splice(node.parent.children.indexOf(node), 1) },
  setText: (node, text) => { node.text = text }, setElementText: (node, text) => { node.text = text; node.children = [] },
  parentNode: node => node.parent, nextSibling: node => node.parent?.children[node.parent.children.indexOf(node) + 1] ?? null,
})
const find = (node, match) => [...(match(node) ? [node] : []), ...(node.children?.flatMap(child => find(child, match)) ?? [])]
const text = node => (node.text ?? '') + (node.children?.map(text).join('') ?? '')
const bodyRows = root => find(root, node => node.tag === 'tbody').map(body => body.children.find(node => node.tag === 'tr'))
const cells = row => row.children.filter(node => node.tag === 'td' || node.tag === 'th')
const rowPaths = row => find(row.parent, node => node.tag === 'code').map(text)
const category = row => cells(row)[1].props['data-change-category']
const statuses = row => find(cells(row)[2], node => node.props?.['data-change-stage'])
const stage = row => statuses(row)[0]?.props['data-change-stage']
const icon = row => statuses(row)[0]?.props['data-change-icon']
const action = (id, kind, extra = {}) => ({ node_id: id, kind, reason: '', caused_by: [], ...extra })
const plan = { plan_id: 'one', status: 'ready', prepared: false, blockers: [], impacts: [], roots: [], evaluations: [], install_notes: [],
  nodes: [{ node_id: 'web', kind: 'mod', label: 'Web 前置', dll_files: [], candidates: [] }, { node_id: 'level', kind: 'mod', label: 'DIYLevel 框架', dll_files: [], candidates: [] }],
  actions: [action('web', 'downgrade', { from_tag: 'v4.0.0', to_tag: 'v3.10.2' }), action('level', 'replace', { from_tag: 'v0.10', to_tag: 'v0.10' })] }
function mounted(t) {
  fixture.state.value = { phase: 'confirming', plan, error: null }; fixture.preparation.value = null
  fixture.execution.clear(); fixture.calls = []; fixture.cancelDownload.value = false; fixture.installNotes.value = []; fixture.locale.value = 'zh-CN'
  fixture.packageReview.value = null; fixture.packageReviewNotes.value = []; fixture.installRelease.value = undefined
  const root = { children: [] }, app = host.createApp(Dialog)
  const previousObserver = Object.getOwnPropertyDescriptor(globalThis, 'ResizeObserver')
  globalThis.ResizeObserver = class {
    constructor(callback) { this.callback = callback }
    observe(node) { if (node.tag === 'scroll-container') node.reportResize = this.callback }
    disconnect() {}
  }
  app.mount(root); t.after(() => {
    app.unmount()
    if (previousObserver) Object.defineProperty(globalThis, 'ResizeObserver', previousObserver)
    else delete globalThis.ResizeObserver
  })
  return root
}

const reviewScroll = root => find(root, node => node.tag === 'scroll-container')[0]
function scrollReview(root, remaining) {
  const scroll = reviewScroll(root)
  scroll.scrollTop = scroll.scrollHeight - scroll.clientHeight - remaining
  scroll.onScroll()
}

test('explicit installation shows one prepared confirmation, six columns, and concrete overwrite evidence', async t => {
  const root = mounted(t)
  const confirmButtons = () => find(root, node => node.props?.['data-plan-action'] === 'confirm')
  fixture.installRelease.value = { name: 'Web', releases: [{ tag: 'v4', body: 'Release history.' }] }
  fixture.state.value = { installation: true, phase: 'preparing', plan, error: null }
  await nextTick()
  assert.deepEqual(confirmButtons(), [])

  const verified = { ...plan, plan_id: 'fresh-install', prepared: true,
    untracked_overwrites: [{ node_id: 'web', path: 'BepInEx/plugins/loose.dll', backup_path: 'backups/loose.dll' }] }
  fixture.state.value = { installation: true, phase: 'reconfirming', applyReview: 'prepared', plan: verified, error: null }
  await nextTick()
  assert.deepEqual(bodyRows(root).map(row => cells(row).length), [6, 6])
  assert.deepEqual(bodyRows(root).map(stage), ['prepared', 'prepared'])
  const evidence = find(root, node => node.props?.['data-untracked-overwrites'] !== undefined)[0]
  assert.match(text(evidence), /BepInEx\/plugins\/loose\.dll/)
  assert.match(text(evidence), /backups\/loose\.dll/)
  const history = find(root, node => node.props?.['data-install-release-history'] !== undefined)[0]
  assert.match(find(history, node => node.props?.class === 'markdown-body')[0].props.innerHTML, /Release history\./)
  const [confirmation] = confirmButtons()
  assert.equal(confirmButtons().length, 1)
  assert.equal(text(confirmation), '确认安装')
  assert.equal(confirmation.props.type, 'warning')
  confirmation.props.onClick({ detail: 1 })
  confirmation.props.onClick({ detail: 2 })
  assert.deepEqual(fixture.calls, [['confirm', 'fresh-install']])

  fixture.state.value = { installation: true, phase: 'reconfirming', applyReview: 'prepared', plan: {
    ...verified, recovery_approval: 'proof', recovery_conflicts: [{ transaction_id: 'recovery', paths: ['pending.dll'] }],
  }, error: null }
  await nextTick()
  assert.equal(confirmButtons().length, 0)
  assert.equal(find(root, node => node.props?.['data-plan-action'] === 'open-transaction-recovery').length, 1)
  const button = key => find(root, node => node.props?.['data-plan-action'] === key)[0]
  button('review-recovery-conflict').props.onClick()
  await nextTick()
  assert.equal(text(button('confirm-recovery-conflict')), '仅确认恢复影响')
  button('confirm-recovery-conflict').props.onClick({ detail: 1 })
  await nextTick()
  assert.deepEqual(fixture.calls, [['confirm', 'fresh-install'], ['approve-recovery', 'fresh-install', 'proof']])
  assert.equal(text(button('confirm')), '确认安装')
})

test('first install hides the entire plan while the note window can be cancelled', async t => {
  const root = mounted(t)
  fixture.installNotes.value = [
    { id: 'street', name: '街机 MOD 稳定版', text: 'Read before installing.' },
    { id: 'dependency', name: '前置', text: 'Required component.' },
  ]
  await nextTick()
  const modals = find(root, node => node.tag === 'modal')
  assert.equal(modals.length, 1)
  assert.equal(modals[0].props.class, 'package-review-modal')
  assert.match(text(modals[0]), /街机 MOD 稳定版.*前置/)
  assert.doesNotMatch(text(root), /确认并应用|Web 前置/)
  const [cancel, next] = find(root, node => node.tag === 'button')
  assert.equal(text(next), '滚动到底部以继续')
  assert.equal(next.props.disabled, true)
  next.props.onClick()
  assert.deepEqual(fixture.calls, [])
  cancel.props.onClick()
  assert.deepEqual(fixture.calls, ['cancel'])
})

test('a package review renders the selected versions and prerelease marker and waits for the end of the release notes', async context => {
  const root = mounted(context)
  fixture.state.value = null
  fixture.packageReview.value = { show: true, release: { name: 'Arcade', installedTag: 'v1', releases: [
    { tag: 'v2', body: '# 简体中文\n- **中文变更**\n\n# English\n- **English changes**', prerelease: false },
    { tag: 'v3', body: '', prerelease: true },
  ] } }
  await nextTick()
  const modals = find(root, node => node.tag === 'modal')
  assert.deepEqual(modals.map(node => node.props.class), ['package-review-modal'])
  assert.equal(modals[0].props.title, '更新日志')
  assert.match(text(root), /Arcade.*v1 →v3/)
  const releases = find(root, node => node.props?.['data-package-release-tag'])
  assert.deepEqual(releases.map(node => node.props['data-package-release-tag']), ['v2', 'v3'])
  const markdown = () => find(root, node => node.props?.class === 'markdown-body').map(node => node.props.innerHTML)
  assert.deepEqual(markdown(), ['<ul>\n<li><strong>中文变更</strong></li>\n</ul>\n'])
  assert.equal(find(root, node => node.props?.['data-package-preflight-kind'] === 'prerelease').length, 1)
  assert.match(text(releases[1]), /本次更新没有提供说明/)
  fixture.locale.value = 'en'; await nextTick()
  assert.match(markdown()[0], /<strong>English changes<\/strong>/)
  const advance = find(root, node => node.props?.['data-package-preflight-action'] === 'continue')[0]
  assert.equal(advance.props.disabled, true)
  scrollReview(root, 11); await nextTick()
  assert.equal(advance.props.disabled, true)
  scrollReview(root, 10); await nextTick()
  assert.equal(advance.props.disabled, false)
  assert.equal(text(advance), 'Continue')
  advance.props.onClick()
  assert.deepEqual(fixture.calls, [['package-close', []]])
  fixture.packageReview.value = { ...fixture.packageReview.value, show: false }; await nextTick(); await nextTick()
  assert.deepEqual(fixture.calls, [['package-close', []], 'package-finish'])
  assert.equal(find(root, node => node.tag === 'modal').length, 0)
})

test('a first-install note shares the package review and is shown alongside its release history', async context => {
  const root = mounted(context)
  fixture.state.value = null
  fixture.packageReviewNotes.value = [{ id: 'arcade', name: 'Arcade', text: 'Read **before installing**.' }]
  fixture.packageReview.value = { show: true, release: { name: 'Arcade', releases: [
    { tag: 'v3', body: 'Release text', prerelease: true },
  ] } }
  await nextTick()
  const modals = find(root, node => node.tag === 'modal')
  assert.equal(modals.length, 1)
  assert.equal(modals[0].props.title, '安装说明')
  assert.equal(find(root, node => node.props?.['data-package-release-tag']).length, 1)
  const markdown = find(root, node => node.props?.class === 'markdown-body')
  assert.deepEqual(markdown.map(node => node.props.innerHTML), ['<p>Read <strong>before installing</strong>.</p>\n', '<p>Release text</p>\n'])
  const advance = find(root, node => node.props?.['data-package-preflight-action'] === 'continue')[0]
  assert.equal(advance.props.disabled, true)
  const cancel = find(root, node => node.props?.['data-package-preflight-action'] === 'cancel')[0]
  cancel.props.onClick()
  assert.deepEqual(fixture.calls, [['package-close', null]])
})

test('a first-plan duplicate shows one existing file and one planned candidate without leaking repository IDs', async t => {
  const root = mounted(t)
  const localPath = 'BepInEx/plugins/Old HostUtilities/HostUtilities.dll'
  const projectedPath = 'BepInEx/plugins/New HostUtilities/HostUtilities.dll'
  const base = { guid: 'fixture.hostutilities', runtime_conflict: true, rows: [
    { origin: 'installed', enabled: true, installed_enabled: true, path: localPath, label: 'Old HostUtilities', version: '2.0.2',
      repository: { provider: 'github', owner: 'OriginalOwner', repository: 'HostUtilities' }, node_id: 'disk:old' },
    { origin: 'planned', enabled: true, label: 'Planned HostUtilities', name_i18n: { 'zh-CN': '计划版街机 MOD' }, version: '2.0.3',
      repository: { provider: 'gitee', owner: 'MirrorOwner', repository: 'HostUtilities' }, node_id: 'mod:opaque-new-source' },
  ] }
  function fail(evidence) {
    fixture.state.value = { phase: 'failed', plan: null, silent: false,
      error: `modChanges.duplicatePluginRuntime?evidence=${encodeURIComponent(JSON.stringify(evidence))}` }
    return nextTick()
  }
  await fail(base)
  const origins = () => find(root, node => node.tag === 'li' && node.props?.['data-evidence-origin'])
  const markers = key => find(root, node => node.props?.[key] !== undefined)
  assert.deepEqual(origins().map(node => node.props['data-evidence-origin']), ['installed', 'planned'])
  assert.match(text(origins()[0]), /Old HostUtilities.*GitHub.*OriginalOwner\/HostUtilities/)
  assert.match(text(origins()[1]), /计划版街机 MOD.*Gitee.*MirrorOwner\/HostUtilities/)
  assert.doesNotMatch(text(root), /opaque-new-source|\{paths\}|不需要的副本移出插件目录/)
  assert.equal(markers('data-evidence-path-pending').length, 1)
  assert.equal(markers('data-evidence-locate').length, 1)
  assert.equal(text(markers('data-evidence-path')[0]), localPath)

  await fail({ ...base, rows: [base.rows[0], { ...base.rows[1], projected_path: projectedPath }] })
  assert.equal(markers('data-evidence-path-pending').length, 0)
  assert.equal(markers('data-evidence-locate').length, 1)
  assert.match(text(markers('data-evidence-projected-path')[0]), /BepInEx\/plugins\/New HostUtilities\/HostUtilities\.dll/)
})

test('read-and-apply requires the end of the current plan and instructions', async t => {
  const root = mounted(t)
  const notes = [{ id: 'one', name: '前置', text: 'Read this note.' }]
  const prepared = { ...plan, prepared: true }
  fixture.installNotes.value = notes
  fixture.state.value = { phase: 'reconfirming', applyReview: 'prepared', noteOnlyReview: true, plan: prepared, error: null }
  await nextTick()
  const button = () => find(root, node => node.tag === 'button')[1]
  assert.equal(text(button()), '滚动到底部以继续')
  button().props.onClick()
  assert.deepEqual(fixture.calls, [])
  scrollReview(root, 0); await nextTick()
  assert.equal(button().props.disabled, false)
  fixture.state.value = { ...fixture.state.value, plan: { ...prepared, plan_id: 'fresh' } }
  await nextTick()
  assert.equal(button().props.disabled, true)
  const scroll = reviewScroll(root)
  const oldResize = scroll.reportResize
  fixture.installNotes.value = [{ ...notes[0], text: 'New instructions.' }]
  await nextTick()
  scroll.clientHeight = scroll.scrollHeight
  oldResize(); await nextTick()
  assert.equal(button().props.disabled, true)
  scroll.reportResize(); await nextTick()
  assert.equal(text(button()), '已读并应用变更')
  button().props.onClick()
  assert.deepEqual(fixture.calls, [['note-read', fixture.installNotes.value, 'fresh', true]])
})

test('the plan table shows live preparation only in the affected row and leaves transfer details to the race overlay', async t => {
  const root = mounted(t)
  fixture.state.value = { phase: 'preparing', plan, error: null }
  fixture.preparation.value = { plan_id: 'one', stage: 'downloading', actions: [
    action('web', 'upgrade', { from_tag: 'v4.0.0', to_tag: 'v5.0.0' }), action('web', 'disable', { member_key: 'opaque-uuid' })],
    items: [{ node_id: 'web', label: 'Web 前置', tag: 'v5.0.0', candidate_id: 'candidate', stage: 'downloading',
      download: { downloaded: 50, total: 100, speed_bytes: 1024, finished: false, phase: 'connecting' } }] }
  await nextTick()
  const rows = bodyRows(root)
  assert.equal(rows.length, 2)
  assert.match(text(rows[0]), /升级.*Web 前置.*v4\.0\.0.*v5\.0\.0/)
  assert.match(text(rows[1]), /禁用.*包内插件/)
  assert.doesNotMatch(text(root), /opaque-uuid|DIYLevel 框架|降级/)
  assert.deepEqual(rows.map(stage), ['downloading', 'queued'])
  assert.deepEqual(rows.map(icon), ['spinner', 'dots'])
  assert.equal(statuses(rows[0])[0].props.title, '正在下载')
  const table = find(root, n => n.tag === 'table')[0]
  assert.equal(find(table, n => n.tag === 'progress').length, 0)
  assert.doesNotMatch(text(table), /50%|50 B|100 B|KB\/s/)
  assert.equal(find(root, n => n.tag === 'footer').flatMap(n => find(n, x => x.tag === 'progress'))[0].props.percentage, 0)
  fixture.preparation.value = { ...fixture.preparation.value, stage: 'verifying', items: [{ ...fixture.preparation.value.items[0],
    stage: 'verifying', download: { downloaded: 100, total: 100, speed_bytes: 1024, finished: true } }] }
  await nextTick()
  assert.deepEqual(bodyRows(root).map(stage), ['verifying', 'queued'])
  assert.equal(statuses(bodyRows(root)[0])[0].props.title, '正在验证')
  const phase = find(root, n => n.props?.['data-plan-status'] !== undefined)[0]
  assert.match(text(phase), /正在验证下载内容/)
  assert.equal(find(root, n => n.tag === 'spin').length, 1, 'only the active row spins')
  const confirm = find(root, n => n.props?.['data-plan-action'] === 'confirm')[0]
  assert.equal(confirm.props.disabled, true)
  assert.ok(!confirm.props.loading, 'disabled confirm does not duplicate row progress')
  assert.equal(find(table, n => n.tag === 'progress').length, 0)
  assert.doesNotMatch(text(table), /100%|100 B|KB\/s/)
  fixture.preparation.value = { ...fixture.preparation.value, stage: 'failed', items: [{ ...fixture.preparation.value.items[0], stage: 'failed' }] }
  fixture.state.value = { phase: 'failed', plan, error: 'Download failed.' }
  await nextTick()
  assert.deepEqual(bodyRows(root).map(stage), ['preparationFailed', 'queued'])
  assert.deepEqual(bodyRows(root).map(icon), ['error', 'dots'])
  assert.match(statuses(bodyRows(root)[0])[0].props.title, /失败/)
  assert.deepEqual(fixture.calls, [])
})

test('a completed cache or local payload paints a check, and the new apply dialog resets it', async t => {
  const root = mounted(t)
  const verified = { ...plan, prepared: true, actions: [action('level', 'downgrade', { from_tag: 'v0.11', to_tag: 'v0.10' })] }
  fixture.preparation.value = { plan_id: 'one', stage: 'ready', actions: [action('web', 'upgrade', { to_tag: 'v5' })], items: [] }
  const panel = () => find(root, node => node.tag === 'modal')[0]
  const original = panel()
  fixture.state.value = { phase: 'prepared', plan: verified, error: null }
  await nextTick()
  assert.strictEqual(panel(), original)
  assert.deepEqual(bodyRows(root).map(stage), ['prepared'])
  assert.deepEqual(bodyRows(root).map(icon), ['check'])
  assert.equal(statuses(bodyRows(root)[0])[0].props.title, '文件已验证，等待应用')
  assert.deepEqual(fixture.calls, [])
  fixture.state.value = { phase: 'reconfirming', applyReview: 'prepared', plan: verified, error: null }
  await nextTick()
  assert.notStrictEqual(panel(), original)
  const rows = bodyRows(root)
  assert.equal(rows.length, 1); assert.match(text(rows[0]), /降级.*DIYLevel 框架.*v0\.11.*v0\.10/)
  assert.deepEqual(rows.map(stage), ['queued'])
  assert.deepEqual(rows.map(icon), ['dots'])
  assert.equal(statuses(rows[0])[0].props.title, '等待处理')
  assert.doesNotMatch(text(rows[0]), /升级|v5|Web 前置/)
  assert.equal(find(root, n => n.tag === 'details').length, 0)
  assert.deepEqual(fixture.calls, [])
  assert.match(text(find(root, n => n.tag === 'footer')[0]), /确认并应用/)
})

test('only the apply review groups replacements by package and shows every distinct full path', async t => {
  const root = mounted(t)
  const paths = ['BepInEx/plugins/Existing DLL.dll', 'BepInEx/plugins/Details<local>.ini',
    'BepInEx/plugins/Assets/official-all.txt', 'BepInEx/plugins/Assets/readme.txt']
  const verified = { ...plan, prepared: true,
    nodes: [{ ...plan.nodes[0], name_i18n: { 'zh-CN': '本地化前置', en: 'Localized prerequisite' } }],
    untracked_overwrites: [{ node_id: 'web', path: paths[0] }, { node_id: 'unlabelled', path: paths[1] },
      { node_id: 'web', path: paths[2] }, { node_id: 'unlabelled', path: paths[3] }, { node_id: 'web', path: paths[0] }] }
  const notice = () => find(root, n => n.props && Object.hasOwn(n.props, 'data-untracked-overwrites'))[0]
  for (const state of [
    { phase: 'confirming', plan: verified },
    { phase: 'preparing', plan },
    { phase: 'prepared', plan: verified },
    { phase: 'reconfirming', applyReview: 'changed', plan: { ...verified, untracked_overwrites: [] } },
  ]) {
    fixture.state.value = { ...state, error: null }
    await nextTick()
    assert.equal(notice(), undefined)
  }
  fixture.state.value = { phase: 'reconfirming', applyReview: 'changed', plan: verified, error: null }
  await nextTick()
  assert.equal(notice().props.type, 'warning')
  assert.equal(notice().props.title, '将覆盖的现有文件')
  assert.match(text(notice()), /确认后，所选版本会替换下面列出的文件。/)
  assert.deepEqual(find(notice(), n => n.tag === 'strong').map(text), ['本地化前置', '未命名项目'])
  const [groups] = find(notice(), n => n.tag === 'ul')
  assert.deepEqual(groups.children.filter(group => group.tag === 'li')
    .map(group => find(group, n => n.tag === 'code').map(text)), [[paths[0], paths[2]], [paths[1], paths[3]]])
  fixture.locale.value = 'en'
  await nextTick()
  assert.equal(notice().props.title, 'Existing files to overwrite')
  assert.deepEqual(find(notice(), n => n.tag === 'strong').map(text), ['Localized prerequisite', 'Unnamed item'])
  fixture.state.value = { ...fixture.state.value, phase: 'executing' }
  await nextTick()
  assert.equal(notice(), undefined)
})

test('source uncertainty exposes a risk warning and an explicit overwrite action in the final review', async t => {
  const root = mounted(t)
  const fixturePath = 'BepInEx/plugins/OC2DIYLevel/common'
  const verified = { ...plan, prepared: true, untracked_overwrites: [
    { node_id: 'level', path: fixturePath, unverified_source: true },
  ] }
  const button = action => find(root, node => node.props?.['data-plan-action'] === action)[0]
  fixture.state.value = { phase: 'confirming', plan: verified, error: null }
  await nextTick()
  assert.doesNotMatch(text(root), /继续覆盖|找不到可核对的来源/)
  fixture.state.value = { phase: 'reconfirming', plan: verified, applyReview: 'prepared', error: null }
  await nextTick()
  assert.match(text(root), /找不到可核对的来源.*本地修改可能丢失/)
  assert.match(text(root), /BepInEx\/plugins\/OC2DIYLevel\/common/)
  assert.equal(text(button('confirm')), '继续覆盖')
  assert.equal(button('confirm').props.type, 'warning')
  assert.deepEqual(fixture.calls, [])
  button('cancel').props.onClick()
  assert.deepEqual(fixture.calls, ['cancel'])
  button('confirm').props.onClick()
  assert.deepEqual(fixture.calls, ['cancel', 'confirm'])
})

test('reinstall offers to back up the exact conflict only after preparation', async t => {
  const root = mounted(t)
  const path = 'BepInEx/plugins/OC2DIYLevel/LevelEditorStub.dll'
  const backupPath = `backups/mod-reinstall/78dac972-0024-4669-a598-3bc59131aa98/${path}`
  const conflict = { node_id: 'level', path, unverified_source: true, backup_path: backupPath }
  const verified = { ...plan, prepared: true, untracked_overwrites: [conflict] }
  const button = action => find(root, node => node.props?.['data-plan-action'] === action)[0]
  fixture.state.value = { phase: 'confirming', plan: verified, error: null }
  await nextTick()
  assert.doesNotMatch(text(root), /备份冲突文件并重装|mod-reinstall/)
  fixture.state.value = { phase: 'reconfirming', applyReview: 'prepared', plan: verified, error: null }
  await nextTick()
  assert.match(text(root), /无法核对.*来源.*重装前.*备份到管理器数据目录/)
  assert.doesNotMatch(text(root), /本地修改可能丢失/)
  assert.deepEqual(find(root, node => node.props && Object.hasOwn(node.props, 'data-evidence-path')).map(text), [path, backupPath])
  assert.equal(text(button('confirm')), '备份冲突文件并重装')
  assert.equal(button('confirm').props.type, 'warning')
  assert.deepEqual(fixture.calls, [])

  fixture.state.value = { ...fixture.state.value, plan: { ...verified, untracked_overwrites: [conflict,
    { node_id: 'level', path: 'BepInEx/plugins/OC2DIYLevel/common', unverified_source: true },
  ] } }
  await nextTick()
  assert.match(text(root), /本地修改可能丢失/)
  assert.ok(text(root).includes(backupPath))
  assert.equal(text(button('confirm')), '备份冲突文件并重装')
  button('cancel').props.onClick()
  assert.deepEqual(fixture.calls, ['cancel'])
  button('confirm').props.onClick()
  assert.deepEqual(fixture.calls, ['cancel', 'confirm'])
})

test('the only view is a six-column table with separate actions, version changes, and readable reasons', async t => {
  const root = mounted(t)
  fixture.state.value = { phase: 'confirming', plan: { ...plan, impacts: ['mod:opaque'], actions: [
    action('web', 'disable', { from_tag: 'v4.0.0', to_tag: 'v4.0.0', reason: 'disable_conflict_or_dependent',
      reason_details: [{ kind: 'conflicts_with', related_node_ids: ['web', 'level'], requirement: '>=0.11', prerelease: true }] }),
    action('web', 'upgrade', { from_tag: 'v3.10.2', to_tag: 'v4.0.0',
      reason_details: [{ kind: 'required_by', related_node_ids: ['level'], requirement: '>=4' }] }),
  ] }, error: null }
  await nextTick()
  const [modal] = find(root, n => n.tag === 'modal')
  assert.equal(modal.props.maxWidth, '90%'); assert.equal(modal.props.maxHeight, '90%'); assert.ok(!modal.props.fill)
  assert.equal(find(root, n => n.tag === 'table').length, 1)
  assert.deepEqual(find(root, n => n.props?.scope === 'col').map(text), ['操作', '标识', '状态', '项目', '版本', '变更原因'])
  assert.equal(find(root, n => n.tag === 'article' || n.tag === 'details').length, 0)
  const rows = bodyRows(root)
  assert.equal(rows.length, 2)
  assert.deepEqual(cells(rows[0]).slice(0, 5).map(text), ['禁用', 'MOD', '', 'Web 前置', ''])
  assert.match(text(cells(rows[0])[5]), /与 DIYLevel 框架 冲突.*冲突版本 >=0\.11.*仅预发布版/)
  assert.equal(text(cells(rows[1])[4]), 'v3.10.2 → v4.0.0')
  assert.match(text(cells(rows[1])[5]), /DIYLevel 框架 依赖此项.*要求 >=4/)
  assert.doesNotMatch(text(root), /disable_conflict_or_dependent|mod:opaque/)
})

test('a manual map selection remains visible by name and version when no action covers it', async t => {
  const root = mounted(t)
  fixture.state.value = { phase: 'confirming', error: null, plan: { ...plan,
    actions: [], roots: [{ node_id: 'preview:temporary-id', label: '羊的回合', tag: '0.8' }],
  } }
  await nextTick()
  const [row] = bodyRows(root)
  assert.equal(bodyRows(root).length, 1)
  assert.match(text(cells(row)[3]), /羊的回合/)
  assert.equal(text(cells(row)[4]), '0.8')
  assert.doesNotMatch(text(root), /temporary-id/)
})

test('blocked plans show tried versions and actual failures without exposing any plan action or runtime check', async t => {
  const root = mounted(t)
  const web = version => ({ owner_id: 'web', owner_version: 'v4.0.0', relation: { guid: 'dev.gua.overcooked.diylevel', version: '>=0.11,<0.12' },
    targets: [{ node_id: 'level', version, enabled: true }], state: 'satisfied', reason: 'relation_satisfied' })
  const fix = { owner_id: 'level', owner_version: '0.11.1', relation: { guid: 'com.example.fastinit', version: '>=1.9.6', prerelease: false }, targets: [],
    state: 'missing', reason: 'required_plugin_missing' }
  const versionMismatch = { ...fix, owner_version: '0.11.0', targets: [{ node_id: 'old-fix-id', version: '1.6.4', enabled: true }],
    state: 'version_mismatch', reason: 'required_version_mismatch' }
  const ownership = { ...versionMismatch, targets: [...versionMismatch.targets, { node_id: 'older-fix-id', version: '1.3.0', enabled: true }],
    reason: 'modChanges.multipleInstalledCopies' }
  fixture.execution.set(changeStatusKey('level'), 'applied')
  fixture.state.value = { phase: 'reconfirming', plan: { ...plan, status: 'incomplete',
    roots: [{ node_id: 'web', label: 'Web 前置', tag: 'v4.0.0' }], blockers: [
      { code: 'relation_has_no_solution', traces: [[web('0.11.1'), fix], [web('0.11.0'), versionMismatch], [web('0.11.0'), ownership],
      [{ ...fix, owner_id: 'independent', owner_version: '2.0', relation: undefined, state: 'unknown', reason: 'candidate_relations_unknown' }]], traces_truncated: true },
      { code: 'search_exhausted', owner_id: 'web' },
    ] }, error: null }
  await nextTick()
  const rows = bodyRows(root)
  assert.deepEqual(rows.map(row => [text(cells(row)[0]), text(cells(row)[3]), text(cells(row)[4]), stage(row)]), [
    ['', 'Web 前置', 'v4.0.0', undefined], ['', 'DIYLevel 框架', '0.11.1', undefined], ['', 'com.example.fastinit', '—', 'blocked'],
    ['', 'DIYLevel 框架', '0.11.0', undefined], ['', 'com.example.fastinit', '1.6.4', 'blocked'], ['', 'com.example.fastinit', '', 'blocked'],
    ['', '未命名项目', '2.0', 'blocked'],
  ])
  assert.match(text(rows[0]), /路径 1.*所选目标/)
  assert.match(text(rows[1]), /路径 1\.1.*Web 前置 \(v4\.0\.0\) 依赖此项.*要求 >=0\.11,<0\.12/)
  assert.match(text(rows[2]), /DIYLevel 框架 \(0\.11\.1\) 依赖此项.*要求 >=1\.9\.6.*仅正式版.*依赖未安装/)
  assert.match(text(rows[3]), /路径 1\.2/)
  assert.match(text(rows[5]), /路径 1\.2\.2.*1\.6\.4.*1\.3\.0.*对应多个已安装副本/)
  assert.deepEqual(rows.map(row => row.props['data-diagnostic-depth']), [undefined, 1, 2, 1, 2, 2, undefined])
  const failures = rows.flatMap(statuses)
  assert.ok(failures.every(status => status.props.role === 'img'))
  assert.match(failures.map(status => status.props['aria-label']).join('\n'),
    /^无法继续：依赖未安装\n无法继续：依赖版本不符\n无法继续：这个仓库对应多个已安装副本[^\n]+\n无法继续：缺少确认所需的版本或关系元数据。$/)
  assert.match(text(root), /不会执行任何操作.*还有未展示的依赖路径/)
  assert.match(text(root), /安全搜索范围/)
  assert.doesNotMatch(text(root), /relation_has_no_solution|请确认完整变更列表|请重新确认完整列表|old-fix-id/)
  assert.equal(find(root, node => node.props?.['data-plan-action'] === 'confirm')[0].props.disabled, true)
  assert.deepEqual(fixture.calls, [])
})

test('an older blocked result without traces still explains the known issue and hides attempts', async t => {
  const root = mounted(t)
  fixture.state.value = { phase: 'confirming', error: null, plan: { ...plan, status: 'unsatisfiable',
    roots: [{ node_id: 'web', label: 'Web 前置', tag: 'v4.0.0' }],
    blockers: [{ code: 'relation_has_no_solution', owner_id: 'web', target_guid: 'dev.gua.overcooked.diylevel' }],
  } }
  await nextTick()
  assert.match(text(root), /无法找到同时满足.*Web 前置.*dev\.gua\.overcooked\.diylevel/)
  assert.equal(bodyRows(root).length, 1)
  assert.equal(text(cells(bodyRows(root)[0])[0]), '')
  assert.equal(find(root, node => node.props?.['data-plan-action'] === 'confirm')[0].props.disabled, true)
})

test('verified files never get an execution check before changes actually run', async t => {
  const root = mounted(t)
  const actions = [action('web', 'disable'), action('level', 'upgrade', { from_tag: 'v0.10', to_tag: 'v0.11.1' })]
  fixture.state.value = { phase: 'preparing', plan: { ...plan, actions }, error: null }
  fixture.preparation.value = { plan_id: 'one', stage: 'downloading', actions, items: [
    { node_id: 'web', label: 'Web 前置', candidate_id: 'installed', stage: 'ready' },
    { node_id: 'level', label: 'DIYLevel 框架', candidate_id: 'next', tag: 'v0.11.1', stage: 'downloading',
      download: { downloaded: 25, total: 100, speed_bytes: 1024, finished: false } },
  ] }
  await nextTick()
  const rows = bodyRows(root)
  assert.deepEqual(rows.map(stage), ['queued', 'downloading'])
  assert.match(text(rows[0]), /禁用.*Web 前置/)
  assert.doesNotMatch(text(rows[0]), /准备完成|文件已就绪|执行完毕|已禁用|✓/)
  assert.equal(text(cells(rows[0])[4]), '')
  assert.equal(text(cells(rows[1])[4]), 'v0.10 → v0.11.1')
  assert.deepEqual(fixture.calls, [])
})

test('execution icons follow exact member writes, and a rolled-back write loses its check', async t => {
  const root = mounted(t)
  const activePlan = { ...plan, prepared: true, nodes: [
    { ...plan.nodes[0], members: [{ key: 'a', dll_file: 'Package/A.dll', enabled: true }, { key: 'b', dll_file: 'Package/B.dll', enabled: true }] },
    plan.nodes[1],
  ], actions: [action('web', 'disable', { member_key: 'a' }), action('web', 'disable', { member_key: 'b' }),
    action('level', 'upgrade', { from_tag: 'v0.10', to_tag: 'v0.11.1' })] }
  fixture.state.value = { phase: 'executing', plan: activePlan, error: null }
  fixture.execution.set(changeStatusKey('web', 'a'), 'applying')
  await nextTick()
  const rows = bodyRows(root)
  assert.equal(rows.length, 3)
  assert.match(text(cells(rows[0])[3]), /Web 前置.*A\.dll/)
  assert.match(text(cells(rows[1])[3]), /Web 前置.*B\.dll/)
  assert.deepEqual(rows.map(stage), ['applying', 'queued', 'queued'])
  assert.equal(statuses(rows[0])[0].props.title, '正在处理')
  assert.equal(find(statuses(rows[0])[0], node => node.tag === 'spin').length, 1)
  fixture.execution.set(changeStatusKey('web', 'a'), 'processed')
  fixture.execution.set(changeStatusKey('level'), 'applying')
  await nextTick()
  assert.deepEqual(bodyRows(root).map(stage), ['processed', 'queued', 'applying'])
  assert.equal(statuses(bodyRows(root)[0])[0].props.title, '已处理，等待整批提交')
  fixture.execution.set(changeStatusKey('web', 'a'), 'rolled_back')
  fixture.execution.set(changeStatusKey('level'), 'failed')
  fixture.state.value = { phase: 'failed', plan: activePlan, error: 'Rolled back.' }
  await nextTick()
  assert.deepEqual(bodyRows(root).map(stage), ['rolled_back', 'queued', 'failed'])
  assert.deepEqual(bodyRows(root).map(icon), ['undo', 'dots', 'error'])
  assert.match(statuses(bodyRows(root)[0])[0].props.title, /已回滚/)
  assert.equal(statuses(bodyRows(root)[2])[0].props.title, '未能应用')
  assert.match(text(root), /Rolled back\./)
  assert.deepEqual(fixture.calls, [])
})

test('package actions show each old copy and its exact file paths, with independent execution status', async t => {
  const root = mounted(t)
  const id = 'mod:fastinit'
  const first = { member_key: 'old/a.dll', label: 'FastInit', version: '2.0', dll_file: 'BepInEx/plugins/Old/A.dll', recycle: true,
    resource_files: [`BepInEx/plugins/Old/${'LongAssetDirectory'.repeat(12)}/common`, 'BepInEx/plugins/Old/settings.json'] }
  const second = { member_key: 'old/b.dll', label: 'FastInit', version: '1.4', dll_file: 'BepInEx/plugins/Other/B.dll.disabled' }
  const incoming = 'BepInEx/plugins/FastInit/FastInit.dll'
  const activePlan = { ...plan, nodes: [{ ...plan.nodes[0], node_id: id, label: 'FastInit',
    members: [{ key: incoming, dll_file: incoming, enabled: true }] }],
    actions: [action(id, 'downgrade', { from_tag: 'v2.0', to_tag: 'v1.9.6' })],
    retired_mod_copies: { [id]: [first, second] } }
  for (const kind of ['install', 'upgrade', 'downgrade', 'replace', 'enable', 'disable']) {
    const packageAction = { ...activePlan.actions[0], kind }
    fixture.state.value = { phase: 'confirming', plan: { ...activePlan, actions: [packageAction] }, error: null }
    await nextTick()
    const rows = bodyRows(root)
    if (kind === 'enable' || kind === 'disable') {
      assert.equal(rows.length, 1, kind)
      continue
    }
    assert.deepEqual(rows.slice(1).map(row => [text(cells(row)[0]), text(cells(row)[4]), row.props['data-change-parent']]), [
      ['移入回收站', '2.0', id], ['卸载', '1.4', id],
    ], kind)
    assert.deepEqual(rows.slice(1).map(rowPaths), [
      [first.dll_file, ...first.resource_files], [second.dll_file],
    ], kind)
    assert.match(text(cells(rows[1])[5]), /同一 MOD 的现有副本/)
  }
  assert.deepEqual(fixture.calls, [])
  fixture.execution.set(changeStatusKey(id), 'applying')
  fixture.execution.set(changeStatusKey(id, first.member_key), 'processed')
  fixture.state.value = { phase: 'executing', plan: { ...activePlan, prepared: true }, error: null }
  await nextTick()
  assert.deepEqual(bodyRows(root).map(stage), ['applying', 'processed', 'queued'])
  assert.deepEqual(rowPaths(bodyRows(root)[0]), [incoming])
  fixture.execution.set(changeStatusKey(id), 'failed')
  fixture.execution.set(changeStatusKey(id, first.member_key), 'rolled_back')
  await nextTick()
  assert.deepEqual(bodyRows(root).map(stage), ['failed', 'rolled_back', 'queued'])
})

test('package retirements remain visible once when the install action is grouped with bundled rows', async t => {
  const root = mounted(t)
  const bundled = { parent_node_id: 'web', node_id: 'level', member_key: 'loader', dll_file: 'New/Loader.dll', action_kind: 'replace', kind: 'install' }
  const activePlan = { ...plan, prepared: true, actions: [action('web', 'install'), action('level', 'replace')],
    bundled_dlls: { web: [bundled, { ...bundled, member_key: 'other', dll_file: 'New/Other.dll' }] },
    retired_mod_copies: { level: [{ member_key: 'old/loader.dll', label: 'Loader', version: '2.0', dll_file: 'Old/Loader.dll', recycle: true }] } }
  fixture.state.value = { phase: 'reconfirming', plan: activePlan, error: null }
  await nextTick()
  const rows = bodyRows(root)
  assert.equal(rows.length, 4)
  assert.equal(rows[3].props['data-change-retired'], 'old/loader.dll')
  assert.deepEqual(rowPaths(rows[3]), ['Old/Loader.dll'])
})

test('a map install names the existing standalone DLL that will be recycled', async t => {
  const root = mounted(t)
  const id = 'map:young'
  const old = 'BepInEx/plugins/Loose/OldRuntime.dll'
  const incoming = 'BepInEx/plugins/DIYLevel/levels/Young/NewRuntime.dll'
  const activePlan = { ...plan, prepared: true, nodes: [{ ...plan.nodes[0], kind: 'map', node_id: id, label: '羊的回合' }],
    actions: [action(id, 'install')],
    bundled_dlls: { [id]: [{ parent_node_id: id, node_id: id, member_key: 'bundle', dll_file: incoming, action_kind: 'install', kind: 'install' }] },
    retired_mod_copies: { [id]: [{ member_key: old, label: '独立 Runtime', version: '1.3.3', dll_file: old, recycle: true }] } }
  fixture.state.value = { phase: 'reconfirming', plan: activePlan, error: null }
  await nextTick()
  const rows = bodyRows(root)
  assert.equal(rows.length, 3)
  assert.match(text(cells(rows[0])[3]), /羊的回合/)
  assert.match(text(cells(rows[1])[3]), /NewRuntime\.dll/)
  assert.deepEqual(rowPaths(rows[1]), [incoming])
  assert.equal(text(cells(rows[2])[0]), '移入回收站')
  assert.match(text(cells(rows[2])[3]), /独立 Runtime/)
  assert.deepEqual(rowPaths(rows[2]), [old])
  assert.match(text(cells(rows[2])[5]), /羊的回合/)
  assert.deepEqual(fixture.calls, [])
})

test('the rows for a bundled DLL stay with its map and show the map transaction status', async t => {
  const root = mounted(t)
  const activePlan = { ...plan, prepared: true, nodes: [
    { ...plan.nodes[0], kind: 'map', members: [{ key: 'addon', dll_file: 'Map/Addon.dll', enabled: true }] },
    plan.nodes[1],
  ], actions: [action('web', 'disable'), action('level', 'upgrade', { from_tag: 'v0.10', to_tag: 'v0.11.1' })],
  bundled_dlls: { web: [{ parent_node_id: 'web', node_id: 'web', member_key: 'addon', dll_file: 'Map/Addon.dll', action_kind: 'disable', kind: 'disable' }] } }
  fixture.state.value = { phase: 'executing', plan: activePlan, error: null }
  fixture.execution.set(changeStatusKey('web'), 'processed')
  await nextTick()
  const rows = bodyRows(root)
  assert.equal(rows.length, 3)
  assert.deepEqual(rows.map(stage), ['processed', 'processed', 'queued'])
  assert.deepEqual(rows.map(row => text(cells(row)[3]).trim()), ['Web 前置', 'Addon.dll', 'DIYLevel 框架'])
  assert.match(text(cells(rows[1])[5]), /随包.*禁用/)
  fixture.execution.set(changeStatusKey('web'), 'applied')
  fixture.execution.set(changeStatusKey('level'), 'applied')
  await nextTick()
  assert.deepEqual(bodyRows(root).map(stage), ['applied', 'applied', 'applied'])
  assert.equal(statuses(rows[1])[0].props.title, '已应用')
})

test('names switch with the UI for sources, local maps, actions and reasons and survive progress updates', async t => {
  const root = mounted(t)
  const nodes = [
    { node_id: 'online', kind: 'map', label: 'Source fallback', name_i18n: { 'zh-CN': '在线地图卡片', en: 'Online map card' } },
    { node_id: 'local', kind: 'map', label: 'Local Map', map_name_zh: '本地地图', map_dir_name: 'Dir' },
    { node_id: 'mod', kind: 'mod', label: 'Package.dll', name_i18n: { 'zh-CN': '仓库卡片名称', en: 'Repository card name' } },
  ]
  const actions = [action('local', 'disable'), action('mod', 'upgrade', { to_tag: '2.0',
    reason_details: [{ kind: 'required_by', related_node_ids: ['online'] }] })]
  const activePlan = { ...plan, nodes, actions, roots: [{ node_id: 'online', label: 'Stale fallback' }] }
  fixture.state.value = { phase: 'preparing', plan: activePlan, error: null }
  fixture.preparation.value = { plan_id: 'one', stage: 'verifying', actions, items: [
    { node_id: 'mod', label: 'Raw DLL progress label', stage: 'verifying' },
  ] }
  await nextTick()
  assert.deepEqual(bodyRows(root).map(row => text(cells(row)[3])), ['本地地图', '仓库卡片名称', '在线地图卡片'])
  assert.match(text(cells(bodyRows(root)[1])[5]), /在线地图卡片 依赖此项/)
  assert.doesNotMatch(text(root), /Raw DLL progress label|Stale fallback/)
  fixture.locale.value = 'en'
  await nextTick()
  assert.deepEqual(bodyRows(root).map(row => text(cells(row)[3])), ['Local Map', 'Repository card name', 'Online map card'])
  assert.match(text(cells(bodyRows(root)[1])[5]), /Online map card requires this item/)
})

test('the missing edge and blocker notes use the source title while retaining the exact failing row', async t => {
  const root = mounted(t)
  const guid = 'Example.Plugin'
  const nodes = [{ node_id: 'owner', kind: 'map', label: 'Local Map', map_name_zh: '本地地图', map_dir_name: 'Dir' }]
  const step = { owner_id: 'owner', owner_version: '1.0', relation: { guid }, targets: [], state: 'missing', reason: 'required_plugin_missing' }
  fixture.state.value = { phase: 'confirming', error: null, plan: { ...plan, status: 'unsatisfiable', nodes,
    roots: [{ node_id: 'owner', label: 'Local Map', tag: '1.0' }],
    relation_labels: { 'example.plugin': { label: 'Dependency package', name_i18n: { 'zh-CN': '依赖仓库卡片', en: 'Dependency card' } } },
    blockers: [{ code: 'relation_has_no_solution', traces: [[step]] }, { code: 'relation_has_no_solution', owner_id: 'owner', target_guid: guid }],
  } }
  await nextTick()
  assert.deepEqual(bodyRows(root).map(row => [text(cells(row)[3]), icon(row)]), [['本地地图', undefined], ['依赖仓库卡片', 'error']])
  assert.deepEqual(bodyRows(root).map(category), ['map', undefined])
  assert.match(text(cells(bodyRows(root)[1])[5]), /本地地图 \(1\.0\) 依赖此项/)
  assert.match(text(root), /无法找到同时满足.*本地地图.*依赖仓库卡片/)
  assert.doesNotMatch(text(root), /Example\.Plugin/)
  fixture.locale.value = 'en'
  await nextTick()
  assert.deepEqual(bodyRows(root).map(row => text(cells(row)[3])), ['Local Map', 'Dependency card'])
})

test('verified package roles distinguish bundled DLLs from other MODs in the dependency chain', async t => {
  const root = mounted(t)
  const pack = { ...plan.nodes[0], presentation_kind: 'mod_package', members: [
    { key: 'plugin', dll_file: 'Package/A.dll', enabled: true, role: 'mod' },
    { key: 'library', dll_file: 'Package/B.dll', enabled: true, role: 'dependency' },
    { key: 'unknown', dll_file: 'Package/C.dll', enabled: true },
  ] }
  const other = { ...plan.nodes[1], members: pack.members }
  const map = { ...plan.nodes[1], node_id: 'map', kind: 'map' }
  const activePlan = { ...plan, nodes: [pack, other, map], actions: [
    action('web', 'upgrade'), action('level', 'enable', { reason_details: [{ kind: 'required_by', related_node_ids: ['web'] }] }),
    action('map', 'enable'),
  ], bundled_dlls: { web: pack.members.map(({ key, dll_file, role }) => ({
    parent_node_id: 'web', node_id: 'web', member_key: key, dll_file, role, action_kind: 'upgrade', kind: 'install',
  })) } }
  fixture.state.value = { phase: 'executing', plan: activePlan, error: null }
  fixture.execution.set(changeStatusKey('web'), 'applying')
  await nextTick()
  const rows = bodyRows(root)
  assert.deepEqual(rows.map(category), ['mod_package', 'plugin', 'dependency', undefined, 'mod', 'map'])
  assert.deepEqual(rows.map(row => text(cells(row)[1])), ['MOD 包', '插件', '依赖', '', 'MOD', '地图'])
  assert.deepEqual(rows.map(stage), ['applying', 'applying', 'applying', 'applying', 'queued', 'queued'])
  fixture.locale.value = 'en'
  await nextTick()
  assert.deepEqual(rows.map(row => text(cells(row)[1])), ['MOD Pack', 'Plugin', 'Dependency', '', 'MOD', 'Map'])
  fixture.state.value = { phase: 'confirming', error: null, plan: { ...activePlan, status: 'unsatisfiable',
    roots: [{ node_id: 'web', label: 'Web 前置', tag: 'v4.0.0' }], blockers: [{ code: 'relation_has_no_solution', traces: [[
      { owner_id: 'web', owner_version: 'v4.0.0', relation: { guid: 'com.example.level', version: '>=2' },
        targets: [{ node_id: 'level', version: '1.0', enabled: true }], state: 'version_mismatch', reason: 'required_version_mismatch' },
    ]] }],
  } }
  await nextTick()
  assert.deepEqual(bodyRows(root).map(category), ['mod_package', 'mod'])
  assert.deepEqual(bodyRows(root).map(icon), [undefined, 'error'])
})
