/**
 * 依赖表行的统一构造：MOD 安装页、MOD 管理页、地图下载页、地图管理页共用。
 *
 * ## 为什么要有这个模块
 *
 * 依赖表出现在四个地方，但「一行长什么样」在这四处的口径必须完全一致：
 * 同一个 GUID 在安装页叫「主机实用 MOD（街机 MOD）测试版」，在管理页却叫
 * `com.ch3ngyz.plugin.HostUtilities`，用户会以为是两个东西。所以目标名解析、
 * 状态文案、色调、跳转目标全部收在这里，页面只负责把数据递进来、把行递给
 * `DependencyTable`。
 *
 * ## 名称解析顺序（产品定过的口径）
 *
 * 1. **在线 MOD 卡片名**：仓库配置里作者写好的 `name_i18n`（按 GUID + 发布线
 *    定位，见 `relationTargetRepository`）——这是作者对这个 MOD 的正式称呼。
 * 2. **本地已装 MOD 的包标题**：安装那一刻从线上固化进清单的快照
 *    （`package_name_i18n`），仓库下线后仍能显示，而不是退化成 GUID。
 * 3. **GUID**：以上都没有时才是它。GUID 是事实，但不是名字。
 *
 * ## 为什么是纯模块
 *
 * 被 `tests/dependency-rows.test.mjs` 用 `node --test` 直接 import。引入
 * `vue`/`naive-ui`/`i18n` 都会让测试进程启动即崩，所以文案走 `translate`
 * 回调（视图传 `t`，测试传恒等函数），本地化名字走 `pickName` 回调。
 */
import {
  DEPENDENCY_ISSUE_TEXT,
  installedForGuid,
  relationJumpTarget,
  relationStatusFromEvaluation,
  relationStatusView,
  relationTargetRepository,
  resolveRelation,
  sameGuid,
  relationsForRelease,
  relationStatusesForSubject,
  type RelationStatus,
} from './modRelations.ts'
import { sameRelation } from './modChanges/evaluationProjection.ts'
import type { DependencyRepairTarget, EvaluationSubject } from './modChanges/types'
import { compareVersions, formatVersion, isPrereleaseVersion, localVersion, repositoryForMod } from './modStatus.ts'
import { levelSetRelationStatuses, mapRelationStatuses } from './levelSetStatus.ts'
import { PLUGIN_DIRECTORY, relationLocationKey, relationLocations, relationTarget, relationTargetKey, relationTargetValue } from './relationTarget.ts'
import { formatVersionSpec } from './versionSpec.ts'
import type { TagTone } from './theme'
import type {
  InstalledMod, MapInfo, RelationKind, ModRepository, RepositoryRelation,
} from './types'

/**
 * 状态标签的跳转目标。
 *
 * 有可处理的已评估目标才带它：整链修复优先，也支持定位已知的安装版本。
 */
export interface DependencyJump {
  /** Solving this owner includes every required version and cascading disable. */
  repair?: DependencyRepairTarget
  /** 目标仓库卡片的 `data-focus-id`（安装页据此高亮）。 */
  id: string
  /** 悬停说明（已翻译），说清点了会跳到哪。 */
  title: string
  /** 已解析可安装 Release 的真实 tag，目的页据此选择版本，不再请求候选。 */
  targetVersion?: string
  versionChange?: { direction: 'upgrade' | 'downgrade'; installedVersion: string; targetVersion: string }
}

export interface DependencyRow {
  /** 稳定的关系键，合并表格时也保留同一要求下的不同结论。 */
  key: string
  /** 依赖目标名：仓库名、本地 MOD 包名，或解析不出名字时的 GUID。 */
  name: string
  optional?: boolean
  installByDefault?: boolean
  /** 关系种类；省略时按 `requires` 处理。 */
  kind?: RelationKind
  /**
   * 关系限定的发布线（来自关系的 `prerelease` 三态）。
   *
   * `conflicts` 用它区分「排斥某个版本区间」与「和另一条发布线互斥」，
   * 表格里额外标出「测试版 / 正式版」。
   */
  line?: 'prerelease' | 'stable'
  /** 版本要求文本（区间表达式原文，如 `>=1.2.0,<2.0.0`）；空表示不限版本。 */
  requirement?: string
  /** 尚未取得该条权威评估时不显示状态标签。 */
  status?: string
  /** 状态色调，走 `theme.ts` 的统一刻度。 */
  tone?: TagTone
  /** 需要处理的具体原因，作为普通文字与状态同一行展示。 */
  reason?: string
  /** 有解法可去时给出目标，标签变成可点；省略表示这行无处可去。 */
  jump?: DependencyJump
}

