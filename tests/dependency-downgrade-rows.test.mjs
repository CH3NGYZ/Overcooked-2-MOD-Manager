import assert from 'node:assert/strict'
import test from 'node:test'
import { dependencyRowFromRelation, dependencyRowsFor, installedModDependencyRows,
  mapDependencyRows, levelSetDependencyRows, mergedModDependencyRows } from '../src/dependencyRows.ts'
import { relationsForSubject, sameRelation } from '../src/modChanges/evaluationProjection.ts'
import { conflictRepairStatus, relationStatusesForSubject } from '../src/modRelations.ts'
import { evaluationSnapshot, clearEvaluation } from './helpers/mod-change-evaluations.mjs'

const relation = { kind: 'requires', guid: 'dev.runtime', version: '>=3.10.2,<4' }
const owner = { guid: 'dev.owner', name: 'Owner', dll_file: 'Owner.dll', enabled: true, version: '1.0', relations: [relation] }
const target = { guid: 'dev.runtime', name: 'Runtime', dll_file: 'Runtime.dll', enabled: true, version: '4.0' }
const online = { id: 'repo', relations: [relation], latest_tag: 'v1', name: 'Online' }
const map = { id: 'map', relations: [relation], latest_tag: 'v1', name: 'Map', level_set_name: 'Map', author: 'A' }
const localMap = { dir_name: 'Map', name: 'Map', author: 'A', relations: [relation] }
const options = { mods: [owner, target], repositories: [{ id: 'runtime', name: 'Runtime', plugin_guid: relation.guid,
  cached_releases: [{ tag_name: 'v3.10.2' }, { tag_name: 'v4.0' }] }], jumpToRepository: true }

test('a map file conflict displays the matched path and repairs the installed map', () => {
  const file = { filename: 'old-common', filepath: 'BepInEx/plugins/old-common', hash: 'a'.repeat(64) }
  const path = 'BepInEx/plugins/Other/renamed-common'
  const snapshot = evaluationSnapshot([{ id: 'map:Map', kind: 'map', dir: 'Map' }])
  try {
    snapshot.evaluations[0].file_conflicts = [{ rule: file, state: 'conflict', paths: [path] }]
    const [row] = levelSetDependencyRows(localMap, options)
    assert.equal(row.name, file.filename)
    assert.equal(row.requirement, path)
    assert.equal(row.tone, 'critical')
    assert.deepEqual(row.jump?.repair, { node_id: 'map:Map' })
    snapshot.evaluations[0].file_conflicts = [{ rule: file, state: 'unknown', paths: [] }]
    const [unknown] = levelSetDependencyRows(localMap, options)
    assert.equal(unknown.status, 'tools.relationUnconfirmed')
    assert.equal(unknown.jump, undefined)
  } finally {
    clearEvaluation()
  }
})

test('canonical file evaluations show one row and actual paths in MOD, local map and online map tables', () => {
  const dependency = { kind: 'requires', filename: 'Helper.dll', location: ['BepInEx/plugins/Extra', 'BepInEx/plugins/More', 'BepInEx/plugins/Empty'] }
  const conflict = { kind: 'conflicts', filename: 'Old.dll' }
  const missing = { kind: 'requires', filename: 'Absent.dll' }
  const unknown = { kind: 'requires', filename: 'Unverified.dll' }
  const paths = ['BepInEx/plugins/Extra/Helper.dll', 'BepInEx/plugins/More/Helper.dll']
  const rows = [
    { relation: dependency, state: 'satisfied', paths },
    { relation: conflict, state: 'conflict', paths: ['BepInEx/plugins/Old.dll'] },
    { relation: missing, state: 'missing' },
    { relation: unknown, state: 'unknown' },
  ]
  evaluationSnapshot([{ id: 'mod:owner', dlls: ['Owner.dll'], rows }, { id: 'map:Map', kind: 'map', dir: 'Map', rows },
    { id: 'subject:map:v1', kind: 'map', map: 'map', tag: 'v1', rows }])
  try {
    for (const result of [installedModDependencyRows(owner, options), levelSetDependencyRows(localMap, { ...options, maps: [map] }),
      mapDependencyRows(map, options)]) {
      assert.deepEqual(result.map(row => [row.name, row.requirement, row.status, row.reason]), [
        ['Helper.dll', paths.join(', '), 'tools.relationPassed', undefined],
        ['Old.dll', 'BepInEx/plugins/Old.dll', 'tools.relationNeedsAction', 'modChanges.relation.fileConflict'],
        ['Absent.dll', 'BepInEx/plugins', 'tools.relationNeedsAction', 'modChanges.relation.fileMissing'],
        ['Unverified.dll', 'BepInEx/plugins', 'tools.relationUnconfirmed', 'modChanges.relation.fileUnconfirmed'],
      ])
      assert.ok(result.every(row => row.line === undefined))
    }
    assert.equal(mapDependencyRows(map, options)[1].jump, undefined)
    assert.deepEqual(installedModDependencyRows(owner, options)[1].jump?.repair, { node_id: 'mod:owner' })
    assert.equal(dependencyRowFromRelation({ ...dependency, location: [...dependency.location].reverse() },
      { ...options, subject: { dll_file: owner.dll_file } }).requirement, paths.join(', '))
  } finally {
    clearEvaluation()
  }
})

