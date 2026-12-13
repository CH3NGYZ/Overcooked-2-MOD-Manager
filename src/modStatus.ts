import type { InstalledMod, ModRepository, ModRepositoryBinding } from './types'

export function matchesRepositoryIdentity(repo: ModRepository, binding: ModRepositoryBinding): boolean {
  return repo.provider === binding.provider
    && repo.username.toLowerCase() === binding.owner.toLowerCase()
    && repo.repository.toLowerCase() === binding.repository.toLowerCase()
}

/**
 * 已安装 MOD 与仓库的双向匹配。
 * 安装清单优先记录 repository_id；旧清单或身份绑定兜底用 provider + owner/repository。
 * 两个页面（MOD 管理分组、MOD 安装状态）共用同一套判定，避免两边结论不一致。
 */
export function repositoryForMod(repositories: readonly ModRepository[], mod: InstalledMod): ModRepository | undefined {
  if (mod.repository_id) {
    const byId = repositories.find((repo) => repo.id === mod.repository_id)
    if (byId) return byId
  }
  const binding = mod.repository_binding
  if (binding) {
    const byBinding = repositories.find((repo) => matchesRepositoryIdentity(repo, binding))
    if (byBinding) return byBinding
  }
  for (const id of mod.repository_ids ?? []) {
    const byId = repositories.find((repo) => repo.id === id)
    if (byId) return byId
  }
  return undefined
}

export function isDeveloperRepository(repo: ModRepository): boolean {
  return repo.source_id?.startsWith('dev-') === true
}

export function isReplacementRepository(mod: InstalledMod, repo: ModRepository): boolean {
  return repo.enabled && repo.download_mode === 'release' && repo.id === mod.replacement_repository_id && !isDeveloperRepository(repo)
}

export function modUpdateSource(repositories: readonly ModRepository[], mod: InstalledMod): ModRepository | 'manual_only' | undefined {
  const repo = repositories.find(repo => isReplacementRepository(mod, repo)) ?? repositoryForMod(repositories, mod)
  return repo && isDeveloperRepository(repo) ? 'manual_only' : repo
}

export function updateRepositoryForMod(repositories: readonly ModRepository[], mod: InstalledMod): ModRepository | undefined {
  const source = modUpdateSource(repositories, mod)
  return source === 'manual_only' ? undefined : source
}

/** Prefer the disk scan's reconciled version; explicit null is unknown. */
export function localVersion(mod: InstalledMod): string | undefined {
  return mod.update_version === undefined ? mod.version : mod.update_version ?? undefined
}

/** 同一仓库可能对应多个本地副本（旧版本共存），全部返回以便取最高版本比较。 */
export function modsForRepository(mods: readonly InstalledMod[], repo: ModRepository): InstalledMod[] {
  return mods.filter((mod) => {
    if (isReplacementRepository(mod, repo)) return true
    if (mod.repository_id === repo.id) return true
    if (mod.repository_ids?.includes(repo.id)) return true
    const binding = mod.repository_binding
    return !!binding && matchesRepositoryIdentity(repo, binding)
  })
}

interface ParsedVersion {
  numbers: number[]
  /** 预发布标识符；空数组表示正式版。 */
  prerelease: string[]
  /** 标签里的任意非 build 后缀；不限定 alpha/beta/rc 等固定名称。 */
  prereleaseLabel: string | null
}

/**
 * 版本号解析：三段 + 把第 4 段及以后当作「beta 序号」。
 *
 * 本项目的宽写版本号里，第 4 段是前三位版本号的 beta 序号：
 *   `1.8.7.23` ≡ `1.8.7-beta.23`（1.8.7 的第 23 个 beta）
 * 所以仍然按标准 semver 比较，只是先把多余段搬进预发布标识：
 *   - `1.8.7.23` vs `1.8.7.21` → beta.23 > beta.21 → **有更新**；
 *   - `1.8.7.23` vs `1.8.7`     → beta 低于正式版 → 已是最新；
 *   - `0.4.0.0`、`1.8.7.0`      → 序号为 0，等价于正式版；
 *   - `0.4.0.1-beta`            → `0.4.0-beta.1`（后缀在前，序号追加在后）。
 *
 * beta 写法在本项目不统一，下面四种语义完全相同，都必须识别：
 *   `1.8.5-pre.01`、`1.9.7-beta.4`、`1.8.7-beta1`、`1.8.7.beta4`
 * 所以用「贪婪吃掉所有前导数字段，剩下全部当标识符」的切法，
 * 而不是只找第一个 `-`（那样 `.beta4` 会整个解析失败）。
 *
 * 带标识时该后缀优先作为预发布标识，第 4 段追加到它后面。
 * 无法解析返回 null，调用方据此显示「版本未知」而不是臆断更新。
 */
