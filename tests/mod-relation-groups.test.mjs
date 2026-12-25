import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { dependencyRowsFor, installedModDependencyRows, levelSetDependencyRows, mapDependencyRows, mergedModDependencyRows } from '../src/dependencyRows.ts'
import { mapDependencyMissing, frameworkStates } from '../src/levelSetStatus.ts'
import { sameRelation } from '../src/modChanges/evaluationProjection.ts'
import { toolsUiRelations } from '../src/locale/tools/relations.ts'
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
const fields = ({ name, requirement, line, installByDefault }) =>
  [name, requirement, line, !!installByDefault]

test.afterEach(clearEvaluation)

test('同组名仍按声明方保留独立的默认行', () => {
  const other = { dll_file: 'Other.dll', enabled: true, relations: [first, { ...second, guid: 'dev.c' }] }
  const rows = mergedModDependencyRows([owner, other], options)
  assert.deepEqual(rows.map(fields), [
    ['Alpha', '>=2', undefined, true],
    ['Alpha', '>=2', undefined, true],
  ])
  assert.equal(new Set(rows.map(row => row.key)).size, rows.length)
  assert.ok(rows.every(row => !row.status && !row.jump))
  assert.equal(sameRelation(first, { ...first, group: 'other' }), false)
  assert.equal(sameRelation(first, { ...first, install_by_default: false }), false)
  assert.equal(sameRelation(second, { ...second, install_by_default: false }), true)
})

test('整组未安装时只显示默认项，无默认项才保留全部候选', () => {
  assert.deepEqual(dependencyRowsFor([second, first], options).map(fields), [
    ['Alpha', '>=2', undefined, true],
  ])
  assert.deepEqual(dependencyRowsFor([second, { ...first, install_by_default: false }], { ...options, mods: [] }).map(row => row.name), ['Beta', 'Alpha'])
})

test('只显示启用候选，并保留该候选自己的版本诊断', () => {
  const manualRule = { group: 'runtime', guid: 'dev.manual', version: '>=5', prerelease: true }
  const declarations = [...rules, manualRule]
  const mods = [owner,
    { dll_file: 'Manual.dll', guid: 'DEV.manual', title: 'Manual plugin', enabled: false, version: '1.0' },
    { dll_file: 'Beta.dll', guid: 'DEV.B', enabled: true, version: '5.0' },
  ]
  evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [
    { relation: second, state: 'version_mismatch', group_members: [
      { relation: first, installed_enabled: false, state: 'disabled' },
      { relation: second, installed_enabled: true, state: 'version_mismatch', targets: ['mod:beta'],
        reason: 'required_version_mismatch' },
      { relation: manualRule, installed_enabled: false, state: 'disabled' },
    ] },
  ] }])
  const rows = dependencyRowsFor(declarations, { ...options, mods, subject })
  assert.deepEqual(rows.map(fields), [
    ['Beta', '<4', 'stable', false],
  ])
  assert.deepEqual(rows.map(row => row.status), ['tools.relationNeedsAction'])
  assert.deepEqual(rows.map(row => row.jump?.repair), [{ node_id: 'mod:owner' }])
})

test('禁用组成员按未安装处理并隐藏，仍显示可用的默认项', () => {
  const mods = [owner, { guid: second.guid, dll_file: 'Beta.dll', enabled: false }]
  evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [
    { relation: second, state: 'satisfied', group_members: [
      { relation: first }, { relation: second, installed_enabled: false, state: 'disabled' },
    ] },
  ] }])
  const rows = dependencyRowsFor(rules, { ...options, mods, subject })
  assert.deepEqual(rows.map(row => row.name), ['Alpha'])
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
  const mods = [owner, { guid: second.guid, dll_file: 'Beta.dll', enabled: true }]
  const rows = installedModDependencyRows(owner, { ...options, mods })
  assert.deepEqual(rows.map(row => [row.name, row.kind, row.status]), [
    ['Beta', 'requires', 'tools.relationPassed'], ['Alpha', 'conflicts', 'tools.relationNeedsAction'],
  ])
  assert.equal(rows[0].installByDefault, undefined)
  assert.equal(rows[0].jump, undefined)
  assert.equal(rows[1].reason, 'modsOnline.conflict')
  assert.equal(rows[1].group, undefined)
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
      ['Alpha', '>=2', 'tools.relationNeedsAction', 'mod:owner'],
    ])
    assert.equal(result[0].jump.targetVersion, undefined)
  }
  assert.deepEqual(local[0].jump.repair, { node_id: 'mod:owner' })
  assert.deepEqual(online[0].jump.repair, { node_id: 'mod:owner', candidate_id: 'release:owner:v1' })
  assert.equal(relationJumpTarget({ relation: first, state: 'installable', repository: options.repositories[0] }), undefined)
})