test('explicit map IDs resolve to source names and never use name-derived identity or share GUID keys', () => {
  const relation = { kind: 'requires', mapid: 'team.maps.new-map' }
  const maps = [{ mapid: relation.mapid, name: 'Map from source', name_i18n: { 'zh-CN': '来源地图' } }]
  const legacyIdentityOnly = [{ map_identity: relation.mapid, name: 'Must not match' }]
  evaluationSnapshot([{ id: 'mod:owner', dlls: ['Owner.dll'], rows: [{ relation, targets: ['map:other'] }] }],
    [{ node_id: 'map:other', kind: 'map', dll_files: [], label: 'Map from inventory', map_name_zh: '本地地图' }])
  try {
    assert.equal(installedModDependencyRows(owner, options)[0].name, '本地地图')
    assert.equal(installedModDependencyRows(owner, { ...options, maps })[0].name, '来源地图')
    assert.equal(installedModDependencyRows(owner, { ...options, maps: legacyIdentityOnly })[0].name, '本地地图')
    assert.equal(dependencyRowFromRelation(relation, { maps: legacyIdentityOnly }).name, relation.mapid)
  } finally {
    clearEvaluation()
  }
  assert.equal(dependencyRowFromRelation(relation).name, relation.mapid)
  assert.equal(sameRelation(relation, { kind: 'requires', mapid: 'TEAM.MAPS.NEW-MAP' }), true)
  assert.equal(sameRelation(relation, { guid: relation.mapid }), false)
  assert.equal(sameRelation({ mapid: 'a|m|Ä' }, { mapid: 'a|m|ä' }), false)
  assert.equal(sameRelation({ filename: 'helper.dll' }, { filename: 'Helper.DLL', location: 'BepInEx\\plugins' }), true)
  const rules = [relation, { guid: relation.mapid }, { filename: relation.mapid }]
  assert.equal(new Set(dependencyRowsFor(rules).map(row => row.key)).size, 3)
})

test('absent backend evaluation stays unassessed even when local data appears to satisfy a range', () => {
  clearEvaluation()
  const compatible = { ...options, mods: [{ ...target, version: '3.10.2' }] }
  for (const row of [dependencyRowFromRelation(relation, compatible), installedModDependencyRows(owner, compatible)[0],
    levelSetDependencyRows(localMap, { ...compatible, maps: [map] })[0], mapDependencyRows(map, compatible)[0]]) {
    assert.equal(row.requirement, relation.version)
    assert.equal(row.status, undefined)
    assert.equal(row.tone, undefined)
    assert.equal(row.jump, undefined)
  }
})

