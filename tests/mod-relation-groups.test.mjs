import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { dependencyRowsFor, installedModDependencyRows, levelSetDependencyRows, mapDependencyRows, mergedModDependencyRows } from '../src/dependencyRows.ts'
import { mapDependencyMissing, frameworkStates } from '../src/levelSetStatus.ts'
import { sameRelation } from '../src/modChanges/evaluationProjection.ts'
import { dependencyTagFor, relationJumpTarget, relationStatusesForSubject, unmetRelations } from '../src/modRelations.ts'
import { clearEvaluation, evaluationSnapshot } from './helpers/mod-change-evaluations.mjs'

const first = { kind: 'requires', group: 'runtime', guid: 'dev.a', version: '>=2', install_by_default: true }
const second = { group: 'runtime', guid: 'dev.b', version: '<4', prerelease: false }
const rules = [first, second]
const owner = { dll_file: 'Owner.dll', enabled: true, relations: rules }
const subject = { dll_file: owner.dll_file }
const options = { mods: [owner], jumpToRepository: true, repositories: [
  { id: 'a', plugin_guid: first.guid, name: 'Alpha' },
  { id: 'b', plugin_guid: second.guid, name: 'Beta', channel: 'stable' },
] }
const fields = ({ name, group, requirement, line, installByDefault }) =>
  [name, group, requirement, line, !!installByDefault]

test.afterEach(clearEvaluation)

test('每条候选声明独立成行，按声明方保留各自的分组与版本要求', () => {
  const other = { dll_file: 'Other.dll', enabled: true, relations: [first, { ...second, guid: 'dev.c' }] }
  const rows = mergedModDependencyRows([owner, other], options)
  assert.deepEqual(rows.map(fields), [
    ['Alpha', 'runtime', '>=2', undefined, true],
    ['Beta', 'runtime', '<4', 'stable', false],
    ['Alpha', 'runtime', '>=2', undefined, true],
    ['dev.c', 'runtime', '<4', 'stable', false],
  ])
  assert.equal(new Set(rows.map(row => row.key)).size, rows.length)
  assert.ok(rows.every(row => !row.status && !row.jump))
  assert.equal(sameRelation(first, { ...first, group: 'other' }), false)
  assert.equal(sameRelation(first, { ...first, install_by_default: false }), false)
  assert.equal(sameRelation(second, { ...second, install_by_default: false }), true)
})

test('没有已装候选也展示全部，默认安装不会改变原声明顺序', () => {
  const rows = dependencyRowsFor([second, first], options)
  assert.deepEqual(rows.map(fields), [
    ['Beta', 'runtime', '<4', 'stable', false], ['Alpha', 'runtime', '>=2', undefined, true],
  ])
})

test('停用或不符的候选仍展示，诊断只放在后端代表项而非默认项', () => {
  const manualRule = { group: 'runtime', guid: 'dev.manual', version: '>=5', prerelease: true }
  const declarations = [...rules, manualRule]
  const mods = [owner,
    { dll_file: 'Manual.dll', guid: 'DEV.manual', title: 'Manual plugin', enabled: false, version: '1.0' },
    { dll_file: 'Beta.dll', guid: 'DEV.B', enabled: true, version: '5.0' },
  ]
  evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [
    { relation: second, state: 'version_mismatch' },
  ] }])
  const rows = dependencyRowsFor(declarations, { ...options, mods, subject })
  assert.deepEqual(rows.map(fields), [
    ['Alpha', 'runtime', '>=2', undefined, true],
    ['Beta', 'runtime', '<4', 'stable', false],
    ['Manual plugin', 'runtime', '>=5', 'prerelease', false],
  ])
  assert.deepEqual(rows.map(row => row.status), [undefined, 'tools.relationNeedsAction', undefined])
  assert.deepEqual(rows.map(row => row.jump?.repair), [undefined, { node_id: 'mod:owner' }, undefined])
})

test('后端选用非默认项时只在该行标通过，独立冲突仍然显示', () => {
  const conflict = { kind: 'conflicts', guid: first.guid }
  const snapshot = evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [
    { relation: { ...second, kind: 'requires' }, state: 'satisfied' },
  ] }])
  const statuses = relationStatusesForSubject(subject, options.mods, () => rules)
  assert.equal(statuses.length, 1)
  assert.equal(statuses[0].relation.guid, second.guid)
  assert.equal(dependencyTagFor(statuses, true), undefined)
  assert.deepEqual(unmetRelations(statuses), [])
  snapshot.evaluations[0].runtime.push({ owner_id: 'mod:owner', relation: conflict, state: 'conflict', targets: [] })
  const rows = installedModDependencyRows(owner, options)
  assert.deepEqual(rows.map(row => [row.name, row.kind, row.status]), [
    ['Alpha', 'requires', undefined], ['Beta', 'requires', 'tools.relationPassed'],
    ['Alpha', 'conflicts', 'tools.relationNeedsAction'],
  ])
  assert.ok(rows[0].installByDefault)
  assert.equal(rows[1].jump, undefined)
  assert.equal(rows[2].reason, 'modsOnline.conflict')
  assert.equal(rows[2].group, undefined)
})

