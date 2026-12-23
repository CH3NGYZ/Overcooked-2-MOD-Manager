<script setup lang="ts">
/**
 * MOD 与地图共享发布详情的布局；调用方负责选中版本的依赖、资产和安装动作。
 * 说明只展示条目内容；仓库级 README 只由 MOD 传入。
 */
import { computed, h, nextTick, ref, shallowRef, watch, type HTMLAttributes } from 'vue'
import type { DependencyInstallTarget } from '../composables/useDependencyInstallGuide'
import { NButton, NDivider, NSelect, NSkeleton, NTabPane, NTabs, NTag } from 'naive-ui'
import type { SelectOption } from 'naive-ui'
import { CloseOutline, DownloadOutline } from '@vicons/ionicons5'
import { locale, t } from '../i18n'
import { selectLocalizedMarkdown } from '../localizedMarkdown'
import { packageReleaseBody } from '../packageReleaseNotes'
import { formatFileSize, formatLocalDateTime } from '../repositoryAssets'
import { repositoryHomepage } from '../providers'
import type { Provider } from '../types'
import DependencyTable, { type DependencyRow } from './DependencyTable.vue'
import MarkdownBody from './MarkdownBody.vue'
import { useReleasePanelFit } from '../composables/useReleasePanelFit'

interface ReleaseDetailAsset {
  name: string
  size?: number | null
  download_count?: number | null
}

interface ReleaseDetailVersion {
  label: string
  value: string
}

const props = withDefaults(
  defineProps<{
    title: string
    initialTab?: 'info' | 'install'

    /* ===== 说明 tab ===== */
    /** 备注（Markdown 源）。空串时显示 `noteEmptyText`。 */
    note?: string
    /** 没有备注时的灰色提示；传空串可整块不显示。 */
    noteEmptyText?: string
    /** README（Markdown 源）；空串 + 不加载 + 无错误 = 整块收起。 */
    readmeContent?: string
    /** README 文件是否确认存在（false + 不加载 + 无错误 = 整块收起）。 */
    readmeExists?: boolean
    readmeLoading?: boolean
    readmeError?: string

    /* ===== 下载安装 tab：版本 ===== */
    /** 版本下拉选项；为空时退化成纯文本（`versionFallback`）。 */
    versions?: ReleaseDetailVersion[]
    /** 当前选中的版本值（配合 `update:version`）。 */
    version?: string | null
    /** 没有下拉选项时显示的版本文本。 */
    versionFallback?: string
    /** 「版本绑定」的仓库；没有有效坐标时整列不渲染。 */
    bindingRepository?: { provider: Provider; username: string; repository: string }
    /** 当前版本的依赖声明，为空不渲染表格。 */
    dependencies?: DependencyRow[]

    /* ===== 提交日志 ===== */
    /** 日志头部显示的 tag / 名称。 */
    releaseTag?: string
    /** 发布时间（`ISO` 字符串，面板只取前 10 位日期）。 */
    publishedAt?: string | null
    /** 预发布标记（元数据标记或版本号带 `-` 后缀，由调用方判定）。 */
    prerelease?: boolean
    /** 提交日志（Markdown 源）。 */
    releaseNotes?: string
    /** 没有提交日志时的提示。 */
    logEmptyText?: string

    /* ===== 资产与主按钮 ===== */
    /** 可下载资产（两个页面都只放「会被安装的那个」——命中资产规则的文件）。 */
    assets?: ReleaseDetailAsset[]
    /** 下拉里当前选中的资产名（配合 `update:asset`）。 */
    assetValue?: string | null
    /** 仓库文件模式的文件路径（`branch/file_path`）；有值时左侧显示它。 */
    fileLabel?: string
    /** 仓库文件模式下统计区的说明文字。 */
    fileHint?: string
    /** 下拉模式且没有命中资产规则时的提示。 */
    noAssetText?: string
    /** 主按钮动作。 */
    primaryAction?: 'install' | 'refresh'
    installLabel?: string
    /** 附加禁用条件（调用方的业务判断）。 */
    actionDisabled?: boolean
    /** 需要展示的「未启用」小标签；留空不渲染。 */
    disabledLabel?: string
    installing?: boolean
    refreshing?: boolean
    /** Only an active request for this entry blocks installing from its cache, not a queue or source refresh. */
    releaseRefreshing?: boolean
    gameBlocked?: boolean
    /** 依赖跳转的精确版本；抽屉展开后引导到安装按钮。 */
    installGuide?: DependencyInstallTarget
    guideReady?: boolean
    actionHint?: string
  }>(),
  {
    note: '',
    readmeContent: '',
    readmeExists: false,
    readmeLoading: false,
    readmeError: '',
    dependencies: () => [],
    initialTab: 'info',
    versions: () => [],
    version: null,
    versionFallback: '',
    releaseTag: '',
    publishedAt: null,
    prerelease: false,
    releaseNotes: '',
    logEmptyText: '',
    assets: () => [],
    assetValue: null,
    fileLabel: '',
    fileHint: '',
    noAssetText: '',
    primaryAction: 'install',
    actionDisabled: false,
    disabledLabel: '',
    installing: false,
    refreshing: false,
    gameBlocked: false,
    guideReady: false,
    actionHint: '',
  },
)

