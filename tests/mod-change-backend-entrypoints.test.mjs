import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import test from 'node:test'
import { readText } from './helpers/source-scan.mjs'

const read = path => readText(resolve('src-tauri/src', path))
const recoveryCall = /\b(?:ensure_plannable|ensure_recovered|try_automatic|recover_all|recover_files|retry_recovery)\s*\(/

function rustFunction(source, name) {
  const body = source.match(new RegExp(`\\bfn ${name}(?:<[^>]+>)?\\([\\s\\S]*?\\n\\}`))?.[0]
  assert.ok(body, `missing Rust function ${name}`)
  return body
}

test('legacy install and switch IPCs block before any live filesystem helper', () => {
  const entries = [
    ['commands/mods_local.rs', ['install_local_mod', 'toggle_local_mod', 'toggle_local_mod_package', 'set_all_local_mods_enabled']],
    ['commands/diy_level.rs', ['set_diy_level_enabled']],
    ['commands/levels.rs', ['set_level_set_enabled', 'set_all_level_sets_enabled']],
    ['commands/map_install.rs', ['import_level_sets']],
    ['mod_preview/commands.rs', ['confirm_mod_install']],
    ['direct_mod.rs', ['install_online_mod']],
  ]
  for (const [file, names] of entries) {
    const source = read(file)
    for (const name of names) {
      const body = source.match(new RegExp(`pub (?:async )?fn ${name}\\([\\s\\S]*?\\n\\}`))?.[0]
      assert.ok(body, `${file}:${name}`)
      assert.match(body, /require_shared_plan\(\)/, `${name} requires an approved shared plan`)
      assert.doesNotMatch(body, /spawn_blocking|fs::|install_manual_mod|set_local_mod_file_state|install_parsed_sets/, `${name} has no legacy live branch`)
    }
  }
  assert.match(read('mods/repository_download.rs'), /preview_only != Some\(true\)\s*\{\s*return crate::mod_changes::guard::require_shared_plan\(\);\s*\}/)
  assert.doesNotMatch(read('mods/repository_download.rs'), /install_downloaded_mod_repository|mod_repository_install_identity|files_result/)
  assert.match(read('commands/mod_repository_install.rs'), /run_repository_install\(/)
})

test('chain preparation consumes the same repository download without creating a UI preview', () => {
  const preparation = read('mod_changes/preparation.rs')
  assert.match(preparation, /download_repository_asset\(/)
  assert.match(preparation, /payload::from_downloaded\(/)
  assert.doesNotMatch(preparation, /run_repository_install|mod_preview|from_preview/)
  const preview = read('mods/repository_download.rs').match(/fn run_repository_install\([\s\S]*?\n\}/)?.[0]
  assert.match(preview, /download_repository_asset\(/)
  assert.match(preview, /stage_downloaded_file\(/)
})

test('recovery gate protects write and game handoff commands while holding their existing locks', () => {
  for (const path of ['commands/game.rs', 'commands/recycle.rs', 'commands/bepinex.rs',
    'commands/mods_local.rs', 'commands/diy_level.rs', 'manager_data.rs', 'commands/mod_settings.rs']) {
    assert.match(read(path), /mod_changes::guard::ensure_recovered/, path)
  }
  const guard = read('mod_changes/guard.rs')
  const method = name => rustFunction(guard, name)
  assert.match(method('ensure_recovered'), /try_automatic\(state\)[\s\S]*check_unscoped_write\(state\)/)
  assert.match(method('check_unscoped_write'), /check_unscoped\(state, true\)/)
  assert.match(method('check_background_write'), /check_unscoped\(state, false\)/)
  const checkUnscoped = method('check_unscoped')
  assert.match(checkUnscoped, /list_recoveries\(&state\.config\.mod_change_transactions_dir\(\), None\)[\s\S]*blocks_unscoped_write\(entry, allow_automatic\)[\s\S]*return Err\(REQUIRED\.into\(\)\)/)
  assert.match(method('blocks_unscoped_write'), /!entry\.archived\s*&&\s*\(!allow_automatic\s*\|\|\s*entry\.state != RecoveryDecisionState::Automatic\s*\|\|\s*!entry\.scope_known\)/)
  for (const name of ['check_unscoped_write', 'check_background_write', 'check_unscoped']) {
    assert.doesNotMatch(method(name), /selected_roots\(|state\.config\.load/, name)
    assert.doesNotMatch(method(name), recoveryCall, name)
  }
  assert.match(method('ensure_game_stopped'), /game::ensure_game_stopped/)
  assert.match(method('recover_files'), /ensure_game_stopped\(state, &roots\.game_root\)\?;[\s\S]*let result = recover\(\);/)
  assert.match(method('try_automatic'), /recover_files\([\s\S]*transaction::recover_all[\s\S]*report\.recovered[\s\S]*report\.cleaned/)
  assert.doesNotMatch(method('try_automatic'), /!report\.blocked\.is_empty\(\)/)
  for (const name of ['ensure_recovered', 'records_for_plan', 'check_unscoped_write', 'check_background_write', 'check_unscoped', 'try_automatic']) {
    assert.doesNotMatch(method(name), /state\.operation\.lock\(/, name)
  }
  const decide = method('decide')
  assert.match(decide, /state\.operation\.lock\(\)[\s\S]*Decision::Pause[\s\S]*transaction::pause_recovery\([\s\S]*Decision::Abandon[\s\S]*transaction::abandon_recovery\([\s\S]*Decision::Retry[\s\S]*recover_files\([\s\S]*transaction::retry_recovery\(&transaction_root, &roots, id, revision\)/)
  const commands = read('commands/mod_changes.rs')
  assert.match(rustFunction(commands, 'retry_mod_change_recovery'), /decide_recovery\([\s\S]*Decision::Retry/)
  assert.match(rustFunction(commands, 'decide_recovery'), /guard::decide\(&state, &transaction_id, &revision, decision\)/)
})

test('new transactions check retained recovery under operation without replaying it', () => {
  const guard = read('mod_changes/guard.rs')
  const records = rustFunction(guard, 'records_for_plan')
  assert.match(records, /list_recoveries\(&transaction_root, roots\)[\s\S]*!entries\.iter\(\)\.all\(can_plan\)\s*\{\s*return Err\(REQUIRED\.into\(\)\)/)
  assert.match(records, /let entries = read\(None\)\?;[\s\S]*match selected_roots\(state\)[\s\S]*Ok\(roots\) => read\(Some\(&roots\)\)/)
  assert.match(rustFunction(guard, 'can_plan'), /entry\.archived\s*\|\|\s*entry\.scope_known\s*&&\s*entry\.state == RecoveryDecisionState::Paused\s*\n\}/)
  const revisions = rustFunction(read('mod_changes/recovery_scope.rs'), 'check_plan_revisions')
  assert.match(revisions, /guard::records_for_plan\(state, own_transaction\)\?;[\s\S]*revisions\(&records\) != session\.recovery_revisions[\s\S]*return Err\(CONFLICT_CHANGED\.into\(\)\)/)

  const plan = rustFunction(read('mod_changes/planning.rs'), 'create_inner')
  assert.match(plan, /let recovery_revisions = \{\s*let _operation = state\.operation\.lock\(\)[^;]*\?;\s*super::recovery_scope::revisions\(&super::guard::records_for_plan\(state, None\)\?\)\s*\};[\s\S]*inventory::cached\(state\)/)
  const preparation = read('mod_changes/preparation.rs')
  const prepare = rustFunction(preparation, 'prepare_session')
  const verify = rustFunction(preparation, 'verify_preparation_freshness')
  const validate = rustFunction(preparation, 'ensure_fresh')
  assert.match(prepare, /let _operation = fresh_state\.operation\.lock\(\)[^;]*\?;\s*recovery_scope::check_plan_revisions\(&fresh_state, &session, None\)\.map\(drop\)/)
  assert.match(prepare, /verify_preparation_freshness\(&fresh_state, &session, None, may_download\)[\s\S]*outcome\?;/)
  assert.ok(prepare.indexOf('return Ok(session.plan.clone());') > prepare.indexOf('outcome?;'), 'prepared reuse must check recovery before returning')
  assert.match(verify, /let _operation = state\.operation\.lock\(\)[^;]*\?;\s*recovery_scope::check_plan_revisions\(state, session, None\)\?;\s*let \(root, config\) = freshness::current_target/)
  assert.match(validate, /let _operation = state\.operation\.lock\(\)[^;]*\?;\s*guard::records_for_plan\(state, None\)\?;\s*let \(root, config\) = freshness::current_target/)

  const apply = rustFunction(read('mod_changes/execution.rs'), 'commit_inner')
  assert.match(apply, /let _operation = \{[\s\S]*state\.operation\.lock\(\)[^;]*\?\s*\};[\s\S]*recovery_scope::check_plan_revisions\(state, session, None\)\?;[\s\S]*session\.mutations\.take\(\)[\s\S]*prepare_with_owned_staging\(/)
  assert.match(apply, /recovery_scope::review\(state, session, &roots, changes, own_transaction\)\?\s*\.verify\(session\.plan\.recovery_approval\.as_deref\(\), recovery_approval\)/)
  assert.match(apply, /verify_recovery\(\s*session,\s*session\s*\.mutations\s*\.as_deref\(\)\s*\.ok_or\("modChanges\.notPrepared"\)\?,\s*None,\s*\)\?;[\s\S]*session\.mutations\.take\(\)/)
  assert.match(apply, /let check_targets = \|\|[\s\S]*check_game\(\)\?;[\s\S]*verify_recovery\(session, &changes, Some\(&transaction_id\)\)\?;[\s\S]*transaction\.apply_checked\(\s*crate::archive::is_download_cancelled,\s*check_targets,/)
  for (const [name, body] of Object.entries({ records, revisions, plan, prepare, verify, validate, apply })) {
    assert.doesNotMatch(body, recoveryCall, `${name} must not replay an earlier transaction`)
  }
})

test('inventory reads do not recover and background writes check the persistent recovery gate', () => {
  assert.doesNotMatch(read('commands/dashboard.rs'), /guard::ensure_recovered/)
  const levels = read('commands/levels.rs').match(/fn prepare_level_set_scan\([\s\S]*?\n\}/)?.[0]
  assert.doesNotMatch(levels, /guard::ensure_recovered/)
  assert.match(levels, /guard::check_unscoped_write\(state\)\.is_ok\(\)[\s\S]*migrate_legacy_disabled_root\(&roots\)/)
  assert.match(read('level_sets/recompress.rs'), /state\.operation\.lock\(\)[\s\S]*guard::check_unscoped_write\(state\)[\s\S]*if !replace\(/)
  assert.match(read('level_sets/recompress.rs'), /if !recovery::any_pending\(\)\s*\{\s*return Ok\(\(\)\);\s*\}\s*crate::mod_changes::guard::check_unscoped_write\(state\)\?[\s\S]*recovery::restore_all\(\)/)
  assert.match(read('repository_sources/apply.rs'), /guard::check_unscoped_write\(&state\)[\s\S]*Ok\(\(\)\) => sync_manifest_groups/)
  assert.match(read('manager_data.rs'), /transaction::has_retained_material/)
})

test('compression recovery IPC uses the generated Tauri argument names', () => {
  const commands = read('commands/levels.rs')
  const service = readText(resolve('src/services/tauri.ts'))
  for (const name of ['retry', 'ignore']) {
    assert.match(commands, new RegExp(`pub async fn ${name}_level_compression_recovery\\([\\s\\S]*?recovery_id: String`))
    assert.match(service, new RegExp(`${name}LevelCompressionRecovery: \\(id: string\\) => invoke<LevelCompressionRecovery\\[]>\\('${name}_level_compression_recovery', \\{ recoveryId: id \\}\\)`))
  }
})
