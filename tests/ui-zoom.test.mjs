import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'

const read = path => readFileSync(new URL('../' + path, import.meta.url), 'utf8')

test('后端创建、缺字段与界面重置共用 100% 默认缩放资源', () => {
  assert.equal(JSON.parse(read('src/uiZoomDefault.json')), 100)
  assert.match(read('src-tauri/src/config/defaults.rs'), /include_str!\("\.\.\/\.\.\/\.\.\/src\/uiZoomDefault.json"\)/)
  assert.match(read('src-tauri/src/config/defaults.rs'), /ui_zoom: default_ui_zoom\(\)/)
  assert.match(read('src-tauri/src/models/config.rs'), /serde\(default = "crate::config::default_ui_zoom"\)/)
  assert.match(read('src-tauri/src/commands/settings.rs'), /config.ui_zoom = crate::config::default_ui_zoom\(\)/)
})
