import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'

const read = path => readFileSync(new URL('../' + path, import.meta.url), 'utf8')
const rustLevelPaths = read('src-tauri/src/level_sets/paths.rs')
const rustLevelZip = read('src-tauri/src/level_sets/zip_inspect.rs')
const rustLevelPlugins = read('src-tauri/src/level_sets/plugin_assignment.rs')
const rustBundledDisplay = read('src-tauri/src/mod_changes/bundled_display.rs')
const rustLevelModels = read('src-tauri/src/models/levels.rs')
const rustCommands = read('src-tauri/src/commands/drop_source.rs')
const rustLib = read('src-tauri/src/gpui_host/dispatch.rs')

test('分类命令在后端注册，地图与独立 MOD 混合包分流', () => {
  assert.match(rustLib, /commands::drop_source::classify_drop_source/, 'GPUI 调度器必须注册这个命令')
  assert.match(rustCommands, /pub async fn classify_drop_source/, '命令必须是 async（要读 ZIP）')
  assert.match(rustCommands, /let kind = if contents\.map_sets > 0 && !contents\.mod_bundled_maps/, '纯地图和地图随包插件走地图入口')
  assert.match(rustCommands, /else if contents\.plugins > 0/, '独立 MOD 及随该 MOD 打包的地图走 MOD 入口')
  assert.match(rustLevelZip, /pub fn classify_zip/)
})

/**
 * 停用根：BepInEx 5 会递归扫描 `BepInEx/plugins/` 下每一个 DLL，停用地图里
 * 作者随包的修复插件只要还留在 plugins 树里，下次启动照样被加载 ——「停用地图」
 * 就只停了地图。停用根必须在 plugins 之外。
 */
test('停用根在 plugins 之外，且旧位置会一次性迁移', () => {
  assert.match(rustLevelPaths, /const DISABLED_ROOT: &str = "BepInEx\/cache\/modmanager_disabled_maps"/)
  assert.doesNotMatch(rustLevelPaths, /const DISABLED_ROOT: &str = "BepInEx\/plugins/, '停用根不能落在 plugins 里')
  assert.match(rustLevelPaths, /pub fn migrate_legacy_disabled_root/, '老用户的停用地图要搬过去')
  assert.match(rustLevelPaths, /BepInEx\/plugins\/OC2DIYLevel\/disabled/, '旧位置只用于迁移')
})

/**
 * 随包插件：地图包里 `levels包/<集>/` 与 `plugins包/<dll>/` 是同一个作者包的两半，
 * DLL 要落进对应关卡集目录，这样「停用地图」搬走整个文件夹时插件一起走。
 */
test('地图包里的修复插件跟着关卡集目录走', () => {
  assert.match(rustLevelModels, /pub plugins: Vec<ZipLevelSetPlugin>/, '导入结果要带出插件清单')
  assert.match(rustLevelPlugins, /fn assign_plugins/, '插件归集只此一处')
  assert.match(rustBundledDisplay, /summary\.kind == NodeKind::Map[\s\S]+PresentationKind::ModPackage/)
})
