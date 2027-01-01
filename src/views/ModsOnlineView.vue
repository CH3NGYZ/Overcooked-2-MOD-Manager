<script setup lang="ts">
import { useGameOperationGate } from '../composables/useGameOperationGate'
import { computed, onMounted, ref, shallowRef, watch } from 'vue'
import { NButton, NCollapse, NCollapseItem, NDrawer, NDrawerContent, NFloatButton, NSelect, NTag } from 'naive-ui'
import ContentState from '../components/ContentState.vue'
import { AddOutline, LinkOutline, RefreshOutline } from '@vicons/ionicons5'
import DeveloperSourceDialog from '../components/DeveloperSourceDialog.vue'
import { useDashboard } from '../composables/useDashboardStore'
import { prefetchAvatars } from '../avatars'
import { useNotify } from '../useNotify'
import { useModRepositoryRefresh } from '../composables/useModRepositoryRefresh'
import { modsForRepository, parseVersion, versionDisplay } from '../modStatus'
import { repositoryInstallAction, repositoryStatus, type InstallAction, type StatusTone } from '../statusTags'
import { useFocusHighlight, useLocalModLink } from '../crossLink'
import { dependencyTagFor, relationStatusesForSubject, type RelationStatus } from '../modRelations'
import { dependencyRowFromStatus, dependencyTagTitle, type DependencyRow } from '../dependencyRows'
import { useDependencyNavigation } from '../composables/useDependencyNavigation'
import { locale, pickI18n, t } from '../i18n'
import { packageReleaseBody } from '../packageReleaseNotes'
import { tagColorFor } from '../theme'
import { sourceMatchesRegion } from '../repositorySources'
import { modRepositoryIsAvailable } from '../repositoryAvailability'
import { markdownSummary } from '../markdown'
import ModRepositoryDetail from '../components/ModRepositoryDetail.vue'
import PageLoading from '../components/PageLoading.vue'
import HeaderIconAction from '../components/HeaderIconAction.vue'
import HeaderSearch from '../components/HeaderSearch.vue'
import HeaderStatusFilters from '../components/HeaderStatusFilters.vue'
import { useListVisibility } from '../composables/useListVisibility'
import InstallSourceTags from '../components/InstallSourceTags.vue'
import InstallSourceCard from '../components/InstallSourceCard.vue'
import { useModInstallFlow } from '../composables/useModInstallFlow'
import { useDependencyInstallGuide } from '../composables/useDependencyInstallGuide'
import { useFileDrop } from '../composables/useFileDrop'
import { takePendingDrop } from '../composables/useDropRouting'
import { useModRepositoryPreview } from '../composables/useModRepositoryPreview'
import OnlineCard, { type CardAction, type CardDependencyTag } from '../components/OnlineCard.vue'
import SourceGroupSlot from '../components/SourceGroupSlot.vue'
import SourceTitle from '../components/SourceTitle.vue'
import SourceDirectory from '../components/SourceDirectory.vue'
import OnlineSourceFeedback from '../components/OnlineSourceFeedback.vue'
import {
  useSourceGroupTree,
  type SourceGroupEntry,
  type SourceGroupLeaf,
  type SourceGroupOrder,
} from '../composables/useSourceGroupTree'
import type { ModRepository, RepositorySource } from '../types'
import { demoActive, withDemoConfig, withDemoMods, withDemoRepositories, withDemoSources } from '../tutorial/demo'
import { onlineModRelease, recentAccentMix, sortOnlineModsByTime } from '../onlineReleaseTime'
import { onlineModGroups } from '../onlineSourceGroups'
import { useOnlineSourceCards } from '../composables/useOnlineSourceCards'
import { useOnlineTimeClock } from '../composables/useOnlineTimeClock'
import { useOnlineSortMode } from '../composables/useOnlineSortMode'

const message = useNotify()
const onlineTime = useOnlineTimeClock()
const { blockModOperation: gameBlocked } = useGameOperationGate()
const { ensureLoaded, loading, config: realConfig, mods: realMods } = useDashboard()
const config = computed(() => withDemoConfig(realConfig.value))
const mods = computed(() => withDemoMods(realMods.value))

/** 刷新引擎是模块级单例：启动刷新与页面挂载解耦（教程门控脚手架仍在引擎里，当前无调用方）。 */
const engine = useModRepositoryRefresh()
/**
 * `anyRefreshing`：禁用按钮用（源文档阶段也算忙，避免重复触发）。
 * `repositoriesLoading`：只跟随全量操作，贯穿主文件、子源与 Release 队列。
 */
const { refreshing, queued, preparingSources, sourceRefreshing, anyRefreshing, repositoriesLoading } = engine
/** 状态标签跳转：点标签跳到 MOD 管理页，并高亮绑定该仓库的 MOD 卡片 3 秒。 */
const { linkToLocalMods } = useLocalModLink()
/**
 * 从 MOD 管理页跳回来时，高亮对应仓库卡片 3 秒并滚动到它。
 * `focus` 也用于**页内**跳转：点卡头的「缺依赖」标签时直接高亮依赖仓库，
 * 不需要绕一圈路由。
 */