const emit = defineEmits<{
  /** 关闭面板（头部右上角的关闭按钮）。 */
  close: []
  /** 版本下拉变化。 */
  'update:version': [value: string]
  /** 资产下拉变化。 */
  'update:asset': [value: string]
  /** 主按钮：安装当前选中版本（无 tag 时由调用方回退到最新）。 */
  install: [tag?: string, asset?: string]
  /** 主按钮：刷新（没有缓存 Release 时）。 */
  refresh: []
  /** 依赖表里可点的状态标签被点击（跳到对应的仓库 / 本地卡片，由调用方决定）。 */
  'dependency-jump': [row: DependencyRow]
}>()

/** 说明 / 下载安装；切换由面板自己持有，调用方换条目时用 `:key` 重置。 */
const activeTab = ref<'info' | 'install'>(props.initialTab)
function tabButtonProps(tab: typeof activeTab.value): HTMLAttributes {
  return {
    role: 'button', tabindex: 0, 'aria-pressed': activeTab.value === tab,
    onKeydown(event) {
      if (event.key !== 'Enter' && event.key !== ' ') return
      event.preventDefault()
      activeTab.value = tab
    },
  }
}
const guideHighlighted = shallowRef(false)
watch([() => props.installGuide, () => props.guideReady, () => props.actionDisabled], async () => {
  const guide = props.installGuide
  guideHighlighted.value = false
  if (!guide || !props.guideReady) return
  activeTab.value = 'install'
  await nextTick()
  if (props.installGuide !== guide || !props.guideReady || props.actionDisabled) return
  guideHighlighted.value = true
  panelElement.value?.querySelector<HTMLButtonElement>('.install-primary')?.focus({ preventScroll: true })
}, { immediate: true, flush: 'post' })
watch(() => props.initialTab, value => { activeTab.value = value })

/* ===== 说明 tab ===== */
/** README 区域是否出现：加载中、请求失败、有内容时都显示。 */
const readmeText = computed(() => selectLocalizedMarkdown(props.readmeContent, locale.value))
const readmeSectionVisible = computed(() => {
  if (props.readmeLoading) return true
  if (props.readmeError) return true
  return !!props.readmeExists && !!readmeText.value.trim()
})
/** 备注为空时的兜底文案；`noteEmptyText` 传空串表示「什么都不显示」。 */
const noteEmptyVisible = computed(() => props.noteEmptyText !== '')
const emptyNoteText = computed(() => props.noteEmptyText || t('tools.thisRepositoryHasNoNote'))

