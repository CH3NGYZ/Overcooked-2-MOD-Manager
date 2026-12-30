use super::{delete_recycled_mod_blocking, restore_recycled_mod_blocking};
use crate::mod_changes::{guard, transaction::*};
use crate::recycle_bin::test_support::LegacyRecord;
use crate::{app_state::AppState, config::ConfigService, recycle_bin};
use std::fs;

#[test]
fn retired_archive_cannot_replay_pending_game_writes_but_can_be_deleted() {
    assert_legacy_restore_boundary(LegacyRecord::Archive);
}

#[test]
fn old_unclaimed_model_cannot_replay_pending_game_writes_but_can_be_deleted() {
    assert_legacy_restore_boundary(LegacyRecord::PackageWithExtraModel);
}

fn assert_legacy_restore_boundary(case: LegacyRecord) {
    const INSTALLED: &str = "BepInEx/plugins/installed.dll";
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let game = root.join("game");
    let data = root.join("data");
    fs::create_dir_all(game.join("BepInEx/plugins")).unwrap();
    fs::write(game.join("Overcooked2.exe"), b"fixture").unwrap();
    let state = AppState::with_config(ConfigService::for_test(data.clone()));
    let mut config = crate::config::default_config();
    config.game.path = game.to_string_lossy().into_owned();
    state.config.save(&config).unwrap();

    let recycle = state.config.mod_recycle_bin_dir();
    let manifests = state.config.manifests_dir();
    let id = case.write_fixture(&recycle, &manifests, &game);
    let entry = recycle.join(&id);

    let target = game.join(INSTALLED);
    fs::write(&target, b"before transaction").unwrap();
    let source = data.join("replacement.dll");
    fs::write(&source, b"interrupted transaction").unwrap();
    let transactions = state.config.mod_change_transactions_dir();
    let pending = prepare(
        &transactions,
        &TransactionRoots {
            game_root: game.clone(),
            data_root: data,
        },
        vec![Mutation::File(FileChange {
            target: TransactionPath {
                root: RootKind::Game,
                relative: INSTALLED.into(),
            },
            source: Some(StagedFile::capture(source).unwrap()),
            expected: Fingerprint::capture(&target).unwrap(),
            require_single_link: false,
        })],
    )
    .unwrap();
    let directory = transactions.join(pending.id());
    let held = target.with_file_name(format!(".oc2-batch-{}-0.tmp", pending.id()));
    let backup = directory.join("before/0");
    let preserved = directory.join("preserved-original");
    let error = pending
        .apply_checked(
            || false,
            || Ok(()),
            || {
                fs::remove_file(held).unwrap();
                fs::rename(&backup, &preserved).unwrap();
                Err("modChanges.targetChanged".into())
            },
            |_| {},
        )
        .unwrap_err();
    assert!(needs_recovery(&error), "{error}");
    fs::rename(preserved, backup).unwrap();

    let fingerprint = |path: &std::path::Path| Fingerprint::capture(path).unwrap();
    let paths = [
        game.as_path(),
        entry.as_path(),
        directory.as_path(),
        manifests.as_path(),
    ];
    let before = paths.map(fingerprint);
    assert_eq!(fs::read(&target).unwrap(), b"interrupted transaction");
    assert_eq!(
        restore_recycled_mod_blocking(&state, &id).err().as_deref(),
        Some("recycle.invalidRecord")
    );
    assert_eq!(paths.map(fingerprint), before);
    assert!(case.files().iter().all(|file| !game.join(file).exists()));

    // Positive control: the ordinary gate really can roll back the game write.
    {
        let _operation = state.operation.lock().unwrap();
        assert!(guard::ensure_recovered(&state).unwrap());
    }
    assert_eq!(fs::read(target).unwrap(), b"before transaction");
    assert!(!directory.exists());
    assert_eq!(fingerprint(&entry), before[1]);
    assert_eq!(fingerprint(&manifests), before[3]);

    // Both legacy formats remain visible and explicitly deletable, with no
    // pending transaction after the positive control. Deletion never restores payload.
    let listed = recycle_bin::list(&recycle).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert_eq!(listed[0].files, case.files());
    let recovered_game = fingerprint(&game);
    assert!(delete_recycled_mod_blocking(&state, &id).unwrap().ok);
    assert!(recycle_bin::list(&recycle).unwrap().is_empty());
    assert!(!entry.exists());
    assert_eq!(fingerprint(&game), recovered_game);
    assert_eq!(fingerprint(&manifests), before[3]);
}