const { highlightId, focus: focusRepository } = useFocusHighlight()
const installing = ref<Record<string, boolean>>({})
const developerMode = computed(() => !demoActive.value && realConfig.value?.developer?.enabled)
const developerSourcesOpen = ref(false)
const search = ref('')
const modSortMode = useOnlineSortMode('mods')
const modSortOptions = computed(() => [
  { label: t('modsOnline.sortByName'), value: 'name' },
  { label: t('modsOnline.sortByTime'), value: 'time' },
])
const detailRequest = shallowRef<{ id: string; tab: 'info' | 'install'; tag?: string }>()
const detailId = computed(() => detailRequest.value?.id)
const detailReady = shallowRef(false)
/** 手动来源先解析，再由全局整链方案确认与执行。 */
const {
  sourceOpen: installSourceOpen,
  sourceBusy: installSourceBusy,
  openSource: openInstallSource,
  handleSourceSelect: handleInstallSourceSelect,
  pickSourceFile: pickInstallSourceFile,
} = useModInstallFlow()

/**
 * 整窗拖放：拖 DLL / ZIP 进来等价于点「安装 MOD」。
 *
 * 拖放是窗口能力（见 `useFileDrop`），四个 MOD / 地图页面各自声明一次；
 * 来源卡片只负责显示高亮，不再自己挂监听 —— 以前监听挂在卡片里，能不能拖
 * 取决于「这页碰巧挂没挂那张卡片」。
 *
 * `useModInstallFlow` 与文件选择共用分类并转交地图包。
 */
const { dragActive } = useFileDrop({
  accept: ['dll', 'zip'],
  busy: () => demoActive.value || installSourceBusy.value,
  onDrop: path => { void handleInstallSourceSelect({ kind: 'local', value: path }, 'drop') },
})

/** 详情抽屉确认所选版本后进入整链安装预览。 */
const { previewModRepository } = useModRepositoryPreview({
  gameBlocked,
  onBusyChange: (repositoryId, busy) => {
    if (busy) installing.value[repositoryId] = true
    else delete installing.value[repositoryId]
  },
})


function openInstall() {
  openInstallSource()
}

const COMMUNITY_IDS = new Set(['github-community', 'gitee-community', 'gitcode-community'])

// 进入页面只复用现有数据，不触发刷新也不重新扫描；
// 刷新由手动按钮或安装器启动后的刷新链路触发。
onMounted(() => {
  if (demoActive.value) return
  void ensureLoaded()
  // 从地图页「去安装」跳过来：路径已暂存在模块里，直接接着走预览
  const pending = takePendingDrop('mod')
  if (pending) void handleInstallSourceSelect({ kind: 'local', value: pending }, 'routed')
})
watch(demoActive, active => { if (!active) void ensureLoaded() })

/**
 * 主按钮动作：刷新失败 → 刷新，否则安装 / 重装 / 更新。
 *
 * 刷新失败时仓库没有可用 Release，此时「安装」点下去只会提示先刷新，
 * 用户还得再找一个刷新入口。把同一个按钮换成「刷新」，
 * 用户对着同一个位置点一次就能重试。
 */
function installActionOf(repo: ModRepository): InstallAction | 'refresh' {
  if (statusOf(repo).key === 'refresh_failed' || needsReleases(repo)) return 'refresh'
  return repositoryInstallAction(statusOf(repo), repo)
}

const INSTALL_LABELS: Record<InstallAction | 'refresh', string> = {
  install: 'common.action.install',
  reinstall: 'common.action.reinstall',
  update: 'common.action.update',
  refresh: 'common.action.refresh',
}
function needsReleases(repo: ModRepository) {
  return repo.download_mode === 'release' && (repo.release_history_only
    || (!repo.cached_releases.length && groupOf(repo).members.length > 1))
}
function switchingSource(repo: ModRepository) {
  const { installed } = groupOf(repo)
  return !!installed.length && !installed.some(item => item.id === repo.id)
}
function installLabel(repo: ModRepository) {
  const action = installActionOf(repo)
  return action !== 'refresh' && switchingSource(repo) ? t('mapVersion.switchSource') : t(INSTALL_LABELS[action])
}



function openDetail(id: string, tab: 'info' | 'install' = 'info', tag?: string) {
  detailRequest.value = { id, tab, tag }
}

function pinDetailSource(tab: 'info' | 'install') {
  const request = detailRequest.value
  if (tab === 'install' && request?.tab === 'info') detailRequest.value = { ...request, tab }
}

function showFallbackDetail(id: string) {
  const request = detailRequest.value
  if (request?.tab === 'info' && !installing.value[request.id]) openDetail(id)
}

function runCardAction(repo: ModRepository) {
  if (installActionOf(repo) === 'refresh') {
    void refreshModRepository(repo)
    return
  }
  const { replacement, updateTag } = statusOf(repo)
  if (!replacement || updateTag) openDetail(repo.id, 'install', updateTag)
}

/** 卡片的主按钮（给共享卡片组件用）。 */
function cardAction(repo: ModRepository): CardAction {
  const kind = installActionOf(repo)
  const replacement = statusOf(repo).replacement
  return {
    kind,
    label: installLabel(repo),
    loading: !!installing.value[repo.id],
    disabled: kind === 'refresh' ? isRefreshing(repo) : isReleaseRefreshing(repo) || (!!replacement && !replacement.updateTag),
  }
}

