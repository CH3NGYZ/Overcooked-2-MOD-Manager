import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
import { assetRelationOverride, buildOverrides, overrideDrafts, buildRelationFields, readRelationTables, relationIssue, emptyRelationTables, withAssetRelations } from '../src/mapPublishRelations.ts'
import { metadataForStep } from '../src/mapPublishRelease.ts'

const original = [{ version: '>=0.9', relations: [
  { kind: 'requires', guid: 'dev.gua.overcooked.diylevel', version: '>=0.10.0', optional: true },
  { kind: 'compatible', guid: 'compat', version: '*', prerelease: false },
  { kind: 'conflicts', guid: 'bad', version: '>=2.0', prerelease: true },
] }]

test('版本关系草稿隔离默认表、各分类与不同覆盖项，保存保留额外标志', () => {
  const drafts = overrideDrafts(original)
  assert.equal(relationIssue(emptyRelationTables(), drafts), null)
  drafts[0].requires[0].range = '>= 0.11.0'
  const saved = buildOverrides(drafts)
  assert.equal(saved[0].relations[0].version, '>=0.11.0')
  assert.equal(saved[0].relations[0].optional, true)
  assert.equal(saved[0].relations[1].prerelease, false)
  assert.equal(saved[0].relations[2].prerelease, true)
  assert.equal(original[0].relations[0].version, '>=0.10.0')
  assert.equal(overrideDrafts(saved)[0].requires[0].range, '>=0.11.0')
})

test('空版本条件表示不限，写成 * 而不是悄悄丢掉关系', () => {
  const tables = emptyRelationTables()
  tables.requires.push({ guid: ' dep ', range: ' ' })
  assert.deepEqual(buildRelationFields(tables).relations, [{ kind: 'requires', guid: 'dep', version: '*' }])
  assert.deepEqual(overrideDrafts(), [])
})

test('顶层兼容旧 GUID 表和 SHA-256 文件规则，新字段统一写入 relations', () => {
  const hash = 'd'.repeat(64)
  const legacy = { requires: { Legacy: { min_version: '1', optional: true } }, compatible: { Other: '<3' },
    conflicts: {
      Old: { location: 'BepInEx\\plugins\\Legacy', prerelease: true, max_version: '1' },
      'old-data': { filepath: 'BepInEx/plugins/old-data', hash },
    }, relations: [
      { kind: 'compatible', guid: 'other', version: '<3' },
      { kind: 'requires', filename: 'Runtime.dll', location: ['BepInEx/plugins', 'BepInEx/plugins/Extra'] },
      { kind: 'conflicts', mapid: 'Map.Collection/100%', location: 'BepInEx/plugins/Maps', prerelease: false },
      { kind: 'conflicts', filename: 'old-data' },
    ] }
  const draft = readRelationTables(legacy)
  assert.equal(relationIssue(draft, []), null)
  const saved = buildRelationFields(draft)
  assert.deepEqual(saved, {
    requires: {}, compatible: {}, conflicts: { 'old-data': legacy.conflicts['old-data'] },
    relations: [
      { kind: 'requires', filename: 'Runtime.dll', location: ['BepInEx/plugins', 'BepInEx/plugins/Extra'] },
      { kind: 'requires', guid: 'Legacy', version: '>=1', optional: true },
      { kind: 'compatible', guid: 'other', version: '<3' },
      { kind: 'conflicts', mapid: 'Map.Collection/100%', version: '*', location: ['BepInEx/plugins/Maps'], prerelease: false },
      { kind: 'conflicts', filename: 'old-data' },
      { kind: 'conflicts', guid: 'Old', version: '<=1', location: ['BepInEx/plugins/Legacy'], prerelease: true },
    ],
  })
  assert.deepEqual(buildRelationFields(readRelationTables(JSON.parse(JSON.stringify(saved)))), saved)
})

test('逐版本 mapid、目录和文件规则往返；文件不带版本或发布线', () => {
  const file = { filename: 'old-data', filepath: 'BepInEx/plugins/legacy-name', hash: 'c'.repeat(64) }
  const input = [{ version: '==1.2', relations: [
    { kind: 'requires', mapid: 'A|Map|地图', version: '>= 1.0' },
    { kind: 'conflicts', filename: 'helper.dll', location: 'BepInEx/plugins/Legacy', version: '*' },
  ], file_conflicts: [file] }]
  const drafts = overrideDrafts(input)
  assert.equal(relationIssue(emptyRelationTables(), drafts), null)
  const saved = buildOverrides(drafts)
  assert.deepEqual(saved, [{ version: '==1.2', relations: [
    { kind: 'requires', mapid: 'A|Map|地图', version: '>=1.0' },
    { kind: 'conflicts', filename: 'helper.dll', location: ['BepInEx/plugins/Legacy'] },
  ], file_conflicts: [file] }])
  assert.deepEqual(buildOverrides(overrideDrafts(JSON.parse(JSON.stringify(saved)))), saved)
})

