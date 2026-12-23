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

test.afterEach(clearEvaluation)

test('未评估时按声明方合并候选，每项保留自己的要求，不把默认项当必装', () => {
  const other = { dll_file: 'Other.dll', enabled: true, relations: [first, { ...second, guid: 'dev.c' }] }
  const rows = mergedModDependencyRows([owner, other], options)
  assert.equal(rows.length, 2)
  assert.deepEqual(rows.map(row => row.name), ['Alpha >=2 / Beta <4 tools.stableLine', 'Alpha >=2 / dev.c <4 tools.stableLine'])
  assert.deepEqual(rows[0].group, { id: 'runtime', optional: false, hiddenCount: 1, members: [
    { key: 'dev.a', name: 'Alpha', requirement: '>=2', line: undefined, installByDefault: true, visibleByDefault: true },
    { key: 'dev.b', name: 'Beta', requirement: '<4', line: 'stable', installByDefault: false, visibleByDefault: false },
  ] })
  for (const row of rows) {
    assert.equal(row.requirement, 'tools.relationAnyOf')
    assert.equal(row.line, undefined)
    assert.equal(row.status, undefined)
    assert.equal(row.jump, undefined)
  }
  assert.equal(sameRelation(first, { ...first, group: 'other' }), false)
  assert.equal(sameRelation(first, { ...first, install_by_default: false }), false)
  assert.equal(sameRelation(second, { ...second, install_by_default: false }), true)
})

test('本地没有候选时只展示声明默认项，没声明默认项时展示全部', () => {
  const reversed = [second, first]
  const [preferred] = dependencyRowsFor(reversed, options)
  assert.equal(preferred.group.hiddenCount, 1)
  assert.deepEqual(preferred.group.members.map(member => [member.key, member.visibleByDefault]), [
    ['dev.b', false], ['dev.a', true],
  ])

  const [all] = dependencyRowsFor(reversed.map(rule => ({ ...rule, install_by_default: false })), options)
  assert.equal(all.group.hiddenCount, 0)
  assert.deepEqual(all.group.members.map(member => [member.key, member.installByDefault, member.visibleByDefault]), [
    ['dev.b', false, true], ['dev.a', false, true],
  ])
})

test('按清单忽略 GUID 大小写，停用和不符版本的候选仍按声明顺序显示，修复仍只属于整组', () => {
  const manualRule = { group: 'runtime', guid: 'dev.manual', version: '>=5', prerelease: true }
  const declarations = [...rules, manualRule]
  const mods = [owner,
    { dll_file: 'Manual.dll', guid: 'DEV.manual', title: 'Manual plugin', enabled: false, version: '1.0' },
    { dll_file: 'Beta.dll', guid: 'DEV.B', enabled: true, version: '5.0' },
  ]
  // 后端只返回用于说明组结论的一个代表项，而不是所有已安装项。
  evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [
    { relation: second, state: 'version_mismatch' },
  ] }])
  const rows = dependencyRowsFor(declarations, { ...options, mods, subject })
  assert.equal(rows.length, 1)
  const [row] = rows
  assert.equal(row.group.hiddenCount, 1)
  assert.deepEqual(row.group.members.filter(member => member.visibleByDefault), [
    { key: 'dev.b', name: 'Beta', requirement: '<4', line: 'stable', installByDefault: false, visibleByDefault: true },
    { key: 'dev.manual', name: 'Manual plugin', requirement: '>=5', line: 'prerelease', installByDefault: false, visibleByDefault: true },
  ])
  assert.equal(row.status, 'tools.relationNeedsAction')
  assert.deepEqual(row.jump.repair, { node_id: 'mod:owner' })
})

test('后端选用非默认项时整组通过，未选项不报缺失，独立冲突仍然显示', () => {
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
  assert.deepEqual(rows.map(row => [row.kind, row.status]), [
    ['requires', 'tools.relationPassed'], ['conflicts', 'tools.relationNeedsAction'],
  ])
  assert.equal(rows[0].jump, undefined)
  assert.deepEqual(rows[0].group.members.filter(member => member.installByDefault).map(member => member.key), ['dev.a'])
  assert.equal(rows[1].reason, 'modsOnline.conflict')
  assert.equal(rows[1].group, undefined)
})

test('组缺失只修复声明方，在线使用选定版本，不跳转默认候选', () => {
  const rows = [{ relation: first, state: 'missing' }]
  evaluationSnapshot([
    { id: 'mod:owner', dlls: [owner.dll_file], rows },
    { id: 'subject:owner:v1', repo: 'owner', tag: 'v1', enabled: false, candidates: [{ id: 'release:owner:v1', tag: 'v1' }], rows },
  ])
  const local = installedModDependencyRows(owner, options)
  const online = dependencyRowsFor(rules, { ...options, subject: { repository_id: 'owner', tag: 'v1' } })
  for (const result of [local, online]) {
    assert.equal(result.length, 1)
    assert.equal(result[0].status, 'tools.relationNeedsAction')
    assert.equal(result[0].requirement, 'tools.relationAnyOf')
    assert.equal(result[0].jump.id, 'mod:owner')
    assert.equal(result[0].jump.targetVersion, undefined)
  }
  assert.deepEqual(local[0].jump.repair, { node_id: 'mod:owner' })
  assert.deepEqual(online[0].jump.repair, { node_id: 'mod:owner', candidate_id: 'release:owner:v1' })
  assert.equal(relationJumpTarget({ relation: first, state: 'installable', repository: options.repositories[0] }), undefined)
})

