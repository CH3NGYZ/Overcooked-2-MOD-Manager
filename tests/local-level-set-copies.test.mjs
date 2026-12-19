import assert from 'node:assert/strict'
import test from 'node:test'
import { localLevelSetCopies } from '../src/localLevelSetCopies.ts'
import { levelSetCardTags } from '../src/levelSetStatus.ts'
import { levelSetStatusKeys, summarizeLevelSetTags } from '../src/levelSetStatusSummary.ts'

function local(dir, extra = {}) {
  return { path: `C:/levels/${dir}`, enabled: true, dir_name: dir, name: 'Spring', name_zh: '春', author: 'Cook',
    version: '1.0', level_count: 3, uid: dir, ...extra }
}

test('mixed physical directories keep separate tags, path hints and filter counts during source refresh', () => {
  const a = local('One')
  const b = local('Two', { path: 'C:/disabled/Two', enabled: false, name: ' SPRING ', author: 'cook', version: 'v1.0.0' })
  const c = local('Three', { version: '2' })
  const sets = [a, b, c]
  const index = localLevelSetCopies(sets)
  const tags = set => levelSetCardTags(set, [], [], false, [], { maps: new Set(), sources: new Set(), entryStateUnavailable: true }, index.get(set))
  const multi = 'tag:copies:modsLocal.duplicate'
  const copies = 'tag:copies:modsLocal.multipleCopies'
  assert.deepEqual(tags(a).filter(tag => tag.paths).map(tag => tag.paths), [[a.path, c.path], [a.path, b.path]])
  assert.deepEqual(sets.filter(set => levelSetStatusKeys(set, tags(set)).includes(copies)), [a, b])
  assert.deepEqual(summarizeLevelSetTags(sets, tags).filter(tag => tag.key.startsWith('tag:copies:')).map(tag => [tag.key, tag.count]), [[multi, 3], [copies, 2]])
  assert.ok(levelSetStatusKeys(b, tags(b)).includes('disabled'))
  assert.ok(tags(c).filter(tag => tag.paths).every(tag => !tag.clickable && !tag.mapId))
  assert.equal(localLevelSetCopies([a]).size, 0)
  assert.equal(a.same_version_paths, undefined)
})

test('shared installation marker cannot override per-directory Info, and fix releases with equal Info differ', () => {
  const a = local('A', { installed_mapset_version: '1.0' })
  const b = local('B', { installed_mapset_version: 'v1.0.0' })
  const fix = local('Fix', { installed_mapset_version: '1.0-fix' })
  const next = local('Next', { installed_mapset_version: '1.0', version: '2.0' })
  const index = localLevelSetCopies([a, b, fix, next])
  assert.deepEqual(index.get(a), { same_version_paths: [b.path], other_version_paths: [fix.path, next.path] })
  for (const value of [undefined, '', 'unknown']) {
    assert.equal(localLevelSetCopies([a, local('Old', { installed_mapset_version: value })]).size, 0)
  }
})

test('explicit map IDs have the same ASCII case rules as installed relations', () => {
  const a = local('A', { mapid: ' set.SPRING ' })
  const b = local('B', { mapid: 'set.spring' })
  assert.deepEqual(localLevelSetCopies([a, b]).get(a)?.same_version_paths, [b.path])
})

test('unknown versions, bad Info, ambiguous identities, and path aliases provide no evidence', () => {
  const first = local('One', { mapid: 'map-1' })
  for (const extra of [
    { version: '' }, { version: 'unknown' }, { error: 'levelSet.invalidInfo' }, { name: ' ' }, { name_zh: '夏' },
    { author: 'someone else' }, { mapid: 'map-2' }, { path: '' }, { path: 'C:\\Levels\\ONE\\' }, { path: 'C:/levels/./One/' },
  ]) {
    assert.equal(localLevelSetCopies([first, local('Two', extra)]).size, 0, JSON.stringify(extra))
  }
  const second = local('Two', { mapid: 'map-2' })
  assert.equal(localLevelSetCopies([first, second, local('Unknown')]).size, 0)
  assert.equal(localLevelSetCopies([local('A', { author: '' }), local('B', { author: '' })]).size, 0)
  assert.equal(localLevelSetCopies([local('A', { author: '', mapid: 'same' }), local('B', { author: '', mapid: 'same' })]).size, 2)
})
