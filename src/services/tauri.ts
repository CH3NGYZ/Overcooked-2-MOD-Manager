import type { LevelPreview, LevelPreviewDetail } from '../types'
import type { ChangeRequest, ChangePlan, ChangeInstallNote, ChangePreparationOutcome, ChangePreparationProgress, EvaluationSnapshot, EvaluationSubject, ChangeExecutionOutcome, ChangeExecutionProgress } from '../modChanges/types'
import { ChangePreparationError } from '../modChanges/types'
import type { TransactionRecoveryEntry } from '../modChanges/transactionRecoveryTypes'
import type { AnnouncementSnapshot } from '../announcements/types'
import type { DiyMaintenancePreview, DiyRepairProgress, DiyRepairRequest, DiyRepairResult, DiySaveBackupResult } from '../diyMaintenanceTypes'
import type { LocalModSnapshot, ChefEditorOpen, ChefEditorSnapshot, ChefDraft, ChefValidation, ChefFilesChanged } from '../diychef/types'
import type { ChefPreviewScene } from '../diychef/preview/types'
import type { PublishProvider } from '../types'
import { Channel } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { open } from '@tauri-apps/plugin-dialog'
import { invoke } from './invoke'
// 只读当前界面语言（用于让后端选择仓库的本地化名称）；不引入任何 UI 依赖
import { locale } from '../i18n'
import type { Locale } from '../locale/types'
import type {
  StartupProbe,
  AppDistribution,
  AppUpdateCheckResult,
  AppUpdateInfo,
  BepInExInstallResult,
  DashboardSummary,
  InstalledMod,
  UpdateStatus,
  DependencySyncResult,
  DropSourceKind,
  DiyLevelInfo,
  DownloadProgress,
  GameInfo,
  ModConfigDocument,
  ModPreview,
  ModRecycleEntry,
  ModSourceKind,
  OperationResult,
  PermissionStatus,
  Provider,
  PublicConfig,
  ReleaseInfo,
  ModRepositoryReleaseSnapshot,
  ModRepositoryReleaseProgress,
  RepositoryReadme,
  RepositorySourceImportResult,
  LogFileEntry,
  LogKind,
  RustLog,
  DeveloperSource,
  SettingsPatch,
  UserRegion,
  TokenPatch,
  UninstallLocalModResult,
  LevelSetFlattenReport,
  LevelSetInfo,
  LevelCommonCleanupPreview,
  LevelCommonCleanupResult,
  LevelCompressionRecovery,
  LevelSetScanProgress,
  LevelSetCompressionProgress,
  LevelSetZipProgress,
  MapInfo,
  MapReleaseProgress,
  MapTreeProgress,
  PublishAsset,
  PublishAuthPoll,
  PublishAuthState,
  PublishSessionCheck,
  PublishAuthorization,
  PublishDeleteReleaseRequest,
  PublishRelease,
  PublishRepositoryList,
  PublishSaveRequest,
  PublishUploadRequest,
  PublishUploadProgress,
  PublishZipInspection,
  StagedMapSource,
} from '../types'

let gameStateRevision = 0
let latestGameState: GameInfo | undefined

async function readDashboard(): Promise<DashboardSummary> {
  const revision = gameStateRevision
  const dashboard = await invoke<DashboardSummary>('get_dashboard')
  // 概览读取期间保留较新的游戏事件快照，避免迟到响应覆盖。
  if (revision !== gameStateRevision && latestGameState) dashboard.game = latestGameState
  return dashboard
}

/**
 * v2 前端调用面：只封装新版 UI 实际使用的命令。
 * 教程、社区搜索、代理管理、导入导出、配置编辑器等 v1 功能已裁剪；
 * 后端命令仍全部注册，供后续版本按需恢复。
 */
export interface CacheUsage {
  bytes: number
  clearable: boolean
}

export interface PreferredIpStatus {
  generation: number
  configured: boolean
  canRestart?: boolean
  running: boolean
  completed: number
  total: number
  speeds: number[]
}

