<script setup lang="ts">
/**
 * BepInEx 框架管理面板（放在设置页右侧抽屉里）。
 *
 * 迁自原「框架管理」独立页面。用户判断：框架管理和装一个 MOD 差不多复杂，
 * 不值得占一个常驻导航位，所以收进设置——卡片只展示版本与启用状态，
 * 所有操作在抽屉里完成。
 *
 * 抽屉只放**框架自己**的操作：
 *   · 打开路径   —— `<game>/BepInEx`（框架文件所在层，不是 plugins）
 *   · 配置管理   —— 编辑 `BepInEx/config/BepInEx.cfg`（复用 ModConfigEditor）
 *   · 安装 / 重装 / 备份 / 恢复 / 卸载
 *
 * 不放游戏目录的选择与恢复：那是设置页「路径管理 → 游戏目录」的职责，
 * 同一件事在两处出现会让用户以为框架有独立的路径配置。
 */
import { computed, ref, watch } from 'vue'
import { useDialog } from 'naive-ui'
import { NButton, NSelect, NSpin, NSwitch, NTag } from 'naive-ui'
import {
  AddCircleOutline, FolderOpenOutline, SaveOutline, SettingsOutline, TrashOutline, WarningOutline,
} from '@vicons/ionicons5'
import { api } from '../services/tauri'
import { useNotify } from '../useNotify'
import { t } from '../i18n'
import { tagColorFor } from '../theme'
import { formatBackupLabel } from '../backupLabel'
import { backendMessageOf, translateBackendMessage } from '../locale/backend'
import { beginDownloadTask, endDownloadTask, failDownloadTask, updateDownloadProgress } from '../downloadTask'
import { markDialogBusy } from '../dialogBusy'
import { useDashboard } from '../composables/useDashboardStore'
import { useGameOperationGate } from '../composables/useGameOperationGate'
import { bepinexDefaultProvider } from '../gameRuntime'
import ModConfigEditor from './ModConfigEditor.vue'
import BepInExSetupGuide from './BepInExSetupGuide.vue'
import BusyOverlay from './BusyOverlay.vue'
import type { BepInExInstallResult, GameRuntime, OperationResult } from '../types'

const message = useNotify()
const dialog = useDialog()
const { load, loading, game, config } = useDashboard()
const { blockModOperation } = useGameOperationGate()

const working = ref(false)
const defaultInstallProvider = computed(() => bepinexDefaultProvider(config.value?.region))
const installProvider = ref(defaultInstallProvider.value)
watch(defaultInstallProvider, provider => { installProvider.value = provider }, { flush: 'sync' })
const installing = ref(false)
/** BepInEx 配置编辑器（与 MOD 配置共用同一个组件，数据源切到 bepinex）。 */
const configEditorOpen = ref(false)

const winhttpEnabled = computed(() => game.value?.winhttp_state === 'modenabled')
const backups = computed(() => game.value?.bepinex.backups ?? [])
/**
 * 备份行展示数据：`时间 · 路径`（时间已转成当前时区）。
 *
 * 在 computed 里一次算好，模板里不再反复格式化（每次重渲染会为同一行
 * 算三遍），也让「有没有时间」只判断一次。
 */
const backupRows = computed(() =>
  backups.value.map((path) => ({ path, time: formatBackupLabel(path).time })))
const isWindows = computed(() => config.value?.platform === 'windows')
/**
 * 框架是否已安装。
 *
 * 判据是 `BepInEx/core` 里的核心程序集，**不是** `BepInEx/` 目录存在：
 * 装任何 MOD 都会创建 `BepInEx/plugins/`，用目录判断会把空壳当已安装，
 * 于是界面给出启用开关和卸载按钮，而它们必然失败。
 */
const installed = computed(() => !!game.value?.bepinex.installed)
/** 目录在、核心不在：装过 MOD 留下的空壳，安装时会保留其中的 MOD。 */
const hasResidue = computed(() => !!game.value?.bepinex.has_residue)

function fail(reason: unknown) {
  message.error(backendMessageOf(reason))
}

async function afterInstall(result: BepInExInstallResult) {
  if (result.ok) message.success(translateBackendMessage(result.message) || t('overlays.installFramework'))
  else message.error(translateBackendMessage(result.message))
  if (result.wine_override_error) message.warning(translateBackendMessage(result.wine_override_error))
  await load()
}