test('关系编辑拒绝空 GUID、重复、坏区间及无范围或无内容的覆盖，定位到真实字段', () => {
  const tables = emptyRelationTables()
  tables.requires.push({ guid: '', range: '' })
  assert.equal(relationIssue(tables, []), 'relation-default-requires-0-guid')
  tables.requires[0].guid = 'test'
  tables.requires.push({ guid: 'TEST', range: '>=1' })
  assert.equal(relationIssue(tables, []), 'relation-default-requires-1-guid')
  tables.requires.pop()
  tables.requires[0].range = '~=1'
  assert.equal(relationIssue(tables, []), 'relation-default-requires-0-range')
  for (const range of ['', '*', '~=0.9']) {
    const overrides = overrideDrafts(original)
    overrides[0].version = range
    assert.equal(relationIssue(emptyRelationTables(), overrides), 'relation-override-0-version')
  }
  assert.equal(relationIssue(emptyRelationTables(), [{ version: '==0.9', ...emptyRelationTables() }]), 'relation-override-0-version')
})

test('一条关系只能填一个合法目标，文件名只用于依赖和冲突', () => {
  for (const [kind, row, field] of [
    ['requires', { guid: 'plugin.id', mapid: 'map.custom' }, 'mapid'],
    ['requires', { mapid: '' }, 'mapid'],
    ['requires', { mapid: 'bad\nmap' }, 'mapid'],
    ['compatible', { filename: 'Runtime.dll' }, 'filename'],
    ['requires', { filename: 'dir/Runtime.dll' }, 'filename'],
    ['requires', { filename: 'Runtime?.dll' }, 'filename'],
    ['conflicts', { filename: 'Runtime.dll', range: '>=1' }, 'filename'],
    ['conflicts', { filename: 'Runtime.dll', prerelease: false }, 'filename'],
    ['requires', { guid: 'plugin.id', location: ['BepInEx/plugins'] }, 'guid'],
    ['requires', { mapid: 'a|m|地图', location: ['BepInEx/plugins'] }, 'mapid'],
    ['conflicts', { mapid: 'a|m|地图', location: ['BepInEx/plugins/../A'] }, 'location'],
    ['requires', { filename: 'Runtime.dll', location: ['BepInEx/core'] }, 'location'],
  ]) {
    const tables = emptyRelationTables()
    tables[kind].push({ range: '', ...row })
    assert.equal(relationIssue(tables, []), `relation-default-${kind}-0-${field}`)
    assert.equal(relationIssue(emptyRelationTables(), [{ ...tables, version: '==2' }]), `relation-override-0-${kind}-0-${field}`)
  }
  const tables = emptyRelationTables()
  tables.conflicts.push({ guid: 'Old', range: '' }, { guid: 'Old', range: '', location: ['BepInEx/plugins/Legacy'] })
  assert.equal(relationIssue(tables, []), null)
  tables.conflicts.push({ guid: 'OLD', range: '', location: ['BepInEx\\plugins'] })
  assert.equal(relationIssue(tables, []), 'relation-default-conflicts-2-guid')
  tables.conflicts.pop()
  const hash = 'a'.repeat(64)
  tables.fileConflicts.push({ filename: 'Legacy.dll', filepath: 'BepInEx/plugins/Legacy.dll', hash })
  assert.equal(relationIssue(tables, []), 'relation-default-file-conflicts-0-filename')
  tables.fileConflicts[0] = { filename: 'theme?.bank', filepath: 'BepInEx/plugins/theme?.bank', hash }
  assert.equal(relationIssue(tables, []), null)
})

test('统一文件关系保留 SHA-256，区分同名文件的不同内容', () => {
  const hash = 'AB'.repeat(32)
  const row = { kind: 'conflicts', filename: 'theme.bank', hash }
  const tables = readRelationTables({ relations: [row, { ...row, hash: 'cd'.repeat(32) }] })
  assert.equal(relationIssue(tables, []), null)
  assert.equal(buildRelationFields(tables).relations[0].hash, hash.toLowerCase())
  const drafts = overrideDrafts([{ version: '>=1', relations: [{ ...row, kind: 'requires' }] }])
  assert.equal(buildOverrides(drafts)[0].relations[0].hash, hash.toLowerCase())
  drafts[0].requires[0].hash = 'invalid'
  assert.equal(relationIssue(tables, drafts), 'relation-override-0-requires-0-hash')
})

const chopSpeedGroup = [
  { kind: 'requires', guid: 'fixture.local.chopspeed', group: 'solo_chop_speed', version: '>=1' },
  { kind: 'requires', guid: 'fixture.catalog.chopspeed', group: 'solo_chop_speed', version: '*', install_by_default: true },
]

