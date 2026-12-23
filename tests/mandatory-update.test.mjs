import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
import { readText, sourceFiles } from './helpers/source-scan.mjs'
import { LOCALE_CODES } from '../src/locale/types.ts'
import { update as updateMessages } from '../src/locale/update.ts'
import nativeMessages from '../src/locale/updateNative.json' with { type: 'json' }

const source = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')
const offer = {
  version: '9.9.9', current_version: '2.4.2', install_mode: 'deferred', source_channel: 'github-direct',
  installer_url: 'https://example.invalid/installer.exe', installer_signature: 'fixture-signature',
}
const verified = { ...offer, source_channel: 'mirror', installer_url: 'https://mirror.invalid/installer.exe', body: 'Verified release notes' }
const result = (patch = {}) => ({ channels: [], all_failed: false, region: 'cn', distribution: 'standalone', update: offer, ...patch })
let instance = 0
const fresh = () => import(`../src/appUpdateState.ts?test=${++instance}`)

function check(state, response) {
  assert.equal(state.beginAppUpdateCheck(), true)
  assert.equal(state.appUpdateBlocksOperations(), true, 'including a manual recheck')
  assert.equal(state.beginAppUpdateCheck(), false)
  return state.finishAppUpdateCheck(response)
}

function locked(state, stage, website = false) {
  assert.equal(state.appUpdateState.stage, stage)
  assert.equal(state.appUpdateBlocksOperations(), true, stage)
  assert.equal(state.canExitForAppUpdate('apply'), stage === 'ready')
  assert.equal(state.canExitForAppUpdate('website'), website)
}

test('production starts closed; failure, missing result and stale offline offers never unlock or start a download', async () => {
  const state = await fresh()
  locked(state, 'idle')
  for (const response of [undefined, {}, { all_failed: false, update: null }, result({ update: undefined }), result({ all_failed: true, update: null }), result({ all_failed: true }),
    result({ update: null, installation_status: 'unknown' }), result({ update: null, distribution: 'unexpected' })]) {
    assert.equal(check(state, response), undefined)
    locked(state, 'checkFailed', true)
    assert.equal(state.appUpdateState.error, 'dialogs.updateCheckFailed')
  }
  check(state, result({ update: null }))
  assert.equal(state.appUpdateState.stage, 'current')
  assert.equal(state.appUpdateBlocksOperations(), false)
  check(state, undefined)
  locked(state, 'checkFailed', true)
})

test('Store identity bypasses the standalone gate, including late replies after discovery', async () => {
  const state = await fresh()
  check(state, result({ distribution: 'microsoft_store' }))
  assert.equal(state.appUpdateState.update, null)
  assert.equal(state.appUpdateBlocksOperations(), false)
  assert.equal(state.beginAppUpdateCheck(), false)
  assert.equal(state.finishAppUpdateCheck(result()), undefined)
  assert.equal(state.appUpdateState.distribution, 'microsoft_store')
  assert.equal(state.canExitForAppUpdate('apply'), false)
})

for (const mode of ['deferred', 'administrator']) test(`${mode}: only a successfully staged package offers immediate installation`, async () => {
  const state = await fresh()
  assert.equal(check(state, result({ update: { ...offer, install_mode: mode } })), 'github-direct')
  locked(state, 'downloading')
  assert.equal(state.beginAppUpdateCheck(), false)
  state.setBackgroundAppUpdateProgress({ downloaded: 512, total: 1024 })
  assert.equal(state.appUpdateState.progress.downloaded, 512)
  state.finishBackgroundAppUpdate({ update: { ...verified, install_mode: mode } })
  locked(state, 'ready')
  assert.equal(state.appUpdateState.progress, null)
  assert.equal(state.appUpdateState.update.version, verified.version)
  assert.equal(state.appUpdateState.update.body, verified.body)
  assert.equal(state.beginAppUpdateCheck(), false)
  assert.equal(state.beginAppUpdateExit('apply'), true)
  locked(state, 'applying')
  assert.equal(state.beginAppUpdateExit('apply'), false)
  state.finishAppUpdateExit('ready', 'update.adminInstallCancelled')
  locked(state, 'ready')
  assert.equal(state.beginAppUpdateExit('apply'), true)
  state.finishAppUpdateExit('ready')
  locked(state, 'handoff')
  state.finishBackgroundAppUpdate({ error: 'late' })
  state.finishAppUpdateCheck(result({ update: null }))
  locked(state, 'handoff')
})

