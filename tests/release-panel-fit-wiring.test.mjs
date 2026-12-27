import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')
const panel = read('src/components/ReleaseDetailPanel.vue')
const repositoryDetail = read('src/components/ModRepositoryDetail.vue')
const modsOnline = read('src/views/ModsOnlineView.vue')
const mapsOnline = read('src/views/MapsOnlineView.vue')
const mapReleaseDetail = read('src/composables/useMapReleaseDetail.ts')
const fit = read('src/composables/useReleasePanelFit.ts')
const pureFit = read('src/releasePanelFit.ts')
const dependencyTable = read('src/components/DependencyTable.vue')

test('release panel delegates DOM sizing and lifecycle to one composable', () => {
  assert.match(panel, /useReleasePanelFit\(/)
  assert.match(panel, /:class="\{ 'detail--fill': isFitted \}"/)
  assert.match(panel, /ref="panelElement"/)
  assert.match(panel, /:ref="setLogBoxElement"/)
  assert.match(panel, /logBoxElement\.value = element/)
  assert.doesNotMatch(panel, /new ResizeObserver|function fitInstallPanel|function scheduleFitInstallPanel|onBeforeUnmount\(/)

  assert.match(fit, /new ResizeObserver/)
  assert.match(fit, /onBeforeUnmount\(/)
  assert.match(fit, /cancelAnimationFrame\(fitFrame\)/)
  assert.match(fit, /\.n-scrollbar-container/)
  assert.match(fit, /\.n-drawer/)
  assert.match(fit, /\.install-row/)
  assert.match(fit, /fitsMinLogHeight\(/)
  assert.match(fit, /releasePanelHeight\(/)
})

test('install-tab height fitting is removed from the info tab', () => {
  assert.match(fit, /activeTabValue\(\) === 'install' && fittedPanelHeight\.value/)
  assert.match(fit, /activeTabValue\(\) === 'install' && fittedPanelHeight\.value !== null/)
  assert.doesNotMatch(panel, /\.detail--fill \.detail-tabs :deep\(\.info-pane\)/)
})

test('MOD and map release details share all four dependency table columns', () => {
  const columns = ['relationTarget', 'relation', 'requirement', 'status']
    .map(key => dependencyTable.indexOf(`{{ t('tools.${key}') }}`))
  assert(columns.every((index, position) => index >= 0 && index < (columns[position + 1] ?? Infinity)))
  assert.doesNotMatch(dependencyTable, /v-if="showKind"/)
})

test('both online pages use the shared release panel through their domain adapters', () => {
  assert.match(repositoryDetail, /<ReleaseDetailPanel v-if="repo"/)
  assert.match(repositoryDetail, /:initial-tab="initialTab"/)
  assert.match(repositoryDetail, /:dependencies="dependencyRows"/)
  assert.match(modsOnline, /import ModRepositoryDetail from '\.\.\/components\/ModRepositoryDetail\.vue'/)
  assert.match(modsOnline, /openDetail\(repo\.id, 'install', updateTag\)/)
  assert.match(modsOnline, /@open="openDetail\(repo\.id\)"/)
  assert.match(modsOnline, /:initial-tab="detailRequest\?\.tab" :initial-tag="detailRequest\?\.tag"/)
  assert.match(modsOnline, /<n-drawer :show="!!detailRepo" width="min\(720px, 100%\)"/)
  assert.match(mapsOnline, /<n-drawer :show="!!detailMap" width="min\(720px, 100%\)"/)
  assert.match(mapsOnline, /<ReleaseDetailPanel :key="detailMap\.id"/)
  assert.match(mapsOnline, /:initial-tab="detailRequest\?\.tab"/)
  assert.match(mapsOnline, /:assets="detailAssets"/)
  assert.match(mapsOnline, /useMapReleaseDetail\(/)
  assert.match(mapsOnline, /:dependencies="detailDependencies"/)
  assert.doesNotMatch(mapsOnline, /useModRepositoryReadme/)

  assert.match(mapReleaseDetail, /mapDependencyRows\(/)
  assert.match(mapReleaseDetail, /mapReleaseAssets\(/)
  assert.match(mapReleaseDetail, /watch\(\s*\[activeMapId, latestTag\]/s)
  assert.match(mapReleaseDetail, /selectedAssetName\.value = null/)
  assert.doesNotMatch(mapsOnline, /mapDependencyRows\(|matchedReleaseAssets\(|isPrereleaseVersion\(/)
})

test('both drawers keep refresh-retry activity separate from the selected entry’s active Release request', () => {
  assert.match(modsOnline, /:refreshing="isRefreshing\(detailRepo\)"\s+:release-refreshing="isReleaseRefreshing\(detailRepo\)"/)
  assert.match(repositoryDetail, /:installing="installing"/)
  assert.match(repositoryDetail, /:refreshing="refreshing" :release-refreshing="releaseRefreshing"/)
  assert.match(mapsOnline, /:refreshing="isRefreshing\(detailMap\)"\s+:release-refreshing="isReleaseRefreshing\(detailMap\)"/)
})

test('shared release panel has one header and puts dependencies between version selection and notes', () => {
  const infoPane = panel.match(/<n-tab-pane name="info"[\s\S]*?<\/n-tab-pane>/)?.[0] ?? ''
  const installPane = panel.match(/<n-tab-pane name="install"[\s\S]*?<\/n-tab-pane>/)?.[0] ?? ''
  assert.match(panel, /<template #suffix>\s*<n-button class="detail-close"[\s\S]*?:aria-label="t\('nav\.close'\)"/)
  assert.doesNotMatch(panel, /tabsOnlyHeader|dependenciesTab|detail-head|name="status"/)
  assert.match(infoPane, /<h3 class="info-title">\{\{ title \}\}/)
  assert.doesNotMatch(infoPane, /DependencyTable/)
  assert.match(installPane, /t\('modsOnline\.downloadAndInstall'\)/)
  assert.match(installPane, /<div class="summary-row">[\s\S]*?v-if="dependencies\.length">\s*<n-divider\b[^>]*\/>\s*<DependencyTable[\s\S]*?<\/template>\s*<div class="release-log">[\s\S]*?<div class="install-row">/)
  assert.match(panel, /\.release-log \{[^}]*border-top: 1px solid var\(--oc2-row-line\);/)
  assert.match(installPane, /t\('dialogs\.packageReleaseNotes'\)/)
  assert.match(installPane, /t\('modsOnline\.preRelease'\)/)
  assert.match(panel, /packageReleaseBody\(props\.releaseNotes, locale\.value\)/)
})

test('online cards prepare an unambiguous selection and retain the existing drawer for choices', () => {
  const runAction = mapsOnline.match(/function runAction\(map: MapInfo\) \{[\s\S]*?\n\}/)?.[0] ?? ''
  assert.match(mapsOnline, /@open="openDetail\(map\.id\)"/)
  assert.match(mapsOnline, /@action="runAction\(map\)"/)
  assert.match(runAction, /=== 'refresh'\) \{\s*void refresh\(map\)\s*return/)
  assert.match(runAction, /map\.cached_releases\.length === 1[\s\S]*?if \(asset\?\.download_url && !alternative\) \{ void install\(map, release\.tag_name, asset\.name\); return \}[\s\S]*?openDetail\(map\.id, 'install'\)/)
  assert.doesNotMatch(runAction, /\binstallRelease\(/)
  assert.match(modsOnline, /if \(asset && !alternative\) \{ void previewModRepository\(repo, release\.tag_name, asset\.name\); return \}[\s\S]*?openDetail\(repo\.id, 'install', updateTag\)/)
  assert.match(mapsOnline, /@install="installFromDetail" @refresh="refreshDetail" @close="closeDetail"/)
  assert.match(mapsOnline, /if \(map\) void install\(map, tag, asset\)/)
})

test('release panel pure geometry remains the single owner of height and scroll rules', () => {
  assert.match(fit, /from '\.\.\/releasePanelFit'/)
  assert.match(pureFit, /export function releasePanelHeight\(/)
  assert.match(pureFit, /export function fitsMinLogHeight\(/)
  assert.match(pureFit, /export function wheelNeedsHandoff\(/)
})