test('未上架 GUID 和已收录的默认项同组，地图资料、版本保存与重开保留关系', () => {
  const initial = {
    ...buildRelationFields(emptyRelationTables()), relations: chopSpeedGroup,
    asset: '', asset_versions: [], release_relations: [],
  }
  const tables = readRelationTables(initial)
  assert.equal(relationIssue(tables, []), null)
  tables.requires[0].group = ' solo_chop_speed '
  const draft = { ...initial, ...buildRelationFields(tables) }
  assert.deepEqual(draft.relations, chopSpeedGroup)
  const wire = metadataForStep('metadata', initial, draft)
  assert.deepEqual(buildRelationFields(readRelationTables(JSON.parse(JSON.stringify(wire)))).relations, chopSpeedGroup)
  assert.deepEqual(metadataForStep('versions', initial, { ...draft, relations: [] }).relations, chopSpeedGroup)
})

test('逐资产预填继承组成员及默认项，确认只替换等值覆写且重开不丢组', () => {
  const defaults = readRelationTables({ relations: chopSpeedGroup })
  assert.deepEqual(buildOverrides([assetRelationOverride(defaults, [], '2.1')])[0].relations, chopSpeedGroup)
  const inherited = [{ version: '>=2,<3', relations: chopSpeedGroup.map(rule => ({ ...rule, optional: true })) }]
  const entries = overrideDrafts(inherited)
  const editing = assetRelationOverride(defaults, entries, '2.1')
  editing.requires[0].range = '>=1.2'
  assert.deepEqual(buildOverrides(entries), inherited)
  const saved = buildOverrides(withAssetRelations(entries, '2.1', editing))
  const reopened = overrideDrafts(JSON.parse(JSON.stringify(saved)))
  assert.equal(relationIssue(defaults, reopened), null)
  assert.deepEqual(buildOverrides([assetRelationOverride(defaults, reopened, '2.1')])[0], saved[0])
  assert.equal(saved[0].relations[0].version, '>=1.2')
  assert.equal(saved[0].relations[1].install_by_default, true)
  assert.deepEqual(buildOverrides(withAssetRelations(reopened, '2.1', null)), inherited)
  assert.deepEqual(buildOverrides([assetRelationOverride(defaults, reopened, '2.2')])[0].relations, inherited[0].relations)
})

test('依赖组选项限 requires + GUID；组内 GUID 唯一、optional 一致、默认项唯一', () => {
  for (const [candidate, field] of [
    [{ guid: 'Fixture.Local.CHOPSPEED', version: '>=2' }, 'guid'],
    [{ optional: true }, 'group'],
    [{ group: '', install_by_default: true }, 'group'],
    [{ group: 'solo\nchop_speed' }, 'group'],
    [{ guid: 'x'.repeat(257) }, 'guid'],
  ]) {
    const tables = readRelationTables({ relations: [chopSpeedGroup[0], { ...chopSpeedGroup[1], ...candidate }] })
    assert.equal(relationIssue(tables, []), `relation-default-requires-1-${field}`)
  }
  const tables = readRelationTables({ relations: chopSpeedGroup.map(rule => ({ ...rule, install_by_default: true })) })
  assert.equal(relationIssue(tables, []), 'relation-default-requires-1-group')
  tables.requires[1].group = 'Solo_chop_speed'
  assert.equal(relationIssue(tables, []), null)
  tables.requires[1] = { mapid: 'fixture.map', group: 'solo_chop_speed', range: '' }
  assert.equal(relationIssue(tables, []), 'relation-default-requires-1-mapid')
  tables.requires.pop()
  tables.conflicts.push({ guid: 'fixture.conflict', group: 'solo_chop_speed', range: '' })
  assert.equal(relationIssue(tables, []), 'relation-default-conflicts-0-guid')
})

test('IPC、草稿重置与保存都携带 release_relations，进度用每次请求的回调开关', () => {
  const read = path => readFileSync(new URL('../' + path, import.meta.url), 'utf8').replace(/\r\n/g, '\n')
  const draft = read('src/composables/useMapPublishDraft.ts')
  assert.match(draft, /overrideDrafts\(metadata\?\.release_relations\)/)
  assert.match(draft, /release_relations: buildOverrides\(draft.releaseRelations\)/)
  const upload = read('src/composables/useMapPublish.ts').split('async function uploadAsset(')[1].split('async function inspectZip(')[0]
  assert.match(upload, /let acceptingProgress = true/)
  assert.match(upload, /!disposed && acceptingProgress/)
  assert.match(upload, /phase === 'done' \? null : progress/)
  assert.match(upload, /finally \{\s*acceptingProgress = false\s*uploadProgress.value = null\s*uploading.value = false/)
  const css = read('src/styles/publish.css')
  assert.match(css, /grid-template-columns: auto minmax\(0, 1fr\) auto/)
  assert.match(css, /publish-upload-progress > span \{ white-space: nowrap;/)
})
