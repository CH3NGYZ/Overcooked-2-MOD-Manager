import assert from 'node:assert/strict'
import test from 'node:test'

/**
 * 仓库「是否存在」：地区与 enabled 共同决定，且必须与后端一致。
 * 真实源码直接执行（不 import i18n / naive-ui）。
 */
const {
  OFFICIAL_INDEX_ID,
  modRepositoryIsAvailable,
  normalizeRepositoryRegion,
  repositoryRegionMatches,
  sourceMatchesRegion,
  shouldFallbackToBuiltin,
} = await import('../src/repositoryAvailability.ts')

const sources = [
  { id: 'official', region: 'chinese_mainland' },
  { id: 'intl-source', region: 'international' },
  { id: 'any-source', region: undefined },
  { id: 'gitee-community', region: 'chinese_mainland' },
]

/** 默认所有属性都「可用」，逐项覆盖。 */
const repo = (extra = {}) => ({
  enabled: true,
  region: undefined,
  source_id: 'any-source',
  ...extra,
})

test('canonical cn/global values normalize legacy aliases on both sides of the region comparison', () => {
  const mainland = ['cn', ' CN ', 'chinese_mainland', 'mainland-china']
  const global = ['global', ' GLOBAL ', 'international', 'other']
  for (const value of mainland) assert.equal(normalizeRepositoryRegion(value), 'cn')
  for (const value of global) assert.equal(normalizeRepositoryRegion(value), 'global')
  for (const current of [...mainland, ...global, undefined]) {
    for (const required of mainland) assert.equal(repositoryRegionMatches(required, current), mainland.includes(current))
    for (const required of global) assert.equal(repositoryRegionMatches(required, current), !mainland.includes(current))
    for (const required of [undefined, '', '  ']) assert.equal(repositoryRegionMatches(required, current), true)
  }
})

test('source, every ancestor and repository regions intersect; missing and cyclic ancestors remain unavailable', () => {
  const chain = [
    { id: 'root', region: 'cn' },
    { id: 'child', parent_id: 'root' },
    { id: 'leaf', parent_id: 'child', region: '' },
  ]
  const childRepo = repo({ source_id: 'leaf' })
  assert.equal(sourceMatchesRegion(chain[2], 'cn', chain), true)
  assert.equal(sourceMatchesRegion(chain[2], 'global', chain), false)
  assert.equal(modRepositoryIsAvailable(childRepo, chain, 'cn'), true)
  assert.equal(modRepositoryIsAvailable(childRepo, chain, 'global'), false)
  assert.equal(modRepositoryIsAvailable({ ...childRepo, region: 'global' }, chain, 'cn'), false)
  const conflicting = chain.map(source => source.id === 'child' ? { ...source, region: 'global' } : source)
  for (const region of ['cn', 'global']) {
    assert.equal(modRepositoryIsAvailable(childRepo, conflicting, region), false)
    for (const broken of [chain.slice(1), [{ id: 'leaf', parent_id: 'leaf' }], [{ id: 'leaf', parent_id: 'a' }, { id: 'a', parent_id: 'leaf' }]]) {
      assert.equal(sourceMatchesRegion(broken.find(source => source.id === 'leaf'), region, broken), false)
      assert.equal(modRepositoryIsAvailable(childRepo, broken, region), false)
    }
  }
})

test('enabled=false 在两种地区都不可用', () => {
  for (const region of ['chinese_mainland', 'international']) {
    assert.equal(modRepositoryIsAvailable(repo({ enabled: false }), sources, region), false, region)
  }
})

test('international 仓库在中国大陆不可用', () => {
  const intl = repo({ region: 'international' })
  assert.equal(modRepositoryIsAvailable(intl, sources, 'chinese_mainland'), false)
  assert.equal(modRepositoryIsAvailable(intl, sources, 'international'), true)
})

test('chinese_mainland 仓库在国际地区不可用', () => {
  const cn = repo({ region: 'chinese_mainland' })
  assert.equal(modRepositoryIsAvailable(cn, sources, 'chinese_mainland'), true)
  assert.equal(modRepositoryIsAvailable(cn, sources, 'international'), false)
})

test('地区为空的仓库在两种地区都可用', () => {
  const any = repo()
  assert.equal(modRepositoryIsAvailable(any, sources, 'chinese_mainland'), true)
  assert.equal(modRepositoryIsAvailable(any, sources, 'international'), true)
})

test('所属来源地区不适用时仓库也不可用', () => {
  // 仓库自身没写地区，但它挂在一个 international 子源下
  const child = repo({ source_id: 'intl-source' })
  assert.equal(modRepositoryIsAvailable(child, sources, 'chinese_mainland'), false)
  assert.equal(modRepositoryIsAvailable(child, sources, 'international'), true)
})