test('组缺失只在代表项修复声明方，在线仍固定所选版本', () => {
  const rows = [{ relation: first, state: 'missing' }]
  evaluationSnapshot([
    { id: 'mod:owner', dlls: [owner.dll_file], rows },
    { id: 'subject:owner:v1', repo: 'owner', tag: 'v1', enabled: false, candidates: [{ id: 'release:owner:v1', tag: 'v1' }], rows },
  ])
  const local = installedModDependencyRows(owner, options)
  const online = dependencyRowsFor(rules, { ...options, subject: { repository_id: 'owner', tag: 'v1' } })
  for (const result of [local, online]) {
    assert.deepEqual(result.map(row => [row.name, row.requirement, row.status, row.jump?.id]), [
      ['Alpha', '>=2', 'tools.relationNeedsAction', 'mod:owner'], ['Beta', '<4', undefined, undefined],
    ])
    assert.equal(result[0].jump.targetVersion, undefined)
  }
  assert.deepEqual(local[0].jump.repair, { node_id: 'mod:owner' })
  assert.deepEqual(online[0].jump.repair, { node_id: 'mod:owner', candidate_id: 'release:owner:v1' })
  assert.equal(relationJumpTarget({ relation: first, state: 'installable', repository: options.repositories[0] }), undefined)
})

test('可选组的候选各占一行且不催修，普通可选项仍不占行', () => {
  const optional = rules.map(rule => ({ ...rule, optional: true }))
  const declarations = [...optional, { guid: 'dev.extra', optional: true }]
  const before = dependencyRowsFor(declarations, { ...options, subject })
  assert.deepEqual(before.map(row => [row.name, row.optional, !!row.installByDefault]), [
    ['Alpha', true, true], ['Beta', true, false],
  ])
  evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [
    { relation: optional[1], state: 'optional' }, { relation: declarations[2], state: 'optional' },
  ] }])
  const after = dependencyRowsFor(declarations, { ...options, subject })
  assert.deepEqual(after.map(fields), before.map(fields))
  assert.ok(after.every(row => !row.status && !row.jump))
  assert.equal(dependencyTagFor(relationStatusesForSubject(subject, options.mods), true), undefined)
})

test('地图详情按选中版本显示候选，已安装地图可用声明快照', () => {
  const alternate = { ...first, install_by_default: false, optional: true }
  const preferred = { ...second, kind: 'requires', install_by_default: true, optional: true }
  const map = { id: 'fixture-map', latest_tag: 'v2.0', relations: rules,
    release_relations: [{ version: '>=2', relations: [alternate, preferred] }] }
  const local = { dir_name: 'fixture-local', name: 'Fixture Map', author: 'Fixture', version: '2.0', relations: [alternate, preferred] }
  const mapOptions = { ...options, version: 'v2.0' }
  evaluationSnapshot([
    { id: 'map:local', kind: 'map', dir: local.dir_name, rows: [{ relation: alternate, state: 'optional' }] },
    { id: 'map:online', kind: 'map', map: map.id, tag: 'v2.0', rows: [{ relation: preferred, state: 'optional' }] },
    { id: 'map:older', kind: 'map', map: map.id, tag: 'v1.0', rows: [{ relation: first, state: 'missing' }] },
    { id: 'map:empty', kind: 'map', map: map.id, tag: 'v0.9', rows: [] },
  ])
  for (const rows of [mapDependencyRows(map, mapOptions), levelSetDependencyRows(local, { ...options, maps: [] })]) {
    assert.deepEqual(rows.map(fields), [
      ['Alpha', 'runtime', '>=2', undefined, false], ['Beta', 'runtime', '<4', 'stable', true],
    ])
    assert.ok(rows.every(row => row.optional && !row.status && !row.jump))
  }
  assert.ok(mapDependencyRows(map, { ...mapOptions, version: 'v1.0' })[0].installByDefault)
  assert.deepEqual(mapDependencyRows(map, { ...mapOptions, version: 'v0.9' }), [])
  assert.deepEqual(frameworkStates(map, options.mods), [])
  assert.equal(mapDependencyMissing(map, options.mods, true), false)
})