/* ===== 平台引导（仅非 Windows） ===== */

/**
 * 引导弹窗的阶段：
 *   · `before-install` —— CrossOver：容器与字体要先准备好，装完才起得来
 *   · `after-install`  —— 原生 macOS：装完再给 Steam 启动项命令
 * `null` 表示不显示。
 */
const guidePhase = ref<'before-install' | 'after-install' | null>(null)
/** 引导确认后要继续执行的安装动作（CrossOver 走这条）。 */
const pendingInstall = ref<{ reinstall: boolean } | null>(null)

const platform = computed(() => config.value?.platform ?? 'windows')
/**
 * 运行形态。
 *
 * 逐层可选链：`config` 或其中的 `game` 段缺失时（配置损坏、旧版本配置、
 * 测试夹具）都不能整块崩掉 —— 之前模板里写 `config?.game.runtime`，只保护
 * 了 `config`，`game` 缺失会抛 `reading 'runtime'` 让整个抽屉渲染失败。
 */
const runtime = computed<GameRuntime>(() => config.value?.game?.runtime ?? 'wine')
/** 只有非 Windows 才需要引导：Windows 装完即可用。 */
const needsGuide = computed(() => platform.value !== 'windows')
/** CrossOver / Wine 分支（macOS 的非原生运行时）。 */
const isWineRuntime = computed(() => runtime.value !== 'native')

/** 真正执行安装（引导之外的部分）。 */
async function runInstall(reinstall: boolean) {
  if (blockModOperation()) return
  installing.value = true
  /*
   * 框架包也是从网上下载的，首字节超时同样要能原地重试：重试只重跑这次
   * 安装（引导步骤与页面状态都不动），失败原因由下载卡片显示。
   */
  const token = beginDownloadTask({
    label: 'BepInEx',
    retry: () => { void runInstall(reinstall) },
  })
  try {
    const result = await api.installBepInEx(reinstall, installProvider.value, progress => updateDownloadProgress(progress, token))
    endDownloadTask(token)
    await afterInstall(result)
    /*
     * 原生 macOS：安装成功后先修 Steam Overlay 注入，再弹启动命令引导。
     * 顺序不能反 —— Overlay 修复是自动的，不该插在用户的手动步骤中间；
     * 而且修复失败也不该阻止用户拿到启动命令（BepInEx 仍能加载）。
     */
    if (result.ok && platform.value === 'macos' && runtime.value === 'native') {
      try {
        const repaired = await api.repairNativeBepInExOverlay()
        if (!repaired.ok) message.warning(translateBackendMessage(repaired.message))
      } catch (reason) {
        // 修复失败只提示，不阻断后续引导
        message.warning(backendMessageOf(reason))
      }
      guidePhase.value = 'after-install'
    }
  } catch (reason) {
    failDownloadTask(token, reason)
    fail(reason)
  } finally {
    installing.value = false
  }
}

/**
 * 安装入口：按平台决定是否先弹引导。
 *
 * 平台判断必须读**当前**的 config。这里踩过一次：早期用 computed 提前算好
 * `needsGuide`，而抽屉可能在 Dashboard 还没加载完时就被打开，`config` 为 null
 * 会退化成 `platform = 'windows'`，于是 CrossOver 分支被当成 Windows
 * 直接安装、跳过了容器准备引导。
 * 现在点击时先确保数据就绪，再判断。
 */
async function install(reinstall: boolean) {
  if (!config.value) await load()
  if (blockModOperation()) return
  if (needsGuide.value && isWineRuntime.value) {
    // CrossOver：先让用户准备容器，确认后再真正安装
    pendingInstall.value = { reinstall }
    guidePhase.value = 'before-install'
    return
  }
  void runInstall(reinstall)
}

/** 引导确认：CrossOver 继续安装；原生只是关闭（安装已完成）。 */
function onGuideConfirmed() {
  const pending = pendingInstall.value
  pendingInstall.value = null
  if (pending) void runInstall(pending.reinstall)
}