for (const [state, text, reason] of [
  ['missing', 'tools.relationNeedsAction', 'modChanges.relation.missing'],
  ['disabled', 'tools.relationNeedsAction', 'modChanges.relation.disabled'],
  ['version_mismatch', 'tools.relationNeedsAction', 'modChanges.relation.versionMismatch · tools.relationInstalledVersion'],
  ['unknown', 'tools.relationUnconfirmed'], ['satisfied', 'tools.relationPassed'],
]) {
  test(`backend ${state} is projected without choosing a release or inventing a downgrade`, () => {
    evaluationSnapshot([{ id: 'mod:owner', dlls: ['Owner.dll'], rows: [{ relation, state, targets: ['mod:runtime'] }] }],
      [{ node_id: 'mod:runtime', dll_files: ['Runtime.dll'] }])
    const row = installedModDependencyRows(owner, options)[0]
    assert.equal(row.status, text)
    assert.equal(row.reason, reason)
    assert.equal(row.jump?.targetVersion, undefined)
    assert.equal(row.jump?.versionChange, undefined)
    assert.deepEqual(row.jump?.repair, ['satisfied', 'unknown'].includes(state) ? undefined : { node_id: 'mod:owner' })
    if (state === 'unknown' || state === 'satisfied') assert.equal(row.jump, undefined)
    clearEvaluation()
  })
}

test('all installed map and MOD rows use the same backend version-mismatch state', () => {
  const rows = [{ relation, state: 'version_mismatch' }]
  evaluationSnapshot([{ id: 'mod:owner', dlls: ['Owner.dll'], rows }, { id: 'map:Map', kind: 'map', dir: 'Map', rows },
    { id: 'subject:map:v1', kind: 'map', map: 'map', tag: 'v1', rows }])
  for (const result of [installedModDependencyRows(owner, options), levelSetDependencyRows(localMap, { ...options, maps: [map] }),
    mapDependencyRows(map, options)]) {
    assert.equal(result[0].status, 'tools.relationNeedsAction')
    assert.equal(result[0].reason, 'modChanges.relation.versionMismatch')
    assert.equal(result[0].jump?.versionChange, undefined)
  }
  assert.equal(mapDependencyRows(map, options)[0].jump, undefined, 'online map versions are fixed in the first solver release')
  clearEvaluation()
})

test('an exact online tag never borrows the installed owner evaluation', () => {
  evaluationSnapshot([{ id: 'mod:repo', repo: 'repo', rows: [{ relation, state: 'satisfied' }] },
    { id: 'subject:repo:v1', repo: 'repo', tag: 'v1', enabled: false, candidates: [{ id: 'release:repo:v1', tag: 'v1' }],
      rows: [{ relation, state: 'missing' }] }])
  const old = dependencyRowsFor([], { ...options, ownerRepository: online, subject: { repository_id: online.id, tag: 'v1' } })[0]
  assert.equal(old.status, 'tools.relationNeedsAction')
  assert.equal(old.reason, 'modChanges.relation.missing')
  assert.deepEqual(old.jump.repair, { node_id: 'mod:repo', candidate_id: 'release:repo:v1' })
  const absent = dependencyRowsFor([relation], { ...options, ownerRepository: online, subject: { repository_id: online.id, tag: 'v0' } })[0]
  assert.equal(absent.status, undefined)
  assert.equal(absent.jump, undefined)
  clearEvaluation()
})

test('known empty backend rows replace stale source declarations and optional rows stay hidden', () => {
  const opts = { ownerRepository: online, subject: { dll_file: owner.dll_file } }
  evaluationSnapshot([{ id: 'mod:repo', repo: 'repo', dlls: [owner.dll_file], rows: [] }])
  assert.deepEqual(dependencyRowsFor([relation], opts), [])
  evaluationSnapshot([{ id: 'mod:repo', repo: 'repo', dlls: [owner.dll_file], rows: [{ relation: { ...relation, optional: true }, state: 'optional' }] }])
  assert.deepEqual(dependencyRowsFor([relation], opts), [])
  clearEvaluation()
})

test('empty inventory assessment with unknown metadata keeps source requirements unassessed', () => {
  const snapshot = evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file] }])
  snapshot.evaluations[0].metadata_known = false
  const row = installedModDependencyRows(owner, options)[0]
  assert.equal(row.requirement, relation.version)
  assert.equal(row.status, undefined)
  assert.equal(row.jump, undefined)
  clearEvaluation()
})