test('可选组只有默认项或已装候选，普通可选项不占行，也不催修', () => {
  const optional = rules.map(rule => ({ ...rule, optional: true }))
  const declarations = [...optional, { guid: 'dev.extra', optional: true }]
  const before = dependencyRowsFor(declarations, { ...options, subject })
  assert.deepEqual(before.map(row => [row.name, row.optional, !!row.installByDefault]), [['Alpha', true, true]])
  const mods = [owner, { guid: second.guid, dll_file: 'Beta.dll', enabled: true }]
  evaluationSnapshot([{ id: 'mod:owner', dlls: [owner.dll_file], rows: [
    { relation: optional[1], state: 'optional', group_members: [
      { relation: optional[0] }, { relation: optional[1], installed_enabled: true, state: 'satisfied' },
    ] }, { relation: declarations[2], state: 'optional' },
  ] }])
  const after = dependencyRowsFor(declarations, { ...options, mods, subject })
  assert.deepEqual(after.map(row => [row.name, row.status, row.jump]), [['Beta', 'tools.relationPassed', undefined]])
  assert.equal(dependencyTagFor(relationStatusesForSubject(subject, mods), true), undefined)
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
      ['Beta', '<4', 'stable', true],
    ])
    assert.ok(rows.every(row => row.optional && !row.status && !row.jump))
  }
  assert.ok(mapDependencyRows(map, { ...mapOptions, version: 'v1.0' })[0].installByDefault)
  assert.deepEqual(mapDependencyRows(map, { ...mapOptions, version: 'v0.9' }), [])
  assert.deepEqual(frameworkStates(map, options.mods), [])
  assert.equal(mapDependencyMissing(map, options.mods, true), false)
})

test('未装地图的可选组都没装时，默认候选也标为待检测', () => {
  const optional = rules.map(rule => ({ ...rule, optional: true }))
  const map = { id: 'fixture-map', relations: [...optional, { guid: 'dev.extra', optional: true }] }
  const opts = { ...options, version: 'v2', deferAssessment: true }
  const assertPending = () => assert.deepEqual(mapDependencyRows(map, opts).map(row =>
    [row.name, row.optional, row.installByDefault, row.status, row.tone, row.jump]), [
    ['Alpha', true, true, 'tools.relationPendingCheck', 'muted', undefined],
  ])
  assertPending()
  evaluationSnapshot([{ id: 'map:online', kind: 'map', map: map.id, tag: 'v2', enabled: false, rows: [
    { relation: optional[0], state: 'optional', group_members: optional.map(relation => ({ relation })) },
  ] }])
  assertPending()
})

test('未装地图忽略禁用目标，并按所选版本标记默认目标待检测', () => {
  const optional = rules.map(rule => ({ ...rule, group: 'extra', optional: true }))
  const map = { id: 'fixture-map', latest_tag: 'v3', relations: [first],
    release_relations: [{ version: '<3', relations: [...rules, ...optional] }] }
  evaluationSnapshot([{ id: 'map:stale', kind: 'map', map: map.id, tag: 'v2', rows: [
    { relation: first, state: 'missing' },
  ] }])
  const mods = [{ guid: 'DEV.B', dll_file: 'manual.dll', title: 'Manually installed', enabled: false }]
  const rows = mapDependencyRows(map, { mods, version: 'v2', deferAssessment: true })
  assert.deepEqual(rows.map(row => [row.name, row.status]), [
    ['dev.a', 'tools.relationPendingCheck'], ['dev.a', 'tools.relationPendingCheck'],
  ])
  assert.ok(rows.every(row => !row.reason && !row.jump))
})

test('停用的包只显示一份声明，附属 DLL 不重复展示候选', () => {
  const stopped = { ...owner, enabled: false }
  const companion = { dll_file: 'Companion.dll', release_companion: true, enabled: false }
  const members = [stopped, companion]
  evaluationSnapshot([{ id: 'mod:package', dlls: members.map(mod => mod.dll_file), enabled: false,
    rows: [{ relation: first, state: 'missing', group_members: rules.map(relation => ({ relation })) }] }])
  for (const order of [members, [...members].reverse()]) {
    const rows = mergedModDependencyRows(order, { ...options, mods: members })
    assert.deepEqual(rows.map(row => row.name), ['Alpha'])
    assert.ok(rows.every(row => !row.status && !row.jump))
  }
})

