import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { APP_DISPLAY_NAME } from '../src/appBrand.ts'
import { tutorialChrome } from '../src/locale/tutorialChrome.ts'
import { LOCALE_CODES } from '../src/locale/types.ts'

const source = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')

test('the desktop title and all tutorial locales show the same untranslated brand', () => {
  assert.equal(APP_DISPLAY_NAME, 'OC2ModHub')
  const { app } = JSON.parse(source('src-tauri/tauri.conf.json'))
  assert.equal(app.windows[0].title, APP_DISPLAY_NAME)
  assert.ok(source('index.html').includes(`<title>${APP_DISPLAY_NAME}</title>`))
  assert.match(source('src/components/AppTitleBar.vue'), /<strong>\{\{ APP_DISPLAY_NAME \}\}<\/strong>/)
  assert.match(source('src/views/SettingsView.vue'), /:title="APP_DISPLAY_NAME" data-testid="app-about"/)
  for (const code of LOCALE_CODES) assert.ok(tutorialChrome['intro.title'][code].includes(APP_DISPLAY_NAME), code)
})

test('installer display branding does not replace the upgrade and Store identities', () => {
  const { productName, mainBinaryName, identifier } = JSON.parse(source('src-tauri/tauri.conf.json'))
  assert.equal(productName, 'OC2ModManager')
  assert.equal(mainBinaryName, productName)
  assert.equal(identifier, 'com.ch3ngyz.oc2.modmanager')
  const nsis = source('src-tauri/nsis/installer.nsi')
  assert.ok(nsis.includes(`!define PRODUCTDISPLAYNAME "${APP_DISPLAY_NAME}"`))
  assert.ok(nsis.includes('WriteRegStr SHCTX "${UNINSTKEY}" "DisplayName" "${PRODUCTDISPLAYNAME}"'))
  assert.ok(nsis.includes('VIAddVersionKey /LANG=1033 "ProductName" "${PRODUCTNAME}"'))
  const msix = source('packaging/msix/AppxManifest.xml')
  assert.match(msix, /<Identity Name="Azhe\.OC2MODManager" Publisher=/)
  assert.match(msix, /<Application Id="OCTwoMODMANAGER" Executable="VFS\\Local AppData\\OC2ModManager\\OC2ModManager\.exe"/)
  assert.ok(msix.includes(`<DisplayName>${APP_DISPLAY_NAME}</DisplayName>`))
  assert.ok(msix.includes(`<uap:VisualElements BackgroundColor="transparent" DisplayName="${APP_DISPLAY_NAME}"`))
  const plist = source('src-tauri/Info.plist')
  for (const key of ['CFBundleDisplayName', 'CFBundleName']) {
    assert.match(plist, new RegExp(`<key>${key}</key>\\s*<string>${APP_DISPLAY_NAME}</string>`))
  }
  assert.doesNotMatch(plist, /CFBundleIdentifier|CFBundleExecutable/)
})