test('a stopped MOD keeps its installed declarations without treating readiness as a problem', () => {
  const stopped = { ...owner, enabled: false }
  const installedRequirement = { ...relation, version: '>=3.10.3,<4' }
  evaluationSnapshot([{ id: 'mod:owner', dlls: [stopped.dll_file], enabled: false,
    rows: [{ relation: installedRequirement, state: 'disabled' }] }])
  const opts = { ...options, mods: [stopped, target], subject: { dll_file: stopped.dll_file } }
  const [row] = installedModDependencyRows(stopped, opts)
  assert.equal(row.requirement, installedRequirement.version, 'keep the actual installed declaration')
  for (const displayed of [row, dependencyRowFromRelation(installedRequirement, opts)]) {
    assert.equal(displayed.status, undefined)
    assert.equal(displayed.reason, undefined)
    assert.equal(displayed.jump, undefined)
  }
  clearEvaluation()
})

test('a partially enabled package reports active requirements; a newer all-off scan hides stale verdicts', () => {
  const other = { ...owner, dll_file: 'Other.dll', enabled: false }
  const inactiveRelation = { ...relation, guid: 'dev.inactive' }
  const snapshot = evaluationSnapshot([{ id: 'mod:package', dlls: [owner.dll_file, other.dll_file],
    members: [owner, other].map(({ dll_file, enabled }) => ({ key: dll_file, dll_file, enabled })),
    rows: [{ relation, state: 'disabled' }] }])
  const entry = snapshot.evaluations[0]
  entry.readiness = [...entry.runtime, { ...entry.runtime[0], relation: inactiveRelation, state: 'missing' }]
  const [live] = mergedModDependencyRows([owner, other], { ...options, mods: [owner, other, target] })
  assert.equal(live.status, 'tools.relationNeedsAction')
  assert.deepEqual(live.jump.repair, { node_id: 'mod:package' })
  const stopped = { ...owner, enabled: false }
  const rows = mergedModDependencyRows([stopped, other], { ...options, mods: [stopped, other, target] })
  assert.equal(rows.length, 2, 'keep declarations from both members while waiting for the next evaluation')
  assert.ok(rows.every(row => !row.status && !row.jump && !row.reason))
  const picked = { ...other, enabled: true }
  const changed = mergedModDependencyRows([stopped, picked], { ...options, mods: [stopped, picked, target] })
  assert.equal(changed.length, 2)
  assert.ok(changed.every(row => !row.status && !row.jump && !row.reason), 'different member is now active')
  const removed = mergedModDependencyRows([other], { ...options, mods: [other, target] })
  assert.equal(removed.length, 2)
  assert.ok(removed.every(row => !row.status && !row.jump && !row.reason), 'the previously active member has gone')
  clearEvaluation()
})

test('a proven peer is shown while conflict repair pins the installed owner', () => {
  const conflict = { ...relation, kind: 'conflicts' }
  evaluationSnapshot([{ id: 'mod:owner', repo: 'owner', dlls: ['Owner.dll'], rows: [{ relation: conflict, state: 'conflict', targets: ['mod:real'] }] }],
    [{ node_id: 'mod:real', kind: 'mod', enabled: true, dll_files: ['Real.dll'] }])
  const duplicate = { ...target, dll_file: 'Other.dll' }, real = { ...target, dll_file: 'Real.dll' }
  const statuses = relationStatusesForSubject({ dll_file: owner.dll_file }, [duplicate, real])
  const issue = conflictRepairStatus(statuses)
  assert.equal(issue?.installedMod, real)
  assert.deepEqual(issue?.repair, { node_id: 'mod:owner' })
  const snapshot = evaluationSnapshot([{ id: 'mod:a', dlls: ['Owner.dll'] }, { id: 'mod:b', dlls: ['Owner.dll'] }])
  assert.equal(relationsForSubject({ dll_file: 'Owner.dll' }, [owner]), undefined)
  assert.equal(conflictRepairStatus(relationStatusesForSubject({ dll_file: owner.dll_file }, [owner])), undefined)
  assert.equal(snapshot.nodes.length, 2)
  clearEvaluation()
})

