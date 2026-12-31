import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { APP_DISPLAY_NAME } from '../src/appBrand.ts'
import { tutorialChrome } from '../src/locale/tutorialChrome.ts'
import { LOCALE_CODES } from '../src/locale/types.ts'

const bytes = path => readFileSync(new URL(`../${path}`, import.meta.url))
const source = path => bytes(path).toString('utf8')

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

test('the app, NSIS and Store packagers have the desktop icon assets they consume', () => {
  const { bundle } = JSON.parse(source('src-tauri/tauri.conf.json'))
  const ico = bundle.icon.find(path => path.endsWith('.ico'))
  assert.equal(bundle.windows.nsis.installerIcon, ico)
  assert.equal(bundle.windows.nsis.uninstallerIcon, ico)
  assert.deepEqual(bytes('src/assets/app-icon.png'), bytes('src-tauri/icons/128x128.png'))
  const icon = bytes(`src-tauri/${ico}`)
  assert.equal(icon.readUInt16LE(2), 1, 'Windows icon type')
  const sizes = new Set()
  for (let offset = 6; offset < 6 + 16 * icon.readUInt16LE(4); offset += 16) {
    assert.equal(icon[offset], icon[offset + 1], 'square ICO frame')
    sizes.add(icon[offset] || 256)
  }
  for (const size of [16, 32, 48, 256]) assert.ok(sizes.has(size), `ICO ${size}px frame`)

  const manifest = source('packaging/msix/AppxManifest.xml')
  for (const [file, size] of [['StoreLogo.png', 50], ...[44, 71, 150].map(size => [`Square${size}x${size}Logo.png`, size])]) {
    assert.ok(manifest.includes(`Assets\\${file}`), file)
    const png = bytes(`src-tauri/icons/${file}`)
    assert.equal(png.subarray(12, 16).toString(), 'IHDR', file)
    assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [size, size], file)
  }
})