export const api = {
  evaluateModChanges: (subjects?: EvaluationSubject[]) => invoke<EvaluationSnapshot>('evaluate_mod_changes', { subjects }),
  previewModInstallNote: (repositoryId: string) => invoke<ChangeInstallNote | null>('preview_mod_install_note', { repositoryId }),
  planModChanges: (request: ChangeRequest) => invoke<ChangePlan>('plan_mod_changes', { request }),
  prepareModChanges: async (planId: string, onProgress?: (value: ChangePreparationProgress) => void) => {
    const onUpdate = new Channel<ChangePreparationProgress>()
    let active = true
    onUpdate.onmessage = value => { if (active) onProgress?.(value) }
    try {
      const outcome = await invoke<ChangePreparationOutcome>('prepare_mod_changes', { planId, onUpdate })
      // Channel JSON may use an asynchronous fetch. Publish the authoritative
      // final snapshot before the workflow leaves preparation or shows an error.
      onProgress?.(outcome.progress)
      if (outcome.error) throw new ChangePreparationError(outcome.error, outcome.manifestOverwrite)
      if (!outcome.plan) throw new Error('modChanges.notPrepared')
      return outcome.plan
    }
    finally { active = false }
  },
  executeModChanges: async (planId: string, onProgress: (value: ChangeExecutionProgress) => void, recoveryApproval?: string) => {
    const onUpdate = new Channel<ChangeExecutionProgress>()
    let active = true
    onUpdate.onmessage = value => { if (active && value.plan_id === planId) onProgress(value) }
    try {
      const { progress, ...result } = await invoke<ChangeExecutionOutcome>('execute_mod_changes', {
        planId, onUpdate, ...(recoveryApproval ? { recoveryApproval } : {}),
      })
      // As in preparation, the command owns its final snapshot; a late Channel
      // packet must never overwrite the actual outcome of the transaction.
      active = false
      if (progress?.plan_id === planId) onProgress(progress)
      return result
    }
    finally { active = false }
  },
  cancelModChanges: (planId: string) => invoke<void>('cancel_mod_changes', { planId }),
  modChangeRecoveries: () => invoke<TransactionRecoveryEntry[]>('get_mod_change_recoveries'),
  pauseModChangeRecovery: (transactionId: string, revision: string) =>
    invoke<TransactionRecoveryEntry[]>('pause_mod_change_recovery', { transactionId, revision }),
  retryModChangeRecovery: (transactionId: string, revision: string) =>
    invoke<TransactionRecoveryEntry[]>('retry_mod_change_recovery', { transactionId, revision }),
  abandonModChangeRecovery: (transactionId: string, revision: string, highRisk: boolean) =>
    invoke<TransactionRecoveryEntry[]>('abandon_mod_change_recovery', { transactionId, revision, highRisk }),
  dashboard: readDashboard,
  localMods: () => invoke<LocalModSnapshot>('get_local_mods'),
  diyChefOpen: (generation: number, targetId?: string) => invoke<ChefEditorOpen>('open_diychef_editor', { generation, targetId }),
  diyChefMigrate: (generation: number, targetId: string) => invoke<void>('migrate_diychef_resources', { generation, targetId }),
  diyChefInitialize: (sessionId: string, expectedRevision: string) => invoke<ChefEditorSnapshot>('initialize_diychef_config', { sessionId, expectedRevision }),
  diyChefValidate: (sessionId: string, draft: ChefDraft) => invoke<ChefValidation>('validate_diychef_draft', { sessionId, draft }),
  diyChefSave: (sessionId: string, draft: ChefDraft) => invoke<ChefEditorSnapshot>('save_diychef_config', { sessionId, draft }),
  diyChefDeleteResource: (sessionId: string, chefId: string) => invoke<ChefEditorSnapshot>('delete_diychef_resource', { sessionId, chefId }),
  diyChefPreview: (sessionId: string, chefId: string, hatId: string) => invoke<ChefPreviewScene>('get_diychef_preview', { sessionId, chefId, hatId }),
  diyChefPreviewAsset: (sessionId: string, assetId: string) => invoke<ArrayBuffer>('read_diychef_preview_asset', { sessionId, assetId }),
  diyChefFingerprint: (sessionId: string, chefId: string, hatId: string) => invoke<string>('get_diychef_preview_fingerprint', { sessionId, chefId, hatId }),
  /** Cached bytes contain one state byte (0 ready / 1 partial), then the PNG. */
  diyChefThumbnail: (key: string, png?: number[], partial?: boolean) => invoke<ArrayBuffer>('diychef_thumbnail_cache', { key, png, partial }),
  /** Clear generated chef scenes, native resources and disk PNGs; no path input. */
  clearDiyChefCache: () => invoke<number>('clear_diychef_cache'),
  rebindLocalMods: (installed: InstalledMod[]) => invoke<InstalledMod[]>('rebind_local_mods', { installed }),
  modUpdates: (installed: InstalledMod[]) => invoke<UpdateStatus[]>('get_mod_updates', { installed }),
  refreshUserRegion: () => invoke<string>('refresh_user_region'),
  probeStartupSource: () => invoke<StartupProbe>('probe_startup_source'),
  cancelStartupProbe: () => invoke<void>('cancel_startup_probe'),
  config: () => invoke<PublicConfig>('get_config'),
  listLogFiles: (kind: LogKind) => invoke<LogFileEntry[]>('list_log_files', { kind }),
  readLog: (kind: LogKind, id: string) => invoke<RustLog>('read_log', { kind, id }),
  clearLog: (kind: LogKind, id: string) => invoke<RustLog>('clear_log', { kind, id }),
  copyLogFile: (kind: LogKind, id: string) => invoke<void>('copy_log_file', { kind, id }),
  writeFrontendLog: (level: string, message: string) => invoke<void>('write_frontend_log', { level, message }),
  saveModNote: (dllFile: string, note: string) => invoke<OperationResult>('save_mod_note', { dllFile, note }),
  /** MOD 在 BepInEx/config 下的配置文件（含 revision 防覆盖）。 */
  readModConfig: (dllFile: string) => invoke<ModConfigDocument>('read_mod_config', { dllFile }),
  saveModConfig: (dllFile: string, revision: string, content: string) =>
    invoke<ModConfigDocument>('save_mod_config', { dllFile, revision, content }),
  /** BepInEx 框架自身的配置文件（`BepInEx/config/BepInEx.cfg`）。 */
  readBepInExConfig: () => invoke<ModConfigDocument>('read_bepinex_config'),
  saveBepInExConfig: (revision: string, content: string) =>
    invoke<ModConfigDocument>('save_bepinex_config', { revision, content }),
  uninstallLocalMod: (dllFile: string, allowUnmanaged = false, duplicateOnly?: boolean) => invoke<UninstallLocalModResult>('uninstall_local_mod', { dllFile, allowUnmanaged, duplicateOnly }),
  uninstallModDll: (dllFile: string, packageId: string) => invoke<OperationResult>('uninstall_mod_dll', { dllFile, packageId }),
  getModRecycleBin: () => invoke<ModRecycleEntry[]>('get_mod_recycle_bin'),
  restoreRecycledMod: (id: string) => invoke<OperationResult>('restore_recycled_mod', { id }),
  deleteRecycledMod: (id: string) => invoke<OperationResult>('delete_recycled_mod', { id }),
  /** 清空回收站：彻底删除全部记录。 */
  deleteAllRecycledMods: () => invoke<OperationResult>('delete_all_recycled_mods'),
  detectGame: () => invoke<GameInfo>('detect_game'),
  setGamePath: (path: string) => invoke<GameInfo>('set_game_path', { path }),
  resetGamePath: () => invoke<GameInfo>('reset_game_path'),
  refreshNetworkConfig: () => invoke<PublicConfig>('refresh_github_proxies'),
  saveSettings: (patch: SettingsPatch) => invoke<PublicConfig>('save_settings', { patch }),
  changeDeveloperSource: (source: DeveloperSource | null, removeId: string | null) =>
    invoke<PublicConfig>('change_developer_source', { source, removeId }),
  probeDeveloperSource: (source: DeveloperSource) =>
    invoke<{ count: number; name: string; latest: string }>('probe_developer_source', { source }),
  refreshDeveloperSource: (id: string) => invoke<MapInfo[]>('refresh_developer_source', { id }),
  chooseAssetDirectory: () => open({ multiple: false, directory: true }),
  watchDeveloperAssets: (callback: (ids: string[]) => void) =>
    listen<string[]>('developer-assets-changed', event => callback(event.payload)),
  /** 保存 / 清除 API 个人 Token（非空字符串覆盖，空字符串保持不变）。 */
  saveTokens: (patch: TokenPatch) => invoke<PublicConfig>('save_tokens', { patch }),
  /**
   * 刷新单个仓库的 Release 列表。
   *
   * 后端对 Release 列表有 5 分钟缓存：批量刷新、自动刷新、切页回来都直接
   * 读缓存，不再逐仓打 API。只有右下角整批刷新才传 `force: true`；
   * 卡片、分组、源级与检查更新入口均复用五分钟快照。
   */
  refreshModRepository: async (
    repositoryId: string,
    force = false,
    onProgress?: (value: ModRepositoryReleaseProgress) => void,
  ) => {
    const onUpdate = new Channel<ModRepositoryReleaseProgress>()
    if (onProgress) onUpdate.onmessage = onProgress
    return invoke<ModRepositoryReleaseSnapshot>('refresh_mod_repository', { repositoryId, force, onUpdate })
  },
  /**
   * 把线上依赖声明同步进本地清单（MOD 安装清单 + 地图依赖清单）。
   *
   * 依赖只写在仓库源文档里，源下线或文档改版后本地就查不到了；所以安装时
   * 固化一份，每次刷新完再按线上声明重写一遍 —— 在线与本地不一致时以在线
   * 为准。返回实际改写的条数（0 = 本来就一致）。
   */
  syncDependencySnapshots: () => invoke<DependencySyncResult>('sync_dependency_snapshots'),
  /** 应用源文档；官方源复用整包，仅显式全量刷新重新获取源码ZIP。 */
  importRepositorySource: (sourceId: string, sourceUrl: string, builtinFallback = false, force = false) =>
    invoke<RepositorySourceImportResult>('import_repository_source', { sourceId, sourceUrl, builtinFallback, force }),
  /**
   * 刷新前清空这些源（含后代）下的仓库与子源缓存，返回清理后的配置。
   *
   * 为什么要先清：不清的话，前端会继续显示上一次的仓库列表，
   * 直到新文档回来才替换 —— 用户看到「旧列表先出现、再跳变」。
   * 清空后列表立即变空（配合页面的加载态），权威数据只来自本次 raw 拉取。
   */
  clearRepositorySourceCache: (sourceIds: string[]) =>
    invoke<PublicConfig>('clear_repository_source_cache', { sourceIds }),
  releases: (repositoryId: string) => invoke<ReleaseInfo[]>('get_repository_releases', { repositoryId }),
  /**
   * 批量读取仓库 owner 头像，返回 `{provider}:{owner} -> data URL`。
   *
   * 后端按 owner 去重、缓存到磁盘、按 Raw 代理候选下载；取不到的 owner
   * **不在结果里**（不是空串），前端据此回落到平台图标。
   */
  repositoryAvatars: (owners: { provider: Provider; owner: string }[]) =>
    invoke<Record<string, string>>('get_repository_avatars', { owners }),
  installBepInEx: (reinstall: boolean, provider: Provider, onProgress: DownloadProgressHandler) =>
    invokeDownload<BepInExInstallResult>('install_bepinex', { reinstall, provider }, onProgress),
  repairNativeBepInExOverlay: () => invoke<OperationResult>('repair_native_bepinex_overlay'),
  uninstallBepInEx: () => invoke<OperationResult>('uninstall_bepinex'),
  backupBepInEx: () => invoke<OperationResult>('backup_bepinex'),
  restoreBepInEx: (backupPath: string) => invoke<OperationResult>('restore_bepinex', { backupPath }),
  deleteBepInExBackup: (backupPath: string) => invoke<OperationResult>('delete_bepinex_backup', { backupPath }),
  /** 仓库 README（详情面板按需加载；requestId 用于取消）。 */
  repositoryReadme: (repositoryId: string, requestId: string) =>
    invoke<RepositoryReadme>('get_repository_readme', { repositoryId, requestId }),
  cancelRepositoryReadme: (requestId: string) => invoke<void>('cancel_repository_readme', { requestId }),
  /** 用系统默认浏览器打开外部链接（Release 页 / 源码仓库）。 */
  openReleasePage: (url: string) => invoke<OperationResult>('open_release_page', { url }),
  openExternalPage: (url: string) => invoke<void>('open_external_page', { url }),
  launchNormal: () => invoke<OperationResult>('launch_normal'),
  /** 停止厨房：Steam 没有停止协议，由管理器结束游戏进程。 */
  stopGame: () => invoke<OperationResult>('stop_game'),
  /**
   * 立刻重算游戏状态并返回最新快照。
   *
   * 观察器每秒推进一次、只在变化时推送；用户切回窗口、点完停止、或某次
   * 操作因 `game.running` 被拒时，界面上的值可能还停在上一轮。主动拉一次
   * 让按钮与各页的可用状态当场收敛，不必等下一轮观察。
   */
  refreshGameState: () => invoke<GameInfo>('refresh_game_state'),
  launchNoMod: () => invoke<OperationResult>('launch_no_mod'),
  switchWinhttp: (enabled: boolean) => invoke<OperationResult>('switch_winhttp', { enabled }),
  openDevtools: () => invoke<OperationResult>('open_devtools'),
  resetUi: () => invoke<OperationResult>('reset_ui'),
  cacheUsage: () => invoke<CacheUsage>('get_cache_usage'),
  clearCache: () => invoke<CacheUsage>('clear_cache'),
  preferredIpStatus: () => invoke<PreferredIpStatus>('get_preferred_ip_status'),
  restartPreferredIpBenchmark: () => invoke<void>('restart_preferred_ip_benchmark'),
  /** 只向握手文件指定的街机 MOD 端口推送多彩名字。 */
  colorfulNameReady: () => invoke<boolean>('colorful_name_ready'),
  pushColorfulName: (name: string) => invoke<OperationResult>('push_colorful_name', { name }),
  /** 复制文本到系统剪贴板。 */
  copyImage: (png: number[]) => invoke<OperationResult>('copy_image', { png }),
  copyText: (text: string) => invoke<OperationResult>('copy_text', { text }),
  openGameDirectory: () => invoke<OperationResult>('open_game_directory'),
  openModDirectory: () => invoke<OperationResult>('open_mod_directory'),
  /** 打开 `<game>/BepInEx`（框架自身文件所在处，不是 plugins）。 */
  openBepInExDirectory: () => invoke<OperationResult>('open_bepinex_directory'),
  /** DIYLevel 自定义关卡框架状态（GUID 判定，与 MOD 列表同源）。 */
  diyLevelInfo: () => invoke<DiyLevelInfo>('get_diy_level_info'),

  /*
   * 地图（DIYLevel 关卡集）管理。
   *
   * 与 MOD 的 api 刻意分开：两者扫描源、身份和安装单元都不同。共用的是
   * 界面组件与样式，不是数据通道。
   */
  /** 列出全部关卡集（启用与停用）。只读，游戏运行时也可调用。 */
  levelSets: () => invoke<LevelSetInfo[]>('get_level_sets'),
  levelCompressionProgress: () => invoke<LevelSetCompressionProgress>('get_level_compression_progress'),
  inspectLevelCommonCleanup: () => invoke<LevelCommonCleanupPreview>('inspect_level_common_cleanup'),
  applyLevelCommonCleanup: (revision: string) => invoke<LevelCommonCleanupResult>('apply_level_common_cleanup', { revision }),
  levelCompressionRecoveries: () => invoke<LevelCompressionRecovery[]>('get_level_compression_recoveries'),
  retryLevelCompressionRecovery: (id: string) => invoke<LevelCompressionRecovery[]>('retry_level_compression_recovery', { recoveryId: id }),
  ignoreLevelCompressionRecovery: (id: string) => invoke<LevelCompressionRecovery[]>('ignore_level_compression_recovery', { recoveryId: id }),
  levelSetPreview: (dirName: string, enabled: boolean) => invoke<LevelPreview[]>('get_level_set_preview', { dirName, enabled }),
  levelPreviewDetail: (dirName: string, enabled: boolean, index: number, part: 'picture' | 'recipes' | 'horde') => invoke<LevelPreviewDetail>('get_level_preview_detail', { dirName, enabled, index, part }),
  /**
   * 整理地图目录：把 `info` 埋在子文件夹里的目录搬成规范的 `levels/<集名>/`。
   *
   * 扫描口径只读 `levels` 的第一层（与游戏插件一致），所以嵌套的集在游戏里
   * 本来就读不到。`dryRun` 只探测候选（不写盘、不要求关游戏），界面先用它
   * 判断要不要提示用户；正式整理会搬文件并把清空的空壳移进回收站。
   */
  flattenLevelSets: (dryRun: boolean) =>
    invoke<LevelSetFlattenReport>('flatten_level_sets', { dryRun }),
  /**
   * 判断一个本地文件是地图包、MOD 包还是都不是。
   *
   * 拖放先过这里再决定走哪条链路：地图包即使带着修复插件也算地图包，
   * 否则「拖地图到 MOD 页」会被装成一个 0 DLL 的空 MOD。
   */
  classifyDropSource: (path: string) => invoke<DropSourceKind>('classify_drop_source', { path }),
  /**
   * 暂存一份地图来源（本地 ZIP 或在线直链），返回里面识别出的关卡集。
   *
   * 「安装地图」的本地文件、拖入、直链三个入口都先走这里：来源统一落到后端
   * 可读的 ZIP 上，`inspect` 与「确认导入」因此只有一份实现。直链会下载到
   * cache 并标记 `staged`，导入结束后由 `discardMapSource` 清理。
   */
  stageMapSource: (kind: 'local' | 'url', value: string, onProgress?: DownloadProgressHandler) =>
    invokeDownload<StagedMapSource>('stage_map_source', { source: { kind, value } }, onProgress),
  /**
   * 丢弃 `stageMapSource` 暂存的 ZIP（只删 cache 内的文件）。
   *
   * 导入成功 / 失败 / 用户取消都要调用，否则每下载一次地图就在 cache 里留一份。
   * 不负责任务失败：清理失败不影响导入结果，缓存文件下次启动仍会被清理。
   */
  discardMapSource: (path: string) => invoke<void>('discard_map_source', { path }),
  /**
   * 在资源管理器中打开一个关卡集目录。
   *
   * 只读操作：游戏运行时也允许。`enabled` 决定去 `levels/` 还是 `disabled/`
   * 找 —— 目录名相同但位置不同的两个集不会互相指错。
   */
  openLevelSetDirectory: (dirName: string, enabled: boolean) =>
    invoke<OperationResult>('open_level_set_directory', { dirName, enabled }),
  /**
   * 删除一个关卡集。
   *
   * 与 MOD 删除同一套策略：默认移入回收站（跟随 `recycle_deleted_mods`），
   * 关闭回收时永久删除。纯地图删除允许游戏运行；涉及随包 DLL 时仍走 MOD 门禁。
   */
  deleteLevelSet: (dirName: string, enabled: boolean) =>
    invoke<OperationResult>('delete_level_set', { dirName, enabled }),
  /**
   * 清空地图（关卡集）`info` 的解析缓存，返回删除的磁盘缓存文件数。
   *
   * 进程内与磁盘两级一起清 —— 只清一侧用户会觉得「点了没反应」：留内存的
   * 命中就直接返回旧结果，留磁盘的下一次解析立刻读回同一份。
   *
   * 缓存的键是文件**内容哈希**，文件不改就永远命中。所以解析结果被旧版本
   * 写错过、或想确认某份 `info` 到底能解析成什么，都得先清一次。清完不影响
   * 已安装的地图，下次进入地图页 / 总览会重新解析并写回缓存。
   */
  clearLevelSetCache: () => invoke<number>('clear_level_set_cache'),

  /*
   * 地图下载：与 MOD 仓库同一套刷新与安装语义，只是数据模型不同。
   */
  /** 列出当前地区可用的地图（只读，不联网）。 */
  maps: () => invoke<MapInfo[]>('get_maps'),
  discoverMapSources: (mapId: string, passId: string, force = false) =>
    invoke<MapInfo[]>('discover_map_sources', { mapId, passId, force }),
  /**
   * 刷新地图源或分支。Channel 用于逐步展示；命令成功返回已提交的源树、
   * 下载列表和本轮查到的过滤身份，后者只用于确认收录情况。
   *
   * `passId` 是「同一次用户点击」的批次号，与随后的 `refreshMapReleases`
   * 共用：tag 模式下同一次加载要为同一个仓库的多个版本取资产，后端按它去重。
   */
  setRepositoryApiFocus: (preferMods: boolean) => invoke<void>('set_repository_api_focus', { preferMods }),
  refreshMapSources: (passId?: string, force = false, onProgress?: (progress: MapTreeProgress) => void, sourceId?: string) => {
    const onUpdate = new Channel<MapTreeProgress>()
    onUpdate.onmessage = progress => onProgress?.(progress)
    return invoke<MapTreeProgress>('refresh_map_sources', { passId, force, onUpdate, sourceId })
  },
  /**
   * 刷新一个地图的 Release 列表（5 分钟缓存）。
   *
   * `force` 由「用户主动点刷新」传入：那个动作的语义就是「现在就要最新的」。
   * `passId` 与 `refreshMapSources` 是同一个批次号：tag 模式下同一批会为同一
   * 仓库的多个版本各要一次资产列表，后端按它把同批请求合并成一次。
   */
  refreshMapReleases: (mapId: string, force = false, passId?: string,
    onProgress?: (page: MapReleaseProgress) => void, fallbackFrom?: string) => {
    const onUpdate = new Channel<MapReleaseProgress>()
    onUpdate.onmessage = page => onProgress?.(page)
    return invoke<MapInfo>('refresh_map_releases', { mapId, force, passId, ...(fallbackFrom ? { fallbackFrom } : {}), onUpdate })
  },
  /**
   * 暂存一次地图 Release 安装（下载资产并识别其中的关卡集）。
   *
   * 与本地文件/直链共用同一条「先暂存、再确认导入」的路：返回的 `sets`
   * 识别包内地图，冲突和确认交给整链计划；`staged` 为真时导入结束
   * 必须 `discardMapSource` 清理。
   * `assetName` 是详情页下拉里选中的资产；不传时后端按地图源的 `asset_rules`
   * 自动选，与 MOD 安装完全同一条规则。
   * 只使用已检测/刷新出的版本快照，缺少缓存时由用户显式刷新。
   * `locale` 用于下载进度标签：下载通过本次命令的 Channel 持续上报，
   * 名称必须在开始前按界面语言算好。
   */
  stageMapRelease: (mapId: string, tag: string, assetName: string | undefined, onProgress: DownloadProgressHandler, catalogPreview?: boolean) =>
    invokeDownload<StagedMapSource>('stage_map_release', {
      mapId, tag, assetName, locale: locale.value, catalogPreview,
    }, onProgress),
  /** 打开 DIYLevel 的地图目录（不自动创建）。 */
  openDiyLevelDirectory: () => invoke<OperationResult>('open_diy_level_directory'),
  /** 备份 DIYLevel 目录（只含 `BepInEx/plugins/OC2DIYLevel`）。 */
  backupDiyLevel: () => invoke<OperationResult>('backup_diy_level'),
  inspectDiyMaintenance: (repair: boolean) => invoke<DiyMaintenancePreview>('inspect_diy_maintenance', { repair }),
  repairDiyLevels: async (request: DiyRepairRequest, onProgress: (progress: DiyRepairProgress) => void) => {
    const onUpdate = new Channel<DiyRepairProgress>()
    onUpdate.onmessage = onProgress
    try {
      return await invoke<DiyRepairResult>('repair_diy_levels', { request, onUpdate })
    } finally {
      onUpdate.onmessage = () => undefined
    }
  },
  backupDiySavefiles: (revision: string) => invoke<DiySaveBackupResult>('backup_diy_savefiles', { revision }),
  /** 恢复 DIYLevel 备份（先删现有目录再整体还原）。 */
  restoreDiyLevel: (backupPath: string) => invoke<OperationResult>('restore_diy_level', { backupPath }),
  deleteDiyLevelBackup: (backupPath: string) =>
    invoke<OperationResult>('delete_diy_level_backup', { backupPath }),
  /** 卸载 DIYLevel 框架：自动备份后按安装清单回收。 */
  uninstallDiyLevel: () => invoke<OperationResult>('uninstall_diy_level'),
  /** 清除头像磁盘缓存，返回删除的文件数。 */
  clearRepositoryAvatars: () => invoke<number>('clear_repository_avatars'),
  openModFileLocation: (dllFile: string, exact?: boolean) => invoke<OperationResult>('open_mod_file_location', { dllFile, exact }),
  openModLogsDirectory: (dllFile: string) => invoke<OperationResult>('open_mod_logs_directory', { dllFile }),
  openBackupDirectory: (backupPath?: string) => invoke<OperationResult>('open_backup_directory', { backupPath: backupPath ?? null }),
  openUpdateRepository: (version?: string) => invoke<OperationResult>('open_update_repository', version ? { version } : {}),
  exitApp: () => invoke<void>('exit_app'),
  /** 实际管理器数据根，只读展示；清理命令不接受前端路径。 */
  getManagerDataDirectory: () => invoke<string>('get_manager_data_directory'),
  openManagerDataDirectory: () => invoke<void>('open_manager_data_directory'),
  /** 确认后安排清除所有管理器数据并退出；成功不继续使用本次会话。 */
  clearAllConfig: () => invoke<void>('clear_all_config', { locale: locale.value }),
  /** 确认后退出并迁移整个数据根，后端按平台确定目标子目录。 */
  migrateManagerData: (parentDirectory: string) => invoke<void>('migrate_manager_data', { parentDirectory, locale: locale.value }),
  chooseManagerDataParentDirectory: () => open({ multiple: false, directory: true }),
  /** 当前进程权限与游戏/数据目录可写性自检。 */
  permissionStatus: () => invoke<PermissionStatus>('permission_status'),
  /** 以管理员身份重启（仅文件访问被拒时由用户主动触发）。 */
  relaunchAsAdmin: () => invoke<OperationResult>('relaunch_as_admin'),
  cancelDownload: () => invoke<OperationResult>('cancel_download'),
  controlDownloadRace: (id: string, action: 'lock' | 'retry' | 'unlock' | 'requeue', source?: number) =>
    invoke<void>('control_download_race', { id, action, source }),
  /**
   * 安装程序在安装时写入的界面语言（`install-language.txt`）。
   *
   * 仅用于「首次启动且用户还没手动选过语言」的场景；后端只返回受支持的
   * 五种语言，其它内容一律为 null，调用方不必再校验。
   */
  installLanguage: () => invoke<string | null>('get_install_language'),
  /**
   * 搜索一个平台的社区仓库并合并进配置，返回合并后的完整配置。
   *
   * 搜索结果由后端 `merge_results` 落盘：与官方源同坐标的社区副本会被标成
   * `enabled=false` 整条隐藏，所以前端拿到配置后直接写回 Dashboard 即可。
   * 同一平台并发搜索时后端返回「社区仓库正在搜索」。
   */
  refreshCommunityRepositories: (provider: Provider) =>
    invoke<PublicConfig>('refresh_community_repositories', { provider }),
  getAppDistribution: () => invoke<AppDistribution>('get_app_distribution'),
  /** 仅同一进程已通过在线检测的重复自动请求可复用结果。手动检查和失败重试始终传 true。 */
  checkAppUpdate: async (force = false, onAttempt: UpdateManifestHandler, region?: UserRegion) => {
    const onManifest = new Channel<string>(onAttempt)
    try { return await invoke<AppUpdateCheckResult>('check_app_update', { force, onManifest, region }) }
    finally { onManifest.onmessage = () => undefined }
  },
  announcements: (language: Locale, fresh: boolean) => invoke<AnnouncementSnapshot | null>('get_announcements', { language, fresh }),
  stageAppUpdate: async (channel: string, onProgress: DownloadProgressHandler, onAttempt: UpdateManifestHandler) => {
    const onManifest = new Channel<string>(onAttempt)
    try { return await invokeDownload<AppUpdateInfo | null>('stage_app_update', { channel, onManifest }, onProgress) }
    finally { onManifest.onmessage = () => undefined }
  },
  applyStagedAppUpdate: (locale: string) => invoke<void>('apply_staged_app_update', { locale }),
  openAppUpdateWebsite: () => invoke<void>('open_app_update_website'),
  openAppUpdateWebsiteAndExit: () => invoke<void>('open_app_update_website_and_exit'),
  chooseGameDirectory: () => open({ multiple: false, directory: true }),
  /** 选择要导入的地图 ZIP。 */
  chooseLevelSetZip: () => open({
    multiple: false,
    directory: false,
    filters: [{ name: 'ZIP', extensions: ['zip'] }],
  }),
  /** 选择要安装的本地 MOD 文件（DLL 或 ZIP）。 */
  chooseModFile: () => open({
    multiple: false,
    directory: false,
    filters: [{ name: 'MOD', extensions: ['dll', 'zip'] }],
  }),
  /** 解析安装源（本地文件 / 在线直链），返回预览而不安装。 */
  analyzeModSource: (kind: ModSourceKind, value: string, onProgress?: DownloadProgressHandler) =>
    invokeDownload<ModPreview>('analyze_mod_source', { source: { kind, value } }, onProgress),
  /** 取消预览，删除暂存。 */
  cancelModPreview: (previewId: string) => invoke<void>('cancel_mod_preview', { previewId }),

  /* ===== 地图发布（GitHub Release）===== */

  /** 当前登录状态：不联网，进页面先调。 */
  mapPublishState: (provider: PublishProvider) => invoke<PublishAuthState>('map_publish_state', { provider }),
  /** 进入发布页时调一次：验证令牌，失效时用 refresh token 换新（只有这里会刷新）。 */
  checkPublishSession: (provider: PublishProvider) => invoke<PublishSessionCheck>('check_publish_session', { provider }),
  /** 启动 GitHub App 用户授权：后端自己打开系统浏览器并监听本机回调端口。 */
  startPublishAuthorization: (provider: PublishProvider, forceAuthorize = false) =>
    invoke<PublishAuthorization>('start_publish_authorization', { provider, forceAuthorize }),
  /** 前端每秒查一次；推荐直接轮询，不要在这里加延迟。 */
  pollPublishAuthorization: (provider: PublishProvider) => invoke<PublishAuthPoll>('poll_publish_authorization', { provider }),
  /** 取消待授权流程，释放本机回调端口（离开上传页时必须调）。 */
  cancelPublishAuthorization: () => invoke<void>('cancel_publish_authorization'),
  signOutMapPublish: (provider: PublishProvider) => invoke<PublishAuthState>('sign_out_map_publish', { provider }),
  /** 当前账号安装范围内的仓库，带 map 标签的排在前面。 */
  listPublishRepositories: (provider: PublishProvider) => invoke<PublishRepositoryList>('list_publish_repositories', { provider }),
  listPublishReleases: (owner: string, repository: string, provider: PublishProvider) =>
    invoke<PublishRelease[]>('list_publish_releases', { owner, repository, provider }),
  savePublishRelease: (request: PublishSaveRequest) =>
    invoke<PublishRelease>('save_publish_release', { request }),
  deletePublishRelease: (request: PublishDeleteReleaseRequest) =>
    invoke<OperationResult>('delete_publish_release', { request }),
  uploadPublishAsset: async (request: PublishUploadRequest, onProgress: (value: PublishUploadProgress) => void) => {
    const progress = new Channel<PublishUploadProgress>()
    let active = true
    progress.onmessage = (value) => { if (active) onProgress(value) }
    try {
      return await invoke<PublishAsset>('upload_publish_asset', { request, onProgress: progress })
    } finally {
      active = false
    }
  },
  deletePublishAsset: (owner: string, repository: string, assetId: string, tag: string, provider: PublishProvider) =>
    invoke<OperationResult>('delete_publish_asset', { owner, repository, assetId, tag, provider }),
  /** 识别本地地图 ZIP（版本号、info、requires）；重活，后端在 spawn_blocking 里跑。 */
  inspectPublishZip: (path: string) =>
    invoke<PublishZipInspection>('inspect_publish_zip', { path }),
  /**
   * 把选中的 ZIP 复制成规范文件名（`tag_v版本号.zip`）供上传。
   *
   * 不改用户的原始文件；返回副本的绝对路径，后续上传读这份。
   */
  stagePublishZip: (path: string, fileName: string) =>
    invoke<string>('stage_publish_zip', { path, fileName }),

}