test('a confirmed conflict with ambiguous recipients still offers repair for the installed owner', () => {
  const declared = { ...relation, kind: 'conflicts' }
  evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [{ relation: declared, state: 'conflict',
    targets: ['mod:old', 'mod:new'] }] }], [
    { node_id: 'mod:old', kind: 'mod', enabled: false, dll_files: ['Old.dll.disabled'] },
    { node_id: 'mod:new', kind: 'mod', enabled: true, dll_files: ['New.dll'] },
  ])
  const mods = [{ ...target, dll_file: 'Old.dll.disabled', enabled: false }, { ...target, dll_file: 'New.dll' }]
  const issue = conflictRepairStatus(relationStatusesForSubject({ dll_file: owner.dll_file }, mods))
  assert.equal(issue?.installedMod, undefined)
  assert.deepEqual(issue?.repair, { node_id: 'mod:owner' })
  assert.deepEqual(installedModDependencyRows(owner, { ...options, mods })[0].jump.repair, { node_id: 'mod:owner' })
  clearEvaluation()
})

test('the conflict shortcut requires a confirmed exclusion and an installed repair owner', () => {
  const exclusion = { ...relation, kind: 'conflicts' }
  const issue = { relation: exclusion, state: 'conflict', installedVersion: null, repair: { node_id: 'mod:owner' } }
  for (const status of [
    { ...issue, repair: undefined },
    { ...issue, repair: { ...issue.repair, candidate_id: 'release:owner:v2' } },
    { ...issue, state: 'unknown' },
    { ...issue, relation: { ...exclusion, kind: 'compatible' } },
  ]) {
    assert.equal(conflictRepairStatus([status]), undefined)
  }
  assert.equal(conflictRepairStatus([issue]), issue)
})

test('an enabled MOD conflict assessment stops offering repair after the local MOD is disabled', () => {
  const conflict = { ...relation, kind: 'conflicts' }
  const stopped = { ...owner, enabled: false }
  evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [{ relation: conflict, state: 'conflict' }] }])
  assert.ok(conflictRepairStatus(relationStatusesForSubject({ dll_file: owner.dll_file }, [owner])))
  assert.equal(conflictRepairStatus(relationStatusesForSubject({ dll_file: stopped.dll_file }, [stopped])), undefined)
  clearEvaluation()
})

test('package rows retain distinct member requirements without applying a frontend strictest-range rule', () => {
  const member2 = { ...owner, dll_file: 'Other.dll', relations: [{ ...relation, version: '<3' }] }
  evaluationSnapshot([{ id: 'mod:owner', dlls: ['Owner.dll'], rows: [{ relation, state: 'version_mismatch' }] },
    { id: 'mod:other', dlls: ['Other.dll'], rows: [{ relation: member2.relations[0], state: 'missing' }] }])
  const rows = mergedModDependencyRows([owner, member2], options)
  assert.equal(rows.length, 2)
  assert.notEqual(rows[0].key, rows[1].key)
  clearEvaluation()
})

test('package members with the same requirement and verdict retain separately explained missing and disabled rows', () => {
  const member2 = { ...owner, dll_file: 'Other.dll' }
  evaluationSnapshot([{ id: 'mod:package', dlls: [owner.dll_file, member2.dll_file], rows: [
    { relation, state: 'missing' }, { relation, state: 'disabled' },
  ] }])
  // Jump is off so reason, rather than different repair owners, distinguishes the rows.
  const rows = mergedModDependencyRows([owner, member2], { ...options, jumpToRepository: false })
  assert.deepEqual(rows.map(({ status, requirement, reason }) => [status, requirement, reason]), [
    ['tools.relationNeedsAction', relation.version, 'modChanges.relation.missing'],
    ['tools.relationNeedsAction', relation.version, 'modChanges.relation.disabled'],
  ])
  assert.equal(new Set(rows.map(row => row.key)).size, 2, 'same-requirement rows still have distinct rendering keys')
  clearEvaluation()
})
