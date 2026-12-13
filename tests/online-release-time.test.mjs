import assert from 'node:assert/strict'
import test from 'node:test'
import {
  RECENT_RELEASE_WINDOW_MS,
  compareMapVersionTimes,
  compareVersionTimes,
  mapVersionTime,
  modVersionTime,
  recentAccentMix,
} from '../src/onlineReleaseTime.ts'

const stamp = value => new Date(value).toISOString()

function release(overrides = {}) {
  return {
    tag_name: 'v1.0.0',
    assets: [],
    ...overrides,
  }
}

function mapWithRelease(value, uploadedAt = null) {
  return { latest_tag: value.tag_name, latest_release: value, cached_releases: [value], latest_package_uploaded_at: uploadedAt }
}

test('map version uses the selected ZIP asset upload time, not a newer historical release', () => {
  const selected = release({ tag_created_at: stamp('2026-11-08T00:00:00Z') })
  const older = release({ tag_name: 'v0.9.0', assets: [{ name: 'map-v1.zip', created_at: stamp('2026-12-12T00:00:00Z') }] })
  const uploadedAt = Date.parse('2026-12-11T12:23:03+08:00')
  const result = mapVersionTime({ ...mapWithRelease(selected, uploadedAt), cached_releases: [selected, older] })
  const hogwaffles = mapVersionTime(mapWithRelease(release(), Date.parse('2026-11-17T18:08:01+08:00')))
  assert.equal(result.timestamp, uploadedAt)
  assert.equal(result.source, 'asset-uploaded')
  assert.ok(compareMapVersionTimes(result, hogwaffles) < 0)
  const now = Date.parse('2026-12-13T00:00:00+08:00')
  assert.ok(recentAccentMix(result, now) > 0)
  assert.equal(recentAccentMix(hogwaffles, now), 0)
})

test('independent tag fallback sorts below verified ZIP uploads and never highlights', () => {
  const fallback = mapVersionTime(mapWithRelease(release({ tag_created_at: stamp('2026-12-12T00:00:00Z') })))
  const uploaded = mapVersionTime(mapWithRelease(release(), Date.parse('2026-12-11T00:00:00Z')))
  assert.equal(fallback.source, 'tag-created')
  assert.equal(fallback.highlight, false)
  assert.ok(compareMapVersionTimes(uploaded, fallback) < 0)
})

test('mapset-shared tag is a sorting fallback and never triggers card highlight', () => {
  const value = release({
    tag_created_at: stamp('2026-12-03T00:00:00Z'),
    shared_release_tag: 'mapset-v1',
    assets: [{ name: 'map-v2.zip', created_at: null }],
  })
  const result = mapVersionTime(mapWithRelease(value))
  assert.equal(result.source, 'mapset-tag')
  assert.equal(result.highlight, false)
  assert.equal(recentAccentMix(result, Date.parse('2026-12-04T00:00:00Z')), 0)
})

const modRepo = (releases, pinned_version) => ({
  download_mode: 'release',
  asset_rules: [{ type: 'glob', value: 'mod-*.zip' }],
  cached_releases: releases,
  pinned_version,
})

test('MOD takes the default installable asset upload time over tag time', () => {
  const asset = (name, created_at) => ({ name, created_at, download_url: `https://example.test/${name}` })
  const selected = release({ tag_name: 'v1.0.0', tag_created_at: '2026-12-09T00:00:00Z', assets: [
    asset('source.zip', '2026-12-13T00:00:00Z'),
    asset('mod-win.zip', '2026-12-10T00:00:00Z'),
    asset('mod-mac.zip', '2026-12-12T00:00:00Z'),
  ] })
  const newer = release({ tag_name: 'v2.0.0', tag_created_at: '2026-12-13T00:00:00Z' })
  const result = modVersionTime(modRepo([newer, selected], 'v1.0.0'))
  assert.equal(result.source, 'asset-uploaded')
  assert.equal(result.timestamp, Date.parse('2026-12-10T00:00:00Z'))
})

test('MOD uses tagger time when the matched asset has no upload time', () => {
  const current = release({
    tag_created_at: '2026-12-10T00:00:00Z',
    release_published_at: '2026-12-12T00:00:00Z',
    assets: [{ name: 'mod-win.zip', download_url: 'https://example.test/mod-win.zip' }],
  })
  const result = modVersionTime(modRepo([current]))
  assert.equal(result.source, 'tag-created')
  assert.equal(result.timestamp, Date.parse('2026-12-10T00:00:00Z'))
})

test('MOD current version falls back to the typed Release date, and shared tags do not replace it', () => {
  const current = release({ release_published_at: stamp('2026-12-03T00:00:00Z') })
  const oldWithNewerDate = release({ tag_name: 'v0.9.0', tag_created_at: stamp('2026-12-06T00:00:00Z') })
  const repo = modRepo([current, oldWithNewerDate])
  assert.equal(modVersionTime(repo).source, 'release-published')
  assert.equal(modVersionTime(repo).timestamp, Date.parse('2026-12-03T00:00:00Z'))
})

test('seven-day highlight fades to zero and excludes future or unknown dates', () => {
  const recent = { timestamp: Date.parse('2026-12-01T00:00:00Z'), source: 'asset-uploaded', highlight: true }
  const now = Date.parse('2026-12-02T00:00:00Z')
  assert.equal(recentAccentMix(recent, now), 13.71)
  assert.equal(recentAccentMix({ ...recent, timestamp: now - RECENT_RELEASE_WINDOW_MS }, now), 0)
  assert.equal(recentAccentMix({ ...recent, timestamp: now + 1 }, now), 0)
  assert.equal(recentAccentMix(null, now), 0)
})

test('unknown versions sort after known dates, with equal dates stable', () => {
  const known = { timestamp: 20, source: 'tag-created', highlight: true }
  const equal = { ...known }
  assert.equal(compareVersionTimes(known, equal), 0)
  assert.ok(compareVersionTimes(known, null) < 0)
})
