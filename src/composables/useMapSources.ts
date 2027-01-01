/**
 * 地图源数据与刷新引擎（**模块级单例**）。
 *
 * ## 为什么不是页面内的 `ref`
 *
 * 整源刷新要依次拉「索引 → 子源 → 每张图的 Release」，真实网络下好几秒。
 * 用户在这期间切走再切回来时，页面实例已经卸载重建 —— 状态挂在页面上的话
 * 就全丢了：回来只剩一个旧列表，用户完全不知道后台那次刷新还在跑，
 * 也看不到任何加载反馈。
 *
 * MOD 与地图两域都在模块级保留刷新状态，切页后继续订阅同一批任务。
 *
 * ## 与 `useModRepositoryRefresh` 的差别
 *
 * MOD 使用 Dashboard 的可信配置及引擎在线展示投影；地图列表与进度快照独立
 * 存放在这里。两域共用刷新状态机、源树状态与局部替换规则。
 */
import { computed, ref, shallowRef, watch, type ShallowRef } from 'vue'
import { api } from '../services/tauri'
import { useDashboard } from './useDashboardStore'
import { developerBusy, developerMaps, developerNodes, refreshDeveloperMap, refreshDeveloperMaps } from './developerMaps'
import { createSourceTreeState, replaceScopedItems, sourceActivity, sourceDescendantIds } from '../sourceTreeState'
import { createRefreshState, type RefreshOutcome, type RefreshTrigger } from '../refreshState'
import { createReleaseSourceFallback, isReleaseSourceFailure, prioritizeByIds, refreshReleaseItem, runReleaseBatch, runSourceReleaseRefresh, type ReleaseFetchSpec } from '../releaseRefresh'
import { backendMessageOf, translateBackendMessage } from '../locale/backend'
import { useNotify, type Notify } from '../useNotify'
import { useLevelSetScan } from './useLevelSetScan'
import type { LevelSetRefreshingHint } from '../levelSetStatus'
import { mapSourcesForInstalledMap } from '../mapVersion'
import { mapCatalogCount } from '../mapCatalogCount'
import { onlineMapReleaseHistory, releaseDisplayScope, sameMapRefreshTarget } from '../onlineReleaseHistory'
import { onlineMapGroups } from '../onlineSourceGroups'
import { demoActive, isDemoId } from '../tutorial/demo'
import type { MapCatalogIdentity, MapInfo, MapReleaseFallback, MapTreeProgress, PublicConfig, SourceNode } from '../types'

/** 普通地图 Release 每个平台最多同时刷新 4 条。 */
const REFRESH_CONCURRENCY = 4

/**
 * 「同一次用户点击的刷新批次」编号（模块级递增）。
 *
 * tag 模式下，一个仓库的多个版本资产会被合成多条 Release；整源刷新一次会
 * 扇出几十张地图，其中常有多条来自同一个仓库。后端按这个编号把同批内同
 * 仓库的 Release 请求合并成一次，否则一次点击会按地图数打 API。
 *
 * 编号必须由**发起动作的地方**生成，并贯穿该动作的全部请求（源树 → Release）：
 * 在 `refreshReleases` 里各自现造就等于每批都是新批次，去重完全失效。
 */
let passSeq = 0
function newPassId(): string {
  passSeq += 1
  return `${Date.now().toString(36)}-${passSeq}`
}

/** 地图源声明的全部地图（含 Release 缓存）。 */
const maps = ref<MapInfo[]>([])
const mapsGeneration = shallowRef<number>()
// Read-only snapshots may overlap source refresh or per-card writes. A late
// snapshot must never roll those newer results back.
let mapsRevision = 0
let discardMapPreview: (() => void) | undefined
/** 首次读数据中（只影响整页加载态，不影响刷新）。 */
const loading = ref(true)
/** 每张地图的安装状态。安装进行中切走再回来也要保持。 */
const installing = ref<Record<string, boolean>>({})

/**
 * 刷新状态（与仓库侧 `useModRepositoryRefresh` 同一份实现 `createRefreshState`）。
 *
 * 条目级 `refreshing`、源级 `refreshingSources`、整批 `refreshingAll`、
 * 检查更新 `checkingBound` 与结果 `outcome` 全部来自它 —— 两套刷新的**规则**
 * 只有一处，不会一边按 4 并发、另一边按串行，也不会一边算成功、另一边算失败。
 */
const state = createRefreshState(REFRESH_CONCURRENCY)
const sourceTree = createSourceTreeState()
const displayScope = (provider?: PublicConfig['data_provider']) =>
  releaseDisplayScope(state.generation.value, useDashboard().config.value, provider)
