import { evaluationSnapshot, clearEvaluation } from './helpers/mod-change-evaluations.mjs'
import assert from 'node:assert/strict'
import test from 'node:test'

/**
 * 「卡片现在该显示什么状态」的判定（`src/modRuntimeStatus.ts`）。
 *
 * 这份判定原来写在 MOD 管理页里，只有页面自己能用；卡片标签下沉成组件后
 * 两边共用它。**必须锁住的第一条是优先级**：仓库通常已经带着上一轮的
 * Release 缓存，如果先按缓存出结论、刷新状态排在后面，整批刷新期间每张卡
 * 都还挂着「最新版」—— 用户点完「检查更新」看不到任何反应。
 */
const { runtimeModStatus, repositoryRefreshing } = await import('../src/modRuntimeStatus.ts')
const { statusActionFor } = await import('../src/statusActions.ts')
const { modUpdateAvailable } = await import('../src/statusTags.ts')

const release = (version) => ({
  tag_name: `v${version}`, version, name: '', body: '',
  prerelease: false, draft: false, assets: [{ name: 'Mod.zip', download_url: 'https://example.invalid/Mod.zip' }],
})

function repo(overrides = {}) {
  return {
    id: 'r1', name: 'r1', provider: 'github', username: 'u', repository: 'r1',
    download_mode: 'release', source_id: 'src-a', enabled: true, asset_rules: [{ type: 'exact', value: 'Mod.zip' }],
    cached_releases: [release('1.0.0')], ...overrides,
  }
}

function mod(overrides = {}) {
  return {
    dll_file: 'BepInEx/plugins/A/A.dll', name: 'A', version: '1.0.0',
    repository_id: 'r1', enabled: true, labels: ['latest'],
    update_available: false, duplicate_guid: false, status: 'latest',
    is_dependency: false, ...overrides,
  }
}

const idle = { refreshing: {}, queued: {}, sourceRefreshing: {}, entryStateUnavailable: false, catalogReady: true }

test('开发者源清掉旧扫描的更新提示和快捷动作，保留其他状态', () => {
  const dev = repo({ source_id: 'dev-fixture.child', cached_releases: [release('2.0.0')] })
  const local = mod({ update_available: true, labels: ['update_available', 'disabled'], enabled: false })
  const result = runtimeModStatus(local, [local], [dev], idle).mod
  assert.deepEqual(result.labels, ['disabled'])
  assert.equal(result.update_available, false)
  assert.equal(statusActionFor(result.labels), undefined)
  assert.equal(modUpdateAvailable(local, [dev]), false)
})

test('unlisted requires catalog evidence and a stopped MOD drops stale relation warnings', () => {
  const local = mod({ repository_id: undefined, labels: ['unlisted', 'disabled'], status: 'unbound', enabled: false })
  const relation = { kind: 'requires', guid: 'missing.guid' }
  evaluationSnapshot([{id:'dll:a',dlls:[local.dll_file],rows:[{relation,state:'missing'}]}])
  try {
    assert.deepEqual(runtimeModStatus(local, [local], [], idle).mod.labels, ['unlisted', 'disabled'])
    const unresolved = runtimeModStatus(local, [local], [], { ...idle, catalogReady: false })
    assert.deepEqual(unresolved.mod.labels, ['unbound', 'disabled'])
    const missingRepo = { ...local, labels: ['bound_repository_missing', 'disabled'] }
    assert.deepEqual(runtimeModStatus(missingRepo, [missingRepo], [], { ...idle, catalogReady: false }).mod.labels,
      ['bound_repository_missing', 'disabled'])
  } finally {
    clearEvaluation()
  }
})

const fastInitRepo = (overrides = {}) => repo({
  id: 'fastinit', username: 'kfyangc', repository: 'Overcooked2-DIYLevelFastInit', ...overrides,
})

