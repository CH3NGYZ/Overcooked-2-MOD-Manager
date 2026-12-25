use super::*;
use crate::config::ConfigService;
use crate::mod_changes::{guard, session::SessionLease, transaction};

fn fixture(root: &Path) -> AppState {
    let state = AppState::with_config(ConfigService::for_test(root.join("data")));
    state
        .app_updates
        .begin_check(false)
        .unwrap()
        .finish(crate::models::AppUpdateCheckResult {
            update: None,
            channels: vec![],
            all_failed: false,
            region: "cn".into(),
            distribution: crate::models::AppDistribution::Standalone,
            installation_status: None,
            restart_path: None,
        })
        .unwrap();
    state
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn assert_usage(cache: &Path, bytes: u64, clearable: bool) {
    assert_eq!(cache_usage(cache).unwrap(), CacheUsage { bytes, clearable });
}

#[test]
fn missing_root_and_zero_byte_entries_have_distinct_usage() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    assert_usage(&cache, 0, false);
    clear_resettable_cache(&cache).unwrap();
    assert!(!cache.exists());

    let empty = cache.join("one/two/empty");
    fs::create_dir_all(&empty).unwrap();
    assert_usage(&cache, 0, true);
    clear_resettable_cache(&cache).unwrap();
    assert!(!cache.join("one").exists());
    assert_usage(&cache, 0, false);

    let zero = cache.join("zero");
    write(&zero, b"");
    assert_usage(&cache, 0, true);
    clear_resettable_cache(&cache).unwrap();
    assert!(!zero.exists());
    assert_usage(&cache, 0, false);
}

#[test]
fn clear_preserves_config_recycle_game_and_the_complete_reserved_tree() {
    let temp = tempfile::tempdir().unwrap();
    let state = fixture(temp.path());
    let game = temp.path().join("game");
    let mut config = crate::config::default_config();
    config.game.path = game.to_string_lossy().into_owned();
    config.ui_zoom = 1.5;
    state.config.save(&config).unwrap();
    let config_before = fs::read(state.config.config_path()).unwrap();
    let cache = state.config.cache_dir();
    let recovery = cache.join("Level-Compression/pending/original");
    let work = cache.join("Level-Compression/in-flight/converted");
    let recycle = state.config.mod_recycle_bin_dir().join("example");
    let game_file = game.join("BepInEx/cache/modmanager_disabled_maps/level");
    let staging = temp.path().join("data/mod-change-staging/staged");
    for (path, bytes) in [
        (&recovery, b"only copy".as_slice()),
        (&work, b"work".as_slice()),
        (&recycle, b"recycle".as_slice()),
        (&game_file, b"level".as_slice()),
        (&staging, b"staged".as_slice()),
    ] {
        write(path, bytes);
    }
    write(&cache.join("nested/one"), b"123");
    write(&cache.join("nested/level-compression/two"), b"45");
    write(&cache.join("ordinary"), b"6789");
    assert_usage(&cache, 22, true);

    let usage = clear_cache_in(&state).unwrap();
    assert_eq!(
        usage,
        CacheUsage {
            bytes: 13,
            clearable: false
        }
    );
    assert_eq!(
        serde_json::to_value(usage).unwrap(),
        serde_json::json!({"bytes": 13, "clearable": false})
    );
    assert!(cache.is_dir());
    for name in ["nested", "ordinary"] {
        assert!(!cache.join(name).exists());
    }
    for (path, bytes) in [
        (&recovery, b"only copy".as_slice()),
        (&work, b"work".as_slice()),
        (&recycle, b"recycle".as_slice()),
        (&game_file, b"level".as_slice()),
        (&staging, b"staged".as_slice()),
    ] {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert_eq!(fs::read(state.config.config_path()).unwrap(), config_before);
}

#[test]
fn clear_rejects_busy_operation_and_live_chain_lease() {
    let temp = tempfile::tempdir().unwrap();
    let state = fixture(temp.path());
    let cache = state.config.cache_dir();
    let file = cache.join("sample");
    write(&file, b"cache");

    let operation = state.operation.lock().unwrap();
    assert_eq!(clear_cache_in(&state).unwrap_err(), "cache.busy");
    assert_usage(&cache, 5, true);
    drop(operation);

    let lease = SessionLease::creating(&state).unwrap();
    assert_eq!(clear_cache_in(&state).unwrap_err(), "cache.busy");
    assert_usage(&cache, 5, true);
    drop(lease);
    assert_eq!(clear_cache_in(&state).unwrap(), CacheUsage::default());
}

#[test]
fn clear_reports_a_poisoned_operation_lock() {
    let temp = tempfile::tempdir().unwrap();
    let state = fixture(temp.path());
    let path = state.config.cache_dir().join("sample");
    write(&path, b"cache");
    let lock = state.operation.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = lock.lock().unwrap();
            panic!("poison fixture operation lock");
        })
        .join()
        .is_err()
    );
    assert_eq!(clear_cache_in(&state).unwrap_err(), "lock.poisoned");
    assert_eq!(fs::read(&path).unwrap(), b"cache");
}