/**
 * 翻译函数（`t`）；参数与 vue-i18n 的命名插值同形。
 *
 * 参数类型对齐 `i18n.ts` 的 `t`（`string | number` 值）：这里放宽成
 * `unknown` 会让每个调用点都要包一层无意义的转换。
 */
export type DependencyTranslate = (key: string, params?: Record<string, string | number>) => string

/**
 * 本地化名字取值函数。
 *
 * 默认实现够测试用，但**视图必须传 `pickI18n`**：它才是全站「当前语言 →
 * en → zh-CN → 任意非空」的唯一口径，在依赖表里另写一份回退顺序迟早会和
 * 其他地方不一致。
 */
export type DependencyPickName = (
  map: Record<string, string> | undefined,
  fallback: string,
) => string

/** MOD 和地图共用关系行投影，不在展示层重算依赖是否满足。 */
export interface DependencyRowOptions {
  /** 本地已装 MOD（向评估结果补足名称和版本）。 */
  mods?: readonly InstalledMod[]
  /** 在线 MOD 仓库（用于取名）。 */
  repositories?: readonly ModRepository[]
  /** 当前地图目录（用于取名）。 */
  maps?: readonly MapInfo[]
  /** 声明方仓库：解析关系目标名时排除自己。 */
  ownerRepository?: ModRepository
  /** 文案翻译，缺省原样返回 key（测试/纯计算场景）。 */
  translate?: DependencyTranslate
  /** 名字本地化，缺省 zh-CN → 任意非空 → 回退值。 */
  pickName?: DependencyPickName
  /** 是否允许状态标签发起整链修复或定位安装来源。 */
  jumpToRepository?: boolean
  /** 主体尚未安装时，只展示关系并等待后端安装后评估。 */
  deferAssessment?: boolean
  subject?: EvaluationSubject
}

const identityTranslate: DependencyTranslate = (key) => key

const defaultPickName: DependencyPickName = (map, fallback) => {
  const chinese = map?.['zh-CN']?.trim()
  if (chinese) return chinese
  const any = Object.values(map ?? {}).find((value) => value.trim().length > 0)
  return any ?? fallback
}

/**
 * 版本要求文本：区间表达式按可读形式原样展示（`>=1.2.0,<2.0.0`）。
 *
 * 前端没有第二套「下限/上限」结构了，所以这里也不能把表达式再拆成
 * `≥ x` / `x ~ y` —— 那会把 `!=1.3`、`>1.0` 这类单条件表达不出来。
 */
export function dependencyRequirement(relation: RepositoryRelation): string {
  return formatVersionSpec(relation.version ?? '')
}

/** 关系的发布线小标：没写 `prerelease` 就是不限定（两条线都算）。 */
export function dependencyLine(relation: RepositoryRelation): DependencyRow['line'] {
  if (relation.prerelease === undefined) return undefined
  return relation.prerelease ? 'prerelease' : 'stable'
}

/**
 * 这条关系在本地对应哪一个 MOD。
 *
 * 关系可以限定发布线（正式版与测试版是同一 GUID 的两个包），所以先按
 * `prerelease` 三态过滤；不限定或过滤不到时退回第一个副本 —— 至少名字
 * 是对的，判定的满足性由 `resolveRelation` 独立负责。
 */
function localModForRelation(
  guid: string,
  want: boolean | undefined,
  mods: readonly InstalledMod[],
): InstalledMod | undefined {
  const candidates = installedForGuid(mods, guid)
  if (!candidates.length) return undefined
  if (want === undefined) return candidates[0]
  return candidates.find((mod) => isPrereleaseVersion(mod.version, mod.prerelease) === want)
    ?? candidates[0]
}

/**
 * 依赖目标的展示名：在线仓库名 → 本地安装包标题 → GUID。
 *
 */