test('未装地图展示选中版本所有候选，必需关系待检测，不用陈旧评估', () => {
  const optional = rules.map(rule => ({ ...rule, group: 'extra', optional: true }))
  const map = { id: 'fixture-map', latest_tag: 'v3', relations: [first],
    release_relations: [{ version: '<3', relations: [...rules, ...optional] }] }
  evaluationSnapshot([{ id: 'map:stale', kind: 'map', map: map.id, tag: 'v2', rows: [
    { relation: first, state: 'missing' },
  ] }])
  const mods = [{ guid: 'DEV.B', dll_file: 'manual.dll', title: 'Manually installed', enabled: false }]
  const rows = mapDependencyRows(map, { mods, version: 'v2', deferAssessment: true })
  assert.deepEqual(rows.map(row => [row.name, row.group, row.status]), [
    ['dev.a', 'runtime', 'tools.relationPendingCheck'], ['Manually installed', 'runtime', undefined],
    ['dev.a', 'extra', undefined], ['Manually installed', 'extra', undefined],
  ])
  assert.ok(rows.every(row => !row.reason && !row.jump))
})

test('停用的包只显示一份声明，附属 DLL 不重复展示候选', () => {
  const stopped = { ...owner, enabled: false }
  const companion = { dll_file: 'Companion.dll', release_companion: true, enabled: false }
  const members = [stopped, companion]
  evaluationSnapshot([{ id: 'mod:package', dlls: members.map(mod => mod.dll_file), enabled: false,
    rows: [{ relation: second, state: 'missing' }] }])
  for (const order of [members, [...members].reverse()]) {
    const rows = mergedModDependencyRows(order, { ...options, mods: members })
    assert.deepEqual(rows.map(row => row.name), ['Alpha', 'Beta'])
    assert.ok(rows.every(row => !row.status && !row.jump))
  }
})

const source = path => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8')

test('详情表只渲染平铺的五列表体，没有组标题、合并单元格或展开按钮', () => {
  const table = source('components/DependencyTable.vue')
  const columns = [...table.matchAll(/<th scope="col"[^>]*>{{ t\('tools\.(\w+)'\) }}<\/th>/g)].map(match => match[1])
  assert.deepEqual(columns, ['relationTarget', 'relationGroupColumn', 'relation', 'requirement', 'status'])
  const row = table.match(/<tr v-for="row in rows"[^>]*>[\s\S]*?<\/tr>/)?.[0] ?? ''
  assert.match(row, /<th scope="row"[^>]*>[\s\S]*?{{ row\.name \|\| '-' }}[\s\S]*?<\/th>/)
  assert.doesNotMatch(row.match(/<th scope="row"[^>]*>[\s\S]*?<\/th>/)?.[0], /installByDefault/)
  assert.match(row, /<td class="dep-group"[^>]*>{{ row\.group }}<\/td>/)
  assert.match(row, /<td class="dep-kind">[\s\S]*?kindLabel\(row\)[\s\S]*?row\.installByDefault[\s\S]*?tools\.relationDefault[\s\S]*?<\/td>/)
  assert.match(row, /<td class="dep-req"[^>]*>[\s\S]*?row\.requirement[\s\S]*?lineLabel\(row\.line\)[\s\S]*?<\/td>/)
  assert.match(row, /@click="clickStatus\(row, \$event\)"/)
  assert.doesNotMatch(table, /rowgroup|rowspan|expandedGroups|toggleGroup|dep-member/)
})

test('四种详情入口都把本地插件清单交给统一的依赖行投影', () => {
  assert.match(source('views/ModsOnlineView.vue'), /<ModRepositoryDetail[^>]* :mods="mods"/)
  assert.match(source('components/ModRepositoryDetail.vue'), /return dependencyRowsFor\([^\n]*\{\s*mods: props\.mods,/)
  assert.match(source('views/MapsOnlineView.vue'), /useMapReleaseDetail\(\{[^}]*\bmods,/)
  assert.match(source('composables/useMapReleaseDetail.ts'), /mapDependencyRows\(map\.value, \{[^}]*mods: toValue\(options\.mods\),/)
  assert.match(source('views/ModsLocalView.vue'), /return installedModDependencyRows\(mod, \{\s*mods: mods\.value,/)
  assert.match(source('views/ModsLocalView.vue'), /return mergedModDependencyRows\([^\n]*\{\s*mods: mods\.value,/)
  assert.match(source('views/LevelsView.vue'), /return levelSetDependencyRows\(set, \{[^}]*mods: mods\.value,/)
})