test('来源已从配置删除时仓库不可用（与后端一致）', () => {
  assert.equal(modRepositoryIsAvailable(repo({ source_id: 'gone' }), sources, 'chinese_mainland'), false)
})

test('社区发现暂停：所有地区隐藏旧社区仓库', () => {
  /*
   * 两个社区源默认 region 为空，因此对所有地区可用。
   * 它们与官方源的关系由后端按身份闪避（官方已收录的副本 enabled=false），
   * 不在地区维度表达。
   */
  const gitee = repo({ region: undefined, source_id: 'gitee-community' })
  const github = repo({ region: undefined, source_id: 'github-community' })
  const sources = [
    { id: 'gitee-community', region: undefined },
    { id: 'github-community', region: undefined },
  ]
  for (const region of ['chinese_mainland', 'international', undefined]) {
    assert.equal(modRepositoryIsAvailable(gitee, sources, region), false, `gitee ${region}`)
    assert.equal(modRepositoryIsAvailable(github, sources, region), false, `github ${region}`)
  }
})

test('没有 source_id 的仓库只看 enabled 与自身地区', () => {
  const standalone = repo({ source_id: undefined })
  assert.equal(modRepositoryIsAvailable(standalone, sources, 'chinese_mainland'), true)
  assert.equal(modRepositoryIsAvailable(standalone, sources, 'international'), true)
  assert.equal(modRepositoryIsAvailable({ ...standalone, enabled: false }, sources, 'international'), false)
})

test('旧地区别名按归一化后的值判断', () => {
  assert.equal(repositoryRegionMatches('other', 'international'), true)
  assert.equal(repositoryRegionMatches('other', 'chinese_mainland'), false)
  assert.equal(repositoryRegionMatches('mainland-china', 'chinese_mainland'), true)
  assert.equal(sourceMatchesRegion({ region: 'other' }, 'chinese_mainland'), false)
})

test('当前地区为空按「非中国大陆」处理，与后端 region_matches 一致', () => {
  const intl = repo({ region: 'international' })
  assert.equal(modRepositoryIsAvailable(intl, sources, undefined), true)
  assert.equal(modRepositoryIsAvailable(repo({ region: 'chinese_mainland' }), sources, undefined), false)
})

/* ===== 内置源回退判定 ===== */

/** 官方根 + 两个子源 + 一个自定义源。 */
const fallbackSources = [
  { id: OFFICIAL_INDEX_ID, nickname: '官方仓库源', parent_id: undefined },
  { id: 'official-child-a', nickname: '官方子源 A', parent_id: OFFICIAL_INDEX_ID },
  { id: 'official-child-b', nickname: '官方子源 B', parent_id: OFFICIAL_INDEX_ID },
  { id: 'custom', nickname: '自定义源', parent_id: undefined },
]
const officialError = '官方仓库源: connection refused'

test('官方源全部失败且树上没有仓库时回退内置源', () => {
  assert.equal(shouldFallbackToBuiltin(fallbackSources, [], [officialError]), true)
})

test('没有失败时不回退', () => {
  assert.equal(shouldFallbackToBuiltin(fallbackSources, [], []), false)
})

test('失败没有覆盖到官方根源时不回退', () => {
  // 只有自定义源失败：官方树可能是好的，不该拿内置内容顶替
  assert.equal(shouldFallbackToBuiltin(fallbackSources, [], ['自定义源: timeout']), false)
})

test('官方子源成功带回仓库时不回退（在线可用）', () => {
  // 这是最关键的一条：只要官方树里还有仓库，就不能用落后几版的内置快照覆盖
  const repos = [{ source_id: 'official-child-a' }]
  assert.equal(shouldFallbackToBuiltin(fallbackSources, repos, [officialError]), false)
})

test('自定义源下的仓库不算官方在线可用', () => {
  // 自定义源有内容不代表官方源可用，仍应回退
  const repos = [{ source_id: 'custom' }]
  assert.equal(shouldFallbackToBuiltin(fallbackSources, repos, [officialError]), true)
})

test('孙子代子源带回的仓库同样算官方在线可用', () => {
  const nested = [
    ...fallbackSources,
    { id: 'grandchild', nickname: '孙子源', parent_id: 'official-child-a' },
  ]
  const repos = [{ source_id: 'grandchild' }]
  assert.equal(shouldFallbackToBuiltin(nested, repos, [officialError]), false)
})