export function dependencyTargetName(
  relation: RepositoryRelation,
  options: DependencyRowOptions = {},
  matchedMap?: RelationStatus['targetMap'],
): string {
  const { repositories = [], mods = [], ownerRepository, maps = [], pickName = defaultPickName } = options
  const target = relationTarget(relation)
  const value = relationTargetValue(relation, target)
  if (target === 'filename' || !value) return value
  if (target === 'mapid') {
    const key = relationTargetKey(relation, target)
    const online = maps.find(map => map.mapid && relationTargetKey({ mapid: map.mapid }) === key)
    if (online) return pickName(online.name_i18n, online.name).trim() || value
    if (matchedMap) {
      const chinese = matchedMap.map_name_zh ?? ''
      const names = matchedMap.name_i18n ?? { en: matchedMap.label, 'zh-CN': chinese, 'zh-TW': chinese }
      return pickName(names, matchedMap.label).trim() || value
    }
    return value
  }

  const online = relationTargetRepository(relation, repositories, ownerRepository?.id)
  if (online) {
    const label = pickName(online.name_i18n, online.name).trim()
    if (label) return label
  }

  /*
   * 本地包标题是**安装时从线上固化**的快照，不是 DLL 里的插件名：
   * 作者在仓库里写的名字才是用户认得的那个，插件名常常是英文代号。
   */
  const local = localModForRelation(value, relation.prerelease, mods)
  if (local) {
    const packageLabel = pickName(local.package_name_i18n, local.package_name ?? '').trim()
    if (packageLabel) return packageLabel
    const title = local.title?.trim()
    if (title) return title
    const name = local.name?.trim()
    if (name) return name
  }

  return value
}

/** 一条关系的完整表格行（内部实现，导出便于单测单条）。 */
export function dependencyRowFromRelation(
  relation: RepositoryRelation,
  options: DependencyRowOptions = {},
): DependencyRow {
  return dependencyRowFromStatus(resolveRelation(relation, options.mods ?? [], options.subject), options)
}

/** 从同一评估结果得到标签、具体原因和精确操作目标。 */
export function dependencyRowFromStatus(status: RelationStatus, options: DependencyRowOptions = {}): DependencyRow {
  const { translate = identityTranslate, jumpToRepository = false } = options
  const relation = status.relation
  const kind = relation.kind ?? 'requires'
  const target = relationTarget(relation)
  const line = target === 'filename' ? undefined : dependencyLine(relation)
  const version = target === 'filename' ? '' : dependencyRequirement(relation)
  const locations = relationLocations(relation.location)
  const paths = status.matchedPaths?.length ? status.matchedPaths.join(', ')
    : status.file?.filepath ?? (locations.length ? locations.join(' · ') : target === 'filename' ? PLUGIN_DIRECTORY : '')
  const view = relationStatusView(status)
  const row: DependencyRow = {
    key: status.file ? JSON.stringify(status.file) : JSON.stringify([
      target, relationTargetKey(relation, target), kind, line, version, relationLocationKey(kind, target, relation.location), relation.hash,
      relation.group, !!relation.install_by_default, status.groupOwnerId, status.groupMembers?.map(member => member.relation),
    ]),
    name: status.file?.filename ?? dependencyTargetName(relation, options, status.targetMap),
    kind,
    line,
    requirement: [version, paths].filter(Boolean).join(' · '),
  }
  if (relation.optional) row.optional = true
  if (relation.install_by_default) row.installByDefault = true
  if (view) {
    row.status = translate(view.text)
    row.tone = view.tone
    if (view.reason) {
      const version = view.reason === DEPENDENCY_ISSUE_TEXT.version_mismatch ? formatVersion(status.installedVersion) : ''
      row.reason = [translate(view.reason), version && translate('tools.relationInstalledVersion', { version })]
        .filter(Boolean).join(' · ')
    }
  }

  const jump = jumpToRepository ? relationJumpTarget(status) : undefined
  if (jump?.repair) {
    row.jump = { id: jump.id, title: translate('modChanges.reviewSelection'), repair: jump.repair }
  } else if (jump?.repository) {
    const targetVersion = status.release?.tag_name || status.release?.version || ''
    const order = status.installedVersion ? compareVersions(status.installedVersion, targetVersion) : null
    const versionChange = (order === 1 || order === -1) && status.installedVersion
      ? { direction: order === 1 ? 'downgrade' as const : 'upgrade' as const,
          installedVersion: status.installedVersion, targetVersion } : undefined
    row.jump = {
      id: jump.id,
      title: translate('modsOnline.viewDependencyInModInstall'),
      // 空字符串表示 Release 来源异常缺 tag；未提供字段才是普通/RAW 导航。
      ...(jump.repository.download_mode === 'release' ? { targetVersion: status.release?.tag_name ?? '' } : {}),
      ...(versionChange ? { versionChange } : {}),
    }
  }
  // Two members of the same evaluated node can share a requirement but differ
  // in verdict, reason or repair. Include those facts rather than the member name.
  row.key = JSON.stringify([row.key, view?.key, view?.reason, status.installedVersion, status.matchedPaths,
    row.jump?.id, row.jump?.repair?.candidate_id, row.jump?.targetVersion])
  return row
}

