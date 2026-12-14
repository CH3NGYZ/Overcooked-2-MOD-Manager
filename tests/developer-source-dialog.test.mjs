import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { compileScript, parse } from '@vue/compiler-sfc'
import { createRenderer, nextTick, ref } from 'vue'

const read = path => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8')
const fixture = globalThis.__developerSourceDialog = { sources: ref([]) }

// Compile the real template and handlers. The service, translated errors and UI leaves are isolated.
const stubs = {
  '../services/tauri': 'export const api = { chooseAssetDirectory: async () => "/test/assets" }',
  '../composables/useDeveloperSources': 'export const useDeveloperSources = () => globalThis.__developerSourceDialog',
  '../locale/backend': 'export const backendMessageOf = reason => `translated:${reason.message}`',
  '../i18n': 'export const t = (key, args) => args ? `${key}=${args.count}` : key',
  './AppModal.vue': `import { h } from 'vue'; export default (_, { slots }) => h('modal', [slots.default(), slots.footer()])`,
  'naive-ui': `import { h } from 'vue'
    const leaf = tag => (attrs, { slots }) => h(tag, attrs, slots.default?.())
    export const NAlert=leaf('alert'), NButton=leaf('button'), NInput=leaf('input'), NSelect=leaf('select'),
      NEmpty=leaf('empty'), NSwitch=leaf('switch'), NPopconfirm=(_, {slots}) => h('confirm', slots.trigger())`,
}
registerHooks({
  resolve(specifier, context, next) {
    if (Object.hasOwn(stubs, specifier)) return { url: `dev-ui:${specifier}`, shortCircuit: true }
    return next(specifier, context.parentURL?.startsWith('dev-ui:') ? { ...context, parentURL: import.meta.url } : context)
  },
  load(url, context, next) {
    if (url.startsWith('dev-ui:')) return { format: 'module', source: stubs[url.slice(7)], shortCircuit: true }
    if (url.endsWith('/DeveloperSourceDialog.vue')) {
      const { descriptor } = parse(read('components/DeveloperSourceDialog.vue'))
      const { content } = compileScript(descriptor, { id: 'dev-ui', inlineTemplate: true })
      return { format: 'module-typescript', source: content, shortCircuit: true }
    }
    return next(url, context)
  },
})
const { default: Dialog } = await import('../src/components/DeveloperSourceDialog.vue')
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
const map = { id: 'dev-a', name: 'Map A', kind: 'document', url: 'https://example.org/maps.toml', asset_base: '', enabled: true }
const mod = { ...map, id: 'dev-mod-b', name: 'Mod B', kind: 'mod', url: 'https://example.org/mods.toml' }
function mount(t, page, overrides = {}) {
  const calls = []
  fixture.sources.value = [map, mod]
  for (const action of ['probe', 'save', 'refresh', 'remove']) {
    fixture[action] = async value => {
      calls.push([action, value])
      return overrides[action]?.(value) ?? { count: 3, name: 'Sample', latest: 'v2.0' }
    }
  }
  const root = { children: [] }
  const app = renderer.createApp(Dialog, { page, show: true })
  app.mount(root)
  t.after(() => app.unmount())
  const nodes = (tag, node = root) => [...(node.tag === tag ? [node] : []), ...(node.children?.flatMap(n => nodes(tag, n)) ?? [])]
  const all = tag => nodes(tag).map(node => node.props)
  const button = key => nodes('button').find(node => text(node) === key).props
  const click = async key => { assert.ok(!button(key).disabled); await button(key).onClick(); await nextTick() }
  return { calls, all, button, click, content: () => text(root) }
}