test('missing package, channel, signature or supported mode at either boundary refuses installation', async () => {
  for (const [patch, reason] of [
    [{ installer_signature: '' }, 'update.manifestOrSignatureUnavailable'],
    [{ installer_url: null }, 'update.manifestOrSignatureUnavailable'],
    [{ install_mode: 'unavailable' }, 'update.formatUnsupported'],
    [{ install_mode: undefined }, 'update.formatUnsupported'],
  ]) {
    for (const staged of [false, true]) {
      const state = await fresh()
      const update = { ...offer, ...patch }
      if (staged) {
        check(state, result())
        state.finishBackgroundAppUpdate({ update })
      } else assert.equal(check(state, result({ update })), undefined)
      locked(state, 'stageFailed', true)
      assert.equal(state.appUpdateState.error, reason)
      assert.equal(state.canCheckAppUpdate(), true)
    }
  }
  const state = await fresh()
  assert.equal(check(state, result({ update: { ...offer, source_channel: undefined } })), undefined)
  locked(state, 'stageFailed', true)
  assert.equal(state.appUpdateState.error, 'update.channelUnavailable')
  check(state, result())
  state.finishBackgroundAppUpdate({ update: null })
  locked(state, 'stageFailed', true)
  assert.equal(state.appUpdateState.error, 'update.stagedUnavailable')
})

test('a mirror may replace the route, not the offered version, package identity or installation mode', async () => {
  for (const patch of [{ version: '10.0.0' }, { installer_signature: 'different' }, { install_mode: 'administrator' },
    { installer_type: 'msi' }, { installer_name: 'different.exe' }]) {
    const state = await fresh()
    check(state, result())
    state.finishBackgroundAppUpdate({ update: { ...verified, ...patch } })
    locked(state, 'stageFailed', true)
    assert.equal(state.appUpdateState.error, 'update.stagedUnavailable')
    assert.equal(state.beginAppUpdateCheck(), true)
    assert.equal(state.appUpdateState.update, null, 'a retry cannot use stale package information')
  }
})

test('retry after a verification or handoff failure needs a new successful online result and staging', async () => {
  const state = await fresh()
  check(state, result())
  state.finishBackgroundAppUpdate({ error: 'update.signatureInvalid' })
  locked(state, 'stageFailed', true)
  assert.equal(state.appUpdateState.error, 'update.signatureInvalid')
  assert.equal(check(state, result({ all_failed: true })), undefined)
  locked(state, 'checkFailed', true)
  assert.equal(check(state, result()), 'github-direct')
  state.finishBackgroundAppUpdate({ update: verified })
  assert.equal(state.beginAppUpdateExit('apply'), true)
  state.finishAppUpdateExit('ready', 'update.installFailed')
  locked(state, 'stageFailed', true)
  assert.equal(state.appUpdateState.error, 'update.installFailed')
  assert.equal(check(state, result()), 'github-direct')
  state.finishBackgroundAppUpdate({ update: verified })
  locked(state, 'ready')
})

test('installer activity, required reboot and installed-but-not-restarted only permit recheck or quit', async () => {
  for (const [status, stage, tag] of [
    ['applying', 'systemApplying', 'update.inProgress'], ['reboot_required', 'systemReboot', 'update.rebootRequired'],
    ['restart_failed', 'restartFailed', 'update.restartFailed'],
  ]) {
    const state = await fresh()
    assert.equal(state.beginAppUpdateCheck(), true)
    state.finishAppUpdateCheck(undefined, tag)
    locked(state, stage)
    for (const response of [result({ installation_status: status, update: null }), undefined, result({ installation_status: status, all_failed: true })]) {
      assert.equal(check(state, response), undefined)
      locked(state, stage)
      assert.equal(state.canCheckAppUpdate(), true)
    }
    assert.equal(check(state, result()), 'github-direct')
    state.finishBackgroundAppUpdate({ error: tag })
    locked(state, stage)
    check(state, result())
    state.finishBackgroundAppUpdate({ update: verified })
    assert.equal(state.beginAppUpdateExit('apply'), true)
    state.finishAppUpdateExit('ready', tag)
    locked(state, stage)
  }
})

test('an old shortcut after a verified repair shows the new manager path, never an executable action', async () => {
  const state = await fresh()
  const restart_path = 'C:/Local/OC2ModManager-2/OC2ModManager.exe'
  check(state, result({ installation_status: 'restart_failed', restart_path }))
  locked(state, 'restartFailed')
  assert.equal(state.appUpdateState.error.params.reason, restart_path)
  assert.equal(check(state, result()), 'github-direct')
  assert.equal(state.appUpdateState.error, '')
})

