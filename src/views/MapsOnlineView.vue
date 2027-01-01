<script setup lang="ts">
import { computed, onMounted, ref, shallowRef, watch } from 'vue'
import {
  NButton,
  NCollapse,
  NCollapseItem,
  NDrawer,
  NDrawerContent,
  NFloatButton,
  NSelect,
  NTable,
  NTag,
} from 'naive-ui'
import ContentState from '../components/ContentState.vue'
import { AddOutline, LinkOutline, RefreshOutline } from '@vicons/ionicons5'
import DeveloperSourceDialog from '../components/DeveloperSourceDialog.vue'
import { t, pickI18n, locale } from '../i18n'
import { packageReleaseBody } from '../packageReleaseNotes'
import { api } from '../services/tauri'
import { backendMessageOf } from '../locale/backend'
import { useNotify } from '../useNotify'
import PageLoading from '../components/PageLoading.vue'
import HeaderIconAction from '../components/HeaderIconAction.vue'
import HeaderSearch from '../components/HeaderSearch.vue'
import HeaderStatusFilters from '../components/HeaderStatusFilters.vue'
import { useListVisibility } from '../composables/useListVisibility'
import InstallSourceTags from '../components/InstallSourceTags.vue'
import { prefetchAvatars } from '../avatars'
import { useDashboard } from '../composables/useDashboardStore'
import { markdownSummary } from '../markdown'
import { modRepositoryIsAvailable } from '../repositoryAvailability'
import { useFocusHighlight, useLevelSetLink, useModRepositoryLink } from '../crossLink'
import { dependencyTagFor, type RelationStatus } from '../modRelations'
import { dependencyRowFromStatus, dependencyTagTitle } from '../dependencyRows'
import { useDependencyNavigation } from '../composables/useDependencyNavigation'
import {
  levelSetForMap,
  levelSetRelationStatuses,
} from '../levelSetStatus'
import { mapCardAction, mapCardActionLabel, mapCardStatus, mapCardVersion, mapCardSwitchTarget } from '../mapCardStatus'
import { matchesOnlineMap } from '../mapSearch'
import OnlineCard, { type CardAction, type CardDependencyTag } from '../components/OnlineCard.vue'
import SourceGroupSlot from '../components/SourceGroupSlot.vue'
import SourceDirectory from '../components/SourceDirectory.vue'
import OnlineSourceFeedback from '../components/OnlineSourceFeedback.vue'
import {
  useSourceGroupTree,
  type SourceGroupEntry,
  type SourceGroupLeaf,
  type SourceGroupSource,
} from '../composables/useSourceGroupTree'
import ReleaseDetailPanel from '../components/ReleaseDetailPanel.vue'
import type { DependencyRow } from '../components/DependencyTable.vue'
import InstallSourceCard from '../components/InstallSourceCard.vue'
import BusyOverlay from '../components/BusyOverlay.vue'
import { useFileDrop } from '../composables/useFileDrop'
import { takePendingDrop } from '../composables/useDropRouting'
import { useLevelSetImport } from '../composables/useLevelSetImport'
import { useLevelSetScan } from '../composables/useLevelSetScan'
import type { MapInfo, ModRepository } from '../types'
import { demoActive, withDemoConfig, withDemoGame, withDemoLevelSets, withDemoMaps, withDemoMapSourceNodes, withDemoMods } from '../tutorial/demo'
import { useMapReleaseDetail } from '../composables/useMapReleaseDetail'
import { sortMapTreeEntries } from '../mapSorting'
import { useOnlineSortMode } from '../composables/useOnlineSortMode'
import { compareMapVersionTimes, recentAccentMix } from '../onlineReleaseTime'
import { onlineMapGroups } from '../onlineSourceGroups'
import { useOnlineSourceCards } from '../composables/useOnlineSourceCards'
import { useOnlineTimeClock } from '../composables/useOnlineTimeClock'