/** 单仓刷新从当前展示的精确来源开始；只由引擎处理可用的备用来源。 */
async function refreshModRepository(repo: ModRepository) {
  // 单条刷新复用未到期缓存；只有整批刷新会强制重读。
  if (isRefreshing(repo) || installing.value[repo.id] || repo.download_mode === 'repository_file') return
  const error = await engine.refreshOne(repo, false, { online: true })
  if (error) message.error(error)
}

/** 该仓库是否有已安装的本地 MOD（决定状态标签能否跳到 MOD 管理）。 */
function localRepository(repo: ModRepository) {
  return switchingSource(repo) ? groupOf(repo).installed[0] : repo
}
function hasLocalInstall(repo: ModRepository) {
  return modsForRepository(mods.value, localRepository(repo)).length > 0
}

/** 点击状态标签：跳到 MOD 管理页并高亮绑定该仓库的 MOD 卡片。 */
function openInLocalMods(repo: ModRepository) {
  if (hasLocalInstall(repo)) linkToLocalMods(localRepository(repo).id)
}

const currentRegion = computed(() => config.value?.region)

/** 仅保留当前下载渠道适用的仓库。 */
/** 当前地区能独立显示的仓库。只有它们声明的同组仓库才可作为跨区选项。 */
/*
 * 教程期间这两个列表整体换成内置示例源（`withDemo*`）：教程讲的是固定的
 * 「源分组 → 卡片 → 详情」路径，真实配置为空、或首启连不上源时那几步没有
 * 东西可指。合并只发生在展示层（见 `tutorial/demo.ts` 的边界说明），教程
 * 一结束这两个 computed 当场回到真实数据。
 *
 * 源必须先换：`modRepositoryIsAvailable` 会查「所属源是否存在」，只换仓库不换源，
 * 示例卡片会被全部滤掉。
 */
const sources = computed<RepositorySource[]>(() =>
  withDemoSources(
    (demoActive.value ? config.value?.repository_sources ?? [] : engine.visibleSources.value).filter((source) => sourceMatchesRegion(source, currentRegion.value, config.value?.repository_sources)),
  ),
)
const repositories = computed<ModRepository[]>(() =>
  withDemoRepositories(
    (demoActive.value ? config.value?.repositories ?? [] : engine.visibleRepositories.value).filter((repo) =>
      modRepositoryIsAvailable(repo, sources.value, currentRegion.value, config.value?.platform),
    ),
  ),
)
const sourceGroups = computed(() => onlineModGroups(repositories.value.filter(repo => !isDuplicateOfOfficial(repo)),
  engine.onlineConfig.value, mods.value))
const candidates = computed(() => sourceGroups.value.flatMap(group => group.members))
const detailRepo = computed(() => candidates.value.find(repo => repo.id === detailId.value) ?? null)

// 两种排序共用卡片图标，按仓库列表批量预取并去重。
watch(repositories, (list) => { void prefetchAvatars(list) }, { immediate: true })

/** 社区仓库（github-community / gitee-community）不展示分组标题，全部按未分组处理。 */
function isCommunityRepo(repo: ModRepository) {
  return COMMUNITY_IDS.has(repo.source_id ?? '')
}

/**
 * 官方仓库源里已经包含的仓库，在社区源里要隐藏（同一 owner/repository 视为重复）。
 * 比较使用 provider + username + repository 的小写组合，避免大小写差异漏判。
 */
const officialRepoKeys = computed(() => {
  const keys = new Set<string>()
  for (const repo of repositories.value) {
    if (isCommunityRepo(repo)) continue
    keys.add(`${repo.provider}:${repo.username.toLowerCase()}/${repo.repository.toLowerCase()}`)
  }
  return keys
})
function repoKey(repo: ModRepository) {
  return `${repo.provider}:${repo.username.toLowerCase()}/${repo.repository.toLowerCase()}`
}
function isDuplicateOfOfficial(repo: ModRepository) {
  return isCommunityRepo(repo) && officialRepoKeys.value.has(repoKey(repo))
}


/* 多语言取值统一走 i18n 的 pickI18n（回收站、MOD 管理页也用它）。 */
function repoName(repo: ModRepository) {
  return pickI18n(repo.name_i18n, repo.name)
}
function repoGroup(repo: ModRepository) {
  return pickI18n(repo.group_i18n, repo.group || '') || t('dialogs.ungrouped')
}
/** 已确认的备用来源展示该版本的日志摘要；常规浏览保留简介。 */
function repoNote(repo: ModRepository) {
  const body = selectedFallback(repo.id)?.id === repo.id && onlineModRelease(repo)?.body
  return (body ? markdownSummary(packageReleaseBody(body, locale.value)) : '')
    || markdownSummary(pickI18n(repo.note_i18n, repo.note || ''))
}

/* ===== 关系提示（依赖 / 冲突） ===== */

