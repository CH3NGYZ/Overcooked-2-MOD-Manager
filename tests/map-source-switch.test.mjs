import assert from 'node:assert/strict'
import test from 'node:test'
import { aggregateLevelSetVersion } from '../src/mapVersion.ts'
import { exactMapSourcesForLevelSet, levelSetCardAction, levelSetForMap, mapForLevelSet } from '../src/levelSetStatus.ts'
import { mapCardActionLabel, mapCardSwitchTarget } from '../src/mapCardStatus.ts'

const set = (overrides = {}) => ({
  dir_name: 'installed-map', name: 'GAODA', name_zh: '胡闹糕中', author: 'GAODA',
  version: '0.73', enabled: true, map_id: 'removed-cn-source', installed_mapset_version: '0.73',
  ...overrides,
})
const map = (id, overrides = {}) => ({
  id, source_id: id, level_set_name: 'GAODA', level_set_name_zh: '胡闹糕中', author: 'GAODA',
  latest_tag: 'v0.74', asset_versions: [{ mapset_version: '0.74', info_version: '0.74' }], source_name: id,
  asset_rules: [{ type: 'exact', value: 'map.zip' }],
  cached_releases: [{ tag_name: 'v0.74', assets: [{ name: 'map.zip', download_url: 'https://example.invalid/map.zip' }] }],
  ...overrides,
})

test('an explicit browsing choice does not take over an installed map update', () => {
  const local = set({ installed_repository_id: 'original' })
  const current = map('original', { latest_tag: 'v0.73', asset_versions: [{ mapset_version: '0.73', info_version: '0.73' }],
    cached_releases: [{ tag_name: 'v0.73', assets: [{ name: 'map.zip', download_url: 'https://example.invalid/current.zip' }] }] })
  const alternative = map('alternative', { region_alternative: true })
  const result = aggregateLevelSetVersion(local, [alternative, current])
  assert.equal(result.order, 'latest')
  assert.equal(result.primaryTarget, undefined)
  assert.equal(result.candidates.find(item => item.mapId === alternative.id).order, 'update_available')
  assert.equal(levelSetCardAction(local, [alternative, current], [], false), undefined)
  assert.equal(mapCardActionLabel(alternative, [local], [current, alternative]), 'mapVersion.switchSource')
  assert.equal(aggregateLevelSetVersion(local, [alternative, map('original')]).primaryTarget.mapId, 'original')
})

test('explicit map IDs use the same case normalization as dependency lookup', () => {
  const local = set({ mapid: '  Winter.01  ' })
  assert.equal(exactMapSourcesForLevelSet(local, [map('winter', { mapid: 'winter.01' })]).length, 1)
})

test('a conflicting explicit mapid cannot be treated as a source switch even with identical names', () => {
  const local = set({ mapid: 'map.author.a' })
  const unrelated = map('other', { mapid: 'map.author.b' })
  assert.deepEqual(exactMapSourcesForLevelSet(local, [unrelated]), [])
  assert.equal(mapCardSwitchTarget(unrelated, [local]), undefined)
  assert.equal(levelSetForMap(unrelated, [local]), undefined)
  assert.equal(mapForLevelSet(local, [unrelated]), undefined)
  assert.equal(aggregateLevelSetVersion({ ...local, installed_repository_id: 'other' }, [unrelated]).order, 'unbound')
  assert.equal(aggregateLevelSetVersion(local, [unrelated]).order, 'unbound')
})

test('direct source choices require the exact installed author, English and Chinese identity', () => {
  const local = set()
  const candidates = [
    map('installed-source'),
    map('wrong-chinese', { level_set_name_zh: '胡闹达学' }),
    map('wrong-author', { author: 'Someone else' }),
    map('wrong-english', { level_set_name: 'Another set' }),
    map('legacy-no-chinese', { level_set_name_zh: '' }),
  ]

  assert.deepEqual(exactMapSourcesForLevelSet(local, candidates).map(item => item.id), ['installed-source'])
  assert.equal(mapForLevelSet(local, [candidates.at(-1)]), candidates.at(-1),
    'legacy sources without Chinese metadata remain usable by ordinary matching')
})

test('an available exact mirror is the explicit switch target after the installed source disappears', () => {
  const local = set({ map_id: null, installed_repository_id: 'removed-cn-source', enabled: false })
  const mirror = map('current-global-mirror', { source_name: 'Global mirror' })
  const candidates = [mirror,
    map('wrong-chinese', { level_set_name_zh: '胡闹达学', asset_versions: [{ mapset_version: '0.74', info_version: '10' }] }),
    map('legacy-no-chinese', { level_set_name_zh: '', asset_versions: [{ mapset_version: '0.74', info_version: '10' }] }),
    map('disabled', { enabled: false, asset_versions: [{ mapset_version: '0.74', info_version: '10' }] }),
    map('no-asset', { asset_versions: [{ mapset_version: '0.74', info_version: '10' }], cached_releases: [] }),
  ]

  assert.deepEqual(levelSetCardAction(local, candidates, [], false), {
    kind: 'switch-source', label: 'mapVersion.switchSource', tone: 'moderate',
    mapId: 'current-global-mirror', tag: 'v0.74',
  })
  const nameless = set({ dir_name: 'legacy-map', name_zh: '' })
  assert.equal(levelSetForMap(mirror, [nameless, local]), local)
  assert.equal(mapCardSwitchTarget(mirror, [nameless, local]), local)
  assert.equal(mapCardActionLabel(mirror, [local]), 'mapVersion.switchSource')
  assert.equal(mapCardSwitchTarget(candidates[1], [local]), undefined)
})

test('fallback offers an equivalent package without making an unproven version the default', () => {
  const local = set({ version: '0.74', installed_mapset_version: 'v0.74' })
  const failed = map('removed-cn-source', { last_error: 'offline' })
  const same = map('same-package')
  const other = map('other-package', {
    latest_tag: 'independent-build',
    cached_releases: [{ tag_name: 'independent-build', assets: [{ name: 'map.zip', download_url: 'https://example.invalid/map.zip' }] }],
  })
  assert.equal(levelSetCardAction(local, [failed, same, other], [], false).mapId, same.id)
  assert.equal(levelSetCardAction(local, [failed, other], [], false), undefined)
  assert.equal(mapCardActionLabel(other, [local]), 'mapVersion.switchSource', 'the selected package can still be reviewed explicitly')
})