/**
 * 地图安装页。
 *
 * ## 与 MOD 安装页的关系
 *
 * 这一页的结构是**照着 MOD 安装页复刻**的：同一个卡片组件（`OnlineCard.vue`）、
 * 同一套三层折叠树（源 → 分类 → 卡片，含每级计数与刷新）、同一套页头
 * （计数 → 搜索 → 安装）、同一套网格与按钮文案规则。用户在同一件事
 * （「把线上这张图装到本地」）上不该看到两套长相。
 *
 * 树本身的规则（分桶键、顺序、展开）只有一份实现：
 * `composables/useSourceGroupTree.ts`，本页只把自己特有的数据投影进去。
 *
 * | 卡片字段 | MOD 安装页来源 | 地图来源 |
 * |---|---|---|
 * | 状态 | 已装插件的 GUID + 版本（`repositoryStatus`） | 本地关卡集（`mapCardStatus`） |
 * | 依赖提示 | 插件依赖关系 | `required_frameworks` + Dashboard 的本地 MOD 列表 |
 * | 主按钮 | 安装 / 重装 / 更新 / 刷新 | 同一张动作表（`mapCardAction`） |
 *
 * ## 为什么状态要读本地关卡集
 *
 * 早先这里只按「有没有 Release」显示「可安装 / 未刷新」，与 MOD 安装页的
 * 「未安装 / 已安装 / 有更新 / 最新版」不是一回事，用户因此觉得两页不像。
 * 与地图管理和总览共用本地关卡集快照：每张卡都能回答「我装没装、要不要更新」。
 *
 * ## 依赖状态使用同一批后端评估
 *
 * 精确地图版本通过共享 store 登记 subject，Rust 批量返回 runtime/readiness。
 * 页面只投影状态，安装与修复均提交根请求到同一整链方案。
 *
 * ## 安装入口在安装页
 *
 * 和「安装 MOD」一样，「安装地图」属于安装页：线上地图的卡片按钮在卡片上，
 * 本地 ZIP / 拖入 / 直链走页头的「安装地图」来源卡片（与 MOD 两页是同一个
 * `InstallSourceCard`）。地图管理页只做管理，不放安装入口。
 *
 * ## 跳转是双向的（与 MOD 两页一致）
 *
 * - 「地图管理 → 地图下载」：管理页点状态标签跳到本页并高亮那张卡（锚点是
 *   地图 id，本页卡片带 `data-focus-id`，由 `useFocusHighlight` 定位）。
 * - 「地图下载 → 地图管理」：本页状态标签的语义是**本地已装状态**（已安装 /
 *   有更新 / 最新版），点它就该去看本地的实物 —— MOD 安装页的「最新版」标签
 *   同样是跳到 MOD 管理页（`modsOnline.viewInModManager`）。未安装的地图没有
 *   本地卡片可去，标签因此不可点（`status-clickable` 只在有绑定时为真）。
 *   目标页与锚点：`#/levels` + 对应关卡集卡片的 `focus-flash`。
 */
const message = useNotify()
const onlineTime = useOnlineTimeClock()
import { useMapSources } from '../composables/useMapSources'

const { mods: realMods, game: realGame, config: realConfig, ensureLoaded } = useDashboard()
const mods = computed(() => withDemoMods(realMods.value))
const game = computed(() => withDemoGame(realGame.value))
const config = computed(() => withDemoConfig(realConfig.value))
const { highlightId } = useFocusHighlight()
const { linkToLevelSets } = useLevelSetLink()
/** 缺依赖的落点：MOD 安装页里那张能补上依赖的仓库卡片（与 MOD 管理页一致）。 */
const { linkToModRepository } = useModRepositoryLink()

/*
 * 地图源数据与刷新状态都来自模块级单例（`useMapSources`）。
 * 放在模块作用域是为了「刷新中切走再切回来」时状态还在 —— 页面实例会被
 * 卸载重建，挂在页面上的 ref 熬不过一次切页。理由详见该 composable 的注释。
 *
 * `anyRefreshing` 也读单例而不是本页自己拼：地图管理页点「检查更新」时，
 * 本页的整源 / 分组刷新按钮必须一起禁用 —— 两页共用同一个刷新引擎，
 * 忙碌状态也只能有一个真相。
 */
const {
  displayMaps: realMaps, onlineMaps: trustedMaps, onlineSourceNodes: realSourceNodes,
  loading, refreshing, queued, preparingSources, refreshingSources, installing, refreshingAll, anyRefreshing,
  loadMaps, discoverSources, refreshAll, refreshSource, refreshReleases, retryAnchor, setFlag, fallbackActive, fallbackSelection, fallbackAttempt,
} = useMapSources()
/**
 * 教程期间地图列表整体换成内置示例数据（与 MOD 安装页同一套 `withDemo*`，
 * 理由见 `tutorial/demo.ts` 的文件头）：地图源要联网才有条目，首启连不上源
 * 时教程那几步没有卡片可指。
 *
 * 用 computed 包一层而不是改名到每个使用点：计数、搜索、分组树与详情抽屉
 * 全都读 `maps.value`，这里换掉数据源即可，展示逻辑一行不用动。
 */
const maps = computed<MapInfo[]>(() => withDemoMaps(realMaps.value))
const sourceNodes = computed(() => withDemoMapSourceNodes(realSourceNodes.value))
const { levelSets: realSets } = useLevelSetScan()
const sets = computed(() => withDemoLevelSets(realSets.value))
/**
 * 「安装地图」的暂存 → 确认 → 导入交给共享实现（地图管理页的拖放用的是同一份）。
 * 地图 ZIP 识别后进入全局整链确认。
 */
const {
  sourceOpen: installSourceOpen,
  importing, importSource, installRelease,
  zipProgress, zipProgressText,
} = useLevelSetImport()

/**
 * 整窗进度遮罩：来源卡片没打开时才用。
 *
 * 本页在线安装是主路径，它没有来源卡片 —— 下载由 `DownloadStrip` 显示，
 * 下载完的识别与写盘只能靠这里告诉用户「读到第几个 info / 写到第几张」；
 * 卡片打开时进度显示在卡片里，不叠两个转圈。
 */