/** 在线卡头也汇总本地副本；详情表才展示选中的在线版本。 */
function repoRelationTag(repo: ModRepository) {
  const localMods = mods.value
  const installed = modsForRepository(localMods, localRepository(repo)).filter(mod => !mod.is_dependency)
  return dependencyTagFor(installed.flatMap(mod => relationStatusesForSubject({ dll_file: mod.dll_file }, localMods)), installed.length > 0)
}

function dependencyRow(status: RelationStatus): DependencyRow {
  return dependencyRowFromStatus(status, { mods: mods.value, repositories: repositories.value,
    translate: t, pickName: pickI18n, jumpToRepository: true })
}

function cardDependency(repo: ModRepository): CardDependencyTag | null {
  const tag = repoRelationTag(repo)
  return tag ? { ...tag, title: dependencyTagTitle(dependencyRow(tag.dependency)) } : null
}

/**
 * 点击时重取当前 owner 的权威关系，交共享整链确认；普通仓库导航仍在页内高亮。
 */
function jumpToRelationRepository(repo: ModRepository) {
  dependencyNavigation.request(() => {
    const current = candidates.value.find(entry => entry.id === repo.id)
    const tag = current && repoRelationTag(current)
    return tag?.clickable ? dependencyRow(tag.dependency) : undefined
  })
}

function openDependencyJump(row: DependencyRow) {
  if (row.jump) focusRepository(row.jump.id)
}

const dependencyNavigation = useDependencyNavigation(openDependencyJump)

/* ===== 搜索 ===== */
const query = computed(() => search.value.trim().toLowerCase())
function matches(repo: ModRepository) {
  if (!query.value) return true
  const haystack = [
    repoName(repo),
    repo.name,
    ...Object.values(repo.name_i18n ?? {}),
    ...Object.values(repo.group_i18n ?? {}),
    repo.plugin_guid,
    repo.note,
    ...Object.values(repo.note_i18n ?? {}),
    repoGroup(repo),
    repo.group ?? '',
    repo.username,
    repo.repository,
    repo.provider,
  ].join(' ').toLowerCase()
  return haystack.includes(query.value)
}

const { selected, visible: searchedRepos, groupOf, selectSource, sourceChoice, followFocus, selectedFallback, followFallback } = useOnlineSourceCards(
  sourceGroups, matches, repoName, repo => onlineModRelease(repo)?.tag_name, engine.fallbackSelection, engine.fallbackAttempt,
)
followFallback(detailId, showFallbackDetail)
const statusByRepo = computed(() => new Map(selected.value.map(repo => [repo.id, repoStatus(repo)])))
const visibility = useListVisibility(query, {
  noData: () => t('tools.noMatchingRepositories'),
  noQueryMatch: () => t('tools.noMatchingRepositories'),
  noStatusMatch: () => t('common.noStatusMatch'),
})
const { activeStatus } = visibility
const { summary: statusSummary, matches: matchesStatus } = visibility.fromCardTags(selected, repo => {
  const dependency = repoRelationTag(repo)
  return dependency ? [statusOf(repo), dependency] : [statusOf(repo)]
})
const visibleRepositories = computed(() => searchedRepos.value.filter(matchesStatus))
const visibleCount = computed(() => visibleRepositories.value.length)
const emptyDescription = computed(() => visibility.emptyText(selected.value.length > 0, visibleCount.value))
const timeCards = computed(() => modSortMode.value === 'time' ? sortOnlineModsByTime(visibleRepositories.value, groupOf) : [])

/* ===== 分组树 ===== */

/*
 * 源 → 分类两级折叠（卡片是第三层，不是折叠节点）。
 *
 * 规则全部在 `useSourceGroupTree`：分桶键用原文而不是翻译名、顺序按源文档的
 * 声明顺序不排序、搜索时强制全展开。地图下载页用**同一份实现** —— 两页各写
 * 一套的结果已经出现过一次：一页按显示名排序，切个语言分组顺序就变了。
 *
 * 本页只负责把自己特有的两件事投影进去：源名来自 `repository_sources`
 * （地图页的源名挂在条目上），社区源不分类。
 */
const treeEntries = computed<SourceGroupEntry<ModRepository>[]>(() =>
  searchedRepos.value.map((repo) => ({
    sourceId: repo.source_id ?? '',
    // 源名在源列表上，交给下面的 order；条目这一级不重复翻译
    sourceLabel: '',
    group: groupOf(repo).anchor.group ?? '',
    groupLabel: repoGroup(groupOf(repo).anchor),
    item: repo,
  })),
)

/** 源顺序 = `config.repository_sources` 的持久化顺序（读取顺序 = 展示顺序）。 */
const sourceOrder = computed<SourceGroupOrder[]>(() => {
  const feedback = new Map((demoActive.value ? [] : engine.sourceNodes.value).map(node => [node.id, node]))
  return sources.value.filter(source => !COMMUNITY_IDS.has(source.id)).map((source) => ({
    id: source.id,
    label: pickI18n(source.nickname_i18n, source.nickname),
    note_i18n: source.note_i18n,
    parentId: source.parent_id, url: source.url,
    status: feedback.get(source.id)?.status,
    error: feedback.get(source.id)?.error,
  }))
})