function fastInitCopies() {
  return ['1.9.5', '1.3', '1.4', '1.5', '1.6.4'].map((version, index) => {
    const filename = version === '1.5' ? 'DIYLevelFastInit 1.5.0（优化存档加载速度）.dll' : 'DIYLevelFastInit.dll'
    return mod({
      name: 'DIYLevel FastInit', version, dll_file: `BepInEx/plugins/${version}/${filename}`,
      guid: version === '1.3' ? 'yang.oc2.diylevel.fastinit' : 'oc2.diylevel.fastinit',
      repository_id: 'fastinit', duplicate_guid: true, duplicate_cleanup_available: index !== 0,
      // 模拟旧版本结论仍在快照中；按仓库重算不能给这些副本重新加上更新按钮。
      status: index === 0 ? 'latest' : 'update_available', update_available: index !== 0,
      labels: index === 0 ? ['latest', 'duplicate'] : ['update_available', 'duplicate', 'duplicate_lower_version'],
    })
  })
}

for (const [remote, expectedUpdates] of [['1.9.5', []], ['1.9.6', ['1.9.5']]]) {
  test(`FastInit 五张卡共用 v${remote}：只有本机最高版本可参与 Release 比较`, () => {
    const copies = fastInitCopies()
    const repositories = [fastInitRepo({ cached_releases: [release(remote)] })]
    const cards = copies.map(copy => runtimeModStatus(copy, copies, repositories, idle).mod)
    assert.deepEqual(cards.filter(card => card.update_available).map(card => card.version), expectedUpdates)
    assert.deepEqual(cards.filter(card => statusActionFor(card.labels)?.kind === 'update').map(card => card.version), expectedUpdates)
    assert.deepEqual(copies.filter(copy => modUpdateAvailable(copy, repositories)).map(copy => copy.version), expectedUpdates)
    assert.deepEqual(cards[0].labels, [expectedUpdates.length ? 'update_available' : 'latest', 'duplicate'])
    for (const card of cards.slice(1)) {
      assert.deepEqual(card.labels, ['duplicate', 'duplicate_lower_version'])
      assert.equal(statusActionFor(card.labels)?.kind, 'uninstall-duplicate')
    }
  })
}

test('FastInit 旧副本保留 RAW 状态，RAW 刷新不覆盖清理标签', () => {
  const copies = fastInitCopies()
  const rawCopy = { ...copies[1], labels: [...copies[1].labels, 'not_release_asset'], status: 'not_release_asset' }
  const raw = fastInitRepo({ download_mode: 'repository_file', cached_releases: [] })
  const result = runtimeModStatus(rawCopy, [copies[0], rawCopy], [raw], {
    ...idle, refreshing: { fastinit: true },
  })
  assert.equal(result.refreshing, false)
  assert.equal(result.mod.update_available, false)
  assert.deepEqual(result.mod.labels, ['duplicate', 'duplicate_lower_version', 'not_release_asset'])
})

test('FastInit 仓库刷新失败时，五张卡都保留错误状态且旧副本仍可清理', () => {
  const copies = fastInitCopies()
  const failed = fastInitRepo({ last_error: 'request failed', cached_releases: [release('1.9.6')] })
  const cards = copies.map(copy => runtimeModStatus(copy, copies, [failed], idle).mod)
  assert.ok(cards.every(card => !card.update_available))
  assert.deepEqual(cards[0].labels, ['repository_unavailable', 'duplicate'])
  for (const card of cards.slice(1)) {
    assert.deepEqual(card.labels, ['repository_unavailable', 'duplicate', 'duplicate_lower_version'])
    assert.equal(statusActionFor(card.labels)?.kind, 'uninstall-duplicate')
  }
})

test('没有刷新时按缓存 Release 出结论', () => {
  const cold = runtimeModStatus(mod(), [mod()], [repo()], idle)
  assert.deepEqual(cold.mod.labels, ['latest'])
  assert.equal(cold.mod.update_available, false)
  assert.equal(cold.refreshing, false)

  const warm = runtimeModStatus(mod(), [mod()], [repo({ cached_releases: [release('2.0.0')] })], idle)
  assert.deepEqual(warm.mod.labels, ['update_available'])
  assert.equal(warm.mod.update_available, true)
})

