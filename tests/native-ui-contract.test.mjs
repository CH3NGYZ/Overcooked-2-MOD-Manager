import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import { collectRustTags, readText } from './helpers/source-scan.mjs'

const read = path => readText(resolve(path))
const host = read('src-tauri/src/lib.rs')
const dispatch = read('src-tauri/src/gpui_host/dispatch.rs')

test('GPUI routes cover the desktop IPC domains, including progress channels', () => {
  const registration = host.match(/\.invoke_handler\(audited_handler!\[([\s\S]*?)\]\)/)?.[1]
  assert.ok(registration)
  const commands = registration.split(',').map(path => path.trim().split('::').at(-1)).filter(Boolean)
  // Only the compatibility window can inspect its embedded browser.
  assert.ok(commands.includes('open_devtools'))
  const native = [...dispatch.matchAll(/^\s*(?:task|blocking)\s+(?:value|result)\s+(\w+(?:::\w+)*)\s*=>\s*(\w+)\(([^)]*)\);/gm)]
  const registered = native.filter(([, path]) => !path.startsWith('gpui_host::')).map(([, , name]) => name)
  if (dispatch.includes('"show_system_notification" =>')) registered.push('show_system_notification')
  assert.deepEqual(registered.sort(), commands.filter(name => name !== 'open_devtools').sort())
  const args = new Map(native.map(([, , name, keys]) => [name, keys.split(', ')]))
  for (const name of ['prepare_mod_changes', 'execute_mod_changes', 'stage_map_source', 'stage_map_release',
    'refresh_map_sources', 'analyze_mod_source', 'stage_app_update', 'upload_publish_asset']) {
    assert.ok(args.get(name)?.includes('progress'), name)
  }
  assert.match(dispatch, /requires_current\(&command\)[\s\S]+\.app_updates\.ensure_current\(\)/)
})

test('native translations cover exactly the application languages', () => {
  const locales = Object.keys(JSON.parse(read('src/locale/labels.json'))).sort()
  for (const [tag, values] of Object.entries(JSON.parse(read('src-gpui/native.json')))) {
    assert.deepEqual(Object.keys(values).sort(), locales, tag)
    for (const locale of locales) assert.ok(values[locale].trim(), tag + '/' + locale)
  }
})

test('native resources cover Rust UI labels and the tutorial for each Cargo target', t => {
  const dir = mkdtempSync(join(tmpdir(), 'oc2-native-tutorial-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const languages = Object.keys(JSON.parse(read('src/locale/labels.json'))).sort()
  const labels = collectRustTags(resolve('src-gpui/src'))
  // Plugin GUIDs in the framework installer and sample inventories.
  for (const id of ['dev.gua.overcooked.diylevel', 'dev.kitchen', 'demo.shared', 'demo.assistant', 'demo.snow']) {
    labels.delete(id)
  }
  // Two deliberately unknown errors, an image host and a GPUI test selector.
  for (const id of ['config.futureFailure', 'download.failed', 'img.example.org', 'framework.bepinex.title.switch']) {
    labels.delete(id)
  }
  assert.ok(labels.has('native.loadImages'))
  assert.ok(labels.has('dialogs.updateCheckFailed'))
  function generate(target) {
    const output = join(dir, target + '.json')
    execFileSync(process.execPath, [resolve('src-gpui/locales.mjs'), output], {
      env: { ...process.env, CARGO_CFG_TARGET_OS: target },
    })
    const catalog = JSON.parse(readText(output))
    assert.deepEqual(Object.keys(catalog).sort(), languages)
    const sections = JSON.parse(readText(output + '.tutorial'))
    const steps = sections.flatMap(section => section.steps)
    const keys = [...sections.map(s => s.titleKey), ...steps.flatMap(s => [s.titleKey, s.bodyKey])]
    for (const locale of languages) {
      for (const key of keys) assert.ok(catalog[locale][key]?.trim(), [target, locale, key].join(' '))
      for (const [tag, locations] of labels) {
        assert.ok(catalog[locale][tag]?.trim(), [target, locale, tag, locations[0]].join(' '))
      }
    }
    const ids = steps.map(s => s.id)
    assert.equal(ids.length, new Set(ids).size)
    return ids
  }
  const windows = generate('windows')
  const mac = generate('macos')
  assert.ok(mac.includes('settings-game-runtime'))
  assert.deepEqual(windows, mac.filter(id => id !== 'settings-game-runtime'))
})

test('old profiles expose only known preference keys and never enumerate stored data', () => {
  const window = {}
  window.top = window
  const document = { querySelector: selector => selector === 'meta[name="oc2-native-profile"]' }
  const keys = new Set(['oc2-locale', 'oc2-theme-mode', 'oc2-theme-accent', 'oc2-colorful-name-history',
    'oc2-announcement-read-ids', 'oc2-online-sort-mods-v2', 'oc2-online-sort-maps-v2', 'oc2-map-publish-provider'])
  const seen = new Set()
  const localStorage = {
    getItem(key) {
      seen.add(key)
      if (key === 'oc2-locale') return 'ja'
      if (key === 'oc2-map-publish-provider') return 'gitcode'
      if (key === 'oc2-colorful-name-history') return '{"broken":'
      if (key === 'oc2-announcement-read-ids') return '["one", "two"]'
      return null
    },
  }
  const source = read('src-tauri/src/gpui_host/profile.js')
  const settings = runInNewContext(source, { window, document, localStorage })
  assert.deepEqual(seen, keys)
  assert.deepEqual(Array.from(settings.names), [])
  assert.deepEqual(Array.from(settings.read_announcements), ['one', 'two'])
  assert.equal(settings.locale, 'ja')
  assert.equal(settings.publish_provider, 'gitcode')
  seen.clear()
  assert.equal(runInNewContext(source, { window: { top: window }, document, localStorage }), null)
  assert.equal(runInNewContext(source, { window, document: { querySelector: () => null }, localStorage }), null)
  assert.equal(seen.size, 0)
})