const sourceHistory = shallowRef<{ scope: string; fromScope: string; maps: MapInfo[] }>()
const cardHistory = shallowRef<{ scope: string; maps: Map<string, MapInfo> }>()
function acceptedDisplayScope() {
  const scope = displayScope()
  const history = sourceHistory.value
  // A current tree can select a backend fallback before the config reread.
  // The generation in both scopes prevents reuse after a manual switch.
  return history?.fromScope === scope ? history.scope : scope
}
type CatalogFallbackScope = {
  ids: ShallowRef<ReadonlySet<string>>
  isCurrent: () => boolean
  committed: Promise<void>
  proofs: Map<string, MapReleaseFallback>
}
const catalogFallbackScope = shallowRef<CatalogFallbackScope>()
const fallbackBrowse = shallowRef<{ scope: string; anchors: Map<string, MapInfo>; pages: Map<string, { anchor: MapInfo; page: MapInfo }> }>()
const browseState = computed(() => fallbackBrowse.value?.scope === acceptedDisplayScope() ? fallbackBrowse.value : undefined)
function retryAnchor(map: MapInfo) {
  const page = browseState.value?.pages.get(map.id)
  return page && map.release_history_only && sameMapRefreshTarget(page.page, map) ? page.anchor : map
}
const knownMaps = computed(() => {
  const byId = new Map<string, MapInfo>()
  if (demoActive.value || state.schedulingPaused.value) return byId
  const catalog = catalogFallbackScope.value
  const current = mapsGeneration.value === state.generation.value
  const scoped = catalog?.isCurrent() ? catalog.ids.value : undefined
  const seen = new Set<string>()
  for (const map of maps.value) {
    if (seen.has(map.id)) byId.delete(map.id)
    else if ((current || scoped?.has(map.id)) && map.enabled !== false && !map.release_history_only
      && !isDemoId(map.id) && !map.source_id?.startsWith('dev-')) byId.set(map.id, map)
    seen.add(map.id)
  }
  return byId
})
const mapGroups = computed(() => onlineMapGroups([
  ...knownMaps.value.values(),
  ...[...browseState.value?.anchors.values() ?? []].filter(map => !maps.value.some(current => current.id === map.id)),
], useLevelSetScan().levelSets.value))
function isEligibleMapTarget(map: MapInfo, catalog?: CatalogFallbackScope) {
  if (installing.value[map.id]) return false
  if (catalog) return catalog.isCurrent() && catalog.ids.value.has(map.id) && !map.release_derived
  return !map.pending_catalog_commit || !!state.refreshing.value[map.id]
}
function onlineMapTarget(item: MapInfo, catalog?: CatalogFallbackScope) {
  const map = knownMaps.value.get(item.id)
  return map && sameMapRefreshTarget(map, item) && isEligibleMapTarget(map, catalog) ? map : undefined
}
const fallback = createReleaseSourceFallback<MapInfo>(state, {
  groups: () => mapGroups.value,
  scope: acceptedDisplayScope,
  binding: map => JSON.stringify([map.id, map.source_id, map.map_identity, map.provider, map.username,
    map.repository, map.release_history_binding, !!map.region_alternative, !!map.release_derived]),
  concurrencyKey: map => map.provider,
})

function updateFallbackBrowse(
  update: (anchors: Map<string, MapInfo>, pages: Map<string, { anchor: MapInfo; page: MapInfo }>) => void,
) {
  const anchors = new Map(browseState.value?.anchors)
  const pages = new Map(browseState.value?.pages)
  update(anchors, pages)
  fallbackBrowse.value = { scope: acceptedDisplayScope(), anchors, pages }
}

function browseOnlyMap(map: MapInfo): MapInfo {
  return { ...map, release_history_only: true, pending_catalog_commit: false, cached_at: null,
    catalog_release_ready: false, preview_installable_tags: undefined }
}

function saveFallbackPage(item: MapInfo, snapshot: MapInfo, anchor: MapInfo) {
  if (!sameMapRefreshTarget(item, snapshot) || !snapshot.latest_tag || !snapshot.cached_releases.length) return false
  updateFallbackBrowse((_anchors, pages) => pages.set(item.id, { anchor, page: browseOnlyMap(snapshot) }))
  return true
}

function saveCardHistory(id: string, history?: MapInfo | null) {
  const scope = acceptedDisplayScope()
  const next = new Map(cardHistory.value?.scope === scope ? cardHistory.value.maps : [])
  if (history) next.set(id, history)
  else if (!next.delete(id)) return
  cardHistory.value = { scope, maps: next }
}
const catalogEvidence = shallowRef<{
  generation: number
  excluded: readonly MapCatalogIdentity[]
  unverifiedBranches: ReadonlySet<string>
}>()
const catalog = computed<NonNullable<LevelSetRefreshingHint['catalog']>>(() => {
  const proof = catalogEvidence.value
  const nodes = sourceTree.nodes.value
  const current = proof?.generation === state.generation.value && !state.schedulingPaused.value && !demoActive.value
  return {
    ready: current && !state.preparingSources.value && !proof.unverifiedBranches.size
      && nodes.some(node => !node.parent_id) && nodes.every(node => node.status === 'ready'),
    excluded: current ? proof.excluded : [],
  }
})
const catalogCount = computed(() => mapCatalogCount(
  mapsGeneration.value === state.generation.value ? maps.value : [],
  catalog.value.ready,
))
/** Persisted map snapshots can display their source notes before a tree refresh. */
const sourceNodes = computed<SourceNode[]>(() => {
  if (sourceTree.nodes.value.length) return sourceTree.nodes.value
  const known = new Map<string, SourceNode>()
  for (const map of maps.value) {
    if (!map.source_id || known.has(map.source_id)) continue
    known.set(map.source_id, { id: map.source_id, label: map.source_name || map.source_id,
      label_i18n: map.source_name_i18n, note_i18n: map.source_note_i18n, status: 'ready' })
  }
  return [...known.values()]
})
/** 每张地图的 Release 刷新状态。 */
const refreshing = state.refreshing
/** 排队中（已在这一批里、还没轮到）：界面上与「刷新中」同等对待。 */
const queued = state.queued
/** 每个地图源的刷新状态（源树重拉 + 该源下全部 Release）。 */
const refreshingSources = computed(() => ({
  ...sourceActivity(sourceTree.nodes.value, state.refreshingSources.value), ...developerBusy.value,
}))
/** 整源刷新进行中（浮动按钮持续到源准备与 Release 队列结束）。 */
const refreshingAll = state.refreshingAll
/**
 * 列表正在重建（主文档成功后的源树阶段）。
 *
 * 卡片标签只认这个、不认 `refreshingAll`；主文档读取期间保留可信列表，成功后
 * 按源进度重新填入，那段时间用它兜住绑定状态；而列表一填回来
 * （`refreshReleases` 之前）就必须关掉，让条目级状态逐个接管 —— 否则整源
 * 标志会把「刷一个回来一个」压成「整批一起回来」。
 */
const entryStateUnavailable = state.entryStateUnavailable
/**
 * 「检查更新」批次进行中（只刷新本地已装地图绑定的那几张）。
 *
 * 与 `refreshingAll` 分开：整源刷新在主文档成功后逐源重建展示，
 * 检查更新保留列表。两个页面读同一个标志，
 * 所以从地图管理页点「检查更新」时，下载页的刷新按钮也会跟着禁用。
 */
