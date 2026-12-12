import assert from 'node:assert/strict'
import test from 'node:test'
import {
  RECENT_RELEASE_WINDOW_MS,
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

function mapWithRelease(value, rules = []) {
  return { latest_tag: value.tag_name, latest_release: value, cached_releases: [value], asset_rules: rules }
}

test('map version uses the selected ZIP asset upload time, not a newer historical release', () => {
  const selected = release({
    tag_created_at: stamp('2026-12-01T00:00:00Z'),
    assets: [
      { name: 'map-v2.zip', created_at: stamp('2026-12-04T00:00:00Z') },
      { name: 'source.tar.gz', created_at: stamp('2026-12-06T00:00:00Z') },
    ],
  })
  const older = release({ tag_name: 'v0.9.0', assets: [{ name: 'map-v1.zip', created_at: stamp('2026-12-07T00:00:00Z') }] })
  const result = mapVersionTime({ ...mapWithRelease(selected), cached_releases: [selected, older] })
  assert.equal(result.timestamp, Date.parse('2026-12-04T00:00:00Z'))
  assert.equal(result.source, 'asset-uploaded')
})

test('map time obeys asset rules and falls back to an independent tag for highlighting', () => {
  const value = release({
    tag_created_at: stamp('2026-12-03T00:00:00Z'),
    assets: [
      { name: 'map-v2.zip', created_at: null },
      { name: 'unrelated.zip', created_at: stamp('2026-12-06T00:00:00Z') },
    ],
  })
  const result = mapVersionTime(mapWithRelease(value, [{ type: 'glob', value: 'map-*.zip' }]))
  assert.equal(result.timestamp, Date.parse('2026-12-03T00:00:00Z'))
  assert.equal(result.source, 'tag-created')
  assert.equal(result.highlight, true)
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

test('MOD current version falls back to the typed Release date, and shared tags do not replace it', () => {
  const current = release({ release_published_at: stamp('2026-12-03T00:00:00Z') })
  const oldWithNewerDate = release({ tag_name: 'v0.9.0', tag_created_at: stamp('2026-12-06T00:00:00Z') })
  const repo = { cached_releases: [current, oldWithNewerDate] }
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
