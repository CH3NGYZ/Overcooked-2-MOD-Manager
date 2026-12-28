import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
import { readText, sourceFiles } from './helpers/source-scan.mjs'
import { LOCALE_CODES } from '../src/locale/types.ts'
import { update as updateMessages } from '../src/locale/update.ts'
import nativeMessages from '../src/locale/updateNative.json' with { type: 'json' }
const source = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')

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
  const commands = source('src-tauri/src/commands/update.rs')
  assert.match(commands, /fn open_app_update_website_and_exit[^]*?ExitAction::OpenRecoveryWebsite/)
  assert.match(commands, /"update\.websiteOpenFailed",\s*&\[\("url", recovery_links::OFFICIAL_WEBSITE\)\]/)
  for (const language of LOCALE_CODES) assert.match(updateMessages.websiteOpenFailed[language], /\{url\}/)
  assert.match(source('src-tauri/src/gpui_host/dispatch.rs'), /commands::update::open_app_update_website\s*=>/)
  assert.match(source('src-tauri/src/app_update/recovery_links.rs'), /OFFICIAL_WEBSITE: &str = "https:\/\/oc2modmanager\.ch3ng\.top"/)
  const system = source('src-tauri/src/commands/system.rs')
  assert.match(system, /quiesce_for_exit\(\);[^]*?state\.operation\.lock\(\)[^]*?restore_map_compression_for_exit\(&compression, &state\)\?;/)
  assert.match(system, /ExitAction::OpenRecoveryWebsite => \{\s*super::update::open_app_update_website\(\)\?;[^]*?exit_process\(&app\)/)
  assert.match(commands, /fn open_app_update_website\(\)[^]*?open_web_page\(\s*recovery_links::OFFICIAL_WEBSITE,\s*shell_open::WebPageKind::External/)
  const shell = source('src-tauri/src/shell_open.rs')
  assert.match(shell, /execute_association\("open", std::ffi::OsStr::new\(target\), None, None, false\)/)
  assert.match(shell, /info\.fMask = SEE_MASK_NOASYNC \| SEE_MASK_FLAG_NO_UI;[^]*?ShellExecuteExW\(&mut info\)/)
})
