import assert from 'node:assert/strict'
import test from 'node:test'
import { registerHooks } from 'node:module'
import { i18n } from '../src/locale/index.ts'
import { LOCALE_CODES } from '../src/locale/types.ts'
import { error } from '../src/locale/error.ts'
import { toolsUiDownloadRace } from '../src/locale/tools/downloadRace.ts'
import { toolsUiDownloadSegments } from '../src/locale/tools/downloadSegments.ts'

// Resolve the app's Vite-style locale import without replacing the real message catalog.
registerHooks({ resolve(specifier, context, next) {
  if (specifier === './locale/state' && context.parentURL?.endsWith('/src/i18n.ts')) return next(`${specifier}.ts`, context)
  return next(specifier, context)
} })
const { downloadAmount, downloadPercent, downloadRate, downloadRoute, downloadSegments } = await import('../src/downloadPresentation.ts')
const { translateBackendMessage } = await import('../src/locale/backend.ts')

test('byte progress distinguishes connecting, known 0%, unknown size and rounded display', () => {
  assert.equal(downloadPercent({ downloaded: 0, total: 10, phase: 'connecting' }), null)
  assert.equal(downloadPercent({ downloaded: 0, total: 10, phase: 'downloading' }), 0)
  assert.equal(downloadPercent({ downloaded: 9, phase: 'downloading' }), null)
  assert.equal(downloadPercent({ downloaded: 9, total: null, phase: 'downloading' }), null)
  assert.equal(downloadPercent({ downloaded: 1, total: 8, phase: 'downloading' }), 12.5)
  assert.equal(downloadPercent({ downloaded: 12, total: 10, phase: 'downloading' }), 100)
  assert.equal(downloadAmount({ downloaded: 0, total: 1024 }), '0 B / 1.0 KB')
  assert.equal(downloadAmount({ downloaded: 512, total: 1024 }), '512 B / 1.0 KB')
})

test('statistics carry only reported data, including a known stalled rate', () => {
  assert.equal(downloadRate({ speed_bytes: 0, phase: 'connecting' }), '')
  assert.equal(downloadRate({ speed_bytes: 2048, phase: 'verifying' }), '')
  assert.equal(downloadRate({ speed_bytes: 0, phase: 'downloading' }), '0 KB/s')
  assert.equal(downloadRate({ speed_bytes: 1024 * 512, phase: 'downloading' }), '512 KB/s')
  assert.equal(downloadRate({ speed_bytes: 1024 * 1024 * 2.5, phase: 'downloading' }), '2.5 MB/s')
  assert.equal(downloadRoute({}), '')
  assert.equal(downloadRoute({ source: 'https://legacy-mirror.example/asset.zip' }), '')
})

test('unknown totals, source states and lock rejection render in all supported languages', () => {
  const original = i18n.global.locale.value
  const received = {
    'zh-CN': '已下载 {amount}', 'zh-TW': '已下載 {amount}', en: 'Downloaded {amount}', ko: '{amount} 다운로드됨', ja: '{amount} ダウンロード済み',
    de: 'Heruntergeladen: {amount}', fr: 'Téléchargé {amount}', it: 'Scaricato {amount}', 'es-ES': 'Descargado {amount}',
    ru: 'Скачано {amount}', pl: 'Pobrano {amount}', 'pt-BR': 'Baixado: {amount}',
  }
  try {
    for (const language of LOCALE_CODES) {
      i18n.global.locale.value = language
      assert.equal(downloadAmount({ downloaded: 0, total: null }), received[language].replace('{amount}', '0 B'), language)
      assert.equal(downloadAmount({ downloaded: 2 * 1024 * 1024 }), received[language].replace('{amount}', '2.0 MB'), language)
      assert.equal(downloadRoute({ route: 'proxy', source: 'https://legacy-mirror.example/file' }), i18n.global.t('common.proxy'))
      assert.equal(downloadRoute({ route: 'direct' }), i18n.global.t('common.direct'))
      assert.equal(downloadRoute({ route: 'proxy', route_id: 'oc2gh-release-public-edgeone' }), `${i18n.global.t('common.proxy')} · oc2gh-release-public-edgeone`)
      assert.equal(downloadRate({ speed_bytes: null, phase: 'downloading' }), toolsUiDownloadRace['downloadRace.measuring'][language])
      for (const [key, copy] of Object.entries({ ...toolsUiDownloadRace, ...toolsUiDownloadSegments })) {
        assert.ok(copy[language], `${key} must include ${language}`)
        const message = i18n.global.t(`tools.${key}`, { count: 5, start: '0', end: '99' })
        assert.equal(message, copy[language].replace('{count}', '5').replace('{start}', '0').replace('{end}', '99'))
      }
      const unavailable = error['download.raceUnavailable'][language]
      assert.ok(unavailable?.trim(), language)
      assert.notEqual(unavailable, 'download.raceUnavailable')
      assert.equal(translateBackendMessage('download.raceUnavailable', language), unavailable, language)
    }
  } finally { i18n.global.locale.value = original }
})

test('the main bar positions out-of-order bytes and a split tail by file offset', () => {
  const part = (start, end, downloaded, active = false) => ({ start, end, downloaded, active, speed_bytes: 0 })
  const before = [part(0, 40, 10, true), part(40, 80, 40), part(80, 100, 0)]
  const after = [part(0, 25, 10, true), part(25, 40, 12, true), ...before.slice(1)]
  const project = (segments, downloaded) => downloadSegments({ segments, total: 100, downloaded })
    .map(({ left, width, fill, state }) => [left, width, fill, state])
  assert.deepEqual(project(before, 50), [[0, 40, 25, 'active'], [40, 40, 100, 'complete'], [80, 20, 0, 'pending']])
  assert.deepEqual(project(after, 62), [[0, 25, 40, 'active'], [25, 15, 80, 'active'], [40, 40, 100, 'complete'], [80, 20, 0, 'pending']])
  assert.deepEqual(project(after, 50), [], 'do not render mixed attempt snapshots')
  assert.deepEqual(project([part(0, 45, 10), ...before.slice(1)], 50), [], 'reject overlap')
  assert.deepEqual(project([part(0, 35, 10), ...before.slice(1)], 50), [], 'reject gaps')
  assert.deepEqual(project(undefined, 50), [], 'old clients have continuous progress')
})

test('primary rate is independent of a faster ranked source and zero differs from measuring', () => {
  const progress = { speed_bytes: 1024, phase: 'downloading', race: { primary_id: 18,
    sources: [{ id: 1, speed_bytes: 3072 }, { id: 18, speed_bytes: null }],
  } }
  assert.equal(downloadRate(progress), i18n.global.t('tools.downloadRace.measuring'))
  progress.race.sources[1].speed_bytes = 0
  assert.equal(downloadRate(progress), '0 KB/s')
})