test('设置默认关闭，开发者入口位于搜索和链接安装之间，分组和时间卡均标明自定义源', () => {
  const settings = read('views/SettingsView.vue')
  assert.match(settings, /data-testid="data-provider"[\s\S]+?developer\?\.enabled \?\? false[\s\S]+?savePreference\(\{ developer_mode: value \}/)
  for (const [view, page, prefix] of [['Maps', 'maps', 'dev-'], ['Mods', 'mods', 'dev-mod-']]) {
    const file = read(`views/${view}OnlineView.vue`)
    assert.match(file, /!demoActive.value && realConfig.value\?\.developer\?\.enabled/)
    assert.match(file, /<HeaderSearch[^>]+>\s*<HeaderIconAction v-if="developerMode"[^>]*>\s*<AddOutline[^>]*>\s*<\/HeaderIconAction>\s*<HeaderIconAction type="primary"/)
    assert.ok(file.includes(`<DeveloperSourceDialog v-if="developerMode" v-model:show="developerSourcesOpen" page="${page}"`))
    const cards = [...file.matchAll(/<OnlineCard\b[\s\S]*?\/>/g)]
    assert.ok(cards.length >= 2)
    for (const [card] of cards) assert.ok(card.includes(`source_id?.startsWith('${prefix}')`))
  }
  assert.match(read('components/OnlineCard.vue'), /v-if="customSource".*t\('source.customSource'\)/)
})

test('地图只列地图源，新增本机地址限制回环，测试与保存分离，切换类型不提交附件地址', async t => {
  const ui = mount(t, 'maps')
  assert.match(ui.content(), /Map A/)
  assert.doesNotMatch(ui.content(), /Mod B/)
  await ui.click('source.editSource')
  assert.equal(ui.all('select')[0].disabled, true)
  await ui.click('source.testConnection')
  assert.match(ui.content(), /entryCount=3/)
  await ui.click('common.action.cancel')
  ui.calls.length = 0
  await ui.click('source.addSource')
  assert.equal(ui.all('select')[0].disabled, false)
  assert.deepEqual(ui.all('select')[0].options.map(o => o.value), ['local', 'repository', 'document'])
  const [, url, assets] = ui.all('input')
  const update = 'onUpdate:value'
  url[update]('http://127.0.0.1:9000/meta')
  for (const invalid of ['https://127.0.0.1.example.org/assets/', 'http://127.0.0.2/', 'http://127.1/', 'ftp://localhost/', 'http://localhost:99999/']) {
    assets[update](invalid)
    await nextTick()
    assert.equal(ui.button('source.testConnection').disabled, true)
    assert.equal(ui.button('common.action.save').disabled, true)
  }
  assets[update]('http://localhost:8080/')
  await nextTick()
  assert.equal(ui.button('source.testConnection').disabled, false)
  assets[update]('https://[::1]:9000/assets/')
  await nextTick()
  await ui.click('source.testConnection')
  assert.deepEqual(ui.calls, [['probe', { id: '', kind: 'local', name: '', url: url.value, asset_base: assets.value, enabled: true }]])
  assert.match(ui.content(), /Sample.*versionCount=3.*v2.0/)
  await ui.click('source.selectFolder')
  assert.equal(ui.all('input')[3].value, '/test/assets')
  ui.all('select')[0][update]('repository')
  url[update](' https://example.org/user/maps ')
  await nextTick()
  assert.doesNotMatch(ui.content(), /Sample/)
  assert.equal(ui.all('input').length, 2)
  await ui.click('common.action.save')
  assert.deepEqual(ui.calls[1], ['save', { id: '', kind: 'repository', name: '', url: 'https://example.org/user/maps', asset_base: '', enabled: true }])
})

test('新增写入后刷新报错，再次保存使用已分配的 ID', async t => {
  const ui = mount(t, 'maps', {
    save(source) {
      if (source.id) return
      fixture.sources.value = [...fixture.sources.value, { ...source, url: new URL(source.url).href, id: 'dev-new' }]
      throw new Error('refresh failed')
    },
  })
  await ui.click('source.addSource')
  ui.all('select')[0]['onUpdate:value']('document')
  ui.all('input')[1]['onUpdate:value']('https://EXAMPLE.ORG/other.toml')
  await nextTick()
  await ui.click('common.action.save')
  assert.match(ui.content(), /translated:refresh failed/)
  assert.equal(ui.all('select')[0].disabled, true)
  await ui.click('common.action.save')
  assert.equal(ui.calls[1][1].id, 'dev-new')
})

test('MOD 只列 MOD 源，编辑保留原记录，失败保留草稿，列表按 ID 启停刷新删除', async t => {
  const ui = mount(t, 'mods', { probe() { throw new Error('offline') } })
  assert.doesNotMatch(ui.content(), /Map A/)
  await ui.click('source.addSource')
  assert.equal(ui.all('select').length, 0)
  assert.match(ui.content(), /modTomlUrl/)
  await ui.click('common.action.cancel')
  await ui.click('source.editSource')
  ui.all('input')[0]['onUpdate:value'](' New name ')
  await nextTick()
  await ui.click('source.testConnection')
  assert.match(ui.content(), /translated:offline/)
  assert.equal(fixture.sources.value[1].name, 'Mod B')
  await ui.click('common.action.save')
  assert.deepEqual(ui.calls[1], ['save', { ...mod, name: 'New name' }])
  await ui.click('common.action.refresh')
  await ui.all('switch')[0]['onUpdate:value'](false)
  await ui.all('confirm')[0].onPositiveClick()
  assert.deepEqual(ui.calls.slice(2), [['refresh', mod.id], ['save', { ...mod, enabled: false }], ['remove', mod.id]])
})