test('可选组只在详情显示，普通可选项不占行，默认项不触发前端安装', () => {
  const optional = rules.map(rule => ({ ...rule, optional: true }))
  const declarations = [...optional, { guid: 'dev.extra', optional: true }]
  const before = dependencyRowsFor(declarations, { ...options, subject })
  assert.equal(before.length, 1)
  assert.equal(before[0].group.optional, true)
  assert.equal(before[0].group.members[0].installByDefault, true)
  evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [
    { relation: optional[0], state: 'optional' }, { relation: declarations[2], state: 'optional' },
  ] }])
  const after = dependencyRowsFor(declarations, { ...options, subject })
  assert.equal(after.length, 1)
  assert.deepEqual(after[0].group, before[0].group)
  assert.equal(after[0].status, undefined)
  assert.equal(after[0].jump, undefined)
  assert.equal(dependencyTagFor(relationStatusesForSubject(subject, options.mods), true), undefined)
})

test('地图详情按选中版本显示组和默认项，已安装地图可用声明快照', () => {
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
    assert.equal(rows.length, 1)
    assert.equal(rows[0].group.id, 'runtime')
    assert.equal(rows[0].group.optional, true)
    assert.deepEqual(rows[0].group.members.map(member => [member.key, member.installByDefault]), [['dev.a', false], ['dev.b', true]])
    assert.equal(rows[0].status, undefined)
    assert.equal(rows[0].jump, undefined)
  }
  assert.equal(mapDependencyRows(map, { ...mapOptions, version: 'v1.0' })[0].group.members[0].installByDefault, true)
  assert.deepEqual(mapDependencyRows(map, { ...mapOptions, version: 'v0.9' }), [])
  assert.deepEqual(frameworkStates(map, options.mods), [])
  assert.equal(mapDependencyMissing(map, options.mods, true), false)
})

test('未装地图用所选版本声明和插件清单决定展示项，必需组仍待检测、可选组无状态', () => {
  const optional = rules.map(rule => ({ ...rule, group: 'extra', optional: true }))
  const map = { id: 'fixture-map', latest_tag: 'v3', relations: [first],
    release_relations: [{ version: '<3', relations: [...rules, ...optional] }] }
  evaluationSnapshot([{ id: 'map:stale', kind: 'map', map: map.id, tag: 'v2', rows: [
    { relation: first, state: 'missing' },
  ] }])
  const mods = [{ guid: 'DEV.B', dll_file: 'manual.dll', title: 'Manually installed', enabled: false }]
  const rows = mapDependencyRows(map, { mods, version: 'v2', deferAssessment: true })
  assert.deepEqual(rows.map(row => [row.group.id, row.status, row.reason, row.jump]), [
    ['runtime', 'tools.relationPendingCheck', undefined, undefined], ['extra', undefined, undefined, undefined],
  ])
  for (const row of rows) {
    assert.deepEqual(row.group.members.filter(member => member.visibleByDefault), [
      { key: 'dev.b', name: 'Manually installed', requirement: '<4', line: 'stable', installByDefault: false, visibleByDefault: true },
    ])
  }
})

test('停用的包只显示一份声明，附属 DLL 不重复展示代表项', () => {
  const stopped = { ...owner, enabled: false }
  const companion = { dll_file: 'Companion.dll', release_companion: true, enabled: false }
  const members = [stopped, companion]
  evaluationSnapshot([{ id: 'mod:package', dlls: members.map(mod => mod.dll_file), enabled: false,
    rows: [{ relation: second, state: 'missing' }] }])
  for (const order of [members, [...members].reverse()]) {
    const rows = mergedModDependencyRows(order, { ...options, mods: members })
    assert.equal(rows.length, 1)
    assert.match(rows[0].name, /Alpha.*Beta/)
    assert.equal(rows[0].status, undefined)
    assert.equal(rows[0].jump, undefined)
  }
})

const source = path => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8')

test('详情表按候选逐行展示名称、默认标签、版本和发布线，状态操作只在组头', () => {
  const table = source('components/DependencyTable.vue')
  const candidate = table.match(/<tr v-if="member\.visibleByDefault[^>]+>[\s\S]*?<\/tr>/)?.[0] ?? ''
  assert.match(candidate, /member\.visibleByDefault \|\| expandedGroups\.has\(row\.key\)/)
  assert.match(candidate, /<th scope="row"[^>]*>[\s\S]*?member\.name[\s\S]*?member\.installByDefault[\s\S]*?<\/th>/)
  assert.match(candidate, /<td class="dep-req">[\s\S]*?member\.requirement[\s\S]*?lineLabel\(member\.line\)[\s\S]*?<\/td>/)
  assert.doesNotMatch(candidate, /row\.(?:status|jump)|clickStatus/)
  assert.equal((table.match(/@click="clickStatus\(row, \$event\)"/g) ?? []).length, 1)
  assert.match(table, /<th v-if="row\.group" scope="rowgroup"[\s\S]*?row\.group\.id[\s\S]*?<button v-if="row\.group\.hiddenCount"[\s\S]*?:aria-expanded="expandedGroups\.has\(row\.key\)" @click\.stop="toggleGroup\(row\.key\)"/)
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
