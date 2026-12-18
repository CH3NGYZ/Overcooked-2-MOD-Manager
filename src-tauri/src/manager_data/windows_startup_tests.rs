use super::*;
use crate::{config, user_paths};

// A fresh test process owns the real OnceLock for each simulated launch. Nothing
// uses the user's data directories, Tauri application or the installer.
#[test]
fn starts_fresh_and_reuses_only_the_new_root_despite_broken_old_locations() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let local = base.join("Local");
    let old_control = local.join("OC2ModManager-bootstrap");
    let documents = base.join("redirected-documents");
    let installed = local.join("OC2ModManager");
    let old_install_data = installed.join("OC2ModManager");
    let old_documents_data = documents.join("OC2ModManager");
    let new_root = local.join("OC2ModManagerData");
    let control = user_paths::bootstrap_dir_at(&local).unwrap();
    assert_eq!(control, local.join("OC2ModManagerData-bootstrap"));
    for root in [&old_documents_data, &old_install_data] {
        fs::create_dir_all(root).unwrap();
        fs::write(root.join("config.toml"), b"invalid old TOML").unwrap();
        fs::write(root.join("logs"), b"not a directory").unwrap();
        fs::write(root.join("install-language.txt"), b"zh-TW").unwrap();
    }
    fs::write(installed.join("OC2ModManager.exe"), b"program").unwrap();
    fs::create_dir(&old_control).unwrap();
    fs::write(old_control.join("data-location.json"), b"broken pointer").unwrap();
    let mut locks = Vec::new();
    for parent in [&old_control, &documents, &local] {
        let lock = File::create(parent.join(".OC2ModManager-session.lock")).unwrap();
        lock.try_lock().unwrap();
        locks.push(lock);
        fs::write(parent.join(".OC2ModManager-reset.json"), b"invalid journal").unwrap();
        fs::write(
            parent.join(".OC2ModManager-helper-diagnostic.json"),
            b"invalid receipt",
        )
        .unwrap();
    }
    let launch = |stage: &str| {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "manager_data::tests::windows_startup::launch_child",
                "--ignored",
                "--nocapture",
            ])
            .env("OC2_ISOLATED_LOCAL", &local)
            .env("OC2_ISOLATED_STAGE", stage)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed; 0 failed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    launch("first");
    assert!(new_root.join("config.toml").is_file());
    assert_eq!(
        fs::read(new_root.join("logs/session.log")).unwrap(),
        b"first"
    );
    assert!(!new_root.join("install-language.txt").exists());
    assert!(control.join(".OC2ModManager-session.lock").exists());
    assert!(!control.join("data-location.json").exists());
    assert!(!control.join(".OC2ModManager-reset.json").exists());
    // Even a valid *old* pointer to an offline volume must be ignored.
    let old_pointer =
        serde_json::to_vec(&serde_json::json!({"schema_version": 1, "root": old_documents_data}))
            .unwrap();
    fs::write(old_control.join("data-location.json"), &old_pointer).unwrap();
    drop(locks);
    let offline = base.join("offline");
    fs::rename(&documents, &offline).unwrap();
    launch("second");

    // Only a request in the new controller can move or clear the selected root.
    let paths = ResetPaths::with_control(&new_root, &control).unwrap();
    let target = base.join("chosen").join(user_paths::DATA_DIRECTORY);
    fs::create_dir(target.parent().unwrap()).unwrap();
    let mut migration = request(&paths);
    migration.action = storage::DataAction::Migrate {
        source: new_root.clone(),
        target: target.clone(),
    };
    paths.write_record(&migration).unwrap();
    paths.finish(migration).unwrap();
    launch("moved");
    let moved = ResetPaths::with_control(&target, &control).unwrap();
    let clear = request(&moved);
    moved.write_record(&clear).unwrap();
    moved.finish(clear).unwrap();
    launch("cleared");
    assert!(target.join("config.toml").is_file());
    assert!(!new_root.exists());
    assert!(!documents.exists());
    assert_eq!(
        fs::read(old_control.join("data-location.json")).unwrap(),
        old_pointer
    );
    assert_eq!(
        fs::read(installed.join("OC2ModManager.exe")).unwrap(),
        b"program"
    );
    for root in [offline.join("OC2ModManager"), old_install_data] {
        assert_eq!(
            fs::read(root.join("config.toml")).unwrap(),
            b"invalid old TOML"
        );
        assert_eq!(fs::read(root.join("logs")).unwrap(), b"not a directory");
        assert_eq!(
            fs::read(root.join("install-language.txt")).unwrap(),
            b"zh-TW"
        );
    }
    for parent in [&old_control, &offline, &local] {
        assert_eq!(
            fs::read(parent.join(".OC2ModManager-reset.json")).unwrap(),
            b"invalid journal"
        );
        assert_eq!(
            fs::read(parent.join(".OC2ModManager-helper-diagnostic.json")).unwrap(),
            b"invalid receipt"
        );
    }
}

#[test]
#[ignore = "fixture-only startup child process"]
fn launch_child() {
    let local = std::path::PathBuf::from(std::env::var_os("OC2_ISOLATED_LOCAL").unwrap());
    let stage = std::env::var("OC2_ISOLATED_STAGE").unwrap();
    let custom = matches!(stage.as_str(), "moved" | "cleared");
    let fresh = matches!(stage.as_str(), "first" | "cleared");
    let control = user_paths::bootstrap_dir_at(&local).unwrap();
    let pointer = control.join("data-location.json");
    let default = local.join(user_paths::DATA_DIRECTORY);
    let expected = if custom {
        local
            .parent()
            .unwrap()
            .join("chosen")
            .join(user_paths::DATA_DIRECTORY)
    } else {
        default.clone()
    };
    assert_eq!(expected.exists(), !fresh);
    let session = initialize_at(&pointer, || Ok(default.clone()))
        .unwrap()
        .unwrap();
    assert_eq!(session.completed_reset_token.is_some(), stage == "cleared");
    assert!(session.failure_diagnostics.is_none());
    assert!(session.helper_failure_diagnostics.is_none());
    assert_eq!(session.completed_operation_diagnostics.is_some(), custom);
    assert_eq!(user_paths::root().unwrap(), expected);
    assert_eq!(user_paths::backups_dir().unwrap(), expected.join("backups"));
    assert_eq!(
        user_paths::updates_dir().unwrap(),
        expected.join("cache/updates")
    );
    let logs = user_paths::logs_dir().unwrap();
    assert_eq!(logs, expected.join("logs"));
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("session.log"), &stage).unwrap();
    let service = config::ConfigService::new().unwrap();
    assert_eq!(service.config_path(), expected.join("config.toml"));
    assert_eq!(service.manifests_dir(), expected.join("manifests"));
    let mut current = service.load().unwrap();
    if fresh {
        assert_eq!(current.ui_zoom, config::default_config().ui_zoom);
        current.ui_zoom = 1.5;
        service.save(&current).unwrap();
    } else {
        assert_eq!(current.ui_zoom, 1.5);
    }
}

#[test]
fn unbound_legacy_clear_cannot_remove_new_data() {
    let (_temp, paths) = fixture();
    let config = paths.root.join("config.toml");
    fs::write(&config, b"new settings").unwrap();
    let mut unbound = request(&paths);
    unbound.data_root = None;
    assert_eq!(paths.finish(unbound), Err(UNSAFE.into()));
    assert_eq!(fs::read(config).unwrap(), b"new settings");
}
