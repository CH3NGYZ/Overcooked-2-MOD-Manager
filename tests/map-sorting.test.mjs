import assert from 'node:assert/strict'
import test from 'node:test'
import { latestMapZipUploadTime, sortMapTreeEntries } from '../src/mapSorting.ts'

function map(name, assets, asset_rules = []) {
  const latest = { tag_name: 'v1.0.0', assets }
  return {
    name,
    asset_rules,
    latest_tag: latest.tag_name,
    latest_release: latest,
    cached_releases: [latest],
  }
}

function asset(name, created_at) {
  return { name, created_at, download_url: `https://example.test/${name}` }
}

function entry(group, groupLabel, item, sourceId = 'source') {
  return { sourceId, sourceLabel: sourceId, group, groupLabel, item }
}

test('map upload time uses the latest matching ZIP and ignores non-ZIP assets', () => {
  const value = map('Map', [
    asset('map-v1.zip', '2026-12-01T00:00:00Z'),
    asset('map-v2.zip', '2026-12-04T00:00:00Z'),
    asset('source.tar.gz', '2026-12-05T00:00:00Z'),
  ])

  assert.equal(latestMapZipUploadTime(value), Date.parse('2026-12-04T00:00:00Z'))
})

test('map upload time ignores ZIP assets excluded by asset rules', () => {
  const value = map('Map', [
    asset('levelset-v1.zip', '2026-12-01T00:00:00Z'),
    asset('unrelated.zip', '2026-12-05T00:00:00Z'),
  ], [{ type: 'glob', value: 'levelset-*.zip' }])

  assert.equal(latestMapZipUploadTime(value), Date.parse('2026-12-01T00:00:00Z'))
})

test('upload-time sorting orders cards and groups by their newest ZIP', () => {
  const entries = [
    entry('older', 'Older group', map('Old map', [asset('old.zip', '2026-12-01T00:00:00Z')])),
    entry('newer', 'Newer group', map('New map', [asset('new.zip', '2026-12-03T00:00:00Z')])),
    entry('older', 'Older group', map('Newest map', [asset('newest.zip', '2026-12-05T00:00:00Z')])),
  ]

  const sorted = sortMapTreeEntries(entries, 'upload-time', item => item.name)
  assert.deepEqual(sorted.map(item => item.item.name), ['Newest map', 'Old map', 'New map'])
})

test('upload-time sorting orders groups globally across sources by their newest ZIP', () => {
  const entries = [
    entry('alpha', 'Alpha', map('Alpha old', [asset('alpha-old.zip', '2026-12-01T00:00:00Z')]), 'first-source'),
    entry('beta', 'Beta', map('Beta', [asset('beta.zip', '2026-12-04T00:00:00Z')]), 'first-source'),
    entry('alpha', 'Alpha', map('Alpha new', [asset('alpha-new.zip', '2026-12-03T00:00:00Z')]), 'first-source'),
    entry('gamma', 'Gamma', map('Gamma', [asset('gamma.zip', '2026-12-05T00:00:00Z')]), 'second-source'),
  ]

  const sorted = sortMapTreeEntries(entries, 'upload-time', item => item.name)
  assert.deepEqual(sorted.map(item => `${item.sourceId}:${item.item.name}`), [
    'second-source:Gamma',
    'first-source:Beta',
    'first-source:Alpha new',
    'first-source:Alpha old',
  ])
})

test('name sorting orders group labels before map names', () => {
  const entries = [
    entry('b', 'Beta', map('Map 2', [])),
    entry('a', 'Alpha', map('Map 2', [])),
    entry('a', 'Alpha', map('Map 1', [])),
  ]

  const sorted = sortMapTreeEntries(entries, 'name', item => item.name)
  assert.deepEqual(sorted.map(item => `${item.group}:${item.item.name}`), ['a:Map 1', 'a:Map 2', 'b:Map 2'])
})

test('maps without a valid ZIP upload time sort after dated maps', () => {
  const entries = [
    entry('unknown', 'Unknown', map('Unknown', [asset('unknown.zip', 'invalid')])),
    entry('dated', 'Dated', map('Dated', [asset('dated.zip', '2026-12-01T00:00:00Z')])),
  ]

  const sorted = sortMapTreeEntries(entries, 'upload-time', item => item.name)
  assert.deepEqual(sorted.map(item => item.item.name), ['Dated', 'Unknown'])
})