/** 卡头悬停显示所选关系的名字、要求和原因，与展开表格用词一致。 */
export function dependencyTagTitle(row: DependencyRow): string {
  const item = [row.name, row.requirement].filter(Boolean).join(' ')
  return [item, row.reason ?? row.status, row.jump?.title].filter(Boolean).join(' · ')
}

const detailStatusOptions = { includeOptionalGroups: true }

/** 表格同时展示可选组声明；普通可选依赖仍隐藏。 */
export function dependencyRowsFor(
  relations: readonly RepositoryRelation[],
  options: DependencyRowOptions = {},
): DependencyRow[] {
  const pending = options.deferAssessment ? (options.translate ?? identityTranslate)('tools.relationPendingCheck') : undefined
  return rowsFromStatuses(relationStatusesForSubject(options.subject, options.mods ?? [], () => relations,
    undefined, { ...detailStatusOptions, deferAssessment: options.deferAssessment }), options, pending)
}

function rowsFromStatuses(statuses: readonly RelationStatus[], options: DependencyRowOptions, pending?: string) {
  const translate = options.translate ?? identityTranslate
  return distinctDependencyRows(statuses.flatMap(status => {
    const members = status.groupMembers
    const representative = dependencyRowFromStatus(status, options)
    if (pending && !representative.optional) {
      representative.status = pending
      representative.tone = 'muted'
    }
    if (!members?.length) return [representative]
    const enabled = new Map(members.map(member => {
      const copies = installedForGuid(options.mods ?? [], member.relation.guid ?? '')
      return [member, member.installed_enabled ?? (copies.length ? copies.some(mod => mod.enabled) : undefined)]
    }))
    const installed = members.filter(member => enabled.get(member) === true)
    const available = members.filter(member => enabled.get(member) !== false)
    const fallback = members.find(member => member.relation.install_by_default)
    let visible = installed
    if (!visible.length) {
      visible = fallback
        ? enabled.get(fallback) === false ? [] : [fallback]
        : available
    }
    return visible.map(member => {
      const memberStatus = member.state ? relationStatusFromEvaluation({
        owner_id: status.groupOwnerId ?? '',
        relation: member.relation,
        scope: 'runtime',
        state: member.state,
        targets: member.targets ?? [],
        reason: member.reason ?? '',
      }, options.mods ?? []) : undefined
      const selected = sameRelation(member.relation, status.relation)
      const row = memberStatus
        ? dependencyRowFromStatus(memberStatus, { ...options, jumpToRepository: false })
        : selected ? representative : dependencyRowFromStatus({
            relation: member.relation, state: 'unassessed', installedVersion: null,
            groupMembers: members, groupOwnerId: status.groupOwnerId,
          }, options)
      if (selected && representative.jump) row.jump = representative.jump
      if (member.relation.optional && enabled.get(member) !== true) {
        row.status = undefined
        row.tone = undefined
        row.reason = undefined
        row.jump = undefined
      } else if (!row.status && enabled.get(member) === true) {
        row.status = translate('modsLocal.installed')
        row.tone = 'muted'
      }
      if (pending && installed.length === 0) {
        row.status = pending
        row.tone = 'muted'
        row.reason = undefined
        row.jump = undefined
      }
      const peers = visible.filter(peer => {
        const target = peer.relation.guid
        return target && member.conflicts_with?.some(guid => sameGuid(guid, target))
      })
      if (peers.length) {
        row.status = translate('tools.relationConflicts')
        row.tone = 'critical'
        row.reason = translate('tools.relationConflictsWith', {
          targets: peers.map(peer => dependencyTargetName(peer.relation, options)).join(' · '),
        })
      }
      return row
    })
  }))
}

function distinctDependencyRows(rows: readonly DependencyRow[]): DependencyRow[] {
  return [...new Map(rows.map(row => [row.key, row])).values()]
}

/* ===== 卡片上的关系提醒标签 → 见 `modRelations.dependencyTagFor` ===== */