export function parseVersion(value: string | null | undefined): ParsedVersion | null {
  if (!value) return null
  const cleaned = value.trim().replace(/^[vV]/, '')
  // 贪婪匹配前导数字段，剩下的全算后缀（兼容 -beta.4 / beta1 / .beta4）
  const match = cleaned.match(/^(\d+(?:\.\d+)*)(.*)$/)
  if (!match) return null
  const all = match[1].split('.').map(Number)
  if (all.some((part) => !Number.isFinite(part))) return null

  const numbers = all.slice(0, 3)
  while (numbers.length < 3) numbers.push(0)

  const suffix = match[2]
    .replace(/^[-+.]/, '')
    .split(/[-+.]/)
    .filter(Boolean)
    // `beta1` 拆成 `beta` + `1`：与 `beta.1` 等价，序号才按数值比。
    // 不拆的话 `beta10` 会小于 `beta9`（单个标识符按字典序比较）。
    .flatMap((part) => {
      const digits = part.match(/^([A-Za-z]+)(\d+)$/)
      return digits ? [digits[1], String(Number(digits[2]))] : [part]
    })
  // 第 4 段及以后：全 0 视为正式版，否则作为 beta 序号
  const build = all.slice(3)
  const hasBuild = build.some((part) => part !== 0)
  const buildParts = hasBuild ? build.map(String) : []
  const prerelease = suffix.length
    ? [...suffix, ...buildParts]
    : hasBuild ? ['beta', ...buildParts] : []

  const prereleaseLabel = match[2].split('+', 1)[0].replace(/^[-.]/, '') || null
  return { numbers, prerelease, prereleaseLabel }
}

/**
 * 是否预发布版本。
 *
 * tag 带有 `-` 或 `.` 后缀时按预发布标签处理，不使用固定名称白名单。
 * 没有标签后缀时采用平台标记或后端结论（包括 false），仅未知时兼容旧快照和四段数字推断。
 * 因此纯数字版本取消平台预发布标记后仍能转正式。
 *
 * 与后端 `releases::resolve_prerelease` 保持一致，两个页面、关系判定和
 * 安装确认共用此入口，避免同一个 beta 在不同位置被当作不同发布线。
 *
 * **调用方必须传 `tag_name`，不能传 `version`。** 后端的 `version` 是
 * `parse_version` 归一后的文本可能丢失第 4 段，无法用于旧式序号推断；
 * `tag_name` 才是仓库发的原始版本字符串。
 */
export function isPrereleaseVersion(
  version: string | null | undefined,
  flag?: boolean | null,
  legacyFlag?: boolean | null,
): boolean {
  const parsed = parseVersion(version)
  if (parsed?.prereleaseLabel) return true
  if (typeof flag === 'boolean') return flag
  if (legacyFlag) return true
  return !!parsed && parsed.prerelease.length > 0
}

/**
 * 版本号规范化显示。
 *
 * 目的只有一个：让「同一版本的不同写法」看起来一致，避免用户误以为版本不同。
 *
 * 版本展示保留原有段数和值，不把四段版本改成三段。
 *   - `0.4.0.0` → `0.4.0.0`
 *   - `1.8.7.23` → `1.8.7.23`
 *   - `0.4.0.1-beta` → `0.4.0.1-beta`（预发布同样保留原样）
 *
 * 为什么不能截断到三段：显示要和 Release tag 逐字对上。用户看到 `1.8.7`
 * 而 tag 其实是 `1.8.7.23` 时，会以为管理器读错了版本，也无法对照 tag
 * 排查问题。比较时第 4 段按历史 beta 序号处理，显示仍与原始版本一致。
 *
 * 本地 MOD 包标题可省略数字版本的 v/V，
 * 其他位置保留发布标签的前缀；用于比较和定位附件的原始标签不在这里改动。
 */