const showZipOverlay = computed(
  () => importing.value && !!zipProgress.value && !installSourceOpen.value,
)
const detailRequest = shallowRef<{ id: string; tab: 'info' | 'install'; trusted?: boolean }>()
const detailId = computed(() => detailRequest.value?.id ?? null)

function openDetail(id: string, tab: 'info' | 'install' = 'info') {
  detailRequest.value = { id, tab, trusted: tab === 'install' }
}

function pinDetailSource(tab: 'info' | 'install') {
  const request = detailRequest.value
  if (tab === 'install' && request?.tab === 'info') {
    detailRequest.value = { ...request, tab, trusted: !maps.value.find(map => map.id === request.id)?.release_history_only }
  }
}

function showFallbackDetail(id: string) {
  const request = detailRequest.value
  if (request?.tab === 'info' && !installing.value[request.id]) openDetail(id)
}

function closeDetail() {
  detailRequest.value = undefined
}

/**
 * 游戏是否已探测。
 *
 * 没探测到游戏时 Dashboard 的 MOD 列表必然是空的，此时「缺框架」只是把
 * 「不知道」说成「缺」，所以在探测到游戏之前不显示依赖标签。
 */
const gameProbed = computed(() => !!game.value?.path)

/**
 * 可安装来源：与 MOD 安装页同一套「在当前地区真实存在」过滤。
 *
 * 地图的前置是框架（DIYLevel / Web Runtime），它们本身也是**在线 MOD 仓库**，
 * 所以缺框架时能像 MOD 的依赖一样被装上。传空数组会让「安装前检查」只显示
 * 一句「缺依赖」而没有可执行的步骤，用户还得自己去设置页找框架。
 */
const repositories = computed<ModRepository[]>(() =>
  (config.value?.repositories ?? []).filter((repo) =>
    modRepositoryIsAvailable(
      repo,
      config.value?.repository_sources,
      config.value?.region,
      config.value?.platform,
    )),
)

/* ===== 搜索 =====
 *
 * 与 MOD 安装页同一套：纯前端过滤，不触发任何网络请求，也不影响刷新状态。
 * 匹配范围包括卡片名称、分类、作者、关卡集和包内关卡名称、仓库坐标、备注。
 */
const developerMode = computed(() => !demoActive.value && realConfig.value?.developer?.enabled)
const developerSourcesOpen = ref(false)
const search = ref('')
const query = computed(() => search.value.trim())
const mapSortMode = useOnlineSortMode('maps')
const mapSortOptions = computed(() => [
  { label: t('levelSet.sortByName'), value: 'name' },
  { label: t('levelSet.sortByTime'), value: 'time' },
])
const sourceGroups = computed(() => onlineMapGroups(maps.value, sets.value))
const { selected, visible: searchedMaps, groupOf, selectSource, sourceChoice, followFocus, selectedFallback, followFallback } = useOnlineSourceCards(
  sourceGroups,
  map => !query.value || matchesOnlineMap(map, query.value, mapName(map))
    || mapSourceName(map).toLowerCase().includes(query.value.toLowerCase()),
  mapSourceName, map => map.latest_tag, fallbackSelection, fallbackAttempt,
)
followFallback(detailId, showFallbackDetail)
function mapSourceName(map: MapInfo) {
  return pickI18n(map.source_name_i18n, map.source_name ?? '') || mapName(map)
}

const statusByMap = computed(() => new Map(selected.value.map(map => [map.id, mapCardStatus(map, sets.value, maps.value)])))
const visibility = useListVisibility(query, {
  noData: () => t('levelSet.noMapSources'),
  noQueryMatch: () => t('levelSet.noMatchMaps'),
  noStatusMatch: () => t('common.noStatusMatch'),
})
const { activeStatus } = visibility
const { summary: statusSummary, matches: matchesStatus } = visibility.fromCardTags(selected, map => {
  const dependency = mapRelationTag(map)
  return dependency ? [statusOf(map), dependency] : [statusOf(map)]
})
const filteredMaps = computed(() => searchedMaps.value.filter(matchesStatus))
const visibleCount = computed(() => filteredMaps.value.length)
const emptyDescription = computed(() => visibility.emptyText(selected.value.length > 0, visibleCount.value))

/* ===== 源 → 分类 → 地图 =====
 *
 * 层级结构与 MOD 安装页完全对齐（同一个 `useSourceGroupTree`）：分桶键用
 * 原文不用翻译名，源顺序保留声明顺序；分类与地图按页头选择的方式排序。
 *
 * 本页特有的两件事由这里投影进去：
 *
 * - **源名挂在条目上**。地图源树在后端不落盘（源只是归类方式），所以每条
 *   地图自带 `source_id` + `source_name(_i18n)`（加载源树时写入并持久化），
 *   源顺序也就只能按条目首次出现的顺序读 —— 那正是源文档的声明顺序。
 * - 没有「社区源」这一层特例，所有源都正常显示分类标题。
 */