test('两项都已装时每项一行，只有后端给出实际排斥时才标出对方', () => {
  const relations = rules.map(rule => ({ ...rule, optional: true }))
  const map = { id: 'group-map', relations }
  const installed = { ...owner, relations }
  const mods = [installed, ...relations.map((relation, i) => ({ guid: relation.guid, enabled: true, dll_file: `${i}.dll` }))]
  const opts = { ...options, mods, translate: (key, params) => params?.targets ? `${key}:${params.targets}` : key }
  const projects = [
    () => installedModDependencyRows(installed, opts),
    () => dependencyRowsFor(relations, { ...opts, subject: { repository_id: 'group-mod', tag: 'v2' } }),
    () => levelSetDependencyRows({ dir_name: 'group-map-local', name: 'test', relations }, { ...opts, maps: [] }),
    () => mapDependencyRows(map, { ...opts, version: 'v2', deferAssessment: true }),
  ]
  for (const conflict of [false, true]) {
    const rows = [{ relation: relations[0], state: 'optional', group_members: relations.map((relation, i) => ({
      relation, installed_enabled: true, state: 'satisfied', targets: [`mod:${relation.guid}`], reason: 'relation_satisfied',
      conflicts_with: conflict ? [relations[1 - i].guid.toUpperCase()] : [],
    })) }]
    evaluationSnapshot([
      { id: 'mod:group', dlls: [installed.dll_file], rows },
      { id: 'subject:group:v2', repo: 'group-mod', tag: 'v2', enabled: false, rows },
      { id: 'map:local', kind: 'map', dir: 'group-map-local', rows },
      { id: 'map:v2', kind: 'map', map: map.id, tag: 'v2', enabled: false, rows },
    ])
    for (const project of projects) {
      const detail = project()
      assert.deepEqual(detail.map(row => [row.name, row.kind, row.reason, row.jump]), [
        ['Alpha', 'requires', conflict ? 'tools.relationConflictsWith:Beta' : undefined, undefined],
        ['Beta', 'requires', conflict ? 'tools.relationConflictsWith:Alpha' : undefined, undefined],
      ])
      assert.deepEqual(detail.map(row => row.status), conflict
        ? Array(2).fill('tools.relationConflicts')
        : Array(2).fill('tools.relationPassed'))
      assert.equal(detail[0].installByDefault, true)
    }
    // Even same-tag stale group facts must not be copied to changed predicates.
    const changed = { ...map, relations: [relations[0], { ...relations[1], version: '<2' }] }
    assert.ok(mapDependencyRows(changed, { ...opts, version: 'v2', deferAssessment: true }).every(row => !row.reason))
  }
})

const source = path => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8')

test('关系类型只显示依赖、排斥或兼容，可选关系不显示红星', () => {
  assert.deepEqual(['relationRequires', 'relationConflicts', 'relationCompatible'].map(key =>
    toolsUiRelations[key]['zh-CN']), ['依赖', '排斥', '兼容'])
  assert.equal('relationGroupColumn' in toolsUiRelations, false)
  assert.equal('relationOptional' in toolsUiRelations, false)
  assert.equal('relationDefault' in toolsUiRelations, false)
  const table = source('components/DependencyTable.vue')
  const kindLabel = table.match(/function kindLabel\([^]*?\n\}/)?.[0] ?? ''
  assert.match(kindLabel, /row\.kind === 'conflicts'.*relationConflicts/)
  assert.match(kindLabel, /row\.kind === 'compatible'.*relationCompatible/)
  assert.match(kindLabel, /relationRequires/)
  assert.match(table, /v-if="row\.kind === 'requires' && !row\.optional"[\s\S]*?dep-required-mark/)
  assert.doesNotMatch(table, /relationOptional|relationDefault/)
})

test('详情表只渲染目标、关系、要求、状态四列', () => {
  const table = source('components/DependencyTable.vue')
  const columns = [...table.matchAll(/<th scope="col"[^>]*>{{ t\('tools\.(\w+)'\) }}<\/th>/g)].map(match => match[1])
  assert.deepEqual(columns, ['relationTarget', 'relation', 'requirement', 'status'])
  const row = table.match(/<tr v-for="row in rows"[^>]*>[\s\S]*?<\/tr>/)?.[0] ?? ''
  assert.match(row, /<th scope="row"[^>]*>[\s\S]*?{{ row\.name \|\| '-' }}[\s\S]*?<\/th>/)
  assert.doesNotMatch(row, /relationGroupColumn|row\.group|installByDefault|relationOptional|relationDefault/)
  assert.match(row, /<span class="dep-kind-label">{{ kindLabel\(row\) }}<span[^>]*\s+class="dep-required-mark"[^>]*>\*<\/span><\/span>/)
  assert.match(table, /\.dep-kind-label\s*\{\s*white-space:\s*nowrap/)
  assert.equal([...table.matchAll(/<th scope="col" class="oc2-table-fit"/g)].length, 3)
  assert.match(table, /\.dep-name-text\s*\{[^}]*min-inline-size:\s*12ch[^}]*text-overflow:\s*ellipsis/)
  assert.match(table, /\.dep-table tr > :not\(:first-child\)\s*\{[^}]*text-align:\s*center/)
  assert.match(table, /\.dep-verdict\s*\{[^}]*justify-items:\s*center/)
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
