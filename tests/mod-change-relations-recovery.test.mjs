import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import test from 'node:test'
import { readText } from './helpers/source-scan.mjs'

test('dependency snapshot sync checks recovery under operation without replaying it', () => {
  const source = readText(resolve('src-tauri/src/commands/relations.rs'))
  assert.match(source, /pub fn sync_dependency_snapshots\([\s\S]*?sync_dependency_snapshots_in\(&state\)/)
  const body = source.match(/fn sync_dependency_snapshots_in\([\s\S]*?\n\}/)?.[0]
  assert.ok(body)
  assert.match(body, /let _guard = state\s*\.operation\s*\.lock\(\)\s*\.map_err\([^;]*\)\?;\s*crate::mod_changes::guard::check_background_write\(state\)\?;/)
  assert.doesNotMatch(body, /\b(?:ensure_plannable|ensure_recovered|try_automatic|recover_all|recover_files|retry_recovery|check_unscoped_write)\s*\(/)
  const gate = body.indexOf('guard::check_background_write(state)?')
  assert.ok(gate >= 0)
  for (const marker of ['load_or_default()', 'archive::read_manifests', 'archive::read_map_relation_snapshots']) {
    assert.ok(body.indexOf(marker) > gate, `${marker} must follow the read-only recovery gate`)
  }
  assert.match(body, /manifest_updates\s*\.iter\(\)[\s\S]*manifest_dir\.join\(format!\("\{\}\.toml", manifest\.repository_id\)\)[\s\S]*protected_paths\.push\(manifest_dir\.join\("map-relations\.json"\)\);/)
  const protection = body.indexOf('guard::protect_recovery_material(state, &protected_paths)?')
  assert.ok(protection > gate, 'check write paths against retained recovery material')
  for (const marker of ['archive::write_manifest', 'archive::write_map_relation_snapshots']) {
    assert.ok(body.indexOf(marker) > protection, `${marker} must follow write-path protection`)
  }
})
