import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { i18n } from '../src/locale/index.ts'
import { LOCALE_CODES } from '../src/locale/types.ts'

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')

test('cache sits next to the recycle bin and only calls pathless manager cache commands', () => {
  assert.match(read('src/components/AppTitleBar.vue'), /<RecycleBinStatus\s*\/>\s*<CacheStatus\s*\/>/)
  const component = read('src/components/CacheStatus.vue')
  assert.match(component, /await api\.cacheUsage\(\)/)
  assert.match(component, /await api\.clearCache\(\)/)
  const api = read('src/services/tauri.ts')
  assert.match(api, /cacheUsage: \(\) => invoke<CacheUsage>\('get_cache_usage'\)/)
  assert.match(api, /clearCache: \(\) => invoke<CacheUsage>\('clear_cache'\)/)
})

test('cache state and backend error text is registered in all supported languages', () => {
  for (const locale of LOCALE_CODES) {
    for (const key of ['title', 'clear', 'overLimit', 'keepsRecovery', 'cleared', 'busy', 'unsafePath', 'readFailed', 'clearFailed']) {
      assert.ok(i18n.global.te(`cache.${key}`, locale), `${locale}: cache.${key}`)
    }
  }
})