/* ===== 下载安装 tab ===== */
const versionText = computed(() => props.versionFallback || props.version || '—')
const versionBinding = computed(() => {
  const binding = props.bindingRepository
  if (!binding) return null
  const username = binding.username?.trim()
  const repository = binding.repository?.trim()
  // 与后端仓库坐标一致：必须是两个独立的非空路径段，不能被 URL 折叠。
  if (!username || !repository || [username, repository].some(part => /^\.{1,2}$|[\s\\/:?#\p{Cc}]/u.test(part))) return null
  return { label: `${username}/${repository}`, href: repositoryHomepage(binding.provider, username, repository) }
})
/** 资产区用本地时间的时分秒；UTC 的 `published_at` 直接截日期会跨时区错位。 */
const publishedDateTime = computed(() => formatLocalDateTime(props.publishedAt))
const logText = computed(() => {
  const body = packageReleaseBody(props.releaseNotes, locale.value)
  return body.trim() ? body : ''
})
const emptyLogText = computed(() => props.logEmptyText || t('modsLocal.thisReleaseHasNoNotes'))

/** 版本下拉与资产下拉的 Naive 选项（外部传入的是纯数据，`SelectMixedOption` 要求 `type`，这里统一转换）。 */
const versionOptions = computed<SelectOption[]>(() =>
  props.versions.map((item) => ({ label: item.label, value: item.value })),
)
const assetOptions = computed<SelectOption[]>(() =>
  props.assets.map((asset) => ({ label: asset.name, value: asset.name })),
)

/**
 * 资产选项：文件名在左，发布时间 / 大小 / 下载次数在右。
 *
 * 这些信息原本是下拉外的一排标签，会挤占安装行宽度；收进选项后，收起状态
 * 只显示文件名（见下面 `.asset-option-meta` 的隐藏规则），展开时才带附属
 * 信息。菜单会 teleport 到 body，scoped 样式够不到，所以布局用内联样式。
 */
function renderAssetLabel(option: SelectOption) {
  const asset = props.assets.find((item) => item.name === option.value)
  if (!asset) return String(option.label ?? '')
  const meta = [
    h(DownloadOutline, { width: 12, height: 12 }),
    h('span', String(asset.download_count ?? 0)),
    h('span', { style: { opacity: '.55' } }, '·'),
    h('span', formatFileSize(asset.size)),
  ]
  if (publishedDateTime.value) {
    meta.push(h('span', { style: { opacity: '.55' } }, '·'))
    meta.push(h('span', publishedDateTime.value))
  }
  return h(
    'div',
    {
      style: {
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'space-between',
        gap: '16px',
        width: '100%',
      },
    },
    [
      h('span', { class: 'mono', style: { fontSize: '12px' } }, asset.name),
      h(
        'span',
        {
          class: 'asset-option-meta',
          style: {
            display: 'inline-flex',
            alignItems: 'center',
            gap: '4px',
            fontSize: '11px',
            color: 'var(--oc2-text-3)',
            whiteSpace: 'nowrap',
          },
        },
        meta,
      ),
    ],
  )
}

/** 当前选中的资产（下拉模式）：找不到就回落到第一个。 */
const selectedAsset = computed<ReleaseDetailAsset | null>(
  () => props.assets.find((asset) => asset.name === props.assetValue) ?? props.assets[0] ?? null,
)
const emptyAssetText = computed(
  () => props.noAssetText || t('tools.noAssetInThisReleaseMatchesTheAssetRules'),
)
const fileHintText = computed(
  () => props.fileHint || t('tools.repositoryFileModeDownloadsThisFileDirectly'),
)

const actionIsRefresh = computed(() => props.primaryAction === 'refresh')
const actionLoading = computed(() => (actionIsRefresh.value ? props.refreshing : props.installing))
const actionDisabled = computed(() => {
  if (props.gameBlocked) return true
  if (props.actionDisabled) return true
  if (actionIsRefresh.value) return false
  if (props.releaseRefreshing) return true
  // 没有任何可安装资产 → 安装必然失败；仓库文件模式有 `fileLabel`，不受影响
  if (!props.fileLabel && !props.assets.length) return true
  return false
})
/** 安装时下发给调用方的 tag；仓库文件模式没有版本概念。 */
const installTag = computed(() => (props.fileLabel ? undefined : (props.version ?? undefined)))
/**
 * 安装时下发的资产名。
 *
 * 必须和下拉里当前显示的**是同一个**文件：后端拿它精确匹配资产，只有
 * 传下去才能保证「界面上显示的」= 「实际下载的」。仓库文件模式没有资产。
 */
const installAsset = computed(() => (props.fileLabel ? undefined : (selectedAsset.value?.name ?? undefined)))

function runPrimaryAction() {
  if (actionDisabled.value || actionLoading.value) return
  if (actionIsRefresh.value) emit('refresh')
  else emit('install', installTag.value, installAsset.value)
}

/* ===== 下载安装 tab：把「资产 / 安装」一行钉在抽屉视口内 ===== */
/*
 * 面板高度 = 抽屉可视高度，日志框吃掉剩下的空间（有下限），安装行靠
 * `margin-top: auto` 贴面板底边。高度必须用 JS 量一次抽屉：CSS 拿不到
 * 「被 Naive 抽屉裁出来的可视高度」，而 `100vh - 常数` 那类估算会随着头部、
 * 分段 tab、行高一起漂移（旧实现实测在 720 高的窗口里多算 47px）。
 */
const {
  panelElement,
  logBoxElement,
  panelStyle,
  logBoxStyle,
  isFitted,
} = useReleasePanelFit({
  activeTab,
  logText,
  dependencies: [
    () => props.version,
    () => props.assetValue,
    () => props.fileLabel,
    () => props.releaseTag,
    () => props.disabledLabel,
    () => props.dependencies,
  ],
})
const setLogBoxElement = (element: unknown) => { logBoxElement.value = element as HTMLElement | null }
</script>

<template>
  <div ref="panelElement" class="detail" data-tutorial="detail-panel"
    :class="{ 'detail--fill': isFitted }"
    :style="panelStyle">
    <!-- 分段切换：条目说明 / 版本、依赖、日志、下载 -->
    <!--
      不用 `animated`：它会给 pane 内容做高度收缩/展开动画，切到说明页时
      日志框高度从最大化被压到 0，看起来就是「突然坍缩」。面板高度已经由
      `useReleasePanelFit` 锁定，这里只需要新内容淡入。
    -->
    <n-tabs v-model:value="activeTab" type="segment" class="detail-tabs">
      <template #suffix>
        <n-button class="detail-close" quaternary circle size="small"
          :title="t('nav.close')" :aria-label="t('nav.close')" @click="emit('close')">
          <template #icon><CloseOutline /></template>
        </n-button>
      </template>
      <n-tab-pane name="info" class="info-pane" :tab-props="tabButtonProps('info')">
        <template #tab>{{ t('tools.details') }}</template>
        <h3 class="info-title">{{ title }}</h3>
        <slot name="before-note" />
        <MarkdownBody v-if="note" class="note" :source="note" />
        <section v-else-if="noteEmptyVisible" class="note muted">{{ emptyNoteText }}</section>

        <!-- README：加载中显示骨架动画；文件不存在时整块（含分割线）收起 -->
        <Transition name="readme-collapse">
          <div v-if="readmeSectionVisible" class="readme-section">
            <n-divider />

            <section class="readme">
              <Transition name="readme-content" mode="out-in">
                <div v-if="readmeLoading" key="loading" class="readme-loading" role="status"
                  :aria-label="t('tools.loadingRepositoryReadme')">
                  <!-- 宽度与圆角统一在 .readme-loading :deep(.n-skeleton) 里定义 -->
                  <n-skeleton text class="skeleton-line" />
                  <n-skeleton text class="skeleton-line" />
                  <n-skeleton text class="skeleton-line" />
                  <n-skeleton text class="skeleton-line" />
                </div>
                <div v-else-if="readmeError" key="error" class="muted">{{ readmeError }}</div>
                <MarkdownBody v-else key="body" :source="readmeText" />
              </Transition>
            </section>
          </div>
        </Transition>
      </n-tab-pane>

      <!-- 面板 2：下载安装（版本选择 / 依赖 / 更新日志 / 资产与安装） -->
      <n-tab-pane name="install" class="install-pane" :tab-props="tabButtonProps('install')">
        <template #tab>{{ t('modsOnline.downloadAndInstall') }}</template>
        <!-- 指标 + 安装合并区：版本下拉 / 版本绑定 / 资产信息 / 安装 -->
        <div class="summary">
          <div class="summary-row">
            <div class="metric metric-version">
              <span class="muted">{{ t('tools.selectVersion') }}</span>
              <n-select v-if="versions.length" :value="version" class="version-select" size="small"
                :options="versionOptions" :placeholder="t('tools.selectVersion')"
                @update:value="(value: string) => emit('update:version', value)" />
              <b v-else class="mono">{{ versionText }}</b>
            </div>
            <div v-if="versionBinding" class="metric metric-id">
              <span class="muted">{{ t('tools.versionBinding') }}</span>
              <a class="mono binding-link" :href="versionBinding.href">{{ versionBinding.label }}</a>
            </div>
          </div>

          <template v-if="dependencies.length">
            <n-divider :theme-overrides="{ color: 'var(--oc2-row-line)' }" />
            <DependencyTable :rows="dependencies" @jump="(row) => emit('dependency-jump', row)" />
          </template>

          <div class="release-log">
            <div class="log-head">
              <b class="log-title">{{ t('dialogs.packageReleaseNotes') }}</b>
              <b class="mono">{{ releaseTag }}</b>
              <n-tag v-if="prerelease" size="small" type="warning">{{ t('modsOnline.preRelease') }}</n-tag>
            </div>
            <div :ref="setLogBoxElement" class="log-box" :class="{ 'log-empty muted': !logText }" :style="logBoxStyle">
              <MarkdownBody v-if="logText" :source="logText" />
              <template v-else>{{ emptyLogText }}</template>
            </div>
          </div>

          <!-- 资产选择 / 大小与下载次数 / 安装按钮 -->
          <p v-if="actionHint" class="install-action-hint" role="alert">{{ actionHint }}</p>
          <div class="install-row">
            <!-- 左侧：可选已识别的 Release 资产（或仓库文件模式的文件） -->
            <n-select v-if="assets.length" class="asset-select" size="small"
              :value="selectedAsset?.name ?? null"
              :options="assetOptions"
              :placeholder="t('tools.selectFile')"
              :render-label="renderAssetLabel"
              :menu-props="{ style: { minWidth: '440px' } }"
              @update:value="(value: string) => emit('update:asset', value)" />
            <span v-else-if="fileLabel" class="asset-select-file mono">{{ fileLabel }}</span>
            <span v-else class="asset-select-file muted">{{ emptyAssetText }}</span>

            <!-- 资产模式的附属信息已收进下拉选项；仓库文件模式仍需要一句说明 -->
            <span v-if="fileLabel" class="muted file-hint">{{ fileHintText }}</span>

            <!-- 最右：安装 / 刷新 -->
            <n-button type="primary" class="install-primary" :class="{ 'install-primary--guided': guideHighlighted }"
              :loading="actionLoading" :disabled="actionDisabled" @click="runPrimaryAction">
              <DownloadOutline v-if="!actionIsRefresh" width="15" height="15" />{{ actionIsRefresh
                ? t('common.action.refresh')
                : installLabel || t('common.action.install') }}
            </n-button>
          </div>

          <!-- 仓库文件模式的下载方式已由安装行表达，这里只保留未启用提示 -->
          <div v-if="disabledLabel" class="summary-tags">
            <n-tag size="small" :bordered="false">{{ disabledLabel }}</n-tag>
          </div>
        </div>
      </n-tab-pane>
    </n-tabs>
  </div>
</template>

<style scoped>
.detail {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 16px 18px 20px;
  border: 1px solid var(--oc2-row-line);
  border-radius: 14px;
  background: var(--oc2-card);
  /* 面板切换由 n-tabs 自己裁剪，这里只兜底裁掉圆角外的内容 */
  overflow: clip;
  /*
   * 面板铺满抽屉内容区。
   *
   * 抽屉 `n-drawer-content` 的 body-content 容器带 `.drawer-detail-body`
   * （规则在 global.css：flex 列 + `min-height: 100%`）：内容比抽屉短时，
   * 面板被拉到抽屉底边；内容更长时面板按内容长高，由抽屉 body 滚动。
   *
   * `flex-shrink: 0` 是下限的保障：抽屉不够高时面板**不压缩**，而是照自身
   * 内容高度长出去、让抽屉 body 出现滚动条。若允许收缩，下载安装页里
   * 日志框的最小高度就会顶破父层、压到下面的资产/安装行上（实测重叠）。
   */
  flex: 1 0 auto;
}
/* 量测态：临时按内容长高，量完立刻换回锁定的像素高度（同一个任务内完成，不闪）。 */
/*
 * 分段切换用 Naive 的 n-tabs type="segment"：
 * 撑满容器宽度、选中项自动使用主题色，这里只补一处间距。
 */
.detail-tabs :deep(.n-tabs-nav) { margin-bottom: 2px; }
.detail-tabs :deep(.n-tabs-tab:focus-visible) { outline: 2px solid var(--oc2-accent); outline-offset: -2px; }
/* 面板内部保持纵向间距；Naive 的默认 pane padding 由它自己的变量控制 */
.detail-tabs :deep(.n-tab-pane) {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding-top: 12px;
}
/*
 * 下载安装页：面板高度 = 抽屉可视高度，安装行钉在面板底边、留在视口内。
 *
 * 说明页**不加**这个类（按内容自然长高，长 README 由抽屉 body 滚动）。
 *
 * 高度由 `useReleasePanelFit` 量出抽屉可视高度后写成内联像素（`panelStyle`），
 * 面板内部每一层都是 flex 列，剩余高度一路传到日志框：日志长了在框内滚，
 * 短了长高补齐，安装行靠 `margin-top: auto` 贴底。
 *
 * 为什么不能只靠 flex 自己长：日志一长，`.detail` 只涨不缩（`flex: 1 0 auto`），
 * 面板跟着变高，安装行被推到抽屉折叠线以下 —— 用户得先滚抽屉才能看见按钮，
 * 正是这次要修掉的行为。改成「锁面板高度 + 日志框内滚」后按钮恒在面板底边。
 *
 * 两条关键约束，缺一条就会出问题：
 *
 * 1. 每一层都必须是 flex 列：中间任何一层是 `height: auto` 的块级盒，
 *    高度就传不到日志框（早先用 `100vh - 410px` 估算正是因此差出几十像素）。
 * 2. 视口连日志最低高度都放不下时（矮窗口），`useReleasePanelFit` 回退成「不锁
 *    面板高度」：此时面板按内容长高、由抽屉 body 滚动，按钮需要滚一下才可见。
 *    硬锁高度会把安装行裁掉（`.detail` 是 `overflow: clip`），比滚动更糟。
 */
.detail--fill .detail-tabs { flex: 1 1 auto; min-height: 0; }
.detail--fill .detail-tabs :deep(.n-tabs-pane-wrapper) {
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
}
.detail--fill .detail-tabs :deep(.install-pane) { flex: 1 1 auto; min-height: 0; }
/* 切换 tab 时新 pane 淡入，避免硬切；高度由面板锁定，不参与动画 */
.detail-tabs :deep(.n-tab-pane) { animation: detail-pane-in .16s ease; }
@keyframes detail-pane-in {
  from { opacity: 0; }
  to { opacity: 1; }
}
/* 高度锁只服务安装页；说明页内容始终自然撑开，由抽屉统一滚动。 */
.detail--fill .summary { flex: 1 1 auto; min-height: 0; }
.detail--fill .release-log { flex: 1 1 auto; min-height: 0; }
/* 固定行不参与伸缩：只有日志框吸收剩余高度 */
.detail--fill .summary-row,
.detail--fill .summary > :deep(.dep-block),
.detail--fill .log-head,
.detail--fill .install-row { flex: 0 0 auto; }
/* 日志框吸收剩余高度：内容长了在框内滚，短了长高补齐，安装行靠 margin 贴底 */
.detail--fill .log-box { flex: 1 1 auto; min-height: 0; }
/* 日志与按钮之间的空白：短日志时把安装行顶到面板底边 */
.detail--fill .install-row { margin-top: auto; }
.detail-close { color: var(--oc2-text-3); }
.detail-close:hover { color: var(--oc2-accent); }
.info-title { margin: 0; font-size: 16px; line-height: 1.4; color: var(--oc2-text-1); overflow-wrap: anywhere; }

/* 指标 + 安装合并区 */
.summary {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border: 1px solid var(--oc2-row-line);
  border-radius: 10px;
  background: var(--oc2-sunken);
}
.summary-row {
  /* 版本列按内容自适应（不挤压版本号），版本绑定吃掉剩余空间 */
  display: grid;
  grid-template-columns: minmax(120px, max-content) minmax(0, 1fr);
  gap: 12px;
  align-items: start;
}
/*
 * 第二段：提交日志。
 *
 * 高度由面板内部 flex 链分配（`.detail--fill .release-log` 吃掉剩余空间），
 * 这里不写固定高度：短日志时长高、长日志时由内部的 `.log-box` 内滚。
 */
.release-log {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding-top: 8px;
  border-top: 1px solid var(--oc2-row-line);
}
.log-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  min-width: 0;
}
.log-head b {
  font-size: 12.5px;
  color: var(--oc2-text-1);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 100%;
}
.log-head .log-title { flex: 0 0 auto; max-width: none; font-size: 12px; }
/*
 * 日志框：高度由面板的 flex 链分配（`.detail--fill .log-box`），只有下限
 * `RELEASE_LOG_MIN_HEIGHT` 由 `logBoxStyle` 写成内联 `min-height` —— 它是
 * `releasePanelFit.ts` 的唯一来源，别在这里再写一份常数。
 *
 * 内容比可用高度高时**在框内滚动**，按钮因此不会被顶出视口。
 * `overflow-y: auto` 是常态（长日志内滚）；横向留在框内，长代码行不把抽屉撑出
 * 横向滚动条。
 *
 * `overscroll-behavior: auto`（**不能是 contain**）：日志内容不足、或滚到两端时，
 * 滚轮必须继续交给父级 —— 抽屉自己的 `.n-scrollbar-container` 才是「整个右侧
 * 卡片」真正能滚的那一层。之前写 contain 把链条掐死在日志框里，滚轮落在日志框
 * 上时整个面板一动不动；只要日志框放手，原生滚动链就会把这次滚轮交给抽屉，
 * 而抽屉那层在 global.css 里是 contain，滚到底也不会外溢到背后的地图列表。
 *
 * 为什么不用 `position: sticky` 钉底部：n-tabs 的 pane 容器带 `overflow: hidden`，
 * sticky 会以它为滚动容器，抽屉 body 滚动时不会生效。
 */
.log-box {
  padding: 8px 10px;
  border: 1px solid var(--oc2-row-line);
  border-radius: 8px;
  background: var(--oc2-card);
  font-size: 12px;
  --markdown-font-size: 12px;
  overflow-y: auto;
  overscroll-behavior: auto;
}
.log-box.log-empty {
  display: grid;
  place-items: center;
  min-height: 56px;
  font-size: 12px;
}
.metric {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}
.metric b {
  font-size: 13px;
  color: var(--oc2-text-1);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.metric-version {
  /* 版本列只有 1/6 宽：下拉撑满该列，靠省略号处理长版本号 */
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}
.version-select {
  /* 宽度随所选版本号内容自适应（不截断版本号），列宽也由内容决定 */
  display: inline-flex !important;
  width: auto !important;
  min-width: 0;
}
.version-select :deep(.n-base-selection) {
  min-width: 0;
}
.version-select :deep(.n-base-selection-label) {
  padding-right: 24px;
}
/*
 * 下拉框后缀：Naive 用 n-base-loading 包装箭头，未 loading 时里面是
 * placeholder。这里只保留箭头、隐藏多余的占位层，避免出现看似转圈的圆。
 */
.version-select :deep(.n-base-loading),
.asset-select :deep(.n-base-loading) {
  width: 16px;
  height: 16px;
}
.version-select :deep(.n-base-loading__placeholder),
.asset-select :deep(.n-base-loading__placeholder) {
  display: block;
}
.version-select :deep(.n-base-selection-input) {
  min-width: 0;
  overflow: visible;
}
.version-select :deep(.n-base-selection-input__content) {
  /* 不省略：版本号完整显示，宽度由内容撑开 */
  overflow: visible;
  text-overflow: clip;
  white-space: nowrap;
}
.binding-link {
  align-self: flex-start;
  max-width: 100%;
  color: var(--oc2-accent);
  font-size: 11.5px;
  font-weight: bold;
  text-decoration: underline;
  text-underline-offset: .15em;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.binding-link:focus-visible { outline: 2px solid var(--oc2-accent); outline-offset: 2px; }
.summary-tags { display: flex; gap: 6px; flex-wrap: wrap; }
/* 安装行：资产下拉 / 大小与下载次数 / 安装按钮 */
.install-row {
  display: flex;
  align-items: center;
  gap: 12px;
  /* 一行放到底：资产占满剩余宽度，安装按钮固定在最右 */
  flex-wrap: nowrap;
  padding-top: 8px;
  border-top: 1px solid var(--oc2-row-line);
}
.asset-select {
  /* 下拉吸收所有剩余空间，不再设上限 */
  flex: 1 1 auto;
  min-width: 0;
  max-width: none;
}
.asset-select-file {
  flex: 1 1 auto;
  min-width: 0;
  max-width: none;
  font-size: 12px;
  color: var(--oc2-text-1);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* 安装按钮不参与收缩，永远贴最右 */
.install-row :deep(.n-button) { flex: 0 0 auto; }
.install-action-hint { color: var(--oc2-danger, #dc4545); font-size: 12px; margin: 8px 0; }
.install-primary--guided { outline: 2px solid var(--oc2-accent); outline-offset: 4px;
}
.install-primary--guided::after { content: ''; position: absolute; inset: -7px; border-radius: inherit;
  box-shadow: 0 0 0 4px color-mix(in srgb, var(--oc2-accent) 35%, transparent);
  pointer-events: none; animation: dependency-install-pulse 700ms ease-out 3; opacity: 0; }
@keyframes dependency-install-pulse {
  from { opacity: 1; }
  to { opacity: 0; }
}
@media (prefers-reduced-motion: reduce) {
  .install-primary--guided::after, .detail-tabs :deep(.n-tab-pane) { animation: none; }
}
/* 仓库文件模式的说明文字：空间不足时省略，不挤压文件名与按钮 */
.file-hint {
  flex: 0 1 auto;
  min-width: 0;
  font-size: 12px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* 收起状态只显示文件名：附属信息留在展开的选项里 */
.asset-select :deep(.n-base-selection-label .asset-option-meta) { display: none; }
/* 分隔线由 Naive 的 n-divider 负责，这里只收紧它的上下间距 */
.detail-tabs :deep(.n-divider) { margin: 2px 0; }
/* 备注区与 README 用同一套 Markdown 样式，这里只补外层间距。 */
.note {
  margin: 0;
}

/* README：内容决定高度，不额外留底部空白（骨架态自己撑高） */
.readme { margin: 0; padding: 0; }
/* README 整块（含分割线）在「文件不存在」时平滑收起，而不是瞬间消失 */
.readme-section {
  overflow: hidden;
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.readme-collapse-enter-active,
.readme-collapse-leave-active {
  overflow: hidden;
  transition: max-height .26s cubic-bezier(.4, 0, .2, 1), opacity .2s ease;
  max-height: 4000px;
  opacity: 1;
}
.readme-collapse-enter-from,
.readme-collapse-leave-to {
  max-height: 0;
  opacity: 0;
}
/* 内容切换（骨架 → 正文 / 错误）：向下展开与向上收起走同一组参数，保持对称 */
.readme-content-enter-active,
.readme-content-leave-active {
  transition: opacity .18s ease, transform .18s ease;
}
.readme-content-enter-from {
  opacity: 0;
  transform: translateY(-6px);
}
.readme-content-leave-to {
  opacity: 0;
  transform: translateY(6px);
}
/* 加载骨架：用 Naive 的 n-skeleton，这里只保留纵向间距 */
/*
 * 加载骨架：高度由内容自己决定，不再预留 min-height。
 * 旧版是 1em 高的满宽矩形，为了不让 README 区域在加载完成时塌缩才垫了
 * 88px；现在骨架条本身只有 9px 高，继续留 88px 会在动画下方空出一大段。
 */
.readme-loading {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
/*
 * 骨架条：Naive 的 n-skeleton 默认是 1em 高的实心矩形，满宽一条很抢眼。
 * 改成圆角长条并缩窄到原宽度的 2/3 左右 —— 骨架只是占位，
 * 不该比真实内容更醒目；长短交错读起来像段落而不是几个色块。
 */
.readme-loading :deep(.n-skeleton) {
  height: 9px;
  border-radius: 999px;
}
.readme-loading :deep(.skeleton-line:nth-child(1)) { width: 66%; }
.readme-loading :deep(.skeleton-line:nth-child(2)) { width: 58%; }
.readme-loading :deep(.skeleton-line:nth-child(3)) { width: 66%; }
.readme-loading :deep(.skeleton-line:nth-child(4)) { width: 42%; }

@media (prefers-reduced-motion: reduce) {
  .readme-content-enter-active,
  .readme-content-leave-active { transition: none; }
}
@media (prefers-reduced-motion: reduce) {
  .readme-collapse-enter-active,
  .readme-collapse-leave-active { transition: none; }
}
</style>
