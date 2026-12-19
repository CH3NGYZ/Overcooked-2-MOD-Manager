import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { effectScope, ref, toRaw } from 'vue'
import { appUpdateState, beginAppUpdateCheck, finishAppUpdateCheck } from '../src/appUpdateState.ts'
import { activeDownloadProgress, beginDownloadTask, downloadTaskState, endDownloadTask, updateDownloadProgress } from '../src/downloadTask.ts'
import { backendMessageOf } from '../src/locale/backend.ts'
import { LOCALE_CODES } from '../src/locale/types.ts'
import { toolsUiDiyMaintenance } from '../src/locale/tools/diyMaintenance.ts'

beginAppUpdateCheck()
finishAppUpdateCheck({ distribution: 'standalone', all_failed: false, update: null })
const boundary = globalThis.__diyMaintenanceTest = {}
registerHooks({
  resolve(specifier, context, next) {
    return next(['../services/tauri', '../modChanges/store', './useModRepositoryRefresh'].includes(specifier) ? `${specifier}.ts` : specifier, context)
  },
  load(url, context, next) {
    if (url.endsWith('/src/services/tauri.ts')) {
      return { format: 'module', shortCircuit: true, source: 'export const api = globalThis.__diyMaintenanceTest' }
    }
    if (url.endsWith('/src/modChanges/store.ts')) {
      return { format: 'module', shortCircuit: true, source: 'export const markModChangesApplied = () => globalThis.__diyMaintenanceTest.onCommitted()' }
    }
    if (url.endsWith('/src/composables/useModRepositoryRefresh.ts')) {
      return { format: 'module', shortCircuit: true, source: 'export const useModRepositoryRefresh = () => ({ anyRefreshing: { value: false } })' }
    }
    return next(url, context)
  },
})
const { useDiyMaintenance } = await import('../src/composables/useDiyMaintenance.ts')

const saves = 'D:/OC2/BepInEx/plugins/OC2DIYLevel/savefiles'
const levels = 'D:/OC2/BepInEx/plugins/OC2DIYLevel/levels'
const repairBackup = 'E:/OC2ModManager/backups/diy-repair/fixture'
const saveBackup = 'E:/OC2ModManager/backups/DIYLevelSaves.backup-20261130125000-fixture'
const packages = [
  { node_id: 'mod:diy', candidate_id: 'diy-v0.11.1', label: 'DIYLevel', tag: 'v0.11.1', stage: 'queued' },
  { node_id: 'mod:web', candidate_id: 'web-v4.0.0', label: 'DIYLevelRuntimeWLoader', tag: 'v4.0.0', stage: 'queued' },
]
const committed = { steps: { backup: 'applied', download: 'applied', install: 'applied', finalize: 'applied' }, amounts: {}, packages: [], activity: null }
const preview = (savefilesPath = saves, levelsPath = levels, gameRunning = false) => ({
  game_directory: 'D:/OC2',
  plugins_directory: 'D:/OC2/BepInEx/plugins',
  diy_level: {
    dll_path: 'D:/OC2/BepInEx/plugins/OC2DIYLevel/DIYLevel.dll', version: '0.11.1',
    savefiles_path: savefilesPath, levels_path: levelsPath,
  },
  game_running: gameRunning,
  revision: 'observed-disk-revision',
  repair_packages: packages,
})

function mount(suite, inspect = async () => preview()) {
  const calls = []
  const commits = []
  boundary.onCommitted = () => { commits.push(true) }
  boundary.inspectDiyMaintenance = () => { calls.push(['inspect']); return inspect() }
  boundary.repairDiyLevels = async request => { calls.push(['repair', request]); return { ok: true, message: '', backup_path: repairBackup, progress: committed } }
  boundary.backupDiySavefiles = async revision => { calls.push(['backup', revision]); return { backup_path: saveBackup } }
  const scope = effectScope()
  suite.after(() => scope.stop())
  const mode = ref(null)
  return { mode, calls, commits, state: scope.run(() => useDiyMaintenance(mode)) }
}

const settle = () => new Promise(resolve => setImmediate(resolve))