const checkingBound = state.checkingBound
/** 最近一次批次结果（地图管理页的「上次检查」摘要读它）。 */
const outcome = state.outcome

/** 任一刷新活动：两个页面的按钮 loading / 禁用统一看它。 */
const anyRefreshing = state.anyRefreshing
const refreshingHint = computed<LevelSetRefreshingHint>(() => ({
  entryStateUnavailable: !demoActive.value && (entryStateUnavailable.value || state.preparingAllSources.value),
  maps: new Set(Object.keys(refreshing.value)),
  queued: new Set(Object.keys(queued.value)),
  sources: new Set(Object.keys(refreshingSources.value)),
  sourceOrder: sourceNodes.value.map(node => node.id),
  catalog: catalog.value,
}))

/**
 * 通知入口。
 *
 * `useNotify()` 依赖 `n-message-provider` 的注入，必须在组件 setup 里取，
 * 所以这里延后到第一次调用 `useMapSources()` 时初始化；之后复用同一个实例
 * （它的底层是全局 provider，不随发起组件销毁而失效）。
 */
let message: Notify | null = null

/** 写条目级标志（安装流程也会用它标记「正在安装」之外的刷新态）。 */
function setFlag(flags: typeof refreshing, id: string, value: boolean) {
  const next = { ...flags.value }
  if (value) next[id] = true
  else delete next[id]
  flags.value = next
}

/**
 * 读一次地图列表（后端缓存，只读不联网）。
 *
 * `force` 区分两种调用方：
 *   · 页面挂载时读 —— 源准备或全量刷新中跳过，避免旧缓存覆盖本轮进度投影。
 *   · 明确要求读取时允许 force；revision 仍拒绝期间已被新条目写回淘汰的快照。
 */
async function loadMaps(options: { force?: boolean } = {}) {
  if (demoActive.value || state.schedulingPaused.value) return
  if ((refreshingAll.value || state.preparingSources.value) && !options.force) return
  const ticket = state.generation.value
  const revision = ++mapsRevision
  loading.value = maps.value.length === 0
  try {
    const result = await api.maps()
    if (revision === mapsRevision && ticket === state.generation.value) {
      maps.value = result
      mapsGeneration.value = ticket
    }
  } catch (reason) {
    if (revision === mapsRevision && ticket === state.generation.value) catalogEvidence.value = undefined
    message?.error(backendMessageOf(reason))
  } finally {
    loading.value = false
  }
}

/** Startup uses the same source → Release/update pipeline as full refresh,
 * with normal TTL caching. It runs once independently of page lifetimes. */
let startupState: 'idle' | 'running' | 'done' = 'idle'
export function requestMapSourcesStartupRefresh() {
  if (demoActive.value) return
  if (startupState !== 'idle') return
  startupState = 'running'
  void refreshAll()
    .finally(() => {
      loading.value = false
      startupState = 'done'
    })
}

async function syncDependencySnapshots() {
  if (demoActive.value) return
  await api.syncDependencySnapshots().catch(() => undefined)
}

/**
 * 逐个刷新一批地图的 Release，返回失败信息。
 *
 * 单个失败不阻断同批其它条目：一次刷几十张图时逐条弹错会把用户淹没，所以
 * 错误交回调用方合并上报（与 MOD 安装页的批量刷新同一套做法）。
 *
 * 结束后把线上依赖声明写回本地清单并重读列表：卡片状态与依赖表要立刻反映
 * 新缓存，否则用户刷完看到还是旧版本。
 */
/**
 * 地图域「刷一个条目」的全部回调：单条刷新与批量刷新共用这一份定义。
 *
 * 与仓库侧的 `repositoryReleaseSpec` 同构 —— 差别只有「请求哪个命令」
 * 和「写回哪个对象」，其余（标志、写回时机、并发、结果收集）都在
 * `releaseRefresh` / `refreshState` 里。
 */