test('完整刷新但没有当前渠道的版本时，替换本地列表和汇总里的旧版本结论', () => {
  const stale = mod({ labels: ['update_available', 'disabled'], update_available: true, enabled: false,
    repository_binding: { provider: 'github', owner: 'u', repository: 'r1', channel: 'stable', tag: 'v1.0.0' } })
  const betaOnly = repo({ channel: 'all', cached_releases: [release('2.0.0-beta.1')] })
  assert.equal(modUpdateAvailable(stale, [betaOnly]), true, '旧缓存没有刷新完成的证据时保留快照')
  for (const cached_releases of [betaOnly.cached_releases, []]) {
    const current = [{ ...betaOnly, cached_releases, cached_releases_complete: true }]
    const result = runtimeModStatus(stale, [stale], current, idle).mod
    assert.deepEqual(result.labels, ['unknown', 'disabled'])
    assert.equal(result.update_available, false)
    assert.equal(modUpdateAvailable(stale, current), false)
    assert.equal(statusActionFor(result.labels), undefined)
  }
})

test('刷新中优先于缓存结论（否则点检查更新界面毫无反应）', () => {
  const state = { refreshing: { r1: true }, queued: {}, sourceRefreshing: {}, entryStateUnavailable: false }
  const result = runtimeModStatus(mod(), [mod()], [repo()], state)
  assert.deepEqual(result.mod.labels, ['refreshing'])
  assert.equal(result.refreshing, true)
  // 旧结论必须被替换掉，不能一边「刷新中」一边「最新版」
  assert.ok(!result.mod.labels.includes('latest'))
})

test('排队中（还没轮到）也算刷新中', () => {
  /*
   * 并发只有 4：20 个仓库里 16 个在排队。只把「正在飞」当刷新中的话，
   * 用户点一次「检查更新」只会看到 4 张卡变灰，剩下 16 张还挂着旧结论，
   * 看起来就像「只查了四个」。
   */
  const state = { refreshing: {}, queued: { r1: true }, sourceRefreshing: {}, entryStateUnavailable: false }
  const result = runtimeModStatus(mod(), [mod()], [repo()], state)
  assert.deepEqual(result.mod.labels, ['refreshing'])
  assert.equal(result.refreshing, true)
})

test('条目集合重建中（整批刷新的源树阶段）也算刷新中', () => {
  /*
   * 整批刷新会先把仓库列表清空再填回来：这段时间按仓库 id 的状态一个都
   * 匹配不上，卡片只能靠 `entryStateUnavailable` 兜住，否则会显示一个
   * 马上就会被推翻的旧结论。
   */
  const clearing = { refreshing: {}, queued: {}, sourceRefreshing: {}, entryStateUnavailable: true }
  assert.deepEqual(runtimeModStatus(mod(), [mod()], [repo()], clearing).mod.labels, ['refreshing'])

  // 源文档重拉时还没有按仓库发的请求，只能靠源级状态反映进度
  const source = { refreshing: {}, queued: {}, sourceRefreshing: { 'src-a': true }, entryStateUnavailable: false }
  assert.deepEqual(runtimeModStatus(mod(), [mod()], [repo()], source).mod.labels, ['refreshing'])
})

test('整批刷新进入条目阶段后按仓库粒度显示，不再整批一起转', () => {
  /*
   * 「结果一批一起回来」的回归守护。
   *
   * 整批刷新（启动刷新 / 刷新全部）在 Release 阶段 `refreshingAll` 仍是 true，
   * 但它**不再参与**卡片判定：只有真正轮到的那个仓库显示刷新中，其余按自己
   * 的缓存出结论。以前把批次标志也算进来，所有卡片会被一直按到整批结束。
   */
  const entryPhase = {
    refreshing: { r1: true }, queued: {}, sourceRefreshing: {}, entryStateUnavailable: false,
  }
  const other = mod({ repository_id: 'r2', dll_file: 'b.dll' })
  const result = runtimeModStatus(
    other, [other], [repo({ id: 'r2', cached_releases: [release('1.0.0')] })], entryPhase)
  // 别的仓库在飞，不影响这一张：结论要按缓存当场出，而不是等整批
  assert.equal(result.refreshing, false)
  assert.deepEqual(result.mod.labels, ['latest'])
})

test('无关的仓库在刷不影响这个 MOD', () => {
  const state = { refreshing: { 'r9': true }, queued: {}, sourceRefreshing: { 'src-z': true }, entryStateUnavailable: false }
  assert.deepEqual(runtimeModStatus(mod(), [mod()], [repo()], state).mod.labels, ['latest'])
})