test('opening is read-only and an older inspection cannot replace a reopened dialog', async suite => {
  let finishOldRead
  const oldRead = new Promise(resolve => { finishOldRead = resolve })
  const { mode, calls, state } = mount(suite, () => calls.length === 1 ? oldRead : Promise.resolve(preview(null)))
  mode.value = 'repair'
  assert.equal(state.inspecting.value, true)
  mode.value = null
  mode.value = 'backup'
  await settle()
  finishOldRead(preview())
  await settle()
  assert.deepEqual(calls, [['inspect'], ['inspect']])
  assert.equal(state.preview.value.diy_level.savefiles_path, null)
  assert.equal(state.canApply.value, false)
  assert.equal(state.inspecting.value, false)
})

test('repair requires independent consent for each missing directory', async suite => {
  const { mode, calls, state } = mount(suite, async () => ({ ...preview(), diy_level: null }))
  mode.value = 'repair'
  await settle()
  assert.equal(state.canApply.value, false)
  state.skipSaves.value = true
  await state.apply()
  assert.deepEqual(calls, [['inspect']])
  state.skipLevels.value = true
  assert.equal(state.canApply.value, true)
  await state.apply()
  assert.deepEqual(calls[1], ['repair', {
    revision: 'observed-disk-revision', skip_missing_savefiles: true, skip_missing_levels: true,
  }])
  assert.equal(state.done.value, true)
  assert.equal(state.backupPath.value, repairBackup)
  mode.value = null
  mode.value = 'repair'
  await settle()
  assert.equal(state.skipSaves.value, false)
  assert.equal(state.skipLevels.value, false)
  assert.equal(state.canApply.value, false)
})

test('a running game blocks either operation even after skip acknowledgements', async suite => {
  const { mode, calls, state } = mount(suite, async () => preview(saves, null, true))
  mode.value = 'repair'
  await settle()
  state.skipLevels.value = true
  await state.apply()
  mode.value = 'backup'
  await settle()
  await state.apply()
  assert.deepEqual(calls, [['inspect'], ['inspect']])
})

test('repair sends one call, ignores present items’ skip flags, and preserves a failed repair backup', async suite => {
  const { mode, calls, commits, state } = mount(suite, async () => preview(saves, null))
  let finishRepair
  let reportProgress
  boundary.repairDiyLevels = (request, report) => {
    calls.push(['repair', request])
    reportProgress = report
    return new Promise(resolve => { finishRepair = resolve })
  }
  mode.value = 'repair'
  await settle()
  state.skipSaves.value = true
  state.skipLevels.value = true
  const operation = state.apply()
  await state.apply()
  assert.equal(state.working.value, true)
  assert.equal(state.canApply.value, false)
  assert.deepEqual(calls, [['inspect'], ['repair', {
    revision: 'observed-disk-revision', skip_missing_savefiles: false, skip_missing_levels: true,
  }]])
  const live = { steps: { backup: 'applied', download: 'applying' }, amounts: {}, packages: [{ ...packages[0], stage: 'downloading' }] }
  const failed = { steps: { backup: 'applied', install: 'failed', remove: 'rolled_back' }, amounts: {}, packages }
  reportProgress(live)
  assert.deepEqual(state.progress.value, live)
  finishRepair({ ok: false, message: 'recovery-required', backup_path: repairBackup, progress: failed })
  await operation
  reportProgress(live)
  assert.deepEqual(state.progress.value, failed)
  assert.equal(state.working.value, false)
  assert.equal(state.done.value, false)
  assert.equal(state.canApply.value, false)
  assert.equal(state.backupPath.value, repairBackup)
  assert.equal(state.error.value.reason, 'recovery-required')
  assert.deepEqual(commits, [])
})