function mapReleaseSpec(
  passId: string | undefined, force = false, catalogIsCurrent?: () => boolean,
  eligible?: (item: MapInfo) => boolean, catalog?: CatalogFallbackScope,
): ReleaseFetchSpec<MapInfo, MapInfo> {
  const scope = displayScope()
  // Catalog tasks already follow the accepted backend selection. A fallback may
  // update the frontend's provider while these per-card commands are in flight.
  const isCurrent = catalogIsCurrent ?? (() => scope === displayScope())
  const skipped = new Set<string>()
  const direct = new Map<string, MapInfo[]>()
  const detached = (item: MapInfo) => catalog?.proofs.has(item.id) && item.release_history_only
    && !maps.value.some(map => map.id === item.id)
  const canBrowse = (item: MapInfo, anchor: MapInfo) => {
    const current = knownMaps.value.get(anchor.id) ?? browseState.value?.anchors.get(anchor.id)
    if (!isCurrent() || demoActive.value || installing.value[item.id] || installing.value[anchor.id]
      || !current || !sameMapRefreshTarget(current, anchor)) return false
    const peers = maps.value.filter(map => map.id === item.id)
    // The proof can name a peer absent from the online catalog. A loaded row must agree with it.
    return !peers.length || (peers.length === 1 && peers[0].enabled !== false && sameMapRefreshTarget(peers[0], item))
  }
  return {
    fallbackCandidates: eligible && (async anchor => {
      // A provisional ordinary worker may fail before the catalog commits its peers.
      await catalog?.committed
      const proof = catalog?.proofs.get(anchor.id)
      if (proof && !sameMapRefreshTarget(proof.anchor, anchor)) return []
      const candidates = direct.get(anchor.id)
      // An ordinary worker can fail before the server can attach candidates to its error.
      return (candidates?.length ? candidates : proof?.candidates.filter(map => proof.candidate_ids.includes(map.id)) ?? [])
        .filter(map => canBrowse(map, anchor))
    }),
    fallbackApply: (item, snapshot, anchor) => !!canBrowse(item, anchor) && saveFallbackPage(item, snapshot, anchor),
    // Only the floating full-refresh button bypasses TTL; same-pass reads still coalesce.
    // Queued real jobs may reach the worker after the tutorial has started.
    fetch: (item, onPage, fallbackFrom) => {
      if (fallbackFrom) {
        if (!canBrowse(item, fallbackFrom)) return Promise.reject('source.repositoryConfigChanged')
        let pending = true
        return api.refreshMapReleases(item.id, force, passId, ({ map }) => {
          // Only this channel's live projection counts. Replayed history cannot win.
          if (pending && map && canBrowse(item, fallbackFrom) && saveFallbackPage(item, map, fallbackFrom)) onPage?.()
        }, fallbackFrom.id).finally(() => { pending = false })
      }
      if (!isCurrent() || demoActive.value || isDemoId(item.id) || (eligible && !eligible(item) && !detached(item))) {
        skipped.add(item.id)
        // A cancelled peer must not be recorded as a successful fallback.
        return eligible ? Promise.reject(new Error('source.repositoryConfigChanged')) : Promise.resolve(item)
      }
      if (detached(item)) {
        // The source command already tried this release-tags declaration in this pass.
        return Promise.reject({ message: item.last_error ?? 'mapSource.releaseMissing', release_source_failed: true })
      }
      let pending = true
      return api.refreshMapReleases(item.id, force, passId, ({ map, history }) => {
        const previous = maps.value.find(entry => entry.id === item.id)
        if (!pending || !isCurrent() || !previous || !sameMapRefreshTarget(previous, item)
          || (map && !sameMapRefreshTarget(previous, map))
          || (history && !sameMapRefreshTarget(previous, history))) return
        saveCardHistory(item.id, history)
        if (map) {
          patchMap(item.id, { ...map, catalog_release_ready: false })
          if (!map.release_history_only && (map.cached_releases.length || map.latest_release)) onPage?.()
        }
      }).catch(reason => {
        if (eligible && isReleaseSourceFailure(reason) && 'map_candidates' in reason && Array.isArray(reason.map_candidates)) {
          direct.set(item.id, reason.map_candidates)
        }
        throw reason
      }).finally(() => { pending = false })
    },
    /*
     * 成功写回只替换这一张图，不等整批结束重载列表：`latest_tag` 取自缓存的
     * 第一条，与后端 `map_to_info` 完全同一条规则（所以不必在前端另立判定）。
     */
    apply: (item, snapshot) => {
      if (!isCurrent() || skipped.has(item.id)
        || !maps.value.some(map => sameMapRefreshTarget(map, item))) return
      // The declaration, relationships and releases belong to one API snapshot.
      saveCardHistory(item.id)
      if (browseState.value?.pages.size) updateFallbackBrowse((_anchors, pages) => {
        for (const [id, { anchor }] of pages) if (anchor.id === item.id || id === item.id) pages.delete(id)
      })
      replaceMap(item.id, snapshot)
    },
    fail: (item, message) => {
      const previous = maps.value.find(map => map.id === item.id)
      if (!isCurrent() || skipped.has(item.id) || !previous || !sameMapRefreshTarget(previous, item)) return
      // Keep accepted page history ahead of the saved snapshot, but neither can authorize installation.
      const history = cardHistory.value?.scope === acceptedDisplayScope() ? cardHistory.value.maps.get(item.id) : undefined
      if (previous.cached_at != null && previous.cached_releases.length && (!history || !sameMapRefreshTarget(previous, history))) {
        saveCardHistory(item.id, browseOnlyMap(previous))
      }
      patchMap(item.id, {
        cached_releases: [],
        pending_catalog_commit: false,
        latest_release: null,
        latest_tag: null,
        latest_package_uploaded_at: null,
        cached_release_count: 0,
        cached_at: null,
        preview_installable_tags: undefined,
        catalog_release_ready: false,
        last_error: message,
      })
    },
    errorText: (_item, reason) => backendMessageOf(reason),
    waitForPreparation: !catalogIsCurrent,
  }
}

/**
 * 只替换列表里的一行（不动其它地图的引用）。
 *
 * `maps` 是页面共同使用的列表，每张 Release 返回后立即写回。批次结束仅同步
 * 依赖快照，避免整表回读覆盖无关分组或刚完成的条目。
 */
/** Wait only until this exact map has usable evidence, not for its whole list. */
async function waitForInstallRelease(
  item: MapInfo, ready: (map: MapInfo) => boolean, signal: AbortSignal,
): Promise<MapInfo> {
  const generation = state.generation.value
  const current = () => maps.value.find(map => sameMapRefreshTarget(map, item))
  const available = () => !signal.aborted && !state.schedulingPaused.value && state.generation.value === generation
  const initial = current()
  if (initial && available() && ready(initial)) return initial
  let stop: (() => void) | undefined
  let cancel: (() => void) | undefined
  try {
    return await Promise.race([
      new Promise<MapInfo>((resolve, reject) => {
        cancel = () => reject(new Error('download.cancelled'))
        signal.addEventListener('abort', cancel, { once: true })
        stop = watch(() => [available(), current()] as const, ([valid, latest]) => {
          if (!valid || !latest) reject(new Error('source.repositoryConfigChanged'))
          else if (ready(latest)) resolve(latest)
        }, { immediate: true, flush: 'sync' })
      }),
      refreshReleaseItem(state, item, { ...mapReleaseSpec(undefined), waitForPreparation: false },
        { key: item.provider, priority: true, signal }).then(error => {
        if (error) throw new Error(error)
        const latest = current()
        if (!available() || !latest) throw new Error('source.repositoryConfigChanged')
        if (!ready(latest)) throw new Error('mapSource.releaseMissing')
        return latest
      }),
    ])
  } finally {
    stop?.()
    if (cancel) signal.removeEventListener('abort', cancel)
  }
}