test('仓库文件（RAW）模式刷新时也不显示刷新中', () => {
  const raw = repo({ download_mode: 'repository_file', cached_releases: [] })
  const state = { refreshing: { r1: true }, queued: {}, sourceRefreshing: {}, entryStateUnavailable: false }
  const result = runtimeModStatus(mod({ labels: ['installed'] }), [mod()], [raw], state)
  assert.deepEqual(result.mod.labels, ['installed'])
  assert.equal(repositoryRefreshing(raw, state), false)
})

test('关系标签与「刷新中」并存，且关系始终在最前', () => {
  // 仓库声明：A 依赖缺了 B —— 缺依赖与版本结论是两件事，刷新期间也要保留
  const withRelation = repo({
    plugin_guid: 'com.a',
    relations: [{ kind: 'requires', guid: 'com.b' }],
  })
  const target = mod({ guid: 'com.a' })
  const state = { refreshing: { r1: true }, queued: {}, sourceRefreshing: {}, entryStateUnavailable: false }
  evaluationSnapshot([{id:'mod:r1',repo:'r1',dlls:[target.dll_file],rows:[{relation:withRelation.relations[0],state:'missing'}]}])
  const result = runtimeModStatus(target, [target], [withRelation], state)
  clearEvaluation()
  assert.equal(result.mod.labels[0], 'relation_needs_action')
  assert.ok(result.mod.labels.includes('refreshing'))
  assert.equal(result.relationTag?.dependency.state, 'missing')
})

test('有候选版本时卡头仍显示「需处理」，不自己选择修复版本', () => {
  const owner = repo({
    plugin_guid: 'com.a',
    relations: [{ kind: 'requires', guid: 'com.b' }],
  })
  const provider = repo({
    id: 'dep-repo',
    username: 'dep',
    plugin_guid: 'com.b',
    cached_releases: [release('2.0.0')],
  })
  const target = mod({ guid: 'com.a' })
  evaluationSnapshot([{id:'mod:r1',repo:'r1',dlls:[target.dll_file],rows:[{relation:owner.relations[0],state:'missing'}]}])
  const result = runtimeModStatus(target, [target], [owner, provider], idle)
  clearEvaluation()
  assert.equal(result.relationTag?.dependency.state, 'missing')
  assert.deepEqual(result.relationTag?.dependency.repair, { node_id: 'mod:r1' })
  assert.equal(result.mod.labels[0], 'relation_needs_action')
})

test('旧版、禁用、缺失同时只有一枚卡头标签，详情仍可取各条评估', () => {
  const owner = repo({
    plugin_guid: 'com.a',
    relations: [{ kind: 'requires', guid: 'com.b', version: '>=2.0.0' }],
  })
  const provider = repo({
    id: 'dep-repo',
    username: 'dep',
    plugin_guid: 'com.b',
    cached_releases: [release('2.0.0')],
  })
  const target = mod({ guid: 'com.a' })
  const stale = mod({ guid: 'com.b', dll_file: 'Dep.dll', version: '1.5.0' })
  evaluationSnapshot([{ id:'mod:r1', repo:'r1', dlls:[target.dll_file], rows:[
    {relation:owner.relations[0],state:'version_mismatch',targets:['mod:dep']},
    {relation:{guid:'disabled.one'},state:'disabled'},
    {relation:{guid:'disabled.two'},state:'disabled'},
    {relation:{guid:'missing'},state:'missing'},
  ] }], [{node_id:'mod:dep',dll_files:[stale.dll_file]}])
  const result = runtimeModStatus(target, [target, stale], [owner, provider], idle)
  clearEvaluation()
  assert.deepEqual(result.mod.labels.filter(label => label.startsWith('relation_')), ['relation_needs_action'])
  assert.deepEqual(result.relations.map(status => [status.relation.guid, status.state]), [
    ['com.b', 'version_mismatch'], ['disabled.one', 'disabled'], ['disabled.two', 'disabled'], ['missing', 'missing'],
  ])
})

test('未绑定仓库的 MOD 保持后端标签', () => {
  const result = runtimeModStatus(
    mod({ repository_id: undefined, labels: ['unbound'] }), [mod()], [], idle)
  assert.deepEqual(result.mod.labels, ['unbound'])
  assert.equal(result.refreshing, false)
})