test('repair feeds actual downloading packages to the shared floating card, clearing on verification and settlement', async suite => {
  const { mode, state } = mount(suite)
  let finishRepair
  let reportProgress
  let cancellations = 0
  boundary.cancelDownload = async () => { cancellations += 1 }
  boundary.repairDiyLevels = (_, report) => {
    reportProgress = report
    return new Promise(resolve => { finishRepair = resolve })
  }
  mode.value = 'repair'
  await settle()
  const operation = state.apply()
  const snapshot = (item, stage, download) => ({
    steps: { backup: 'applied', download: 'applying' }, amounts: {}, packages: [{ ...item, stage, download }],
  })
  const transfer = { label: 'DIYLevel', downloaded: 50, total: 100, phase: 'downloading', route: 'direct', finished: false }
  assert.equal(downloadTaskState.running, null)
  reportProgress(snapshot(packages[0], 'downloading', transfer))
  const repairTask = downloadTaskState.running
  assert.deepEqual(activeDownloadProgress.value, transfer)
  reportProgress(snapshot(packages[0], 'verifying', { ...transfer, downloaded: 100, finished: true }))
  assert.equal(activeDownloadProgress.value, null)
  await repairTask.cancel()
  assert.equal(cancellations, 0, 'verification must not cancel a download')
  const next = { ...transfer, label: 'Web loader', route: 'proxy', race: { id: 123 } }
  reportProgress(snapshot(packages[1], 'downloading', next))
  assert.equal(downloadTaskState.running.id, repairTask.id)
  assert.deepEqual(activeDownloadProgress.value, next)
  await repairTask.cancel()
  assert.equal(cancellations, 1)
  reportProgress(snapshot(packages[1], 'downloading', { ...next, downloaded: 75 }))
  assert.equal(activeDownloadProgress.value, null, 'late bytes after cancellation must not restore the card')
  await repairTask.cancel()
  assert.equal(cancellations, 1, 'a hidden cancelled download cannot make another cancel request')
  finishRepair({ ok: false, message: 'download.cancelled', backup_path: repairBackup, progress: committed })
  await operation
  reportProgress(snapshot(packages[1], 'downloading', next))
  assert.equal(downloadTaskState.running, null)
  assert.equal(downloadTaskState.failure, null, 'only the repair modal handles failure')
})

test('staging and finalization expose the reported activity and wait for the repair result', async suite => {
  const { mode, commits, state } = mount(suite)
  let finishRepair
  let reportProgress
  boundary.repairDiyLevels = (_, report) => {
    reportProgress = report
    return new Promise(resolve => { finishRepair = resolve })
  }
  mode.value = 'repair'
  await settle()
  const operation = state.apply()
  const verifiedPackages = packages.map(item => ({ ...item, stage: 'ready' }))
  const staging = {
    steps: { backup: 'applied', download: 'applied', prepare: 'applying' },
    amounts: { prepare: { completed: 1024, total: 2048, unit: 'bytes' } }, packages: verifiedPackages,
    activity: { step: 'prepare', phase: 'restore_data' },
  }
  const wrappingUp = {
    steps: { ...committed.steps, prepare: 'applied', saves: 'applied', levels: 'applied', finalize: 'applying' },
    amounts: {}, packages: verifiedPackages, activity: { step: 'finalize', phase: 'cleanup' },
  }
  for (const snapshot of [staging, wrappingUp]) {
    reportProgress(snapshot)
    await settle()
    assert.deepEqual(state.progress.value, snapshot)
    assert.equal(state.working.value, true)
    assert.equal(state.done.value, false)
    assert.equal(state.canApply.value, false)
    assert.equal(activeDownloadProgress.value, null)
    assert.deepEqual(commits, [])
  }
  finishRepair({ ok: true, message: '', backup_path: repairBackup, progress: committed })
  await operation
  assert.equal(state.progress.value.steps.finalize, 'applied')
  assert.equal(state.progress.value.activity, null)
  assert.equal(state.working.value, false)
  assert.equal(state.done.value, true)
  assert.deepEqual(commits, [true])
})

test('an old repair transfer cannot update, cancel or clear a later download', async suite => {
  const { mode, state } = mount(suite)
  let finishRepair
  let reportProgress
  let cancellations = 0
  boundary.cancelDownload = async () => { cancellations += 1 }
  boundary.repairDiyLevels = (_, report) => {
    reportProgress = report
    return new Promise(resolve => { finishRepair = resolve })
  }
  mode.value = 'repair'
  await settle()
  const operation = state.apply()
  const transfer = { label: 'DIYLevel', downloaded: 50, total: 100, finished: false }
  const live = { steps: { download: 'applying' }, amounts: {}, packages: [{ ...packages[0], stage: 'downloading', download: transfer }] }
  reportProgress(live)
  const repairTask = downloadTaskState.running
  const current = beginDownloadTask({ label: 'Other', retry() {} })
  suite.after(() => endDownloadTask(current))
  const other = { ...transfer, label: 'Other' }
  updateDownloadProgress(other, current)
  reportProgress(live)
  await repairTask.cancel()
  finishRepair({ ok: true, message: '', backup_path: repairBackup, progress: committed })
  await operation
  assert.equal(cancellations, 0)
  assert.equal(downloadTaskState.running.id, current)
  assert.deepEqual(activeDownloadProgress.value, other)
})