type DownloadProgressHandler = (progress: DownloadProgress) => void
type UpdateManifestHandler = (source: string) => void

async function invokeDownload<T>(command: string, args: Record<string, unknown>, onProgress?: DownloadProgressHandler): Promise<T> {
  const onUpdate = new Channel<DownloadProgress>(onProgress)
  try { return await invoke<T>(command, { ...args, onUpdate }) }
  finally { onUpdate.onmessage = () => undefined }
}

export function watchGameState(callback: (game: GameInfo) => void): Promise<UnlistenFn> {
  return listen<GameInfo>('game-state-changed', (event) => {
    latestGameState = event.payload
    gameStateRevision += 1
    callback(event.payload)
  })
}

/** Re-read the authoritative runtime projection after selection or fallback. */
export function watchDataProvider(callback: () => void): Promise<UnlistenFn> {
  return listen('data-provider-changed', () => callback())
}

/** Re-read the local DLL snapshot after the OS reports plugin changes. */
export function watchLocalModsChanged(callback: () => void): Promise<UnlistenFn> {
  return listen('local-mods-changed', () => callback())
}

export function watchModChangeRecovery(callback: () => void): Promise<UnlistenFn> {
  return listen('mod-change-recovery-changed', () => callback())
}

/** One process-wide subscription keeps both recycle-bin surfaces current. */
export function watchRecycleBin(callback: () => void): Promise<UnlistenFn> {
  return listen('recycle-bin-changed', () => callback())
}