const {
  tree,
  setOpenSources,
  setOpenGroups,
  sourcesExpanded,
  groupsExpanded,
  revealItem,
  itemsForRefresh,
} = useSourceGroupTree(
  () => treeEntries.value,
  () => ({
    order: sourceOrder.value,
    ungrouped: { id: '__none__', label: t('dialogs.uncategorizedRepositories') },
    /* 社区仓库统一视为未分组：单组、无分类标题，直接平铺卡片。 */
    flat: (sourceId: string) => COMMUNITY_IDS.has(sourceId),
  }),
  () => visibility.forceExpand.value,
  matchesStatus,
)

/*
 * 社区源固定放最下方（内部仍保持原有相对顺序）：它们未经官方索引校验，
 * 混在官方源中间等于把「作者声明的仓库」和「搜索结果」当成同一件事。
 */
const normalTree = computed(() => tree.value.filter((node) => !COMMUNITY_IDS.has(node.id)))
const communityTree = computed(() => tree.value.filter((node) => COMMUNITY_IDS.has(node.id)))
const hasCommunity = computed(() => communityTree.value.length > 0)

function revealRepository(repo: ModRepository) {
  search.value = ''
  activeStatus.value = null
  if (modSortMode.value === 'name') revealItem(item => item.id === repo.id)
}
followFocus(highlightId, revealRepository)

/** 普通 focus 只定位；依赖修复额外携带精确版本，准备现有详情抽屉。 */
const { target: installGuide, cancel: cancelInstallGuide } = useDependencyInstallGuide({
  repositories: () => candidates.value,
  loading: () => loading.value || repositoriesLoading.value,
  reveal: repo => {
    selectSource(repo.id)
    revealRepository(repo)
  },
  focus: focusRepository,
  open: id => {
    detailReady.value = !!detailRequest.value
    openDetail(id, 'install')
  },
  unavailable: () => message.warning(t('tools.dependencyTargetUnavailable')),
})
function closeDetail() {
  cancelInstallGuide()
  detailRequest.value = undefined
}

// Each mode marks only the first visible card for the tutorial.
const tutorialCardId = computed(() => modSortMode.value === 'time'
  ? timeCards.value[0]?.repo.id
  : tree.value.flatMap(node => node.groups.flatMap(group => group.items))[0]?.id)

/* ===== 动作 ===== */

function releaseHasPrereleaseBadge(release: { prerelease: boolean; apiPrerelease?: boolean | null; version?: string | null; tag_name?: string }) {
  if (release.apiPrerelease != null) return release.apiPrerelease
  const hasTagSuffix = !!parseVersion(release.tag_name || release.version)?.prereleaseLabel
  return release.prerelease && !hasTagSuffix
}

/**
 * tag 的预发布后缀与 API 的 prerelease 勾选是两种信息，分别展示。
 * `prerelease` 在旧缓存中可能已由版本后缀推导，因此仅在没有后缀时作为 API
 * 标记的兼容兜底；有 `apiPrerelease` 时它是唯一权威。
 */
function versionParts(repo: ModRepository) {
  const release = onlineModRelease(repo)
  if (!release) return { base: '—', marker: null as string | null, showPrereleaseBadge: false }
  const version = release.tag_name || release.version
  return versionDisplay(version, release.prerelease, releaseHasPrereleaseBadge(release))
}

/** 下载量：优先最新 Release 首个匹配资产的 download_count。 */
function downloadCount(repo: ModRepository) {
  const release = onlineModRelease(repo)
  if (!release) return null
  const total = release.assets.reduce((sum, asset) => sum + (asset.download_count ?? 0), 0)
  return total || null
}

/**
 * 卡片状态标签：统一走共享的 statusTags 模块（与 MOD 管理页同一套文案与配色）。
 * 已安装状态依据「已安装 MOD 的版本」与「仓库最新 Release 版本」比较。
 */
interface RepoStatus { key: string; tone: StatusTone; text: string; updateTag?: string; replacement?: { updateTag?: string } }
function repoStatus(repo: ModRepository): RepoStatus {
  if (switchingSource(repo) && !repo.last_error) {
    return { key: 'installed', tone: 'accent', text: 'modsLocal.installed' }
  }
  const trusted = repo.release_history_only
    ? config.value?.repositories.find(entry => entry.id === repo.id) : repo
  return repositoryStatus(trusted ?? { ...repo, cached_releases: [], release_prerelease_metadata: {} }, mods.value)
}

function statusOf(repo: ModRepository): RepoStatus {
  return statusByRepo.value.get(repo.id) ?? repoStatus(repo)
}

/**
 * 单个源的刷新按钮：先重拉该源文档（父源会连带刷新它声明的子源），
 * 再并行刷新刷新后属于这条源链的仓库。
 */
async function refreshSource(node: { id: string }) {
  const errors = await engine.refreshSource(node.id)
  errors.forEach((error) => message.error(error))
}

/**
 * 首次读取且没有树时才遮罩。手动刷新保留旧内容至主文件成功，再逐源
 * 重建标题和卡片，让用户直接看到数据到达；不遮住中间进度。
 */
const pageLoading = computed(() => loading.value && tree.value.length === 0)