const treeEntries = computed<SourceGroupEntry<MapInfo>[]>(() => {
  const entries = searchedMaps.value.map(map => {
    const { anchor } = groupOf(map)
    return {
      sourceId: anchor.source_id ?? '',
      sourceLabel: pickI18n(anchor.source_name_i18n, anchor.source_name ?? ''),
      group: anchor.group ?? '',
      groupLabel: pickI18n(anchor.group_i18n, anchor.group ?? '') || t('common.other'),
      item: map,
    }
  })
  return mapSortMode.value === 'name' ? sortMapTreeEntries(entries, map => mapName(groupOf(map).anchor)) : entries
})

const { tree, setOpenSources, setOpenGroups, sourcesExpanded, groupsExpanded, revealItem, itemsForRefresh } = useSourceGroupTree(
  () => treeEntries.value,
  () => ({
    order: sourceNodes.value.map(node => ({ id: node.id, parentId: node.parent_id,
      label: pickI18n(node.label_i18n, node.label), note_i18n: node.note_i18n, url: node.url, status: node.status, error: node.error })),
    // Document declarations include pending and failed sources.
    ungrouped: { id: '__none__', label: t('levelSet.uncategorizedMapSource') },
  }),
  () => visibility.forceExpand.value,
  matchesStatus,
)

followFocus(highlightId, map => {
  search.value = ''
  activeStatus.value = null
  if (mapSortMode.value === 'name') revealItem(item => item.id === map.id)
})
const timeCards = computed(() => filteredMaps.value.map(map => ({
  map,
  time: groupOf(map).time,
})).sort((left, right) => compareMapVersionTimes(left.time, right.time)))


/**
 * 预取 owner 头像 —— 与 MOD 安装页同一条链路、同一份实现。
 *
 * 卡片的图标（`ProviderIcon`）只读 `avatars.ts` 的内存缓存，缓存
 * 由这里批量填充：`prefetchAvatars` 按 `provider:owner` 去重，后端再按 owner
 * 单飞 + 磁盘缓存（12 小时），所以同一 owner 只真正下载一次。地图的
 * `provider` / `username` 与仓库同形，不需要为地图另写一份预取。
 *
 * `immediate` + `onMounted` 双触发与 MOD 安装页同因：首次进页面时 `maps`
 * 还是空的，watch 不会触发；数据到了再触发一次，已有在途请求会复用。
 */
watch(maps, (list) => { void prefetchAvatars(list) }, { immediate: true })

onMounted(() => {
  if (demoActive.value) return
  /*
   * 依赖提示与安装前检查都读 Dashboard 的 MOD 列表，而 Dashboard 由页面
   * 自己按需加载。缺少这一步时直接进本页会判不出「依赖缺失」，安装前置检查
   * 也会漏掉已装的框架 —— 结论错在「看起来一切正常」这一侧。
   */
  void ensureLoaded()
  void loadMaps()
  void prefetchAvatars(maps.value)
  // 从 MOD 页「去安装」跳过来：路径已暂存在模块里，直接接着走导入
  const pending = takePendingDrop('map')
  if (pending) void importSource({ kind: 'local', value: pending }, 'routed')
})

watch(demoActive, active => {
  if (active) return
  void ensureLoaded()
  void loadMaps()
})

/** 展示名：多语言表 → 单语言镜像 → 仓库坐标。 */
function mapName(map: MapInfo): string {
  return pickI18n(map.name_i18n, map.name) || `${map.username}/${map.repository}`
}

/** Release 派生卡片和已确认的备用来源优先显示当前版本说明。 */
function mapNote(map: MapInfo): string {
  const body = (map.release_derived || selectedFallback(map.id)?.id === map.id) && map.latest_release?.body
  return (body ? markdownSummary(packageReleaseBody(body, locale.value)) : '')
    || markdownSummary(pickI18n(map.note_i18n, map.note ?? ''))
    || t('levelSet.mapNoNote')
}

function isReleaseRefreshing(map: MapInfo): boolean {
  return !!refreshing.value[map.id] || (!!map.pending_catalog_commit && !map.release_derived)
}

function isCardRefreshing(map: MapInfo): boolean {
  return isReleaseRefreshing(map) || fallbackActive(map)
}

function isRefreshing(map: MapInfo): boolean {
  return preparingSources.value || !!map.pending_catalog_commit || isCardRefreshing(map) || !!queued.value[map.id]
    || !!map.source_id && !!refreshingSources.value[map.source_id]
}

function isInstalling(map: MapInfo): boolean {
  return !!installing.value[map.id]
}

/**
 * 卡片状态：本地已装状态（与 MOD 安装页同款结论）。
 *
 * 判定细节在 `mapCardStatus.ts` 的纯函数里（Node 测试直接覆盖），这里只做
 * 翻译与着色 —— 页面不再自己拼状态字符串，避免两处规则漂移。
 */
function statusOf(map: MapInfo) {
  return statusByMap.value.get(map.id) ?? mapCardStatus(map, sets.value, maps.value)
}