function uninstall() {
  if (blockModOperation()) return
  const instance = dialog.warning({
    title: t('recycle.uninstallBepinex'),
    /*
     * 卸载只回收框架自己的文件（core、doorstop 库、根目录加载器），
     * `plugins/` 与 `config/` 里的 MOD 和配置原地保留 —— 文案必须说清，
     * 否则用户会以为要重装全部 MOD。
     */
    content: t('framework.theBepinexFrameworkFilesExcludingPluginsAndConfigWillBeMovedToTheRecycleBinAndCanBeRestoredContinueUninstalling'),
    positiveText: t('recycle.uninstall'),
    negativeText: t('recycle.cancel'),
    async onPositiveClick() {
      if (blockModOperation()) return false
      markDialogBusy(instance)
      working.value = true
      // 卸载 = 先整目录备份，再按清单回收，两步都是磁盘操作，要遮罩
      busyText.value = t('overlays.backingUpAndRemovingTheBepinexFramework')
      try {
        const result: OperationResult = await api.uninstallBepInEx()
        result.ok ? message.success(translateBackendMessage(result.message) || t('recycle.uninstall')) : message.error(translateBackendMessage(result.message))
        await load()
      } catch (reason) { fail(reason) } finally {
        working.value = false
        busyText.value = null
      }
    },
  })
}

/**
 * 全屏遮罩文案：`null` 不显示。
 *
 * 备份与卸载都要整目录拷贝（BepInEx 里可能几万个文件、几百 MB），
 * 期间只靠按钮转圈不够 —— 用户会以为卡死并尝试切页，反而制造一个
 * 「备份还在跑、界面已经换了」的错觉。全屏遮罩明确告诉他「在等」。
 */
const busyText = ref<string | null>(null)

async function backup() {
  if (blockModOperation()) return
  working.value = true
  busyText.value = t('overlays.backingUpTheBepinexFramework')
  try {
    const result = await api.backupBepInEx()
    result.ok ? message.success(translateBackendMessage(result.message) || t('overlays.createBackup')) : message.error(translateBackendMessage(result.message))
    await load()
  } catch (reason) { fail(reason) } finally {
    working.value = false
    busyText.value = null
  }
}

async function restore(path: string) {
  if (blockModOperation()) return
  working.value = true
  busyText.value = t('overlays.restoringTheBepinexFramework')
  try {
    const result = await api.restoreBepInEx(path)
    result.ok ? message.success(translateBackendMessage(result.message) || t('recycle.restored')) : message.error(translateBackendMessage(result.message))
    await load()
  } catch (reason) { fail(reason) } finally {
    working.value = false
    busyText.value = null
  }
}

function removeBackup(path: string) {
  dialog.warning({
    title: t('recycle.deleteBackup'),
    content: t('recycle.permanentlyDeleteThisBackup') + `\n${path}`,
    positiveText: t('modsLocal.delete'),
    negativeText: t('recycle.cancel'),
    async onPositiveClick() {
      const result = await api.deleteBepInExBackup(path)
      result.ok ? message.success(translateBackendMessage(result.message) || t('recycle.backupDeleted')) : message.error(translateBackendMessage(result.message))
      await load()
    },
  })
}

async function toggleFramework(enabled: boolean) {
  if (blockModOperation()) return
  const result = await api.switchWinhttp(enabled)
  result.ok
    ? message.success(translateBackendMessage(result.message) || (enabled ? t('overlays.frameworkEnabled') : t('overlays.frameworkDisabled')))
    : message.error(translateBackendMessage(result.message))
  await load()
}

/* ===== 框架自身的两个操作 =====
 *
 * 这里**不放**「选择路径 / 恢复默认路径」：它们作用于游戏目录，和设置页
 * 「路径管理 → 游戏目录」那行是同一件事，重复放在抽屉里会让用户以为
 * 框架有自己的路径配置。抽屉只保留真正属于框架的两个动作。
 */

/** 打开 `<game>/BepInEx`（框架文件所在处，不是 plugins）。 */
async function openPath() {
  const result = await api.openBepInExDirectory()
  if (!result.ok) message.error(translateBackendMessage(result.message))
}

async function openBackups() {
  const result = await api.openBackupDirectory()
  if (!result.ok) message.error(translateBackendMessage(result.message))
}