#[test]
fn clear_removes_cache_without_changing_an_automatic_transaction() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let state = fixture(&root);
    let data_root = root.join("data");
    let game_root = root.join("game");
    write(&game_root.join("BepInEx/core/BepInEx.dll"), b"loader");
    let mut config = crate::config::default_config();
    config.game.path = game_root.to_string_lossy().into_owned();
    state.config.save(&config).unwrap();
    let config_before = fs::read(state.config.config_path()).unwrap();
    let relative = "BepInEx/plugins/old.dll";
    let target = game_root.join(relative);
    write(&target, b"installed");
    let source = data_root.join("replacement.dll");
    write(&source, b"replacement");
    let cache = state.config.cache_dir();
    write(&cache.join("pending-cache"), b"keep");
    let transactions = state.config.mod_change_transactions_dir();
    let transaction = transaction::prepare(
        &transactions,
        &transaction::TransactionRoots {
            game_root,
            data_root,
        },
        vec![transaction::Mutation::File(transaction::FileChange {
            target: transaction::TransactionPath {
                root: transaction::RootKind::Game,
                relative: relative.into(),
            },
            source: Some(transaction::StagedFile::capture(source).unwrap()),
            expected: transaction::Fingerprint::capture(&target).unwrap(),
            require_single_link: false,
        })],
    )
    .unwrap();
    drop(transaction);
    let before = guard::list(&state).unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(
        before[0].state,
        transaction::RecoveryDecisionState::Automatic
    );

    let usage = clear_cache_in(&state).unwrap();
    let after = guard::list(&state).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].revision, before[0].revision);
    assert_eq!(fs::read(&target).unwrap(), b"installed");
    assert_eq!(fs::read(state.config.config_path()).unwrap(), config_before);
    assert!(!cache.join("pending-cache").exists());
    assert_eq!(usage, CacheUsage::default());
}

#[test]
fn blocked_clear_does_not_repair_configuration_as_a_side_effect() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let state = fixture(&root);
    let config = state.config.config_path();
    write(&config, b"not valid TOML[");
    let journal = state
        .config
        .mod_change_transactions_dir()
        .join(uuid::Uuid::new_v4().to_string())
        .join("journal.json");
    write(&journal, b"interrupted journal");
    let cached = state.config.cache_dir().join("keep");
    write(&cached, b"cached bytes");

    assert_eq!(
        clear_cache_in(&state).unwrap_err(),
        "modChanges.recoveryRequired"
    );
    assert_eq!(fs::read(config).unwrap(), b"not valid TOML[");
    assert_eq!(fs::read(journal).unwrap(), b"interrupted journal");
    assert_eq!(fs::read(cached).unwrap(), b"cached bytes");
}

#[cfg(windows)]
#[test]
fn a_failed_removal_does_not_report_success() {
    use std::os::windows::fs::OpenOptionsExt;

    let temp = tempfile::tempdir().unwrap();
    let state = fixture(temp.path());
    let cached = state.config.cache_dir().join("locked");
    write(&cached, b"in use");
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1) // FILE_SHARE_READ, not FILE_SHARE_DELETE
        .open(&cached)
        .unwrap();
    assert_eq!(clear_cache_in(&state).unwrap_err(), "cache.clearFailed");
    assert_eq!(fs::read(&cached).unwrap(), b"in use");
    drop(lock);
    assert_eq!(clear_cache_in(&state).unwrap(), CacheUsage::default());
}

#[cfg(windows)]
fn directory_alias(alias: &Path, target: &Path) {
    let output = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(alias)
        .arg(target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
fn directory_alias(alias: &Path, target: &Path) {
    std::os::unix::fs::symlink(target, alias).unwrap();
}

#[cfg(any(windows, unix))]
#[test]
fn linked_root_is_rejected_and_nested_aliases_and_targets_are_left_in_place() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    let external = temp.path().join("outside");
    let outside_file = external.join("do-not-touch");
    write(&outside_file, b"external");
    directory_alias(&cache, &external);
    assert_eq!(cache_usage(&cache).unwrap_err(), "cache.unsafePath");
    assert_eq!(
        clear_resettable_cache(&cache).unwrap_err(),
        "cache.unsafePath"
    );
    #[cfg(windows)]
    fs::remove_dir(&cache).unwrap();
    #[cfg(unix)]
    fs::remove_file(&cache).unwrap();

    let ordinary = cache.join("normal/nested/regular");
    write(&ordinary, b"file");
    let reserved = cache.join("level-compression").join("work");
    write(&reserved.join("backup"), b"recovery");
    // mklink treats a forward slash in its arguments as a switch.
    let normal = cache.join("normal");
    let external_alias = normal.join("nested").join("external-alias");
    let recovery_alias = normal.join("recovery-alias");
    directory_alias(&external_alias, &external);
    directory_alias(&recovery_alias, &reserved);
    assert_usage(&cache, 12, true);
    clear_resettable_cache(&cache).unwrap();
    assert_usage(&cache, 8, false);
    assert!(!ordinary.exists());
    assert!(fs::symlink_metadata(&external_alias).is_ok());
    assert!(fs::symlink_metadata(&recovery_alias).is_ok());
    assert_eq!(fs::read(&outside_file).unwrap(), b"external");
    assert_eq!(fs::read(reserved.join("backup")).unwrap(), b"recovery");
    #[cfg(windows)]
    for alias in [external_alias, recovery_alias] {
        fs::remove_dir(alias).unwrap();
    }
}

#[test]
fn cache_commands_use_the_backend_update_gate() {
    for command in ["get_cache_usage", "clear_cache"] {
        assert!(crate::app_update::staged::requires_current(command));
    }
}