function replaceMap(mapId: string, snapshot: MapInfo) {
  const index = maps.value.findIndex(map => map.id === mapId)
  if (index < 0) return
  mapsRevision += 1
  const next = maps.value.slice()
  const current = next[index]
  const pendingCatalogCommit = !!current.pending_catalog_commit && !!snapshot.pending_catalog_commit
  next[index] = {
    ...snapshot,
    region_alternative: current.region_alternative || snapshot.region_alternative,
    pending_catalog_commit: pendingCatalogCommit,
    catalog_release_ready: pendingCatalogCommit && !snapshot.release_derived,
  }
  maps.value = next
}

function patchMap(mapId: string, patch: Partial<MapInfo>) {
  const index = maps.value.findIndex((map) => map.id === mapId)
  if (index < 0) return
  mapsRevision += 1
  const next = maps.value.slice()
  next[index] = { ...next[index], ...patch }
  maps.value = next
}

async function refreshReleases(
  list: MapInfo[],
  options: {
    force?: boolean
    trigger?: RefreshTrigger
    /** 已装地图的 id：排到队首，先出结论。 */
    priorityIds?: ReadonlySet<string>
    countUpdated?: () => number
    /**
     * 同一个用户动作的批次号：调用方已经生成了就透传（源树与 Release 必须
     * 同一批），单点刷新这类独立动作不传，由这里新生成一个。
     */
    passId?: string
    /** This action already expanded release-tags from its repository snapshot. */
    sourcePrepared?: boolean
    boundIds?: ReadonlySet<string>
    catalog?: CatalogFallbackScope
    isCurrent?: () => boolean
    deferFinalize?: boolean
  } = {},
): Promise<RefreshOutcome> {
  const ticket = state.generation.value
  const unavailable = () => demoActive.value || state.schedulingPaused.value || ticket !== state.generation.value
  const skipped = (): RefreshOutcome => ({ trigger: options.trigger ?? 'partial', refreshed: 0, updated: 0, errors: [], finishedAt: Date.now() })
  if (unavailable()) return skipped()
  const developerIds = new Set(list.flatMap(map => map.source_id?.startsWith('dev-') ? [map.source_id] : []))
  if (developerIds.size) {
    const jobs = await Promise.allSettled([...developerIds].map(refreshDeveloperMap))
    return { trigger: options.trigger ?? 'partial', refreshed: jobs.filter(r => r.status === 'fulfilled').length,
      updated: 0, errors: jobs.flatMap(r => r.status === 'rejected' ? [backendMessageOf(r.reason)] : []), finishedAt: Date.now() }
  }
  if (options.passId === undefined && list.length && mapsGeneration.value !== ticket) {
    // A failed selection keeps the old cards visible. Recheck their exact declarations on retry.
    await loadMaps()
    if (unavailable() || mapsGeneration.value !== ticket) return skipped()
  }
  const priorityIds = options.priorityIds ?? new Set(
    useLevelSetScan().levelSets.value.flatMap(set => mapSourcesForInstalledMap(set, maps.value).map(map => map.id)),
  )
  const passId = options.passId ?? newPassId()
  const exact = options.trigger === 'bound' || options.boundIds !== undefined
  const detached = (item: MapInfo) => item.release_history_only && options.catalog?.proofs.has(item.id)
    && !maps.value.some(map => map.id === item.id)
  const available = list.flatMap(requested => {
    const item = exact ? requested : retryAnchor(requested)
    if (isDemoId(item.id) || installing.value[item.id]) return []
    if (exact) return !item.region_alternative || options.boundIds?.has(item.id) ? [item] : []
    if (detached(item)) return [item]
    const map = knownMaps.value.get(item.id)
    if (!map || !sameMapRefreshTarget(map, item)) return []
    if (map.region_alternative && (options.catalog || (options.trigger !== 'single'
      && !mapGroups.value.some(group => group.refreshOrder.includes(map))))) return []
    if (options.sourcePrepared && map.release_derived && !map.region_alternative) return [map]
    return isEligibleMapTarget(map, options.catalog) ? [map] : []
  })
  // The normal source pass has not refreshed the other region's release-tags tree.
  const wasPrepared = (map: MapInfo) => options.sourcePrepared && map.release_derived && !map.region_alternative && !detached(map)
  const prepared = available.filter(wasPrepared)
  const batch = {
    items: available.filter(map => !wasPrepared(map)),
    ...mapReleaseSpec(passId, options.force, options.isCurrent,
      exact ? undefined : item => !!onlineMapTarget(item, options.catalog), options.catalog),
    trigger: options.trigger ?? 'partial',
    prioritize: priorityIds && priorityIds.size
      ? (items: readonly MapInfo[]) => prioritizeByIds(items, priorityIds)
      : undefined,
    finalize: options.deferFinalize ? undefined : syncDependencySnapshots,
    countUpdated: options.countUpdated,
  }
  const result = await (exact
    ? runReleaseBatch<MapInfo, MapInfo>({ state, concurrencyKey: map => map.provider, ...batch })
    : fallback.runBatch(batch))
  return {
    ...result,
    refreshed: result.refreshed + prepared.length,
    errors: [...prepared.flatMap(map => map.last_error ? [backendMessageOf(map.last_error)] : []), ...result.errors],
  }
}

/** 一次「检查更新」的结果：刷新了多少张图、其中多少有新版、哪些失败。 */
export interface MapBoundRefreshSummary {
  /** 实际进入刷新队列的地图数（已跳过正在刷新/安装中的）。 */
  refreshed: number
  /** 刷新后判定为「有新版」的关卡集数。 */
  updated: number
  /** 失败文案，调用方逐条提示。 */
  errors: string[]
}

/** Load all map declarations first. Bundle entries project their versions from
 * the shared repository snapshot; ordinary single-map sources use the same API
 * refresh queue. Failed nodes stay empty and never roll successful siblings back. */