/** 在文件管理器里打开**某一个**备份目录（与「打开备份目录」同一命令，带路径）。 */
async function openBackup(backupPath: string) {
  const result = await api.openBackupDirectory(backupPath)
  if (!result.ok) message.error(translateBackendMessage(result.message))
}
</script>

<template>
  <n-spin :show="loading">
    <!-- 状态摘要：版本 + 启用开关 + 安装状态 -->
    <div class="panel-head">
      <div class="panel-head-main">
        <!-- 开关只在框架真正安装后才出现：没有加载器可切换 -->
        <n-switch v-if="installed" :value="winhttpEnabled" :title="t('overlays.frameworkEnabledGameLoadsMods')"
          :disabled="working" @update:value="toggleFramework" />
        <span class="panel-title">{{ t('framework.bepinexFramework') }}</span>
        <span class="panel-version muted">{{ t('modsOnline.versions') }}：{{ game?.bepinex.version || '—' }}</span>
        <n-tag size="small" :bordered="false" class="state-tag"
          :color="tagColorFor(installed ? 'accent' : (hasResidue ? 'moderate' : 'muted'))">
          {{ installed ? t('modsLocal.installed') : (hasResidue ? t('overview.notInstalled') : t('overview.notInstalled')) }}
        </n-tag>
        <n-tag v-if="hasResidue" size="small" :bordered="false" type="warning">
          {{ t('overlays.existingModFolderFoundKeptAfterInstall') }}
        </n-tag>
      </div>
      <span v-if="!isWindows" class="panel-runtime muted">
        {{ t('framework.runtime') }}：{{ runtime === 'native' ? t('framework.native') : 'Wine' }}
      </span>
    </div>

    <!--
      框架自身的两个操作。
      「选择路径 / 恢复默认路径」属于游戏目录，已在设置页「路径管理」里，
      这里不再重复 —— 否则用户会以为框架另有路径配置。
    -->
    <div v-if="installed" class="panel-actions">
      <n-button size="small" secondary :disabled="working" @click="openPath">
        <template #icon><FolderOpenOutline width="15" height="15" /></template>
        {{ t('settings.openFolder') }}
      </n-button>
      <n-button size="small" secondary :disabled="working" @click="() => { if (!blockModOperation()) configEditorOpen = true }">
        <template #icon><SettingsOutline width="15" height="15" /></template>
        {{ t('framework.manageConfig') }}
      </n-button>
    </div>

    <!-- 安装：未安装时只有这一个入口；已安装才是「重新安装」并给出维护按钮 -->
    <div class="panel-install">
      <div class="panel-field">
        <span class="muted">{{ t('overlays.downloadChannel') }}</span>
        <n-select v-model:value="installProvider" size="small" style="width: 190px" :options="[
          { label: t('overlays.giteeRecommendedInMainlandChina'), value: 'gitee' },
          { label: 'GitHub', value: 'github' },
        ]" />
      </div>
      <div class="panel-buttons">
        <n-button size="small" type="primary" :loading="installing" :disabled="working"
          @click="install(installed)">
          <template #icon><AddCircleOutline width="15" height="15" /></template>
          {{ installed ? t('overlays.reinstall') : t('overlays.installFramework') }}
        </n-button>
        <template v-if="installed">
          <n-button size="small" secondary :disabled="working" @click="backup">
            <template #icon><SaveOutline width="15" height="15" /></template>
            {{ t('overlays.createBackup') }}
          </n-button>
          <n-button size="small" secondary type="warning" :disabled="working" @click="uninstall">
            <template #icon><WarningOutline width="15" height="15" /></template>
            {{ t('overlays.uninstallFramework') }}
          </n-button>
        </template>
      </div>
      <!-- 未安装时的说明：讲清装完之后能做什么，避免用户找不到维护入口 -->
      <p v-if="!installed" class="muted panel-hint">
        {{ hasResidue
          ? t('overlays.existingPluginsConfigFoundTheyAreKeptAsIsWhenInstallingTheFramework')
          : t('overlays.afterInstallingTheEnableSwitchConfigManagerAndBackupsAppearHere') }}
      </p>
    </div>

    <!-- 备份列表：没有备份且未安装时整块不出现 -->
    <div v-if="installed || backups.length" class="panel-backups">
      <div class="panel-backups-head">
        <b>{{ t('overlays.frameworkBackups') }}</b>
        <n-button size="tiny" quaternary :disabled="working" @click="openBackups">
          <template #icon><FolderOpenOutline width="14" height="14" /></template>
          {{ t('overlays.openBackupFolder') }}
        </n-button>
      </div>
      <div v-if="!backups.length" class="muted panel-empty">
        {{ t('overlays.noBackupsYetCreateOneBeforeUninstallingOrReinstalling') }}
      </div>
      <div v-for="row in backupRows" :key="row.path" class="backup-row">
        <span class="backup-label" :title="row.path">
          <template v-if="row.time">
            <span class="backup-time">{{ row.time }}</span>
            <span class="backup-sep">·</span>
          </template>
          <span class="mono backup-path">{{ row.path }}</span>
        </span>
        <span class="backup-acts">
          <n-button size="tiny" secondary @click="openBackup(row.path)">{{ t('modsLocal.open') }}</n-button>
          <n-button size="tiny" secondary @click="restore(row.path)">{{ t('overlays.restore') }}</n-button>
          <n-button size="tiny" quaternary type="error" :title="t('recycle.deleteBackup')" @click="removeBackup(row.path)">
            <template #icon><TrashOutline width="14" height="14" /></template>
          </n-button>
        </span>
      </div>
    </div>

    <!-- 框架配置编辑器：与 MOD 配置共用同一组件，数据源切到 bepinex -->
    <ModConfigEditor v-model:show="configEditorOpen" source="bepinex" :title="t('framework.bepinexConfig')" />

    <!--
      平台引导：CrossOver 走安装前（先准备容器），原生 macOS 走安装后（给启动命令）。
      用 v-if 确保不显示时不残留 DOM。
    -->
    <BepInExSetupGuide v-if="guidePhase" :show="true" :config="config" :game="game"
      :phase="guidePhase" @update:show="(value: boolean) => { if (!value) guidePhase = null }"
      @confirmed="onGuideConfirmed" />

    <!-- 备份/恢复/卸载期间的全屏遮罩：这些操作都在整目录拷贝，不能被打断 -->
    <BusyOverlay :show="!!busyText" :description="busyText ?? undefined" />
  </n-spin>
