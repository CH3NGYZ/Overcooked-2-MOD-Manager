import assert from 'node:assert/strict'
import test from 'node:test'
import { sortOnlineModsByTime } from '../src/onlineReleaseTime.ts'

function mod(id, source, time = {}, mode = 'release') {
  return {
    id, source_id: source, group: 'same group', download_mode: mode,
    asset_rules: [{ type: 'glob', value: '*.zip' }],
    cached_releases: [{ tag_name: 'v1.0.0', assets: [], ...time }],
  }
}

test('time mode interleaves cards globally; Raw files stay below undated releases', () => {
  const result = sortOnlineModsByTime([
    mod('raw', 'first', { tag_created_at: '2026-12-13T00:00:00Z' }, 'repository_file'),
    mod('old', 'first', { tag_created_at: '2026-12-08T00:00:00Z' }),
    mod('unknown', 'second'),
    mod('new', 'first', { assets: [{ name: 'mod.zip', download_url: 'https://example.test/mod.zip', created_at: '2026-12-12T00:00:00Z' }] }),
    mod('middle', 'second', { tag_created_at: '2026-12-10T00:00:00Z' }),
  ])
  assert.deepEqual(result.map(row => row.repo.id), ['new', 'middle', 'old', 'unknown', 'raw'])
  assert.deepEqual(result.map(row => row.time?.source), ['asset-uploaded', 'tag-created', 'tag-created', undefined, undefined])
})

test('equal timestamps and Raw files each retain their original order', () => {
  const equal = { tag_created_at: '2026-12-12T00:00:00Z' }
  const result = sortOnlineModsByTime([
    mod('raw-first', 'second', {}, 'repository_file'), mod('one', 'first', equal),
    mod('two', 'second', equal), mod('raw-second', 'first', {}, 'repository_file'),
  ])
  assert.deepEqual(result.map(row => row.repo.id), ['one', 'two', 'raw-first', 'raw-second'])
})