test('save backup needs data and calls only the standalone backup command', async suite => {
  let observed = preview(null)
  const { mode, calls, commits, state } = mount(suite, async () => observed)
  mode.value = 'backup'
  await settle()
  await state.apply()
  assert.deepEqual(calls, [['inspect']])
  observed = { ...preview(), revision: 'newer-revision' }
  await state.inspect()
  await state.apply()
  assert.deepEqual(calls, [['inspect'], ['inspect'], ['backup', 'newer-revision']])
  assert.equal(state.done.value, true)
  assert.equal(state.backupPath.value, saveBackup)
  assert.deepEqual(commits, [])
})

test('an unattributed data directory prevents both repair and save backup', async suite => {
  const reason = `tools.diyUnlocatedData?path=${encodeURIComponent(saves)}`
  const { mode, calls, state } = mount(suite, async () => { throw reason })
  for (const action of ['repair', 'backup']) {
    mode.value = action
    await settle()
    state.skipSaves.value = true
    state.skipLevels.value = true
    await state.apply()
    assert.equal(state.preview.value, null)
    assert.equal(state.canApply.value, false)
    assert.equal(state.error.value.reason, reason)
    const message = backendMessageOf(reason)
    assert.ok(message.includes(saves))
    assert.ok(!message.includes('tools.diyUnlocatedData'))
  }
  assert.deepEqual(calls, [['inspect'], ['inspect']])
})

test('required app update blocks maintenance after a successful directory inspection', async suite => {
  const previous = { ...toRaw(appUpdateState) }
  suite.after(() => Object.assign(toRaw(appUpdateState), previous))
  const { mode, calls, state } = mount(suite)
  mode.value = 'repair'
  await settle()
  assert.equal(state.canApply.value, true)
  assert.equal(beginAppUpdateCheck(), true)
  finishAppUpdateCheck({ distribution: 'standalone', update: { install_mode: 'unavailable' }, all_failed: false })
  await state.apply()
  assert.equal(state.canApply.value, false)
  assert.deepEqual(calls, [['inspect']])
})