test('没有官方根源时不回退', () => {
  const noRoot = [{ id: 'custom', nickname: '自定义源', parent_id: undefined }]
  assert.equal(shouldFallbackToBuiltin(noRoot, [], [officialError]), false)
})

test('官方树里只有无归属仓库时仍然回退', () => {
  // source_id 为空（手动安装的遗留条目）不属于任何官方源
  assert.equal(shouldFallbackToBuiltin(fallbackSources, [{ source_id: undefined }], [officialError]), true)
})

/* ===== 昵称多语言：回退前缀必须与报错前缀同源 ===== */

/*
 * 官方源昵称改成只认 nickname_i18n 之后，报错前缀（sourceError）和回退
 * 判定（shouldFallbackToBuiltin）必须取自同一个函数。否则英文/繁体界面下
 * 报错写的是翻译值、判定比的是 zh-CN 镜像值，前缀对不上，回退被静默跳过。
 */
const localizedSources = [{
  id: OFFICIAL_INDEX_ID,
  nickname: '官方仓库源',
  nickname_i18n: {
    'zh-CN': '官方仓库源',
    en: 'Official repositories',
  },
  parent_id: undefined,
}]

test('回退判定按当前语言匹配报错前缀', () => {
  assert.equal(
    shouldFallbackToBuiltin(localizedSources, [], ['Official repositories: timeout'], 'en'),
    true,
  )
  // 英文界面下，用中文前缀的错误不算命中（文案确实不是它产生的）
  assert.equal(
    shouldFallbackToBuiltin(localizedSources, [], ['官方仓库源: timeout'], 'en'),
    false,
  )
})

test('不传语言时按英文兜底匹配', () => {
  // 没有当前语言时与「缺语言」同一条保底顺序：en → zh-CN
  assert.equal(
    shouldFallbackToBuiltin(localizedSources, [], ['Official repositories: timeout']),
    true,
  )
  assert.equal(
    shouldFallbackToBuiltin(localizedSources, [], ['官方仓库源: timeout']),
    false,
  )
})

test('没有翻译表时退回单语镜像值', () => {
  const legacy = [{ id: OFFICIAL_INDEX_ID, nickname: '官方仓库源', parent_id: undefined }]
  assert.equal(shouldFallbackToBuiltin(legacy, [], ['官方仓库源: timeout']), true)
})

test('缺当前语言时先回退英文、再回退中文', () => {
  // 与 `pickI18n` 同一口径：源文档与 Release note 的英文覆盖率最高，
  // 韩文界面缺 ko 时该用英文名；中文只是第二保底
  assert.equal(
    shouldFallbackToBuiltin(localizedSources, [], ['Official repositories: timeout'], 'ko'),
    true,
  )
  assert.equal(
    shouldFallbackToBuiltin(localizedSources, [], ['官方仓库源: timeout'], 'ko'),
    false,
  )
})

/* ===== 平台限定（与 region 同语义层）===== */

const { repositoryPlatformMatches, normalizeRepositoryPlatform } = await import(
  '../src/repositoryAvailability.ts'
)

test('平台为空或缺失时全平台可用', () => {
  assert.equal(repositoryPlatformMatches(undefined, 'windows'), true)
  assert.equal(repositoryPlatformMatches('', 'windows'), true)
  assert.equal(repositoryPlatformMatches('  ', 'macos'), true)
  assert.equal(normalizeRepositoryPlatform(undefined), '')
})

test('平台限定只对匹配的平台可用', () => {
  assert.equal(repositoryPlatformMatches('windows', 'windows'), true)
  assert.equal(repositoryPlatformMatches('windows', 'macos'), false)
  assert.equal(repositoryPlatformMatches('macos', 'macos'), true)
  assert.equal(repositoryPlatformMatches('macos', 'windows'), false)
})

test('平台别名归一化（win / mac / osx / darwin）', () => {
  assert.equal(normalizeRepositoryPlatform('win'), 'windows')
  assert.equal(normalizeRepositoryPlatform('WIN'), 'windows')
  assert.equal(normalizeRepositoryPlatform('mac'), 'macos')
  assert.equal(normalizeRepositoryPlatform('osx'), 'macos')
  assert.equal(normalizeRepositoryPlatform('darwin'), 'macos')
  assert.equal(normalizeRepositoryPlatform('freebsd'), '')
})