/**
 * 本地是否已装这张图。
 *
 * 判据是「地图声明的关卡集身份能在本地找到」——同一个 `level_set_name +
 * level_set_name_zh + author`。只有存在本地副本时，卡片状态才会落到
 * 「已安装 / 有更新 / 最新版」，
 * 也才有本地卡片可以跳过去。
 */
function hasLocalMap(map: MapInfo): boolean {
  return !!levelSetForMap(map, sets.value)
}

/**
 * 状态标签点击 → 地图管理页并高亮那张关卡集卡。
 *
 * 与 MOD 安装页完全对齐：那边「最新版」标签点下去是 MOD 管理页
 * （`modsOnline.viewInModManager`），这里就是地图管理页。未安装的地图没有
 * 本地卡片可去，标签因此不可点（模板用 `status-clickable` 同步视觉）。
 */
function openInLevelSets(map: MapInfo) {
  const set = levelSetForMap(map, sets.value)
  if (set) linkToLevelSets(set.dir_name)
}

const {
  detailMap,
  detailRelease,
  detailVersions,
  detailDependencies,
  detailAssets,
  detailAsset,
  detailSelectedTag,
  detailSelectedAsset,
  detailReleaseTag,
  detailPrerelease,
  detailNote,
  detailName,
  detailPrimaryAction,
} = useMapReleaseDetail({
  maps: () => detailRequest.value?.trusted ? withDemoMaps(trustedMaps.value) : maps.value,
  detailId,
  mods,
  repositories,
  mapName,
  isInstalled: hasLocalMap,
})

/** 地图版本按 Release 标签原样展示；更新顺序由地图仓库历史提供。 */
function versionOf(map: MapInfo) {
  return mapCardVersion(map)
}

/** 下载量：与 MOD 卡片同一算法（最新 Release 全部资产之和）。 */
function downloadCount(map: MapInfo): number | null {
  const total =
    map.latest_release?.assets?.reduce((sum, asset) => sum + (asset.download_count ?? 0), 0) ?? 0
  return total || null
}

/**
 * 依赖提示标签。
 *
 * 已安装卡片读取本地图的权威评估；详情中选择的在线版本只影响详情依赖表。
 * 标签与 MOD 页共用展示及 repair 判定，点击后审阅完整变更方案。
 */
function mapRelationTag(map: MapInfo) {
  if (!gameProbed.value || map.release_history_only) return undefined
  const set = levelSetForMap(map, sets.value)
  return set && dependencyTagFor(levelSetRelationStatuses(set, withDemoMaps(trustedMaps.value), mods.value), true)
}

function dependencyRow(status: RelationStatus): DependencyRow {
  return dependencyRowFromStatus(status, { mods: mods.value, repositories: repositories.value,
    translate: t, pickName: pickI18n, jumpToRepository: true })
}

function dependencyOf(map: MapInfo): CardDependencyTag | null {
  const tag = mapRelationTag(map)
  return tag ? { ...tag, title: dependencyTagTitle(dependencyRow(tag.dependency)) } : null
}

/** 点击时重新读取当前本地图的依赖，再交共享整链确认。 */
function jumpToDependency(map: MapInfo) {
  dependencyNavigation.request(() => {
    const current = maps.value.find(entry => entry.id === map.id)
    const tag = current && mapRelationTag(current)
    return tag?.clickable ? dependencyRow(tag.dependency) : undefined
  })
}

/** 依赖表里可跳的行：同样落到那张仓库卡片上。 */
function openDependencyJump(row: DependencyRow) {
  if (!row.jump) return
  closeDetail()
  linkToModRepository(row.jump.id, row.jump.targetVersion)
}

const dependencyNavigation = useDependencyNavigation(openDependencyJump)

/**
 * 主按钮。
 *
 * 规则完全交给 `mapCardAction`（纯函数、有测试）：没有 Release 只能刷新，
 * 本地没装是安装，本地版本低是更新，已经装了是重装 —— 与 MOD 安装页一致。
 */
function actionOf(map: MapInfo): CardAction {
  const kind = mapCardAction(map, sets.value, maps.value)
  return {
    kind,
    label: t(mapCardActionLabel(map, sets.value, maps.value)),
    loading: isInstalling(map),
    disabled: isInstalling(map) || (kind === 'refresh' && isRefreshing(map)),
  }
}



/** 单图由用户明确触发，沿用引擎缓存；仅全量刷新强制重拉。 */
async function refresh(map: MapInfo) {
  if (isRefreshing(map) || isInstalling(map)) return
  const anchor = retryAnchor(map)
  if (anchor.release_history_only && anchor.release_derived && anchor.source_id) {
    await refreshSource({ id: anchor.source_id }, new Set([anchor.id]))
    return
  }
  const result = await refreshReleases([map], { trigger: 'single' })
  if (result.errors.length) message.error(result.errors[0])
}

/**
 * 下载并暂存选中的资产，再由共享整链确认依赖、替换与安装。
 * 是否需要关闭游戏由后端根据实际变更判断。
 *
 * `asset` 是详情页资产下拉里选中的文件名：不传时后端按 `asset_rules` 自动选，
 * 与 MOD 安装同一条规则。
 *
 * 落盘后卡片从共享快照得到最新安装状态。
 */