</template>

<style scoped>
/*
 * 抽屉内是窄栏（约 520px），所有行都要能收缩：
 * 路径、版本号这类长文本一律单行省略 + title 保留全文。
 */
.panel-head {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding-bottom: 14px;
  border-bottom: 1px solid var(--oc2-row-line);
}
.panel-head-main {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  min-width: 0;
}
.panel-title {
  font-size: 14px;
  font-weight: 600;
  color: var(--oc2-text-1);
}
.panel-version { font-size: 12px; }
.panel-runtime { font-size: 12px; }

.panel-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  padding: 14px 0;
  border-bottom: 1px solid var(--oc2-row-line);
}

.panel-install {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 14px 0;
  border-bottom: 1px solid var(--oc2-row-line);
}
.panel-field {
  display: flex;
  align-items: center;
  gap: 10px;
}
.panel-buttons {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.panel-backups { padding-top: 14px; }
.panel-backups-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  margin-bottom: 8px;
}
.panel-empty { font-size: 12.5px; line-height: 1.6; }
.panel-hint {
  margin: 0;
  font-size: 12.5px;
  line-height: 1.6;
}
.backup-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 7px 0;
  border-bottom: 1px dashed var(--oc2-row-line);
}
.backup-row:last-child { border-bottom: 0; }
/*
 * 备份行文本：`时间 · 路径`。
 *
 * 时间不参与省略（它是最短的辨识信息，必须始终可见），路径单独占剩余宽度
 * 并在过长时省略；两者的 title 都保留完整路径。
 */
.backup-label {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 5px;
  font-size: 11.5px;
  color: var(--oc2-text-3);
}
.backup-time { flex: 0 0 auto; color: var(--oc2-text-2); }
.backup-sep { flex: 0 0 auto; color: var(--oc2-text-4); }
.backup-path {
  flex: 1;
  min-width: 0;
  font-size: 11.5px;
  color: var(--oc2-text-3);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.backup-acts { display: flex; gap: 6px; flex: 0 0 auto; }
</style>