async function prepareMapSources(passId: string, options: {
  force?: boolean; sourceId?: string; preparedIds?: ShallowRef<ReadonlySet<string>>
  onOrdinaryMaps?: (maps: MapInfo[]) => void; preserveIds?: ReadonlySet<string>; onFailure?: () => void
  onCommitted?: (proofs: readonly MapReleaseFallback[], includes: (map: MapInfo) => boolean) => void
} = {}): Promise<string[]> {
  if (demoActive.value) return []
  const { force = false, sourceId, preparedIds } = options
  const ticket = state.generation.value
  const historyScope = displayScope()
  mapsRevision += 1
  const branch = sourceId && sourceId !== 'official-map-index' ? sourceId : undefined
  const previous = maps.value
  const previousNodes = sourceTree.nodes.value
  const previousNodesById = new Map(previousNodes.map(node => [node.id, node]))
  const previousGeneration = mapsGeneration.value
  const savedOrdinary = new Map(previousGeneration === ticket ? previous
    .filter(map => !map.release_derived && map.cached_at != null && map.cached_releases.length)
    .map(map => [map.id, map]) : [])
  let rootReady = !!branch
  let acceptProgress = true
  let catalogCommitted = false
  const scope = branch ? sourceTree.descendants(branch) : undefined
  if (!branch) catalogEvidence.value = undefined
  else if (branch && scope) {
    const proof = catalogEvidence.value
    // A failed refresh may already have removed descendants from the tree.
    // Retire their old evidence now, while the previous scope is still known.
    if (proof?.generation === ticket) catalogEvidence.value = {
      ...proof,
      excluded: proof.excluded.filter(entry => !scope.has(entry.source_id)),
      unverifiedBranches: new Set([...proof.unverifiedBranches, branch]),
    }
  }
  const isCurrent = () => ticket === state.generation.value && !state.schedulingPaused.value && !demoActive.value
  const applyNodes = (nodes: SourceNode[]) => {
    if (branch && scope) {
      for (const id of sourceDescendantIds(nodes, branch)) scope.add(id)
      sourceTree.replace(replaceScopedItems(sourceTree.nodes.value, nodes, node => scope.has(node.id)))
    } else sourceTree.replace(nodes)
  }
  const applyHistory = ({ maps: declared, history_maps: incoming = [], history_source_ids, nodes, data_provider }: MapTreeProgress, settled = false) => {
    // The accepted source tree may have fallen back before reloadConfig learns its provider.
    const receivedScope = displayScope(data_provider)
    if (receivedScope === historyScope && savedOrdinary.size) {
      // A provisional declaration can otherwise lose its saved version before its Release request starts.
      const histories = cardHistory.value?.scope === receivedScope ? cardHistory.value.maps : undefined
      let retained: Map<string, MapInfo> | undefined
      for (const map of declared) {
        const saved = savedOrdinary.get(map.id)
        const history = histories?.get(map.id)
        if (!saved || map.enabled === false || map.release_derived || (!map.pending_catalog_commit && !map.last_error)
          || map.cached_releases.length || (scope && (!map.source_id || !scope.has(map.source_id)))
          || !sameMapRefreshTarget(saved, map) || (history && sameMapRefreshTarget(history, map))) continue
        ;(retained ??= new Map(histories)).set(map.id, browseOnlyMap(saved))
      }
      if (retained) cardHistory.value = { scope: receivedScope, maps: retained }
    }
    const known = sourceHistory.value?.scope === receivedScope ? sourceHistory.value.maps : []
    const statuses = new Map(nodes.map(node => [node.id, node]))
    const next: MapInfo[] = incoming.map(map => ({ ...map, last_error: statuses.get(map.source_id ?? '')?.error ?? map.last_error }))
    if (!settled) {
      const represented = new Set(history_source_ids ?? incoming.map(map => map.source_id))
      const ids = new Set(next.map(map => map.id))
      const old = previousGeneration === ticket && receivedScope === historyScope ? [...known, ...previous] : known
      for (const map of old) {
        const node = statuses.get(map.source_id ?? '')
        const before = previousNodesById.get(map.source_id ?? '')
        if (!map.release_derived || represented.has(map.source_id) || ids.has(map.id)
          || (node?.status !== 'loading' && node?.status !== 'pending') || (before && before.url !== node.url)) continue
        ids.add(map.id)
        next.push({ ...map, release_history_only: true, preview_installable_tags: undefined, cached_at: null })
      }
    }
    sourceHistory.value = {
      scope: receivedScope,
      fromScope: historyScope,
      maps: scope ? replaceScopedItems(known, next, map => !!map.source_id && scope.has(map.source_id)) : next,
    }
  }
  const commitCatalog = (excluded: MapCatalogIdentity[]) => {
    if (!scope) {
      catalogEvidence.value = { generation: ticket, excluded, unverifiedBranches: new Set() }
    } else {
      const proof = catalogEvidence.value
      if (proof?.generation !== ticket) return
      catalogEvidence.value = {
        generation: ticket,
        excluded: replaceScopedItems(proof.excluded, excluded, entry => scope.has(entry.source_id)),
        unverifiedBranches: new Set([...proof.unverifiedBranches].filter(id => !scope.has(id))),
      }
    }
  }
  const apply = (incoming: MapInfo[]) => {
    mapsRevision += 1
    const keepFresh = (items: MapInfo[]) => {
      if (!options.preserveIds?.size) return items
      const fresh = new Map(maps.value.filter(map => options.preserveIds!.has(map.id)).map(map => [map.id, map]))
      return items.map(map => {
        const current = fresh.get(map.id)
        if (!current || !sameMapRefreshTarget(current, map)) return map
        return catalogCommitted ? { ...current, pending_catalog_commit: false, catalog_release_ready: false } : current
      })
    }
    if (scope) maps.value = keepFresh(replaceScopedItems(maps.value, incoming, map => !!map.source_id && scope.has(map.source_id)))
    else {
      maps.value = keepFresh(incoming)
      mapsGeneration.value = ticket
    }
    if (preparedIds) preparedIds.value = new Set(incoming
      .filter(map => !scope || !!map.source_id && scope.has(map.source_id)).map(map => map.id))
  }
  const discard = () => {
    acceptProgress = false
    if ((!rootReady && !sourceId) || catalogCommitted) return
    mapsRevision += 1
    maps.value = previous
    mapsGeneration.value = previousGeneration
    sourceTree.replace(previousNodes)
  }
  discardMapPreview = discard
  try {
    if (sourceId) {
      const removed = sourceTree.begin(sourceId)
      maps.value = maps.value.filter(map => !map.source_id || !removed.has(map.source_id))
    }
    const result = await api.refreshMapSources(passId, force, progress => {
      if (!acceptProgress || !isCurrent()) return
      mapsRevision += 1
      if (!branch) {
        const root = progress.nodes.find(node => !node.parent_id)
        rootReady ||= root?.status === 'ready'
        if (!rootReady) {
          // Main-file failure preserves the previous tree and cards. Its own
          // pending/error declaration is still visible and retryable.
          if (root) sourceTree.replace(replaceScopedItems(sourceTree.nodes.value, [root], node => node.id === root.id))
          return
        }
      }
      applyNodes(progress.nodes)
      apply(progress.maps)
      applyHistory(progress)
      options.onOrdinaryMaps?.(progress.maps.filter(map => !map.release_derived
        && (!scope || !!map.source_id && scope.has(map.source_id))))
    }, sourceId)
    acceptProgress = false
    if (!isCurrent()) return []
    // Apply nodes before selecting maps: a branch can declare new children
    // even if its last Channel message has not arrived yet.
    applyNodes(result.nodes)
    catalogCommitted = true
    apply(result.maps)
    applyHistory(result, true)
    commitCatalog(result.excluded_map_identities)
    options.onCommitted?.(result.release_fallbacks ?? [], map => !scope || !!map.source_id && scope.has(map.source_id))
    return sourceTree.nodes.value.flatMap(node => node.error && (!scope || scope.has(node.id)) ? [backendMessageOf(node.error)] : [])
  } catch (reason) {
    acceptProgress = false
    if (!isCurrent()) return []
    // An IPC/save failure cannot leave the last uncommitted Channel cards actionable.
    options.onFailure?.()
    discard()
    if (preparedIds) preparedIds.value = new Set()
    return [backendMessageOf(reason)]
  } finally {
    acceptProgress = false
    if (discardMapPreview === discard) discardMapPreview = undefined
    // The MOD root gate may have changed the active provider before map loading.
    await useDashboard().reloadConfig({
      project: (current, received) => ticket === state.generation.value
        ? { ...current, data_provider: received.data_provider } : current,
    })
  }
}

