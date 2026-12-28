import assert from 'node:assert/strict'
import { copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import test from 'node:test'

const source = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8').replace(/\r\n/g, '\n')
const installer = source('src-tauri/nsis/installer.nsi')
const directoryCheck = installer.split('Function OC2ValidateInstallDirectory\n')[1].split('FunctionEnd')[0]
const { languages } = JSON.parse(source('src-tauri/tauri.conf.json')).bundle.windows.nsis

test('only an explicit unsafe-directory verdict can trigger automatic migration', () => {
  assert.match(directoryCheck, /\$\{If\} \$0 == 1\n\s*\$\{AndIf\} \$UpdateMode = 1\n\s*\$\{AndIf\} \$OC2MigrationPlan == ""/)
  assert.doesNotMatch(directoryCheck, /\$\{If\} \$0 != 0\n\s*\$\{AndIf\} \$UpdateMode = 1/)
  assert.match(directoryCheck, /\$\{If\} \$0 != 1[\s\S]*?Goto oc2_directory_check_done/)
  assert.ok(directoryCheck.indexOf('Goto oc2_directory_check_done') < directoryCheck.indexOf('--oc2-migrate-update prepare'))
  assert.match(directoryCheck, /StrCpy \$2 "\$\(OC2InvalidInstallDirectory\)"/)
  assert.match(directoryCheck, /\$\{Else\}\n\s*StrCpy \$2 "\$\(OC2MigrationFailed\)"/)
})

test('directory validation keeps diagnostics and blocks unavailable deferred checks', () => {
  assert.match(directoryCheck, /\$\{If\} \$OC2LegacyImageReady != 1\n\s*StrCpy \$OC2UpdateMainDirectory \$PLUGINSDIR\n\s*Call OC2ExtractUpdateMain\n\s*\$\{IfNot\} \$\{Errors\}\n\s*StrCpy \$OC2LegacyImageReady 1/)
  assert.match(directoryCheck, /\$\{If\} \$OC2LegacyImageReady = 1[^]*?nsExec::ExecToStack \/TIMEOUT=10000[^\n]+\n\s*Pop \$0\n\s*Pop \$1/)
  assert.match(installer, /Function \.onInstFailed[^]*?Delete "\$OC2StagedMain"[^]*?"\$PLUGINSDIR\\update-main\.exe" --oc2-migrate-update restore "\$OC2MigrationPlan"/)
  assert.doesNotMatch(installer, /File [^\n]*\$PLUGINSDIR[^\n]*MAINBINARYSRCPATH/)
  assert.match(directoryCheck, /\$\{If\} \$0 != 0\n\s*DetailPrint "Install directory validation: directory=\$INSTDIR; status=\$0"\n\s*DetailPrint "\$1"/)
  assert.match(directoryCheck, /\$\{IfNot\} \$\{Silent\}\n\s*MessageBox MB_OK\|MB_ICONEXCLAMATION "\$\(OC2InstallDirectoryValidationFailed\)" \/SD IDOK/)
  assert.match(directoryCheck, /!insertmacro OC2_UPDATE_RESULT "directory_check_failed"/)
  assert.match(directoryCheck, /MessageBox MB_OK\|MB_ICONSTOP "\$2" \/SD IDOK\n\s*\$\{EndIf\}\n\s*!insertmacro OC2_UPDATE_RESULT "directory_check_failed"\n\s*SetErrorLevel 1\n\s*Pop \$2\n\s*Pop \$1\n\s*Pop \$0\n\s*Abort/)
  assert.match(directoryCheck, /oc2_directory_check_done:\n\s*SetErrorLevel 0\n\s*Pop \$2\n\s*Pop \$1\n\s*Pop \$0/)
  // Old removal, silent checks and target writes all use the resolved target.
  assert.doesNotMatch(installer, /MUI_PAGE_DIRECTORY/)
  assert.match(installer, /reinst_uninstall:[\s\S]*?Call OC2CheckInstallTarget[\s\S]*?HideWindow/)
  assert.match(installer, /Section EarlyChecks[\s\S]*?Call OC2CheckInstallTarget/)
  assert.match(installer, /Section Install\n\s*Call OC2CheckInstallTarget[^]*?SetOutPath \$INSTDIR/)
})

test('installer errors separate helper failures from BepInEx restrictions in all twelve languages', () => {
  const strings = source('src-tauri/nsis/manager-languages.nsh')
  const languageIds = ['1028', '1031', '1033', '1034', '1036', '1040', '1041', '1042', '1045', '1046', '1049', '2052']
  for (const key of ['OC2DefaultInstallDirectoryUnavailable', 'OC2DefaultInstallDirectoryOccupied', 'OC2InvalidInstallDirectory', 'OC2InstallDirectoryValidationFailed', 'OC2MigrationFailed', 'OC2Migrating']) {
    const messages = [...strings.matchAll(new RegExp(`^LangString ${key} (\\d+) "([^"\\n]+)"$`, 'gm'))]
    assert.deepEqual(messages.map(match => match[1]).sort(), languageIds, key)
    for (const [, language, message] of messages) {
      if (key === 'OC2InvalidInstallDirectory') {
        assert.match(message, /BepInEx/, language)
        assert.doesNotMatch(message, /plugins|config\./, language)
      } else if (key === 'OC2DefaultInstallDirectoryOccupied') {
        assert.equal(message.match(/\$INSTDIR/g)?.length, 1, language)
        assert.ok(message.includes('$INSTDIR$\\r$\\n$\\r$\\n'), language)
      } else if (key === 'OC2InstallDirectoryValidationFailed') {
        assert.equal(message.match(/\$0/g)?.length, 1, language)
        assert.doesNotMatch(message, /BepInEx/, language)
        const continuation = {
          2052: /跳过此检查并继续安装/, 1028: /略過此檢查並繼續安裝/,
          1033: /check will be skipped so installation can continue/,
          1042: /확인을 건너뛰고 설치를 계속/, 1041: /確認をスキップしてインストールを続行/,
          1031: /Prüfung wird übersprungen und die Installation fortgesetzt/,
          1036: /vérification sera ignorée et l’installation continuera/,
          1040: /verifica verrà saltata e l’installazione proseguirà/,
          1034: /omitirá esta comprobación y la instalación continuará/,
          1049: /Проверка будет пропущена, и установка продолжится/,
          1045: /Sprawdzenie zostanie pominięte, a instalacja będzie kontynuowana/,
          1046: /verificação será ignorada e a instalação continuará/,
        }
        assert.match(message, continuation[language], language)
      }
    }
  }
})

const makensis = join(process.env.LOCALAPPDATA ?? '', 'tauri', 'NSIS', 'makensis.exe')
const csc = join(process.env.WINDIR ?? 'C:\\Windows', 'Microsoft.NET', 'Framework64', 'v4.0.30319', 'csc.exe')
const nativeProbeAvailable = process.platform === 'win32' && existsSync(makensis) && existsSync(csc)

test('release bundles keep NSIS and both macOS architectures while Store MSIX stays independent', () => {
  const config = JSON.parse(source('src-tauri/tauri.conf.json'))
  assert.deepEqual(config.bundle.targets, ['nsis', 'app', 'dmg'])
  assert.equal(config.bundle.windows.wix, undefined)
  assert.ok(config.bundle.windows.nsis)
  assert.match(source('scripts/package-msix.ps1'), /OC2ModManager_\$\{Version\}_x64\.msix/)
  assert.match(source('scripts/release.mjs'), /uploadStoreMsix/)
})

test('NSIS resolves real PE identity and clears only the confirmed fixed fresh-install directory', {
  skip: nativeProbeAvailable ? false : 'requires Windows build tools',
}, t => {
  const temporary = fileURLToPath(new URL('../TMP/', import.meta.url))
  mkdirSync(temporary, { recursive: true })
  assert.ok(lstatSync(temporary).isDirectory(), 'fixture parent must not be a junction')
  const dir = mkdtempSync(join(temporary, 'installer-target-probe-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const target = join(dir, 'default', 'OC2Probe')
  const old = join(dir, 'old')
  const other = join(dir, 'other')
  const runtime = join(dir, 'runtime')
  const env = { ...process.env, TEMP: runtime, TMP: runtime, TMPDIR: runtime }
  mkdirSync(join(dir, 'default'))
  mkdirSync(old)
  mkdirSync(other)
  mkdirSync(runtime)
  for (const [folder, name] of [[old, 'OC2Probe'], [other, 'Unrelated']]) {
    const cs = join(folder, 'fixture.cs')
    writeFileSync(cs, `using System.Reflection;\n[assembly: AssemblyProduct("${name}")]\nclass Fixture { static void Main() { } }`)
    const result = spawnSync(csc, ['/nologo', `/out:${join(folder, 'manager.exe')}`, cs], { cwd: dir, env, encoding: 'utf8' })
    assert.equal(result.status, 0, result.stdout + result.stderr)
  }
  const location = source('src-tauri/nsis/install-location.nsh')
  const confirmation = 'MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "$(OC2DefaultInstallDirectoryOccupied)" IDYES oc2_clear_confirmed'
  const blocked = 'MessageBox MB_OK|MB_ICONSTOP "$(OC2DefaultInstallDirectoryUnavailable)" /SD IDOK'
  assert.match(location, /StrCpy \$INSTDIR "\$LOCALAPPDATA\\\$\{PRODUCTNAME\}"/)
  assert.ok(location.includes(`${confirmation}\n  Return\n  oc2_clear_confirmed:`))
  assert.ok(location.includes(blocked))
  const fixture = location
    .replaceAll('"$LOCALAPPDATA\\${PRODUCTNAME}"', '"$EXEDIR\\default\\${PRODUCTNAME}"')
    .replace('ReadRegStr $R0 SHCTX "${MANUPRODUCTKEY}" ""', 'ReadEnvStr $R0 OC2_PROBE_REGISTERED')
    // Compile the real MessageBox flags, but drive the two branches without a desktop.
    .replace(confirmation, `ReadEnvStr $R9 OC2_PROBE_CONFIRM
  FileWrite $Probe "confirm:$R9:"
  StrCmp $R9 "yes" oc2_clear_confirmed oc2_probe_declined
  ${confirmation}
  oc2_probe_declined:`)
    .replace(blocked, 'FileWrite $Probe "blocked:"')
  assert.doesNotMatch(fixture, /\$LOCALAPPDATA|\bReadRegStr\b/)
  const nsi = join(dir, 'probe.nsi')
  const probe = join(dir, 'probe.exe')
  writeFileSync(nsi, `Unicode true
RequestExecutionLevel user
OutFile "${probe}"
!include LogicLib.nsh
!include FileFunc.nsh
!define MAINBINARYNAME "manager"
!define PRODUCTNAME "OC2Probe"
!define PLACEHOLDER_INSTALL_DIR "placeholder\\OC2Probe"
InstallDir "\${PLACEHOLDER_INSTALL_DIR}"
Var OC2FreshInstall
Var OC2DeferredUpdate
Var UpdateMode
Var Probe
!macro SetContext
!macroend
!macro OC2_UPDATE_RESULT outcome
  FileWrite $Probe "\${outcome}"
  FileClose $Probe
!macroend
LangString OC2DefaultInstallDirectoryUnavailable 1033 "blocked"
LangString OC2DefaultInstallDirectoryOccupied 1033 "occupied"
${fixture}
!insertmacro OC2_INSTALL_LOCATION_FUNCTIONS
Function OC2ValidateInstallDirectory
  FileWrite $Probe "legacy:"
FunctionEnd
Function .onInit
  FileOpen $Probe "$EXEDIR\\out.txt" w
  ReadEnvStr $UpdateMode OC2_PROBE_UPDATE
  ReadEnvStr $OC2DeferredUpdate OC2_PROBE_DEFERRED
  Call OC2ResolveInstallDirectory
  Call OC2CheckInstallTarget
  FileWrite $Probe "$INSTDIR"
  FileClose $Probe
  SetErrorLevel 0
  Quit
FunctionEnd
Section
SectionEnd
`)
  const compile = spawnSync(makensis, ['/V2', '/INPUTCHARSET', 'UTF8', nsi], { cwd: dir, env, encoding: 'utf8' })
  assert.equal(compile.status, 0, compile.stdout + compile.stderr)
  function run(directory, { registered = '', update = '0', deferred = '0', confirm = '' } = {}) {
    const result = spawnSync(probe, [...(confirm ? [] : ['/S']), ...(directory ? [`/D=${directory}`] : [])], {
      cwd: dir, windowsVerbatimArguments: true, windowsHide: true, timeout: 10000,
      env: { ...env, OC2_PROBE_REGISTERED: registered, OC2_PROBE_UPDATE: update, OC2_PROBE_DEFERRED: deferred, OC2_PROBE_CONFIRM: confirm },
    })
    assert.ifError(result.error)
    return [result.status, readFileSync(join(dir, 'out.txt'), 'utf8')]
  }
  assert.deepEqual(run(), [0, target])
  assert.deepEqual(run(old), [0, target])
  assert.deepEqual(run(other), [0, target])
  assert.deepEqual(run(other, { registered: other }), [0, target])
  assert.deepEqual(run(other, { registered: old }), [0, `legacy:${old}`])
  assert.deepEqual(run(old, { update: '1', deferred: '1' }), [0, `legacy:${old}`])
  assert.deepEqual(run(other, { update: '1', deferred: '1' }), [1, 'directory_check_failed'])
  const outsideFile = join(old, 'keep.txt')
  writeFileSync(outsideFile, 'outside')
  symlinkSync(old, target, 'junction')
  try {
    assert.deepEqual(run(), [1, 'directory_check_failed'])
    assert.equal(readFileSync(outsideFile, 'utf8'), 'outside')
  } finally {
    rmdirSync(target)
  }

  mkdirSync(target)
  assert.deepEqual(run(), [0, target])
  copyFileSync(join(other, 'manager.exe'), join(target, 'manager.exe'))
  assert.deepEqual(run(), [1, 'directory_check_failed'])
  assert.deepEqual(readFileSync(join(target, 'manager.exe')), readFileSync(join(other, 'manager.exe')))

  const nested = join(target, 'nested', 'deeper')
  mkdirSync(nested, { recursive: true })
  mkdirSync(join(target, 'empty-sibling'))
  const nestedFile = join(nested, 'data.txt')
  writeFileSync(nestedFile, 'inside')
  for (const [confirm, receipt] of [['', 'directory_check_failed'], ['no', 'confirm:no:blocked:directory_check_failed']]) {
    assert.deepEqual(run(undefined, { confirm }), [1, receipt])
    assert.deepEqual(readdirSync(target).sort(), ['empty-sibling', 'manager.exe', 'nested'])
    assert.equal(readFileSync(nestedFile, 'utf8'), 'inside')
  }

  const junction = join(nested, 'junction')
  symlinkSync(old, junction, 'junction')
  try {
    assert.deepEqual(run(undefined, { confirm: 'yes' }), [1, 'blocked:directory_check_failed'])
    assert.ok(lstatSync(junction).isSymbolicLink())
    assert.equal(readFileSync(nestedFile, 'utf8'), 'inside')
    assert.equal(readFileSync(outsideFile, 'utf8'), 'outside')
  } finally {
    rmdirSync(junction)
  }
  assert.deepEqual(run(other, { confirm: 'yes' }), [0, `confirm:yes:${target}`])
  assert.deepEqual(readdirSync(target), [])
  assert.equal(readFileSync(outsideFile, 'utf8'), 'outside')
  assert.ok(existsSync(join(other, 'manager.exe')))
})

test('NSIS shares one bundled image and preserves legacy directory outcomes without installing the product', {
  skip: nativeProbeAvailable ? false : 'requires the Windows NSIS and .NET Framework compiler tools',
}, async t => {
  const temporary = fileURLToPath(new URL('../TMP/', import.meta.url))
  mkdirSync(temporary, { recursive: true })
  const directory = mkdtempSync(join(temporary, 'installer-migration-probe-'))
  t.after(() => rmSync(directory, { recursive: true, force: true, maxRetries: 5 }))
  const runtime = join(directory, 'runtime')
  mkdirSync(runtime)
  t.diagnostic('Uses only a synthetic embedded PE and a private fixture directory')
  const helper = join(directory, 'probe-helper.exe')
  const helperSource = join(directory, 'probe-helper.cs')
  writeFileSync(helperSource, `using System;
using System.IO;
using System.Threading;
class ProbeHelper {
  static int Main(string[] args) {
    File.AppendAllText(Environment.GetEnvironmentVariable("OC2_PROBE_HELPER_TRACE"), String.Join("|", args) + Environment.NewLine);
    bool migrating = args.Length > 0 && args[0] == "--oc2-migrate-update";
    string status = Environment.GetEnvironmentVariable(migrating ? "OC2_PROBE_MIGRATION_STATUS" : "OC2_PROBE_GUARD_STATUS");
    Console.WriteLine("probe helper output (" + status + ")");
    if (status == "timeout") { Thread.Sleep(20000); return 0; }
    return Int32.Parse(status);
  }
}`, 'utf8')
  const run = (executable, args, env = {}) => {
    const result = spawnSync(executable, args, {
      cwd: directory, env: { ...process.env, TEMP: runtime, TMP: runtime, TMPDIR: runtime, ...env }, encoding: 'utf8',
      timeout: 25000, windowsHide: true, maxBuffer: 1024 * 1024,
    })
    assert.ifError(result.error)
    return result
  }
  const compiled = run(csc, ['/nologo', '/target:exe', `/out:${helper}`, helperSource])
  assert.equal(compiled.status, 0, compiled.stdout + compiled.stderr)

  // Keep the real instructions and conditionals. Capture only UI/log output,
  // and stop in .onInit before a product section, registry or user data exists.
  const probedDirectoryCheck = directoryCheck
    .replace('Call OC2ExtractUpdateMain', 'FileWriteUTF16LE $ProbeTrace "extract$\\r$\\n"\n    Call OC2ExtractUpdateMain')
    .replace(/^\s*DetailPrint "([^"\n]+)"$/gm, (_, text) => {
      const key = text.startsWith('$(') ? `${text.slice(2, -1)}:` : ''
      return `    FileWriteUTF16LE $ProbeTrace "detail:${key}${text}$\\r$\\n"`
    })
    .replace(/^\s*MessageBox MB_OK\|MB_ICON(?:STOP|EXCLAMATION) "([^"\n]+)" \/SD IDOK$/gm,
      (_, text) => `    FileWriteUTF16LE $ProbeTrace "message:${text}$\\r$\\n"`)
    .replace(/^\s*Abort$/gm, '    FileWriteUTF16LE $ProbeTrace "aborted$\\r$\\nregisters:$0|$1|$2$\\r$\\n"\n    Abort')
  assert.doesNotMatch(probedDirectoryCheck, /^\s*(?:MessageBox|DetailPrint)\b/m, 'the fixture must never display a dialog')
  const rollback = installer.split('Function .onInstFailed\n')[1].split('FunctionEnd')[0]
  const finish = installer.split('Function .onInstSuccess\n')[1].split('  !ifmacrodef NSIS_HOOK_ONINSTSUCCESS')[0]
    .replace(/^\s*MessageBox[^\n]+$/gm, '    DetailPrint "fixture migration failed"')
  const quote = text => text.replaceAll('$', '$$').replaceAll('"', '$\\"')
  const hooks = fileURLToPath(new URL('../src-tauri/installer-hooks.nsh', import.meta.url))
  const buildProbe = (name, embeddedHelper) => {
    const executable = join(directory, `${name}.exe`)
    const script = join(directory, `${name}.nsi`)
    writeFileSync(script, `Unicode true
RequestExecutionLevel user
OutFile "${quote(executable)}"
!define MAINBINARYSRCPATH "${quote(embeddedHelper)}"
!define MAINBINARYNAME "migration-probe"
!define PRODUCTNAME "OC2MigrationProbe"
!define VERSION "2.4.1"
!define OC2_UPDATE_PAYLOAD
!include FileFunc.nsh
!include "${quote(hooks)}"
${languages.map(language => `LoadLanguageFile "\${NSISDIR}\\Contrib\\Language files\\${language}.nlf"`).join('\n')}
Var UpdateMode
Var OC2MigrationPlan
Var OC2MigrationTarget
Var OC2LegacyImageReady
Var ProbeTrace
!macro SetContext
!macroend
!insertmacro OC2_DEFERRED_UPDATE_FUNCTIONS
Function OC2ValidateInstallDirectory
${probedDirectoryCheck}
FunctionEnd
Function ProbeRollback
${rollback}
FunctionEnd
Function ProbeFinish
${finish}
FunctionEnd
Function .onInit
  Call OC2ExtractUpdate
  StrCpy $LANGUAGE 1033
  StrCpy $INSTDIR "$EXEDIR\\chosen"
  ReadEnvStr $UpdateMode OC2_PROBE_UPDATE
  ReadEnvStr $OC2DeferredUpdate OC2_PROBE_DEFERRED
  StrCpy $OC2RestartAfterUpdate 0
  ReadEnvStr $OC2MigrationPlan OC2_PROBE_EXISTING_PLAN
  FileOpen $ProbeTrace "$EXEDIR\\probe-result.txt" w
  ReadEnvStr $R7 OC2_PROBE_IMAGE_COLLISION
  \${If} $R7 != ""
    InitPluginsDir
  \${EndIf}
  \${If} $R7 == "file"
    FileOpen $R8 "$PLUGINSDIR\\update-main.exe" w
    FileWrite $R8 "untrusted file, not a program"
    FileClose $R8
  \${ElseIf} $R7 == "directory"
    CreateDirectory "$PLUGINSDIR\\update-main.exe"
  \${EndIf}
  StrCpy $0 "saved-zero"
  StrCpy $1 "saved-one"
  StrCpy $2 "saved-two"
  Call OC2ValidateInstallDirectory
  ReadEnvStr $R7 OC2_PROBE_CHECK_TWICE
  \${If} $R7 == "1"
    Call OC2ValidateInstallDirectory
  \${EndIf}
  ReadEnvStr $R7 OC2_PROBE_ROLLBACK
  \${If} $R7 == "1"
    StrCpy $OC2StagedMain "$EXEDIR\\staged.tmp"
    Call ProbeRollback
  \${EndIf}
  ReadEnvStr $R7 OC2_PROBE_FINISH
  \${If} $R7 == "1"
    Call ProbeFinish
  \${EndIf}
  FileWriteUTF16LE $ProbeTrace "continued$\\r$\\nregisters:$0|$1|$2$\\r$\\nplan:$OC2MigrationPlan$\\r$\\ndirectory:$INSTDIR$\\r$\\n"
  FileClose $ProbeTrace
  Quit
FunctionEnd
Section
SectionEnd
`, 'utf8')
    const result = run(makensis, ['/V2', '/INPUTCHARSET', 'UTF8', script])
    assert.equal(result.status, 0, result.stdout + result.stderr)
    return executable
  }
  const executable = buildProbe('migration-probe', helper)
  const invalidHelper = join(directory, 'invalid-helper.exe')
  writeFileSync(invalidHelper, 'This is deliberately not a Windows executable.', 'utf8')
  const invalidExecutable = buildProbe('migration-unavailable-probe', invalidHelper)
  const receiptPath = join(directory, 'update-result.txt')
  const probe = ({ status = '0', silent = true, update = false, deferred = false, migrationStatus = '0', invalid = false, existingPlan = '', collision = '', twice = false, rollback = false, finish = false } = {}) => {
    const helperTrace = join(directory, 'helper-invocations.txt')
    writeFileSync(helperTrace, '', 'utf8')
    rmSync(receiptPath, { force: true })
    const stagedPath = join(directory, 'staged.tmp')
    if (rollback) writeFileSync(stagedPath, 'synthetic staged image')
    const result = run(invalid ? invalidExecutable : executable, silent ? ['/S'] : [], {
      OC2_PROBE_HELPER_TRACE: helperTrace, OC2_PROBE_GUARD_STATUS: status,
      OC2_PROBE_MIGRATION_STATUS: migrationStatus, OC2_PROBE_UPDATE: update ? '1' : '0',
      OC2_PROBE_DEFERRED: deferred ? '1' : '0',
      OC2_PROBE_EXISTING_PLAN: existingPlan, OC2_PROBE_IMAGE_COLLISION: collision,
      OC2_PROBE_CHECK_TWICE: twice ? '1' : '0', OC2_PROBE_ROLLBACK: rollback ? '1' : '0',
      OC2_PROBE_FINISH: finish ? '1' : '0',
    })
    const observation = {
      exit: result.status,
      trace: readFileSync(join(directory, 'probe-result.txt'), 'utf16le'),
      invocations: readFileSync(helperTrace, 'utf8'),
      receipt: existsSync(receiptPath) ? readFileSync(receiptPath, 'utf16le').replace(/^\uFEFF/, '').trimEnd() : null,
    }
    if (rollback) assert.equal(existsSync(stagedPath), false, 'failed install removes only the fixture staged image')
    return observation
  }
  await t.test('one archive entry supplies the exact update image and extraction never runs it', subtest => {
    const args = { cwd: directory, windowsHide: true, env: { ...process.env, TEMP: runtime, TMP: runtime, TMPDIR: runtime } }
    const list = spawnSync('7z.exe', ['l', '-slt', '--', executable], { ...args, encoding: 'utf8' })
    if (list.error?.code !== 'ENOENT') {
      assert.ifError(list.error)
      assert.equal(list.status, 0, list.stdout + list.stderr)
      assert.match(list.stdout, /^Type = Nsis\r?$/m)
      const entries = [...list.stdout.matchAll(/^Path = (.*update-main\.exe)\r?$/gm)].map(match => match[1])
      assert.equal(entries.length, 1)
      assert.doesNotMatch(list.stdout, /^Path = .*OC2InstallGuard\.exe\r?$/mi)
      const extracted = spawnSync('7z.exe', ['e', '-so', '-spd', '--', executable, entries[0]], args)
      assert.ifError(extracted.error)
      assert.equal(extracted.status, 0, extracted.stderr.toString())
      assert.deepEqual(extracted.stdout, readFileSync(helper))
      subtest.diagnostic(`7-Zip: NSIS entry ${entries[0]} (${extracted.stdout.length} bytes), identical to the synthetic PE; legacy entry absent`)
    } else {
      subtest.diagnostic('7-Zip unavailable; checked runtime extraction only')
    }
    const output = join(directory, 'update-main.exe')
    assert.equal(run(executable, ['/S', '/OC2ExtractUpdate']).status, 0)
    assert.deepEqual(readFileSync(output), readFileSync(helper))
    assert.equal(existsSync(join(directory, 'probe-result.txt')), false)
    assert.equal(run(executable, ['/S', '/OC2ExtractUpdate']).status, 1)
    assert.deepEqual(readFileSync(output), readFileSync(helper))
    rmSync(output)
  })
  await t.test('legacy checks overwrite a stray file once and reuse the extracted image', () => {
    const result = probe({ update: true, deferred: true, collision: 'file', twice: true })
    assert.equal(result.exit, 0)
    assert.equal(result.trace.match(/extract\r\n/g)?.length, 1)
    assert.equal(result.invocations.match(/--validate-manager-install-dir/g)?.length, 2)
    assert.match(result.trace, /continued/)
    assert.equal(result.receipt, null)
  })
  await t.test('an extraction failure is reported without starting a file from the plugin directory', () => {
    for (const deferred of [false, true]) {
      const result = probe({ update: true, deferred, collision: 'directory' })
      assert.equal(result.exit, Number(deferred))
      assert.match(result.trace, /status=error/)
      assert.match(result.trace, /Could not extract the bundled update image/)
      assert.equal(result.invocations, '')
      assert.equal(result.receipt, deferred ? `2.4.1|directory_check_failed|${join(directory, 'chosen')}|restart=0` : null)
      assert.match(result.trace, deferred ? /aborted/ : /continued/)
    }
  })
  await t.test('deferred update continues when directory validation succeeds', () => {
    const result = probe({ update: true, deferred: true })
    assert.equal(result.exit, 0)
    assert.match(result.trace, /continued/)
    assert.doesNotMatch(result.trace, /message:|aborted|status=/)
    assert.equal(result.receipt, null)
  })
  for (const failure of [{ status: '2' }, { invalid: true }, { status: 'timeout' }]) {
    await t.test(`deferred update blocks unavailable validation ${JSON.stringify(failure)}`, () => {
      const result = probe({ ...failure, update: true, deferred: true })
      assert.equal(result.exit, 1)
      assert.match(result.trace, /aborted/)
      assert.match(result.trace, /registers:saved-zero\|saved-one\|saved-two/)
      assert.doesNotMatch(result.trace, /message:|continued/)
      assert.doesNotMatch(result.invocations, /--oc2-migrate-update/)
      assert.equal(result.receipt, `2.4.1|directory_check_failed|${join(directory, 'chosen')}|restart=0`)
    })
  }
  for (const silent of [false, true]) {
    await t.test(`allowed directory: silent=${silent}`, () => {
      const result = probe({ silent })
      assert.equal(result.exit, 0)
      assert.match(result.trace, /continued/)
      assert.match(result.trace, /registers:saved-zero\|saved-one\|saved-two/)
      assert.doesNotMatch(result.trace, /message:|aborted|status=/)
      assert.doesNotMatch(result.invocations, /--oc2-migrate-update/)
    })
    await t.test(`forbidden directory: silent=${silent}`, () => {
      const result = probe({ status: '1', silent })
      assert.equal(result.exit, 1)
      assert.match(result.trace, /aborted/)
      assert.match(result.trace, /registers:saved-zero\|saved-one\|saved-two/)
      assert.match(result.trace, /status=1/)
      assert.match(result.trace, /probe helper output \(1\)/)
      assert.doesNotMatch(result.trace, /continued|OC2InstallDirectoryValidationFailed/)
      assert.equal(result.trace.includes('message:'), !silent)
      assert.doesNotMatch(result.invocations, /--oc2-migrate-update/)
    })
    for (const failure of [{ status: '2' }, { invalid: true }, { status: '-1073741502' }, { status: 'timeout' }]) {
      await t.test(`unavailable validator ${JSON.stringify(failure)}: silent=${silent}`, () => {
        const result = probe({ ...failure, silent, update: true })
        assert.equal(result.exit, 0)
        assert.match(result.trace, /continued/)
        assert.match(result.trace, /registers:saved-zero\|saved-one\|saved-two/)
        assert.match(result.trace, /detail:OC2InstallDirectoryValidationFailed:/)
        assert.equal(result.trace.includes('message:'), !silent)
        assert.doesNotMatch(result.trace, /aborted|inside the BepInEx|plan:.+migration\.json/)
        assert.doesNotMatch(result.invocations, /--oc2-migrate-update/)
        assert.equal(result.receipt, null)
        if (failure.invalid) assert.match(result.trace, /status=error/)
        else {
          assert.match(result.trace, new RegExp(`status=${failure.status}`))
          assert.match(result.trace, /probe helper output/)
        }
      })
    }
  }
  await t.test('only a forbidden update can prepare and retain a relocation plan', () => {
    const result = probe({ status: '1', update: true })
    assert.equal(result.exit, 0)
    assert.match(result.trace, /continued/)
    assert.match(result.trace, /plan:.+migration\.json/)
    assert.match(result.trace, /status=1/)
    assert.match(result.invocations, /--oc2-migrate-update\|prepare\|/)
    assert.doesNotMatch(result.trace, /OC2InstallDirectoryValidationFailed|message:|aborted/)
  })
  await t.test('install failure after prepare restores through the same embedded image', () => {
    const result = probe({ status: '1', update: true, rollback: true })
    assert.equal(result.exit, 0)
    assert.equal(result.trace.match(/extract\r\n/g)?.length, 1)
    const invocations = result.invocations.split(/\r?\n/).filter(Boolean)
    assert.equal(invocations.length, 3)
    assert.match(invocations[0], /^--validate-manager-install-dir\|/)
    assert.match(invocations[1], /^--oc2-migrate-update\|prepare\|/)
    assert.match(invocations[2], /^--oc2-migrate-update\|restore\|/)
    assert.equal(invocations[1].split('|').at(-1), invocations[2].split('|').at(-1))
  })
  await t.test('deferred migration without auto-launch sends finish the no-restart flag', () => {
    const result = probe({ status: '1', update: true, deferred: true, finish: true })
    assert.equal(result.exit, 0)
    const invocations = result.invocations.split(/\r?\n/).filter(Boolean)
    assert.equal(invocations.length, 3)
    assert.match(invocations[1], /^--oc2-migrate-update\|prepare\|/)
    assert.match(invocations[2], /^--oc2-migrate-update\|finish\|.+\|--no-restart$/)
    assert.equal(invocations[1].split('|').at(-1), invocations[2].split('|')[2])
    assert.match(result.receipt, /^2\.4\.1\|installed\|.+\|restart=0$/)
  })
  await t.test('a failed relocation remains blocked even when its helper returns an unavailable status', () => {
    const result = probe({ status: '1', update: true, migrationStatus: '2' })
    assert.equal(result.exit, 1)
    assert.match(result.trace, /status=1/)
    assert.match(result.trace, /status=2/)
    assert.match(result.trace, /probe helper output \(2\)/)
    assert.match(result.trace, /aborted/)
    assert.doesNotMatch(result.trace, /continued|OC2InstallDirectoryValidationFailed/)
  })
  await t.test('an existing relocation plan cannot be prepared twice', () => {
    const result = probe({ status: '1', update: true, existingPlan: 'already-prepared.json' })
    assert.equal(result.exit, 1)
    assert.doesNotMatch(result.invocations, /--oc2-migrate-update/)
    assert.match(result.trace, /aborted/)
  })
})
