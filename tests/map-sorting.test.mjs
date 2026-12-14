import assert from 'node:assert/strict'
import test from 'node:test'
import { sortMapTreeEntries } from '../src/mapSorting.ts'
import { compareMapVersionTimes, mapVersionTime } from '../src/onlineReleaseTime.ts'

function entry(group, name, uploadedAt, sourceId = 'source') {
  const item = { name, latest_package_uploaded_at: uploadedAt, cached_releases: [] }
  return { sourceId, group, groupLabel: group, item }
}

function byTime(entries) {
  return entries.toSorted((a, b) => compareMapVersionTimes(mapVersionTime(a.item), mapVersionTime(b.item)))
}

test('map upload time uses the selected package even when other ZIPs or non-ZIP files are newer', () => {
  const selected = Date.parse('2026-12-01T00:00:00Z')
  const map = {
    latest_package_uploaded_at: selected,
    latest_release: { assets: [
      { name: 'levelset-v1.zip', created_at: '2026-12-01T00:00:00Z' },
      { name: 'unrelated.zip', created_at: '2026-12-04T00:00:00Z' },
      { name: 'source.tar.gz', created_at: '2026-12-05T00:00:00Z' },
    ] },
  }
  assert.equal(mapVersionTime(map).timestamp, selected)
})

test('a ZIP excluded from the package selection cannot supply a missing upload time', () => {
  const latest_release = { assets: [{ name: 'unrelated.zip', created_at: '2026-12-05T00:00:00Z' }] }
  assert.equal(mapVersionTime({ latest_release, latest_package_uploaded_at: null }), null)
})

test('upload-time sorting interleaves maps from different groups by package time', () => {
  const entries = [entry('A', 'Old', 1), entry('B', 'New', 3), entry('A', 'Newest', 5)]
  assert.deepEqual(byTime(entries).map(row => row.item.name), ['Newest', 'New', 'Old'])
})

test('upload-time sorting interleaves sources and keeps the original order for ties', () => {
  const entries = [entry('A', 'Alpha', 1, 'first'), entry('B', 'Beta', 4, 'second'), entry('A', 'Gamma', 4, 'first')]
  assert.deepEqual(byTime(entries).map(row => row.item.name), ['Beta', 'Gamma', 'Alpha'])
})

test('name sorting keeps source order and sorts group labels before map names', () => {
  const entries = [entry('Beta', 'Map 2'), entry('Alpha', 'Map 10'), entry('Alpha', 'Map 2'), entry('Alpha', 'Map 1', null, 'second')]
  const sorted = sortMapTreeEntries(entries, item => item.name)
  assert.deepEqual(sorted.map(row => row.item.name), ['Map 2', 'Map 10', 'Map 2', 'Map 1'])
  assert.deepEqual(sorted.map(row => row.group), ['Alpha', 'Alpha', 'Beta', 'Alpha'])
})

test('maps without a valid upload time sort after dated maps', () => {
  const entries = [entry('A', 'Unknown', NaN), entry('B', 'Dated', 1)]
  assert.deepEqual(byTime(entries).map(row => row.item.name), ['Dated', 'Unknown'])
})