test('modRepositoryIsAvailable 把平台不适用当作「不存在」', () => {
  const macOnly = { enabled: true, region: undefined, source_id: undefined, platform: 'macos' }
  const windowsOnly = { enabled: true, region: undefined, source_id: undefined, platform: 'windows' }
  assert.equal(modRepositoryIsAvailable(macOnly, undefined, undefined, 'macos'), true)
  assert.equal(modRepositoryIsAvailable(macOnly, undefined, undefined, 'windows'), false)
  /*
   * 不传平台时按本机平台判断，而不是跳过过滤。
   * 「忘了传参数」若等于「平台限定失效」，那种失效没有任何报错，
   * 只会让本该隐藏的仓库悄悄出现在别的平台列表里。
   *
   * 不能断言「回落到 windows」：Node 21+ 已经提供 `globalThis.navigator`，
   * 它的 `platform` 就是宿主平台（macOS runner 上是 MacIntel），早先这条断言
   * 因此在两个 macOS 目标上红过。这里改断言与平台无关的不变量：两个互斥平台的
   * 仓库恰好只有一个可用 —— 既证明回退真的按平台过滤，也不绑定具体平台。
   */
  const macAvailable = modRepositoryIsAvailable(macOnly, undefined, undefined)
  const windowsAvailable = modRepositoryIsAvailable(windowsOnly, undefined, undefined)
  assert.notEqual(macAvailable, windowsAvailable)
  assert.equal(macAvailable || windowsAvailable, true)
})

// 专用仓库需要明确标记平台，避免通用 MOD 被误隐藏。
test('内置仓库源每项都声明 platform，Windows 和 macOS 专用仓库按平台限定', async () => {
  const { readFileSync, readdirSync } = await import('node:fs')
  const dir = new URL('../src-tauri/resources/mods/', import.meta.url)
  const files = readdirSync(dir).filter((name) =>
    name.startsWith('mods-') && name.endsWith('.toml'))
  assert.ok(files.length > 0, '必须扫描到 MOD 子文档，不能因路径迁移静默跳过检查')

  let totalRepos = 0
  let totalPlatformLines = 0
  const macOnly = []
  const expectedWindowsOnly = new Set([
    'kfyangc/Overcooked2-AutoAudioDevice',
    'OrderNumberLabel',
  ])
  for (const file of files) {
    const text = readFileSync(new URL(file, dir), 'utf8').replace(/\r\n/g, '\n')
    // 按 [[mods]] 切块，逐块检查
    const blocks = text.split(/^\[\[mods\]\]$/m).slice(1)
    for (const block of blocks) {
      totalRepos += 1
      const platform = block.match(/^platform = "(.*)"$/m)
      if (platform) totalPlatformLines += 1
      const repo = block.match(/^repository = "(.*)"$/m)?.[1]
      const owner = block.match(/^username = "(.*)"$/m)?.[1]
      const target = platform?.[1].trim()
      if (target === 'macos') macOnly.push(repo ?? '(unknown)')
      if (repo === 'Overcooked-2-MOD-DLC-Grid') assert.equal(target, '', 'DLC Grid declares no platform restriction')
      if (expectedWindowsOnly.delete(`${owner}/${repo}`) || expectedWindowsOnly.delete(repo)) {
        assert.equal(target, 'windows', `${repo} 仅支持 Windows`)
      } else if (target && target !== 'macos') {
        assert.fail(`${file} 出现非预期平台限定：${target}`)
      }
    }
  }

  assert.equal(totalRepos, totalPlatformLines, '每个仓库都应有 platform 字段')
  assert.deepEqual([...expectedWindowsOnly], [], '已知的 Windows 专用仓库必须包含在内置源')
  // 已知的 macOS 专用仓库必须确实被标记（漏标会让它出现在 Windows 列表里）
  assert.ok(
    macOnly.includes('Overcooked-2-MacosControllerFix'),
    'macOS 手柄修复必须限定 macos',
  )
  assert.equal(new Set(macOnly).size, macOnly.length, `同一仓库重复限定：${macOnly.join(', ')}`)
})

/* 只发布 Windows 与 macOS：`linux` 不再是合法平台名，前后端都不给它开特例。
 * 后端导入时直接拒绝 platform = "linux"；前端归一化得到空串，于是
 * 「仓库限定 windows」与「当前平台是 linux」比较不相等 —— 平台限定的仓库
 * 不显示。这与「平台未知时不放行平台限定仓库」的既有规则一致。 */
test('linux 不是可识别的平台名', () => {
  assert.equal(normalizeRepositoryPlatform('linux'), '')
  assert.equal(repositoryPlatformMatches('windows', 'linux'), false)
  assert.equal(repositoryPlatformMatches('macos', 'linux'), false)
  // 没有平台限定的仓库仍然对任何平台可见（含未知平台名）
  assert.equal(repositoryPlatformMatches('', 'linux'), true)
})