async function install(map: MapInfo, tag?: string, asset?: string) {
  if (isInstalling(map) || map.release_history_only) return
  const targetTag = tag ?? map.latest_tag ?? undefined
  setFlag(installing, map.id, true)
  try {
    await installRelease(map.id, targetTag, asset, () => t('levelSet.installDone', { name: mapName(map) }),
      mapCardSwitchTarget(map, sets.value))
  } catch (reason) {
    message.error(backendMessageOf(reason))
  } finally {
    setFlag(installing, map.id, false)
  }
}

/**
 * 整窗拖放：拖一个 ZIP 进来等价于在本页点「安装地图」。
 *
 * 拖放是窗口能力而不是某张卡片的属性（见 `useFileDrop`），所以地图管理页也
 * 能用同一条链路。`useLevelSetImport` 与文件选择共用分类并转交 MOD 包。
 */
const { dragActive } = useFileDrop({
  accept: ['zip', 'dll'],
  busy: () => demoActive.value || importing.value,
  onDrop: path => { void importSource({ kind: 'local', value: path }, 'drop') },
})

/** 详情抽屉里的安装：把当前选中的 tag 与资产一起传下去。 */
function installFromDetail(tag?: string, asset?: string) {
  const map = detailMap.value
  if (map) void install(map, tag, detailSelectedAsset.value ?? asset)
}

function refreshDetail() {
  const map = detailMap.value
  if (map) void refresh(map)
}

/** 主按钮点击：刷新保持原动作，其余先打开下载安装详情。 */
function runAction(map: MapInfo) {
  if (mapCardAction(map, sets.value, maps.value) === 'refresh') {
    void refresh(map)
    return
  }
  openDetail(map.id, 'install')
}

/** 分类里已有刷新或安装任务时不重复发起。 */
function groupRefreshing(group: SourceGroupLeaf<MapInfo>): boolean {
  return itemsForRefresh(group).some((map) => isRefreshing(map) || isInstalling(map))
}

/** 源内已有任务时不重复发起刷新。 */
function sourceRefreshing(node: SourceGroupSource<MapInfo>): boolean {
  if (refreshingSources.value[node.id]) return true
  return node.groups.some(groupRefreshing)
}


/**
 * 刷新一个分类下的全部 Release。
 *
 * 只刷本分类内的 Release，不重拉源树：源文档是分类与地图的来源，只点一个
 * 分类就把整棵源树清空重载没有意义。
 */
async function refreshGroup(group: SourceGroupLeaf<MapInfo>) {
  if (refreshingAll.value || groupRefreshing(group)) return
  const targets = itemsForRefresh(group)
  if (!targets.length) return
  const result = await refreshReleases(targets)
  if (result.errors.length) message.error(result.errors[0])
}


/**
 * 首次读取且没有树时才遮罩。手动刷新保留旧内容至主文件成功，之后逐源
 * 展示真实进度，不用整页遮罩盖住增量过程。
 */
const pageLoading = computed(() => loading.value && tree.value.length === 0)

</script>

