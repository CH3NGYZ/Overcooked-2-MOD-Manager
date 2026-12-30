import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import test from 'node:test'
import { readText, sourceFiles } from './helpers/source-scan.mjs'

const root = resolve('src-tauri/src')
const read = path => readText(resolve(root, path))
const dispatch = read('gpui_host/dispatch.rs')

test('commands remain domain-owned and GPUI dispatch exposes business operations', () => {
  const index = read('commands.rs').replace(/^\/\/.*$/gm, '').trim()
  assert.ok(index)
  assert.match(index, /pub\(crate\) mod [a-z_]+;/)
  for (const name of ['prepare_mod_changes', 'execute_mod_changes', 'stage_map_source',
    'stage_map_release', 'refresh_map_sources', 'stage_app_update', 'upload_publish_asset']) {
    assert.match(dispatch, new RegExp(`\\b${name}\\b`), name)
  }
  const declared = sourceFiles(resolve(root, 'commands'), ['.rs']).flatMap(path =>
    [...readText(path).matchAll(/^#\[tauri::command\]\s*pub(?:\(crate\))? (?:async )?fn ([a-z_]+)\(/gm)].map(m => m[1]))
  assert.equal(new Set(declared).size, declared.length, 'commands must have unique definitions')
})

test('shared Rust domains do not import command implementations', () => {
  const host = read('gpui_host.rs')
  assert.match(host, /crate::commands::logs::RendererCrash/)
  assert.match(host, /crate::commands::system::exit_renderer_session/)
  for (const file of sourceFiles(root, ['.rs'])) {
    if (file.endsWith('tests.rs') || file.includes('orchestration_tests') || file.includes(`${resolve(root, 'tests')}`)) continue
    if (file === resolve(root, 'gpui_host.rs')) continue
    assert.doesNotMatch(readText(file), /\bcrate::commands::/, `${file} depends on the IPC layer`)
  }
})

test('extracted business helpers have one owner outside IPC', () => {
  const owners = [
    ['mods/install.rs', 'mod_repository_install_identity'],
    ['mods/repository_download.rs', 'run_repository_install'],
    ['mod_changes/payload.rs', 'from_preview'],
    ['mods/status.rs', 'collect_update_status'],
    ['framework.rs', 'backup_framework'],
    ['repository_sources/apply.rs', 'import_repository_source_into_config'],
    ['level_sets/view.rs', 'bind_map_relation_snapshot'],
    ['map_sources/view.rs', 'map_to_info'],
  ]
  const files = sourceFiles(root, ['.rs']).map(file => [file, readText(file)])
  for (const [file, name] of owners) {
    const actual = files.filter(([, source]) => new RegExp(`\\bfn\\s+${name}\\s*\\(`).test(source)).map(([path]) => path)
    assert.deepEqual(actual, [resolve(root, file)], `${name} must have one domain owner`)
  }
})