export function watchPreferredIpStatus(callback: (status: PreferredIpStatus) => void): Promise<UnlistenFn> {
  return listen<PreferredIpStatus>('preferred-ip-status', event => callback(event.payload))
}

/**
 * 关卡集扫描进度（`get_level_sets` 执行期间逐份上报）。
 *
 * 首次进地图页要解析几十到上百 MB 的 `info`，转圈条下面靠它显示
 * 「已读取 x/y」与「正在读取的文件夹」，否则用户分不出是在跑还是卡死。
 */
export function watchLevelSetScan(callback: (progress: LevelSetScanProgress) => void): Promise<UnlistenFn> {
  return listen<LevelSetScanProgress>('level-set-scan-progress', (event) => callback(event.payload))
}

/**
 * 来源 ZIP 的识别 / 导入暂存进度（`stage_map_source`、`stage_map_release` 与
 * 整链计划的私有地图暂存期间逐份上报）。
 *
 * 与 `watchLevelSetScan` 的分工：那个读游戏目录里已落盘的关卡集，这个读
 * 用户刚拖进来 / 刚下载的 ZIP —— 两种等待都要在转圈下面给出真实进度。
 */
export function watchLevelSetZipProgress(callback: (progress: LevelSetZipProgress) => void): Promise<UnlistenFn> {
  return listen<LevelSetZipProgress>('level-set-zip-progress', (event) => callback(event.payload))
}

/**
 * 「磁盘上的关卡集变了」。
 *
 * 后端 `level_watch` 递归盯着 `levels` 与停用目录，按 600ms 防抖压成一声；
 * 用户在资源管理器里删掉一个集、或别的工具往这个目录写东西时，页面靠它
 * 自动重读，不必让用户回去点刷新。载荷为空 —— 事件只表达「该重读了」，
 * 差异由重读本身给出。
 */
export function watchLevelSetsChanged(callback: () => void): Promise<UnlistenFn> {
  return listen('level-sets-changed', () => callback())
}

/** Selected DIYChef files changed; revisions determine whether this is our own save. */
export function watchDiyChefFiles(callback: (changed: ChefFilesChanged) => void): Promise<UnlistenFn> {
  return listen<ChefFilesChanged>('diychef-files-changed', event => callback(event.payload))
}


export function watchLevelSetCompression(callback: (progress: LevelSetCompressionProgress) => void): Promise<UnlistenFn> {
  return listen<LevelSetCompressionProgress>('level-set-compression-progress', event => callback(event.payload))
}