<template>
  <Teleport to="#page-header-title-extra" defer>
    <InstallSourceTags />
    <HeaderStatusFilters :entries="statusSummary" :active="activeStatus" @toggle="visibility.toggleStatus" />
    <OnlineSourceFeedback v-if="mapSortMode === 'time'" :nodes="tree"
      :loading="pageLoading || preparingSources || Object.values(refreshingSources).some(Boolean)"
      :disabled="anyRefreshing" @refresh="refreshSource" @refresh-all="refreshAll({ force: true })" />
  </Teleport>

  <!--
    开发者模式下，搜索与安装之间显示自定义源入口。「安装地图」固定在最右。
    整源刷新由右下角浮动按钮承担，页头不再重复放一个按钮。
  -->
  <Teleport to="#page-header-actions" defer>
    <span class="header-count muted">{{ visibility.countLabel(visibleCount, selected.length) ?? `${visibleCount} ${t('levelSet.mapCount')}` }}</span>
    <NSelect v-model:value="mapSortMode" size="small" :options="mapSortOptions"
      :input-props="{ 'aria-label': t('levelSet.sortBy') }" style="width: 116px" />
    <HeaderSearch v-model:value="search" />
    <HeaderIconAction v-if="developerMode" :label="t('source.mapSources')" @click="developerSourcesOpen = true">
      <AddOutline width="16" height="16" aria-hidden="true" />
    </HeaderIconAction>
    <HeaderIconAction type="primary" :label="t('levelSet.installMap')" :loading="importing" :disabled="importing"
      @click="installSourceOpen = true">
      <LinkOutline width="16" height="16" aria-hidden="true" />
    </HeaderIconAction>
  </Teleport>

  <DeveloperSourceDialog v-if="developerMode" v-model:show="developerSourcesOpen" page="maps" />
  <PageLoading :show="mapSortMode !== 'time' && pageLoading">
    <template #status>{{ t('levelSet.readingMapSources') }}</template>
    <div v-if="tree.length && mapSortMode === 'time'" class="online-time-list" data-tutorial="maps-online-page">
      <div class="online-card-grid">
        <OnlineCard v-for="{ map, time } in timeCards" :key="groupOf(map).key" :data-focus-id="map.id"
          :source-choice="sourceChoice(map)" @select-source="selectSource" @refresh-source="refresh(map)"
          :can-discover="!demoActive && !!map.source_id && !map.source_id.startsWith('dev-')"
          :discovery-busy="anyRefreshing" @discover="discoverSources(map)"
          :provider="map.provider" :owner="map.username" :title="mapName(map)" :custom-source="map.source_id?.startsWith('dev-')" :note="mapNote(map)"
          :status-text="t(statusOf(map).text)" :status-tone="statusOf(map).tone"
          :status-clickable="hasLocalMap(map)" :status-title="t('mapVersion.sourceLatest', { version: map.latest_tag || '—' })"
          :dependency="dependencyOf(map)" :version="versionOf(map)" :version-label="t('mapVersion.sourceLatestLabel')"
          :refreshing="isCardRefreshing(map)" :refresh-disabled="isRefreshing(map)" :downloads="downloadCount(map)" :action="actionOf(map)"
          :error="map.last_error" :active="detailId === map.id" :focus-flash="highlightId === map.id"
          :recent-highlight="recentAccentMix(time, onlineTime)"
          @open="openDetail(map.id)" @status-click="openInLevelSets(map)"
          @dependency-click="jumpToDependency(map)" @action="runAction(map)" />
      </div>
    </div>
    <SourceDirectory v-else-if="tree.length" data-tutorial="maps-online-page" transparent-root="official-map-index" :nodes="tree" :expanded="sourcesExpanded" :disabled="anyRefreshing"
      :busy="sourceRefreshing" @refresh="refreshSource" @update:expanded="setOpenSources" v-slot="{ node }">
        <SourceGroupSlot :get-tree="() => tree" :source-id="node.id" v-slot="{ node }">
          <n-collapse :expanded-names="groupsExpanded" class="group-collapse"
            @update:expanded-names="setOpenGroups">
            <n-collapse-item v-for="group in node.groups" :key="group.key" :name="group.key">
              <template #header>
                <SourceGroupSlot :get-tree="() => tree" :source-id="node.id" :group-key="group.key" v-slot="{ group }">
                  <div class="group-head">
                    <span>{{ group.label }}</span>
                    <n-tag size="tiny" :bordered="false">{{ group.items.length }}</n-tag>
                    <!-- 分类刷新：只刷新本分类内的地图，不影响其它分类 -->
                    <n-button size="tiny" quaternary class="group-refresh"
                      :disabled="anyRefreshing || groupRefreshing(group)"
                      :title="t('common.action.refresh')" @click.stop="refreshGroup(group)">
                      <template #icon><RefreshOutline width="12" height="12" /></template>
                    </n-button>
                  </div>
                </SourceGroupSlot>
              </template>
              <SourceGroupSlot :get-tree="() => tree" :source-id="node.id" :group-key="group.key" v-slot="{ group }">
                <div class="online-card-grid">
                  <!-- 卡片就是 MOD 安装页那张：只把数据换成地图的 -->
                  <OnlineCard v-for="map in group.items" :key="groupOf(map).key" :data-focus-id="map.id"
                    :source-choice="sourceChoice(map)" @select-source="selectSource" @refresh-source="refresh(map)"
                    :can-discover="!demoActive && !!map.source_id && !map.source_id.startsWith('dev-')"
                    :discovery-busy="anyRefreshing" @discover="discoverSources(map)"
                    :provider="map.provider" :owner="map.username" :title="mapName(map)" :custom-source="map.source_id?.startsWith('dev-')"
                    :note="mapNote(map)"
                    :status-text="t(statusOf(map).text)" :status-tone="statusOf(map).tone"
                    :status-clickable="hasLocalMap(map)"
                    :status-title="t('mapVersion.sourceLatest', { version: map.latest_tag || '—' })"
                    :dependency="dependencyOf(map)"
                    :version="versionOf(map)" :version-label="t('mapVersion.sourceLatestLabel')" :refreshing="isCardRefreshing(map)" :refresh-disabled="isRefreshing(map)"
                    :downloads="downloadCount(map)"
                    :action="actionOf(map)"
                    :error="map.last_error"
                    :recent-highlight="recentAccentMix(groupOf(map).time, onlineTime)"
                    :active="detailId === map.id"
                    :focus-flash="highlightId === map.id"
                    @open="openDetail(map.id)"
                    @status-click="openInLevelSets(map)"
                    @dependency-click="jumpToDependency(map)"
                    @action="runAction(map)" />
                </div>
              </SourceGroupSlot>
            </n-collapse-item>
          </n-collapse>
        </SourceGroupSlot>
    </SourceDirectory>
    <ContentState v-if="!pageLoading && !visibleCount && (visibility.filtering.value || !tree.length)"
      :description="emptyDescription" :data-tutorial="tree.length ? undefined : 'maps-online-page'" />
  </PageLoading>

  <n-drawer :show="!!detailMap" width="min(720px, 100%)" placement="right"
    @update:show="(value: boolean) => { if (!value) closeDetail() }">
    <n-drawer-content v-if="detailMap" :native-scrollbar="false" body-content-class="drawer-detail-body">
      <ReleaseDetailPanel :key="detailMap.id" :title="detailName" :initial-tab="detailRequest?.tab"
        @update:tab="pinDetailSource"
        :note="detailNote"
        :note-empty-text="t('levelSet.mapNoNote')"
        :dependencies="detailDependencies"
        :versions="detailVersions" :version="detailSelectedTag"
        :binding-repository="detailMap.source_id?.startsWith('dev-local-') ? undefined : detailMap"
        :release-tag="detailReleaseTag"
        :prerelease="detailPrerelease" :release-notes="detailRelease?.body ?? ''"
        :assets="detailAssets" :asset-value="detailAsset?.name ?? null"
        :primary-action="detailPrimaryAction" allow-install-without-assets
        :install-label="mapCardSwitchTarget(detailMap, sets) ? t('mapVersion.switchSource') : undefined"
        :installing="isInstalling(detailMap)" :refreshing="isRefreshing(detailMap)"
        @update:version="(value: string) => { detailSelectedTag = value }"
        @update:asset="(value: string) => { detailSelectedAsset = value }"
        @dependency-jump="openDependencyJump"
        @install="installFromDetail" @refresh="refreshDetail" @close="closeDetail">
        <template #before-note>
          <n-table v-if="detailMap.level_names?.length" class="map-level-table" size="small" :single-line="false"
            :aria-label="t('levelPreview.name')">
            <thead>
              <tr>
                <th scope="col">{{ t('levelPreview.nameEnglish') }}</th>
                <th scope="col">{{ t('levelPreview.nameChinese') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="(level, index) in detailMap.level_names" :key="index">
                <td>{{ level.name || '—' }}</td>
                <td>{{ level.name_zh || '—' }}</td>
              </tr>
            </tbody>
          </n-table>
        </template>
      </ReleaseDetailPanel>
    </n-drawer-content>
  </n-drawer>

  <!--
    安装前检查：缺框架时先补装（与 MOD 安装页同一个弹窗与同一套执行顺序）
  -->


  <!--
    「安装地图」来源卡片：与 MOD 两页同一个组件（本地选择 / 拖放 / 直链），
    只是这里只收 ZIP、标题是「安装地图」。取到来源后统一经后端暂存再确认导入。
  -->
  <InstallSourceCard v-model:show="installSourceOpen" :accept="['zip']"
    :title="t('levelSet.installMap')" :busy="importing" :drag-active="dragActive"
    :read-progress-text="importing ? zipProgressText : ''"
    :pick-file="api.chooseLevelSetZip" @select="importSource" />

  <!--
    来源卡片没打开时的进度（本页主路径的在线安装、确认后的写盘阶段）：与卡片里
    那行文案同一份数据，避免两处各写一套「到第几个了」。
  -->
  <BusyOverlay :show="showZipOverlay" :status="zipProgressText" />

  <!--
    整源刷新入口，与 MOD 安装页同一个位置与观感。
    - 禁用看共享的 `anyRefreshing`（不再只看 `refreshingAll`）：地图管理页正在
      「检查更新」时同一批图也在刷，这时候再点整源刷新会并发两批请求、列表以
      后完成的那批为准 —— 用户看到的是「刷新完又变回去」。
    - 动态反馈只显示在正在读取 Release 或尝试备用来源的卡片上。
  -->
  <n-float-button position="fixed" bottom="28" right="32" :disabled="anyRefreshing"
    :tooltip="t('levelSet.refreshAllHint')" @click="refreshAll({ force: true })">
    <RefreshOutline width="17" height="17" />
  </n-float-button>
</template>

<style scoped>
.map-level-table {
  margin-bottom: 12px;
  overflow-wrap: anywhere;
}

/* 页头计数：与 MOD 安装页同一档字号/颜色（`muted` 在全局，这里补不换行） */
.header-count {
  flex: 0 0 auto;
  white-space: nowrap;
  font-size: 12.5px;
}


/*
 * 与 `ModsOnlineView.vue` 的 `.source-collapse` / `.source-head` /
 * `.group-head` / `.group-refresh` 保持
 * 同一份数值 —— 两页列表要看起来是同一个东西。卡片内部样式全在
 * `OnlineCard.vue`，这里只管列表骨架。
 */
.source-collapse {
  width: 100%;
}

.source-head {
  display: flex;
  align-items: center;
  gap: 9px;
  min-width: 0;
}

.source-head b {
  font-size: 14px;
  color: var(--oc2-text-1);
}

.group-head {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  font-weight: 600;
  color: var(--oc2-accent);
}

.group-refresh {
  flex: 0 0 auto;
  color: var(--oc2-text-3);
}

.group-refresh:hover {
  color: var(--oc2-accent);
}
</style>