/** 浮动按钮和源刷新详情共用同一个整源刷新入口。 */
async function refreshAll() {
  const errors = await engine.refreshEverything({ force: true })
  errors.forEach((error) => message.error(error))
}

/**
 * 分组刷新：只刷新本组内的仓库 Release，不重拉源文档、不影响其它组。
 * 源文档（分组 / 仓库列表的来源）不在这里动，避免只点一个分组就把整棵源树清空重载。
 */
async function refreshGroup(group: SourceGroupLeaf<ModRepository>) {
  if (groupRefreshing(group)) return
  const errors = await engine.refreshMany(itemsForRefresh(group))
  errors.forEach((error) => message.error(error))
}

/** 组内已有刷新任务时不重复发起。 */
function groupRefreshing(group: SourceGroupLeaf<ModRepository>) {
  return itemsForRefresh(group).some(isRefreshing)
}

function isReleaseRefreshing(repo: ModRepository): boolean {
  return !!refreshing.value[repo.id]
}

function isCardRefreshing(repo: ModRepository): boolean {
  return isReleaseRefreshing(repo) || engine.fallbackActive(repo)
}

function isRefreshing(repo: ModRepository): boolean {
  return preparingSources.value || isCardRefreshing(repo) || !!queued.value[repo.id]
    || !!repo.source_id && !!sourceRefreshing.value[repo.source_id]
}


/** 收起详情后展示包含根版本与全部影响的共享方案。 */
function installFromDetail(tag?: string, asset?: string) {
  const repo = detailRepo.value
  if (!repo || installing.value[repo.id] || isReleaseRefreshing(repo) || repo.release_history_only) return
  closeDetail()
  return previewModRepository(repo, tag, asset)
}

defineExpose({ refreshAll, visibleCount })
</script>