test('an unresolved transaction cannot trap an old build or start a second install when resolved', async () => {
  const state = await fresh()
  check(state, result())
  state.finishBackgroundAppUpdate({ update: verified })
  assert.equal(state.beginAppUpdateExit('apply'), true)
  state.finishAppUpdateExit('ready', 'modChanges.recoveryRequired')
  locked(state, 'ready', true)
  state.clearExitRecovery('map')
  assert.equal(state.appUpdateState.recoveryPending, 'transaction')
  state.clearExitRecovery('transaction')
  assert.equal(state.appUpdateState.error, '')
  assert.equal(state.appUpdateState.recoveryPending, null)
  locked(state, 'ready')
  assert.equal(state.beginAppUpdateExit('apply'), true)
  state.finishAppUpdateExit('ready', 'modChanges.recoveryRequired')
  assert.equal(state.beginAppUpdateExit('website'), true)
  state.finishAppUpdateExit('ready', 'update.websiteOpenFailed')
  locked(state, 'stageFailed', true)
  assert.equal(state.canCheckAppUpdate(), true)
})

test('offline users with no version can request a website handoff; failure preserves a usable retry', async () => {
  const state = await fresh()
  check(state, undefined)
  assert.equal(state.appUpdateState.update, null)
  assert.equal(state.beginAppUpdateExit('website'), true)
  locked(state, 'openingWebsite')
  assert.equal(state.beginAppUpdateCheck(), false)
  state.finishAppUpdateExit('checkFailed', 'update.pageOpenFailed')
  locked(state, 'checkFailed', true)
  assert.equal(state.appUpdateState.error, 'update.pageOpenFailed')
  assert.equal(state.beginAppUpdateExit('website'), true)
  state.finishAppUpdateExit('checkFailed')
  locked(state, 'handoff')
})