test('repair and backup entries share one group and the modal blocks normal departure during work', () => {
  const source = path => readFileSync(new URL(path, import.meta.url), 'utf8')
  assert.match(source('../src/views/ToolsView.vue'), /<DiyMaintenanceGroup\s*\/>/)
  const group = source('../src/components/tools/DiyMaintenanceGroup.vue')
  assert.match(group, /<SettingsGroup[^>]+data-testid="diy-maintenance-group"[\s\S]+data-testid="diy-repair-entry"[\s\S]+data-testid="diy-save-backup-entry"[\s\S]+<\/SettingsGroup>/)
  const modal = source('../src/components/tools/DiyMaintenanceDialog.vue')
  assert.match(modal, /usePageLeaveGuard\(\{ busy: working,/)
  const dialogs = [...modal.matchAll(/<AppModal\b[\s\S]*?<\/AppModal>/g)].map(([dialog]) => dialog)
  assert.equal(dialogs.length, 2)
  const [maintenanceDialog, completionDialog] = dialogs
  assert.match(maintenanceDialog, /:show="mode !== null && !\(done && activeMode === 'repair'\)"/)
  assert.match(modal, /:max-width="activeMode === 'repair' \? '90%' : 'min\(620px, 95%\)'" :max-height="activeMode === 'repair' \? '90%' : undefined"/)
  assert.match(modal, /:closable="!working" :mask-closable="false"/)
  assert.match(maintenanceDialog, /@update:show="close" @after-leave="afterMaintenanceLeave"/)
  assert.doesNotMatch(maintenanceDialog, /diy-repair-completion|sponsorImage|diyRepairCompletionTestGame/)
  assert.match(completionDialog, /:show="completionOpen" :title="t\('tools\.diyRepairCompletionTitle'\)"/)
  assert.match(completionDialog, /<section class="diy-repair-completion"[^>]+data-testid="diy-repair-completion"/)
  assert.match(completionDialog, /tools\.diyRepairCompletionTestGame/)
  assert.match(modal, /import sponsorImage from '\.\.\/\.\.\/assets\/collectionCode\.jpg'/)
  assert.match(completionDialog, /:src="sponsorImage"[^>]+data-testid="diy-repair-appreciation-code"/)
  assert.match(completionDialog, /tools\.diyRepairAppreciationPrompt/)
  assert.match(completionDialog, /data-testid="diy-repair-completion-confirm" @click="closeCompletion\(\)"/)
  assert.match(completionDialog, /t\('common\.action\.ok'\)/)
  assert.match(completionDialog, /max-height="90%"/)
  assert.match(modal, /@media \(max-height: 420px\)[\s\S]+n-card-header[\s\S]+n-card-content[\s\S]+app-modal-footer/)
  assert.match(modal, /function afterMaintenanceLeave\(\)\s*\{\s*if \(done\.value && activeMode\.value === 'repair' && mode\.value === 'repair'\) completionOpen\.value = true/)
  assert.match(modal, /function closeCompletion\(visible = false\)[\s\S]+completionOpen\.value = false[\s\S]+mode\.value = null/)
  assert.match(maintenanceDialog, /<template v-if="!working && !\(done && activeMode === 'repair'\)" #footer>/)
  assert.match(modal, /@click="openBackup\(backupPath\)"/)
  assert.match(maintenanceDialog, /<DiyRepairPlan v-if="activeMode === 'repair' && preview && !done"[^>]+:progress="progress"/)
  assert.match(modal, /data-testid="refreshingReleases \? 'diy-maintenance-refreshing'/)
  assert.doesNotMatch(modal, /<DownloadStrip/)
  const plan = source('../src/components/tools/DiyRepairPlan.vue')
  assert.match(plan, /oc2-detail-table[\s\S]+<ChangeRowStatus/)
  assert.match(plan, /class="oc2-table-fit">{{ t\('modChanges\.column\.status'\) }}[\s\S]+class="oc2-table-fit">{{ t\('tools\.diyRepairProgressColumn'\) }}[\s\S]+column\.item/)
  assert.match(plan, /data-diy-progress>\s*<span class="diy-plan-metric diy-plan-amount">{{ keepAmountUnits\(stepAmount\(progress\?\.amounts\[row\.key\]\)\) }}/)
  assert.doesNotMatch(plan, /table-layout:\s*fixed/)
})

test('maintenance labels cover all supported languages', () => {
  for (const [key, strings] of Object.entries(toolsUiDiyMaintenance)) {
    assert.deepEqual(Object.keys(strings).sort(), [...LOCALE_CODES].sort(), key)
    for (const [language, text] of Object.entries(strings)) assert.ok(text.trim(), `${key}: ${language}`)
  }
  for (const message of Object.values(toolsUiDiyMaintenance.diyUnlocatedData)) assert.match(message, /\{path\}/)
})

test('verified repair packages retain their download state instead of mirroring installation', () => {
  const plan = readFileSync(new URL('../src/components/tools/DiyRepairPlan.vue', import.meta.url), 'utf8')
  assert.match(plan, /if \(item\.stage === 'ready'\) return 'prepared'/)
  assert.match(plan, /:stage="packageStage\(item\)"\s+:label="item\.stage === 'ready' \? t\('tools\.diyRepairPackageVerified'\) : undefined"/)
  assert.doesNotMatch(plan, /progress\?\.steps\.install/)
  assert.match(plan, /:stage="stepStage\(row\.key, row\.skipped\)"/)
  assert.equal(toolsUiDiyMaintenance.diyRepairPackageVerified['zh-CN'], '已校验')
})

test('repair shows the activity on its owning row and finalization follows map restoration', () => {
  const plan = readFileSync(new URL('../src/components/tools/DiyRepairPlan.vue', import.meta.url), 'utf8')
  const steps = [...plan.matchAll(/\{ key: '(\w+)', title:/g)].map(([, step]) => step)
  assert.deepEqual(steps, ['backup', 'download', 'prepare', 'remove', 'install', 'saves', 'levels', 'finalize'])
  assert.match(plan, /key: 'finalize', title: 'tools\.diyRepairFinalizeStep'/)
  assert.match(plan, /v-if="activity\?\.step === row\.key"[^>]+:data-diy-activity="activity.phase"[^>]*>\s*{{ t\(activityLabels\[activity.phase\]\) }}/)
  assert.deepEqual(Object.fromEntries([...plan.matchAll(/(\w+): 'tools\.(diyRepairActivity\w+)'/g)].map(([, phase, key]) => [phase, toolsUiDiyMaintenance[key]['zh-CN']])), {
    stage_packages: '在隔离目录准备安装包', restore_data: '复制存档和地图到暂存目录',
    prepare_transaction: '校验目标并准备写入', commit: '校验写入并提交结果', cleanup: '清理临时文件',
  })
})
