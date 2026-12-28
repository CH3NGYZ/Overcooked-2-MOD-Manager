import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import test from 'node:test'
import { readText } from './helpers/source-scan.mjs'

const read = file => readText(resolve('src-tauri/src', file))

test('cache reset holds operation and completes chain recovery before deleting ordinary caches', () => {
  const source = read('commands/settings.rs')
  assert.match(source, /pub fn reset_ui\([\s\S]*?reset_ui_in\(&state\)/)
  const body = source.match(/fn reset_ui_in\([\s\S]*?\n\}/)?.[0]
  assert.ok(body)
  assert.ok(body.indexOf('.operation') < body.indexOf('ensure_recovered(state)?'))
  assert.ok(body.indexOf('ensure_recovered(state)?') < body.indexOf('clear_resettable_cache('))
  assert.match(body, /repo\.cached_releases\.clear\(\);\s*repo\.cached_releases_complete = false;/)
  assert.doesNotMatch(body, /shutdown|remove_dir_all/)
  assert.match(source, /use super::cache::clear_resettable_cache;/)
})

test('cache commands use the trusted cache root, share the reset traversal and never auto-recover', () => {
  const source = read('commands/cache.rs')
  for (const command of ['get_cache_usage', 'clear_cache']) {
    const signature = new RegExp(`pub async fn ${command}\\(state: State<'_, AppState>\\)`)
    assert.match(source, signature)
    assert.ok(read('gpui_host/dispatch.rs').includes(`commands::cache::${command},`))
  }
  const clear = source.match(/fn clear_cache_in\([\s\S]*?\n\}/)?.[0]
  assert.ok(clear)
  assert.match(clear, /\.operation\.try_lock\(\)[\s\S]*?state\.app_updates\.ensure_current\(\)\?[\s\S]*?SessionLease::try_idle\(state\)[\s\S]*?check_unscoped_write\(state\)\?[\s\S]*?state\.config\.cache_dir\(\)[\s\S]*?clear_resettable_cache\(&cache\)\?[\s\S]*?cache_usage\(&cache\)/)
  assert.doesNotMatch(source, /ensure_recovered|try_automatic|remove_dir_all/)
  assert.match(source, /fn clear_resettable_cache\([\s\S]*?walk_cache\(cache, CacheWalk::Clear\)/)
  assert.match(source, /symlink_metadata\(cache\)[\s\S]*?is_alias\(&metadata\)[\s\S]*?cache\.unsafePath/)
  assert.match(source, /eq_ignore_ascii_case\("level-compression"\)[\s\S]*?if mode == CacheWalk::Clear \{\s*continue;/)
  assert.match(source, /symlink_metadata\(&path\)[\s\S]*?if is_alias\(&metadata\) \{[\s\S]*?continue;[\s\S]*?walk_directory\(&path/)
  assert.match(source, /file_attributes\(\) & 0x400 != 0/)
})

test('map source discard accepts only downloader-owned root files after resolving aliases', () => {
  const source = read('level_sets/staging.rs')
  const body = source.match(/fn cache_file_to_discard\([\s\S]*?\n\}/)?.[0]
  assert.ok(body)
  assert.match(body, /fs::canonicalize\(path\.trim\(\)\)/)
  assert.match(body, /uuid::Uuid::parse_str/)
  assert.match(body, /matches!\(extension, "download" \| "zip"\)/)
  assert.match(body, /target\.parent\(\) != Some\(cache_dir\.as_path\(\)\)/)
  assert.match(read('archive/transfer.rs'), /temp_dir\.join\(format!\("\{\}\.download", Uuid::new_v4\(\)\)\)/)
  assert.match(read('archive/release_download.rs'), /cache\.join\(format!\("\{\}\.zip", uuid::Uuid::new_v4\(\)\)\)/)
})