/**
 * 一个已安装 MOD 该用哪份关系声明。
 *
 * **在线与本地不一致时以在线为准**（产品口径）：绑定仓库还在配置里，就用
 * 仓库当前的声明（并按已装版本筛 `release_relations`）；仓库不在了（源下线、
 * 自定义源被删、社区仓库被官方覆盖隐藏）才退回安装清单快照，否则依赖表会
 * 凭空消失。
 */
export function installedModRelations(
  mod: InstalledMod,
  repositories: readonly ModRepository[],
): RepositoryRelation[] {
  // A companion shares the package's binding, but not its primary declaration.
  // The solver projects its independent relations from its own GUID/version.
  if (mod.release_companion) return []
  const repo = repositoryForMod(repositories, mod)
  if (!repo) return mod.relations ?? []
  /*
   * 传已装版本：仓库可以按版本区间声明不同依赖（`release_relations`），
   * 拿最新版的关系去解释旧版本会给出错误结论。
   */
  return relationsForRelease(repo, localVersion(mod) ?? null)
}

/**
 * 计算关卡集依赖时真正需要的字段。
 *
 * ZIP 导入确认弹窗里的集还没落盘，只有 `info` 解析出来的身份与版本
 * （`ZipLevelSet`），没有 `uid`、`path`、`plugins` 这些已安装侧字段；而
 * 「绑定了哪张在线地图」只取决于身份（中文名 + 英文名 + 作者）与本地关系
 * 快照。把入参收窄到这个交集，确认界面与地图管理页才能共用同一套依赖判定，
 * 而不是给弹窗另写一份只看快照的简化版。
 */
type LevelSetRelationSource = Parameters<typeof levelSetRelationStatuses>[0]

/** 已安装 MOD 的依赖表行（MOD 管理页 / 详情用）。 */
export function installedModDependencyRows(
  mod: InstalledMod,
  options: Omit<DependencyRowOptions, 'ownerRepository'> = {},
): DependencyRow[] {
  const repositories = options.repositories ?? []
  return dependencyRowsFor(installedModRelations(mod, repositories), {
    ...options,
    ownerRepository: repositoryForMod([...repositories], mod),
    subject: { dll_file: mod.dll_file },
    jumpToRepository: options.jumpToRepository ?? true,
  })
}

/** 同包成员可能有不同原因，共用「需处理」标签也不能合成一行。 */
export function mergedModDependencyRows(
  members: readonly InstalledMod[],
  options: Omit<DependencyRowOptions, 'ownerRepository'> = {},
): DependencyRow[] {
  const owners = members.filter(mod => !mod.is_dependency)
  // 先投影拥有完整声明的主 DLL；附属 DLL 的同包评估可能只带代表项。
  owners.sort((a, b) => Number(!!a.release_companion) - Number(!!b.release_companion))
  return distinctDependencyRows(owners.flatMap(mod => installedModDependencyRows(mod, options)))
}

export function mapDependencyRows(
  map: MapInfo | null | undefined,
  options: Omit<DependencyRowOptions, 'ownerRepository' | 'subject'> & { version?: string | null; deferAssessment?: boolean } = {},
): DependencyRow[] {
  const { mods = [], repositories, version, jumpToRepository = true, deferAssessment } = options
  const statuses = mapRelationStatuses(map, mods, repositories, version, { ...detailStatusOptions, deferAssessment })
  const pending = deferAssessment ? (options.translate ?? identityTranslate)('tools.relationPendingCheck') : undefined
  return rowsFromStatuses(statuses, { ...options, jumpToRepository }, pending)
}

/** 本地关卡集的依赖表行（地图管理页详情用；与地图下载页同一口径）。 */
export function levelSetDependencyRows(
  set: LevelSetRelationSource,
  options: Omit<DependencyRowOptions, 'ownerRepository' | 'subject'> & {
    /**
     * 当前地图源列表（必填）。
     *
     * 它决定「这个集绑定了哪张在线地图」：在线条目在就以它的声明为准，
     * 不在才用本地快照。传漏会静默退化成只看快照，所以这里不给默认值。
     */
    maps: readonly MapInfo[]
  },
): DependencyRow[] {
  const { maps, mods = [], repositories, jumpToRepository = true } = options
  const statuses = levelSetRelationStatuses(set, maps, mods, repositories, detailStatusOptions)
  return rowsFromStatuses(statuses, { ...options, jumpToRepository })
}