export function formatVersion(value: string | null | undefined, { stripVPrefix = false } = {}): string {
  if (!value) return ''
  const trimmed = stripVPrefix ? value.trim().replace(/^[vV](?=\d)/, '') : value.trim()
  return trimmed
}

/** 数字段逐段比较，短版本缺少的尾段都按 0。 */
export function compareVersionSegments(left: readonly number[], right: readonly number[]): -1 | 0 | 1 {
  const length = Math.max(left.length, right.length)
  for (let index = 0; index < length; index += 1) {
    const a = left[index] ?? 0
    const b = right[index] ?? 0
    if (a !== b) return a > b ? 1 : -1
  }
  return 0
}

/** 比较版本：左新于右返回 1，相等 0，左旧于右 -1；任一方无法解析返回 null。 */
export function compareVersions(left: string | null | undefined, right: string | null | undefined): number | null {
  const a = parseVersion(left)
  const b = parseVersion(right)
  if (!a || !b) return null
  const order = compareVersionSegments(a.numbers, b.numbers)
  if (order) return order
  // 数字段相同：正式版高于预发布版；两个预发布版按 semver 标识符逐段比较。
  if (!a.prerelease.length && !b.prerelease.length) return 0
  if (!a.prerelease.length) return 1
  if (!b.prerelease.length) return -1
  const count = Math.max(a.prerelease.length, b.prerelease.length)
  for (let index = 0; index < count; index += 1) {
    const leftPart = a.prerelease[index]
    const rightPart = b.prerelease[index]
    if (leftPart === undefined) return -1
    if (rightPart === undefined) return 1
    const leftNumber = /^\d+$/.test(leftPart) ? Number(leftPart) : null
    const rightNumber = /^\d+$/.test(rightPart) ? Number(rightPart) : null
    if (leftNumber !== null && rightNumber !== null) {
      if (leftNumber !== rightNumber) return leftNumber > rightNumber ? 1 : -1
      continue
    }
    if (leftNumber !== null) return -1
    if (rightNumber !== null) return 1
    if (leftPart !== rightPart) return leftPart > rightPart ? 1 : -1
  }
  return 0
}

/**
 * 版本号的主干、标签后缀与平台预发布状态分开展示。
 *
 * 为什么要拆：`v1.9.9-beta.2` 这类完整写法在卡片上占很宽，可以把主干和标签
 * 分开展示，同时保留标签的完整文本。
 *
 * 规则：
 *   `1.9.9-beta.2` → base `1.9.9`, marker `beta.2`
 *   `1.9.9-fix.5`  → base `1.9.9`, marker `fix.5`
 *   `1.9.9.2`      → base `1.9.9.2`, marker null（完整显示四段版本）
 *   `1.9.9`        → base `1.9.9`, marker null（正式版）
 *
 * 有版本后缀时保留原文作为徽标；API 明确标记 prerelease 时另外显示状态徽标。
 */
export interface VersionDisplay {
  /** 主干版本（已规范化：去尾部全 0 段，但至少两段）。 */
  base: string
  /** 版本号中的原始预发布标签或旧式序号；正式版为 null。 */
  marker: string | null
  /** Release API 明确标记为 prerelease。 */
  showPrereleaseBadge: boolean
}

export function versionDisplay(
  value: string | null | undefined,
  _prerelease?: boolean | null,
  showPrereleaseBadge = false,
): VersionDisplay {
  const base = value ? stripPrerelease(value) : ''
  const display: VersionDisplay = { base: base || '—', marker: null, showPrereleaseBadge }
  if (!value) return display

  const parsed = parseVersion(value)
  if (parsed?.prereleaseLabel) {
    display.marker = parsed.prereleaseLabel
  }
  return display
}

/** 去掉 tag 的 `v` 前缀和文字后缀，完整保留数字版本的所有段。 */
function stripPrerelease(raw: string): string {
  const value = raw.trim().replace(/^[vV]/, '')
  return value.match(/^(\d+(?:\.\d+)*)(?:[-.+].*)?$/)?.[1] ?? value.split(/[-+]/)[0]
}