test('the modal owns recovery and installation while the title bar retains status, voluntary links and window controls', () => {
  const app = source('src/App.vue')
  const prompt = source('src/components/UpdatePrompt.vue')
  assert.match(app, /<AppCloseGuard v-slot="\{ updateExit, confirmingClose \}">[^]*?<UpdatePrompt[^>]+@update-exit="updateExit"/)
  assert.match(prompt, /:closable="false" :mask-closable="false"/)
  assert.match(prompt, /:show="appUpdatePromptOpen && !confirmingClose/)
  assert.match(prompt, /<AppUpdateNotes[^>]+:update="update"/)
  assert.match(source('src/components/AppUpdateNotes.vue'), /<MarkdownBody v-if="entry.notes"[^>]+:source="entry.notes"/)
  assert.match(prompt, /data-testid="app-update-website" @click="emit\('update-exit', 'website'\)"/)
  assert.match(prompt, /data-testid="app-update-quit" @click="emit\('update-exit', 'quit'\)"/)
  assert.match(prompt, /data-testid="app-update-install-now" @click="emit\('update-exit', 'apply'\)"/)
  assert.match(prompt, /data-testid="app-update-check-again"/)
  assert.doesNotMatch(prompt, /installLater|deferAppUpdate|app-update-install-later/)
  const status = source('src/components/AppUpdateStatus.vue')
  assert.match(status, /api\.openAppUpdateWebsite\(\)/)
  assert.match(status, /openAppUpdatePage\(\)/)
  assert.match(status, /<TitleBarProgressTable\b/)
  assert.doesNotMatch(status, /update-exit|app-update-preview-apply/)
  const title = source('src/components/AppTitleBar.vue')
  assert.match(title, /const showStatusTools = computed\(\(\) => !updateBusy\.value && !props\.choosingLanguage\)/)
  assert.match(title, /<AnnouncementStatus v-if="showStatusTools && canControlWindow"[^>]+\/>\s*<AppUpdateStatus\s*\/>\s*<template v-if="showStatusTools">\s*<LevelCompressionStatus\b[^]*?<RecycleBinStatus\b/)
  assert.match(title, /\.titlebar--mac \.toolbar-group \{ flex-direction: row-reverse; \}/)
  assert.doesNotMatch(title, /action === 'close' && updateBusy|if \(updateBusy\.value\) return/)
  const announcement = source('src/components/AnnouncementStatus.vue')
  assert.match(announcement, /<template #heading-action>\s*<NButton [^>]*@click="openAnnouncementPage"[^]*?data-testid="announcement-refresh"/)
  assert.match(announcement, /api\.openExternalPage\(protocol\.origin\)/)
})

test('normal and restricted administrator prompts describe different restart behavior in all twelve languages', () => {
  const { adminInstallConfirm, repairInstallConfirm, rebootRequired, restartFailed, installFailed, goToWebsite } = nativeMessages
  for (const translations of [adminInstallConfirm, repairInstallConfirm, rebootRequired, restartFailed, installFailed, goToWebsite,
    updateMessages.adminInstallHelp, updateMessages.installHelp, updateMessages.requiredToContinue,
    updateMessages.retryOnline, updateMessages.downloadAndExitHelp, updateMessages.quit]) {
    assert.deepEqual(Object.keys(translations).sort(), [...LOCALE_CODES].sort())
    for (const locale of LOCALE_CODES) assert.ok(translations[locale].trim(), locale)
  }
  for (const locale of LOCALE_CODES) {
    assert.match(adminInstallConfirm[locale], /v\{version\}/, locale)
    assert.match(adminInstallConfirm[locale], /\n\n[^\n]*\{path\}$/, locale)
    assert.doesNotMatch(adminInstallConfirm[locale] + updateMessages.adminInstallHelp[locale], /NSIS|MSI/)
  }
  const nativeKeys = new Set()
  for (const path of sourceFiles('src-tauri/src/app_update', ['.rs'])) {
    const native = readText(path)
    if (!native.includes('native_message')) continue
    for (const [, key] of native.matchAll(/\b(?:native_message|message)\(\s*"(\w+)"/g)) nativeKeys.add(key)
  }
  assert.ok(nativeKeys.has('repairInstallConfirm') && nativeKeys.has('adminInstalled') && nativeKeys.has('repairInstalled'))
  for (const key of nativeKeys) {
    assert.ok(nativeMessages[key], `Missing native update message: ${key}`)
    assert.deepEqual(Object.keys(nativeMessages[key]).sort(), [...LOCALE_CODES].sort(), key)
    for (const locale of LOCALE_CODES) assert.ok(nativeMessages[key][locale].trim(), `${key}/${locale}`)
  }
  for (const locale of LOCALE_CODES) {
    assert.match(repairInstallConfirm[locale], /v\{version\}[^\n]*\n[^\n]*\{source\}\n[^\n]*\{path\}$/, locale)
    assert.match(nativeMessages.adminInstalled[locale], /\n\{path\}$/, locale)
    assert.match(nativeMessages.repairInstalled[locale], /\n\{path\}$/, locale)
    assert.match(restartFailed[locale], /\{reason\}/, locale)
  }
  assert.equal(nativeMessages.adminInstallOnQuitConfirm, undefined)
  assert.equal(updateMessages.installLater, undefined)
  assert.match(updateMessages.installHelp['zh-CN'], /安装成功后.*重开/)
  assert.match(updateMessages.adminInstallHelp['zh-CN'], /不会自动重开/)
  assert.match(adminInstallConfirm['zh-CN'], /不会自动重开/)
  assert.equal(updateMessages.retryOnline['zh-CN'], '联网重试')
  assert.equal(goToWebsite['zh-CN'], '去官网下载')
  assert.match(updateMessages.downloadAndExitHelp['zh-CN'], /联网.*官网.*覆盖安装/)
})

test('native handoffs have separate commands and the offline website action needs no version', () => {
  const services = source('src/services/tauri.ts')
  assert.match(services, /openAppUpdateWebsiteAndExit: \(\) => invoke<void>\('open_app_update_website_and_exit'\)/)
  assert.match(services, /openAppUpdateWebsite: \(\) => invoke<void>\('open_app_update_website'\)/)
  assert.match(services, /exitApp: \(\) => invoke<void>\('exit_app'\)/)
  assert.doesNotMatch(services, /deferStagedAppUpdate|defer_staged_app_update/)
  const commands = source('src-tauri/src/commands/update.rs')
  assert.match(commands, /fn open_app_update_website_and_exit[^]*?ExitAction::OpenRecoveryWebsite/)
  assert.match(commands, /"update\.websiteOpenFailed",\s*&\[\("url", recovery_links::OFFICIAL_WEBSITE\)\]/)
  for (const language of LOCALE_CODES) assert.match(updateMessages.websiteOpenFailed[language], /\{url\}/)
  assert.match(source('src-tauri/src/lib.rs'), /commands::update::open_app_update_website,/)
  assert.match(source('src-tauri/src/app_update/recovery_links.rs'), /OFFICIAL_WEBSITE: &str = "https:\/\/oc2modmanager\.ch3ng\.top"/)
  const system = source('src-tauri/src/commands/system.rs')
  assert.match(system, /quiesce_for_exit\(\);[^]*?state\.operation\.lock\(\)[^]*?restore_map_compression_for_exit\(&compression, &state\)\?;/)
  assert.match(system, /ExitAction::OpenRecoveryWebsite => \{\s*super::update::open_app_update_website\(\)\?;[^]*?exit_process\(&app\)/)
  assert.match(commands, /fn open_app_update_website\(\)[^]*?open_web_page\(\s*recovery_links::OFFICIAL_WEBSITE,\s*shell_open::WebPageKind::External/)
  const shell = source('src-tauri/src/shell_open.rs')
  assert.match(shell, /execute_association\("open", std::ffi::OsStr::new\(target\), None, None, false\)/)
  assert.match(shell, /info\.fMask = SEE_MASK_NOASYNC \| SEE_MASK_FLAG_NO_UI;[^]*?ShellExecuteExW\(&mut info\)/)
})