async function refreshBoundMaps(options: { countUpdated?: () => number } = {}): Promise<MapBoundRefreshSummary> {
  if (demoActive.value || anyRefreshing.value) return { refreshed: 0, updated: 0, errors: [] }
  // Capture installed identities before refreshing declarations, including maps whose source disappeared.
  const installed = useLevelSetScan().levelSets.value
  const result = await refreshMapCatalog({
    trigger: 'bound',
    selects: map => installed.some(set => mapSourcesForInstalledMap(set, [map]).length > 0),
    boundIds: new Set(installed.flatMap(set => !set.error && set.installed_repository_id ? [set.installed_repository_id] : [])),
    countUpdated: options.countUpdated,
  })
  return { refreshed: result.refreshed, updated: result.updated, errors: result.errors }
}

/** Explicit lookup only. A provider change or a more recent catalog write wins. */
async function discoverSources(map: MapInfo) {
  if (demoActive.value || isDemoId(map.id) || !map.source_id || map.source_id.startsWith('dev-')
    || map.release_history_only || !map.enabled || anyRefreshing.value || installing.value[map.id]) return
  const ticket = state.generation.value
  const revision = ++mapsRevision
  const current = () => ticket === state.generation.value && revision === mapsRevision && !demoActive.value
  await state.runSource(map.source_id, async () => {
    try {
      const previous = new Set(maps.value.filter(item => item.region_alternative).map(item => item.id))
      const result = await api.discoverMapSources(map.id, newPassId())
      if (current()) {
        maps.value = result
        mapsGeneration.value = ticket
        if (!result.some(item => item.region_alternative && !previous.has(item.id))) {
          message?.info(translateBackendMessage('mapVersion.noNewSources'), { duration: 3500 })
        }
      }
    } catch (reason) {
      if (current()) message?.error(backendMessageOf(reason))
    }
    return []
  })
}

async function refreshSource(node: { id: string }, onlyIds?: ReadonlySet<string>) {
  if (demoActive.value || isDemoId(node.id) || anyRefreshing.value) return
  if (node.id.startsWith('dev-')) {
    await refreshDeveloperMap(node.id).catch(reason => message?.error(backendMessageOf(reason)))
    return
  }
  const result = await refreshMapCatalog({ trigger: 'partial', sourceId: node.id,
    selects: onlyIds ? map => onlyIds.has(map.id) : undefined })
  if (result.errors.length) message?.error(result.errors[0])
}

