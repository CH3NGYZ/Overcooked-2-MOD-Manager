import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

const profile = readFileSync(new URL('../src-tauri/src/gpui_host/profile.js', import.meta.url), 'utf8')

test('native preference page keeps the one-time import boundary', () => {
  assert.match(profile, /oc2-native-profile/)
  assert.match(profile, /localStorage/)
  assert.match(profile, /top/)
  assert.doesNotMatch(profile, /import\s+.*src\/services\/tauri/)
})