<template>
    <!-- 页头 h1 右侧：地区、当前实际数据来源 -->
    <Teleport to="#page-header-title-extra" defer>
      <InstallSourceTags />
      <HeaderStatusFilters :entries="statusSummary" :active="activeStatus" @toggle="visibility.toggleStatus" />
      <OnlineSourceFeedback v-if="modSortMode === 'time'" :nodes="tree"
        :loading="pageLoading || preparingSources || Object.values(sourceRefreshing).some(Boolean)"
        :disabled="anyRefreshing" @refresh="refreshSource" @refresh-all="refreshAll" />
    </Teleport>

    <!--
      开发者模式下，搜索与安装之间显示自定义源入口。
      「安装 MOD」固定在最右：它是本页最主要的动作入口。
      整源刷新由右下角浮动按钮承担，页头不再重复放一个按钮。
    -->
    <Teleport to="#page-header-actions" defer>
      <span class="header-count muted">{{ visibility.countLabel(visibleCount, selected.length) ?? t('modsOnline.repositories', { count: visibleCount }) }}</span>
      <NSelect v-model:value="modSortMode" size="small" :options="modSortOptions"
        :input-props="{ 'aria-label': t('modsOnline.sortBy') }" style="width: 116px" />
      <HeaderSearch v-model:value="search" data-tutorial="mods-online-search" />
      <HeaderIconAction v-if="developerMode" :label="t('source.modSources')" @click="developerSourcesOpen = true">
        <AddOutline width="16" height="16" aria-hidden="true" />
      </HeaderIconAction>
      <HeaderIconAction type="primary" :label="t('tools.installMod')" @click="openInstall">
        <LinkOutline width="16" height="16" aria-hidden="true" />
      </HeaderIconAction>
    </Teleport>

  <DeveloperSourceDialog v-if="developerMode" v-model:show="developerSourcesOpen" page="mods" />
  <PageLoading :show="modSortMode !== 'time' && pageLoading">
    <template #status>{{ t('modsOnline.readingRepositorySources') }}</template>
    <template v-if="tree.length">
      <div v-if="modSortMode === 'time'" class="online-time-list">
        <div class="online-card-grid">
          <OnlineCard v-for="{ repo, time } in timeCards" :key="groupOf(repo).key" :data-focus-id="repo.id"
            :data-tutorial="repo.id === tutorialCardId ? 'mods-online-card' : undefined"
            :source-choice="sourceChoice(repo)" @select-source="selectSource" @refresh-source="refreshModRepository(repo)"
            :provider="repo.provider" :owner="repo.username" :title="repoName(repo)" :custom-source="repo.source_id?.startsWith('dev-mod-')" :unverified-source="isCommunityRepo(repo)"
            :note="repoNote(repo) || repo.repository" :status-text="t(statusOf(repo).text)"
            :status-tone="statusOf(repo).tone" :status-clickable="hasLocalInstall(repo)"
            :status-title="hasLocalInstall(repo) ? t('modsOnline.viewInModManager') : undefined"
            :dependency="cardDependency(repo)" :version="versionParts(repo)" :refreshing="isCardRefreshing(repo)" :refresh-disabled="isRefreshing(repo)"
            :downloads="downloadCount(repo)" :action="cardAction(repo)" :error="repo.last_error"
            :active="detailId === repo.id" :focus-flash="highlightId === repo.id"
            :recent-highlight="recentAccentMix(time, onlineTime)"
            @open="openDetail(repo.id)" @status-click="openInLocalMods(repo)"
            @dependency-click="jumpToRelationRepository(repo)" @action="runCardAction(repo)" />
        </div>
      </div>
      <SourceDirectory v-else transparent-root="official-repository-index" :nodes="normalTree" :expanded="sourcesExpanded" :disabled="anyRefreshing"
        :busy="node => !!sourceRefreshing[node.id] || node.groups.some(groupRefreshing)"
        @refresh="refreshSource" @update:expanded="setOpenSources" v-slot="{ node }">
          <SourceGroupSlot :get-tree="() => tree" :source-id="node.id" v-slot="{ node }">
            <n-collapse :expanded-names="groupsExpanded" class="group-collapse"
              @update:expanded-names="setOpenGroups">
              <n-collapse-item v-for="group in node.groups" :key="group.key" :name="group.key">
                <template #header>
                  <SourceGroupSlot :get-tree="() => tree" :source-id="node.id" :group-key="group.key" v-slot="{ group }">
                    <div class="group-head">
                      <span>{{ group.label }}</span>
                      <n-tag size="tiny" :bordered="false">{{ group.items.length }}</n-tag>
                      <!-- 分组刷新：只刷新本组内的仓库，不影响其它组 -->
                      <n-button size="tiny" quaternary class="group-refresh"
                        :disabled="anyRefreshing || groupRefreshing(group)" @click.stop="refreshGroup(group)">
                        <template #icon><RefreshOutline width="12" height="12" /></template>
                      </n-button>
                    </div>
                  </SourceGroupSlot>
                </template>
                <SourceGroupSlot :get-tree="() => tree" :source-id="node.id" :group-key="group.key" v-slot="{ group }">
                  <div class="online-card-grid">
                    <OnlineCard v-for="repo in group.items" :key="groupOf(repo).key" :data-focus-id="repo.id"
                      :data-tutorial="repo.id === tutorialCardId ? 'mods-online-card' : undefined"
                      :source-choice="sourceChoice(repo)" @select-source="selectSource" @refresh-source="refreshModRepository(repo)"
                      :provider="repo.provider" :owner="repo.username" :title="repoName(repo)" :custom-source="repo.source_id?.startsWith('dev-mod-')"
                      :note="repoNote(repo) || repo.repository"
                      :status-text="t(statusOf(repo).text)" :status-tone="statusOf(repo).tone"
                      :status-clickable="hasLocalInstall(repo)"
                      :status-title="hasLocalInstall(repo) ? t('modsOnline.viewInModManager') : undefined"
                      :dependency="cardDependency(repo)"
                      :version="versionParts(repo)" :refreshing="isCardRefreshing(repo)" :refresh-disabled="isRefreshing(repo)"
                      :downloads="downloadCount(repo)"
                      :action="cardAction(repo)"
                      :error="repo.last_error" :active="detailId === repo.id"
                      :focus-flash="highlightId === repo.id"
                       :recent-highlight="recentAccentMix(groupOf(repo).time, onlineTime)"
                      @open="openDetail(repo.id)"
                      @status-click="openInLocalMods(repo)"
                      @dependency-click="jumpToRelationRepository(repo)"
                      @action="runCardAction(repo)" />
                  </div>
                </SourceGroupSlot>
              </n-collapse-item>
            </n-collapse>
          </SourceGroupSlot>
      </SourceDirectory>

      <!-- 社区仓库：与上方仓库源用分割线隔开，固定在最下方 -->
      <template v-if="modSortMode === 'name' && hasCommunity">
        <div class="community-divider">
          <span>{{ t('dialogs.communityRepositories') }}</span>
        </div>
        <n-collapse :expanded-names="sourcesExpanded" class="source-collapse"
          @update:expanded-names="setOpenSources">
          <n-collapse-item v-for="node in communityTree" :key="node.id" :name="node.id">
            <template #header>
              <SourceGroupSlot :get-tree="() => tree" :source-id="node.id" v-slot="{ node }">
                <div class="source-head">
                  <SourceTitle :label="node.label" :note-i18n="node.note_i18n" />
                  <!-- 社区来源未经官方索引校验，用严重级红色与「重复」同级提示 -->
                  <n-tag size="tiny" :bordered="false" class="state-tag"
                    :color="tagColorFor('critical')">{{ t('dialogs.unknownOrigin') }}</n-tag>
                  <n-tag size="tiny" :bordered="false" class="state-tag"
                    :color="tagColorFor('muted')">{{ node.count }}</n-tag>
                </div>
              </SourceGroupSlot>
            </template>
            <SourceGroupSlot :get-tree="() => tree" :source-id="node.id" v-slot="{ node }">
              <!-- 社区仓库不分组：直接平铺卡片，没有分类标题 -->
              <div class="online-card-grid">
                <OnlineCard v-for="repo in node.groups[0]?.items ?? []" :key="repo.id"
                  :data-focus-id="repo.id"
                  :data-tutorial="repo.id === tutorialCardId ? 'mods-online-card' : undefined"
                  :provider="repo.provider" :owner="repo.username" :title="repoName(repo)" :custom-source="repo.source_id?.startsWith('dev-mod-')"
                  :note="repoNote(repo) || repo.repository"
                  :status-text="t(statusOf(repo).text)" :status-tone="statusOf(repo).tone"
                  :status-clickable="hasLocalInstall(repo)"
                  :status-title="hasLocalInstall(repo) ? t('modsOnline.viewInModManager') : undefined"
                  :dependency="cardDependency(repo)"
                  :version="versionParts(repo)" :refreshing="isCardRefreshing(repo)" :refresh-disabled="isRefreshing(repo)"
                  :downloads="downloadCount(repo)"
                  :action="cardAction(repo)"
                  :error="repo.last_error" :active="detailId === repo.id"
                  :focus-flash="highlightId === repo.id"
                   :recent-highlight="recentAccentMix(groupOf(repo).time, onlineTime)"
                  @open="openDetail(repo.id)"
                  @status-click="openInLocalMods(repo)"
                  @dependency-click="jumpToRelationRepository(repo)"
                  @action="runCardAction(repo)" />
              </div>
              <div v-if="!node.count" class="community-empty muted">{{ t('tools.noCommunityRepositoriesInThisChannel') }}</div>
            </SourceGroupSlot>
          </n-collapse-item>
        </n-collapse>
      </template>
    </template>
    <ContentState v-if="!pageLoading && !visibleCount && (visibility.filtering.value || !tree.length)" :description="emptyDescription" />

  <!--
    整源刷新入口。
    - 禁用看 `anyRefreshing`：源文档阶段也算忙，防止重复点。
    - 动态反馈只显示在正在读取 Release 或尝试备用来源的卡片上。
  -->
  <n-float-button position="fixed" bottom="28" right="32" :disabled="anyRefreshing"
    :tooltip="t('tools.reloadSourceDocumentsThenRefreshRepositoriesInParallel')" @click="refreshAll">
    <RefreshOutline width="17" height="17" />
  </n-float-button>

  <!--
    安装前检查：依赖 / 冲突 / 兼容一次列清并执行。
    `finished` 携带「是否处理完毕」，前置流程据此决定是否继续装主包。
  -->

  </PageLoading>

  <!-- 点击卡片：从右侧滑出说明与下载安装面板 -->
  <n-drawer :show="!!detailRepo" width="min(720px, 100%)" placement="right"
    @after-enter="detailReady = true" @after-leave="detailReady = false"
    @update:show="(value: boolean) => { if (!value) closeDetail() }">
    <n-drawer-content v-if="detailRepo" :native-scrollbar="false" body-content-class="drawer-detail-body">
      <ModRepositoryDetail :key="detailRepo.id" :repo="detailRepo" :installing="!!installing[detailRepo.id]" :game-blocked="false"
        :mods="mods" :repositories="repositories" :install-guide="installGuide" :guide-ready="detailReady"
        :initial-tab="detailRequest?.tab" :initial-tag="detailRequest?.tag"
        @update:tab="pinDetailSource"
        :switching-source="switchingSource(detailRepo)" :refreshing="isRefreshing(detailRepo)"
        :release-refreshing="isReleaseRefreshing(detailRepo)"
        :needs-releases="needsReleases(detailRepo)" @refresh="refreshModRepository(detailRepo)"
        @close="closeDetail" @install="(tag?: string, asset?: string) => installFromDetail(tag, asset)" />
    </n-drawer-content>
  </n-drawer>

  <!--
    安装流程四段：来源选择 → 同身份冲突检查 → 详情预览 → 确认安装。
    「安装 MOD」按钮走来源选择；仓库卡片的「安装 / 重装 / 更新」
    先用 preview_only 下载解析，然后直接把预览交给同一个详情弹窗。
    解析出来若本地已有同身份的旧装项，先在检查弹窗里卸干净再进详情。
  -->
  <InstallSourceCard v-model:show="installSourceOpen" :busy="installSourceBusy"
    :drag-active="dragActive" :pick-file="pickInstallSourceFile"
    @select="handleInstallSourceSelect" />

</template>

<style scoped>
.source-collapse { width: 100%; }

.source-head {
  display: flex;
  align-items: center;
  gap: 9px;
  min-width: 0;
}
.source-head b { font-size: 14px; color: var(--oc2-text-1); }
.group-head {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  font-weight: 600;
  color: var(--oc2-accent);
}
/* 分组刷新按钮：紧跟分组名与数量，不占额外行高 */
.group-refresh {
  flex: 0 0 auto;
  color: var(--oc2-text-3);
}
.group-refresh:hover { color: var(--oc2-accent); }
.releases {
  padding-top: 8px;
  border-top: 1px dashed var(--oc2-row-line);
  display: grid;
  gap: 6px;
}
.release-row { display: flex; align-items: center; gap: 10px; }
.release-row .n-button { margin-left: auto; }

.community-divider {
  display: flex;
  align-items: center;
  gap: 12px;
  margin: 20px 0 12px;
  width: 100%;
  color: var(--oc2-text-3);
  font-size: 12px;
}
.community-divider::before,
.community-divider::after {
  content: '';
  flex: 1;
  height: 1px;
  background: var(--oc2-row-line);
}
.header-count { white-space: nowrap; flex: 0 0 auto; }

</style>