function refreshMapCatalog(options: {
  trigger: 'full' | 'bound' | 'partial'
  sourceId?: string
  selects?: (map: MapInfo) => boolean
  boundIds?: ReadonlySet<string>
  force?: boolean
  priorityIds?: ReadonlySet<string>
  countUpdated?: () => number
}): Promise<RefreshOutcome> {
  const { sourceId, selects = () => true, force, priorityIds, boundIds, trigger } = options
  const passId = newPassId()
  const preparedIds = shallowRef<ReadonlySet<string>>(new Set())
  const started = new Set<string>()
  const jobs: Promise<RefreshOutcome>[] = []
  const ticket = state.generation.value
  let sourceFailed = false
  const isCurrent = () => !sourceFailed && ticket === state.generation.value && !state.schedulingPaused.value && !demoActive.value
  let finishCommit = () => {}
  const catalog: CatalogFallbackScope | undefined = trigger === 'bound' ? undefined : {
    ids: preparedIds, isCurrent, proofs: new Map(), committed: new Promise(resolve => { finishCommit = resolve }),
  }
  const releaseOptions = { force, priorityIds, boundIds, trigger: 'single' as const, passId, deferFinalize: true, isCurrent, catalog }
  const prepare = () => prepareMapSources(passId, {
    sourceId, force, preparedIds, preserveIds: started,
    onOrdinaryMaps: incoming => {
      const fresh = incoming.filter(map => !map.region_alternative && !started.has(map.id) && selects(map))
      fresh.forEach(map => started.add(map.id))
      if (fresh.length) jobs.push(refreshReleases(fresh, releaseOptions))
    },
    onFailure: () => { sourceFailed = true },
    onCommitted: (proofs, includes) => {
      if (!catalog) return
      for (const proof of proofs) {
        if (includes(proof.anchor) && selects(proof.anchor) && proof.anchor.id === proof.map_id
          && proof.anchor.source_id === proof.source_id) catalog.proofs.set(proof.map_id, proof)
      }
      const present = new Set(maps.value.map(map => map.id))
      updateFallbackBrowse((anchors, pages) => {
        for (const [id, map] of anchors) if (includes(map)) anchors.delete(id)
        for (const [id, { anchor }] of pages) {
          if (includes(anchor) && !started.has(anchor.id) && !catalog.proofs.has(anchor.id)) pages.delete(id)
        }
        for (const proof of catalog.proofs.values()) if (!present.has(proof.map_id)) anchors.set(proof.map_id, proof.anchor)
      })
      finishCommit()
    },
  })
  if (catalog) catalogFallbackScope.value = catalog
  return runSourceReleaseRefresh({
    state,
    trigger,
    prepare: () => (sourceId ? state.runSource(sourceId, prepare) : prepare()).finally(finishCommit),
    refresh: async () => {
      const remainder = maps.value.filter(map => preparedIds.value.has(map.id) && !started.has(map.id) && selects(map))
      for (const id of catalog?.proofs.keys() ?? []) {
        const anchor = browseState.value?.anchors.get(id)
        if (anchor && !started.has(id)) remainder.push(anchor)
      }
      if (remainder.length) jobs.push(refreshReleases(remainder, { ...releaseOptions, sourcePrepared: true }))
      const outcomes = await Promise.all(jobs)
      if (isCurrent()) await syncDependencySnapshots()
      return {
        trigger,
        refreshed: isCurrent() ? outcomes.reduce((total, next) => total + next.refreshed, 0) : 0,
        updated: isCurrent() ? options.countUpdated?.() ?? 0 : 0,
        errors: isCurrent() ? outcomes.flatMap(next => next.errors) : [],
        finishedAt: Date.now(),
      }
    },
  }).finally(() => {
    if (catalogFallbackScope.value === catalog) catalogFallbackScope.value = undefined
  })
}

async function refreshAll(
  options: { countUpdated?: () => number; priorityIds?: ReadonlySet<string>; force?: boolean } = {},
) {
  if (demoActive.value || anyRefreshing.value) return
  state.setEntryStateUnavailable(true)
  const developerRefresh = options.force ? refreshDeveloperMaps() : undefined
  const result = await refreshMapCatalog({ ...options, trigger: 'full' })
  await developerRefresh
  result.errors.forEach((error) => message?.error(error))
}

const onlineMaps = computed(() => [...maps.value, ...developerMaps.value])
const displayMaps = computed(() => {
  const scope = acceptedDisplayScope()
  const display = onlineMapReleaseHistory(onlineMaps.value, sourceHistory.value?.scope === scope ? sourceHistory.value.maps : [],
    cardHistory.value?.scope === scope ? cardHistory.value.maps : new Map())
  const browse = browseState.value
  if (!browse) return display
  const byId = new Map(display.map(map => [map.id, map]))
  for (const [id, map] of browse.anchors) if (!byId.has(id)) byId.set(id, map)
  for (const [id, { anchor, page }] of browse.pages) {
    const currentAnchor = byId.get(anchor.id)
    const currentPeer = byId.get(id)
    if (currentAnchor && sameMapRefreshTarget(currentAnchor, anchor)
      && (!currentPeer || sameMapRefreshTarget(currentPeer, page))) byId.set(id, page)
  }
  return [...byId.values()]
})
const onlineSourceNodes = computed(() => [...sourceNodes.value, ...developerNodes.value])

export function useMapSources() {
  if (!message) message = useNotify()
  return {
    maps,
    onlineMaps,
    displayMaps,
    onlineSourceNodes,
    catalogCount,
    loading: computed(() => !demoActive.value && loading.value),
    sourceNodes,
    refreshing,
    queued,
    preparingSources: computed(() => !demoActive.value && state.preparingAllSources.value),
    refreshingSources,
    installing,
    refreshingAll: computed(() => !demoActive.value && refreshingAll.value),
    entryStateUnavailable,
    checkingBound: computed(() => !demoActive.value && checkingBound.value),
    anyRefreshing: computed(() => !demoActive.value && anyRefreshing.value), refreshingHint,
    outcome: computed(() => demoActive.value ? null : outcome.value),
    loadMaps,
    discoverSources,
    refreshAll,
    invalidateRefresh: () => {
      state.invalidate()
      discardMapPreview?.()
      sourceHistory.value = undefined
      cardHistory.value = undefined
      fallbackBrowse.value = undefined
    },
    whenIdle: state.whenIdle,
    refreshSource,
    retryAnchor,
    fallbackActive: (map: MapInfo) => fallback.active(retryAnchor(map)),
    fallbackSelection: fallback.selection, fallbackAttempt: fallback.pendingAttempt,
    refreshReleases,
    waitForInstallRelease,
    refreshBoundMaps,
    setFlag,
    syncDependencySnapshots,
  }
}
