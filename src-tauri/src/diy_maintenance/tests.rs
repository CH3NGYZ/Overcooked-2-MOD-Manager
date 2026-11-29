use super::{
    progress::{BACKUP, DOWNLOAD, INSTALL, LEVELS, REMOVE, Reporter, SAVES},
    repair::{backup_plugins, preflight, verify_target, write_repair},
    *,
};
use crate::mod_changes::application_progress::Stage;
use crate::{archive, config::ConfigService, mod_changes::diy_repair::staging::StagedInstall};
use std::{fs, sync::atomic::Ordering};

const LOADER: &[u8] = include_bytes!(
    "../mod_changes/orchestration_tests/duplicate_release_target/fastinit_version.pe"
);
const OLD: &str = "BepInEx/plugins/OldFramework";
const NEW: &str = "BepInEx/plugins/NewFramework";

struct Fixture {
    _temp: tempfile::TempDir,
    state: AppState,
    game: PathBuf,
    staged: StagedInstall,
}

fn put(dir: &Path, relative: &str, bytes: &[u8]) {
    let path = dir.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let game = root.join("game");
    put(&game, "BepInEx/core/BepInEx.dll", LOADER);
    put(&game, "BepInEx/config/Keep.cfg", b"configuration");
    put(
        &game,
        "BepInEx/cache/modmanager_disabled_maps/Disabled/info",
        b"disabled map",
    );
    put(
        &game,
        "BepInEx/plugins/Unrelated/Mod.dll",
        b"unrelated plugin",
    );
    let state = AppState::with_config(ConfigService::for_test(root.join("data")));
    let mut config = crate::config::default_config();
    config.game.path = display_path(&game);
    state.config.save(&config).unwrap();
    let game_root = root.join("staged-game");
    let package_root = game_root.join(NEW);
    let manifests_dir = root.join("staged-data/manifests");
    put(
        &package_root,
        "DIYLevel.dll",
        &mods::plugin_blob(plugin_target::DIYLEVEL_GUID, "DIYLevel", "0.11.1"),
    );
    put(
        &package_root,
        "levels/Shared/new-only",
        b"sample that should not override old map",
    );
    put(&package_root, "levels/Example/info", b"new map");
    put(&game_root, "BepInEx/plugins/Web/Loader.dll", b"web");
    manifest(
        &manifests_dir,
        "new",
        &[
            &format!("{NEW}/DIYLevel.dll"),
            "BepInEx/plugins/Web/Loader.dll",
        ],
    );
    Fixture {
        _temp: temp,
        state,
        game,
        staged: StagedInstall {
            game_root,
            package_root,
            manifests_dir,
        },
    }
}

fn manifest(path: &Path, id: &str, files: &[&str]) {
    archive::write_manifest(
        path,
        &archive::new_manifest(
            id,
            "v1",
            Default::default(),
            Default::default(),
            files.iter().map(|file| (*file).into()).collect(),
            Vec::new(),
        ),
    )
    .unwrap();
}

fn old_framework(fixture: &Fixture) {
    let old = fixture.game.join(OLD);
    put(
        &old,
        "DIYLevel.dll.disabled",
        &mods::plugin_blob(plugin_target::DIYLEVEL_GUID, "DIYLevel", "0.10.0"),
    );
    put(&old, "savefiles/slot.json", b"preserved save");
    put(&old, "levels/Shared/info", b"local map is authoritative");
    put(&old, "other.txt", b"preserved in backup");
    let manifests = fixture.state.config.manifests_dir();
    manifest(&manifests, "old", &[&format!("{OLD}/DIYLevel.dll")]);
    manifest(&manifests, "outside", &["BepInEx/config/Keep.cfg"]);
}

fn request_for(state: &AppState, saves: bool, levels: bool) -> RepairRequest {
    RepairRequest {
        revision: inspect(state, false).unwrap().revision,
        skip_missing_savefiles: saves,
        skip_missing_levels: levels,
    }
}

#[test]
fn saves_use_highest_local_dll_and_keep_original_and_multiple_timestamped_backups() {
    let fixture = fixture();
    old_framework(&fixture);
    let newer = fixture.game.join("BepInEx/plugins/Renamed");
    put(
        &newer,
        "OtherName.dll.disabled",
        &mods::plugin_blob(plugin_target::DIYLEVEL_GUID, "DIYLevel", "0.11.0"),
    );
    put(&newer, "savefiles/latest", b"latest saves");
    let preview = inspect(&fixture.state, false).unwrap();
    let level = preview.diy_level.unwrap();
    assert_eq!(level.version.as_deref(), Some("0.11.0"));
    assert_eq!(
        level.dll_path,
        display_path(&newer.join("OtherName.dll.disabled"))
    );
    let backups: Vec<_> = (0..2)
        .map(|_| {
            PathBuf::from(
                backup_saves(&fixture.state, &preview.revision)
                    .unwrap()
                    .backup_path,
            )
        })
        .collect();
    assert_ne!(backups[0], backups[1]);
    for backup in backups {
        assert_eq!(
            fs::read(backup.join("savefiles/latest")).unwrap(),
            b"latest saves"
        );
        assert!(!backup.join("savefiles/slot.json").exists());
    }
    assert_eq!(
        fs::read(newer.join("savefiles/latest")).unwrap(),
        b"latest saves"
    );
}

#[test]
fn missing_items_need_separate_approval_and_inspection_cannot_write() {
    let fixture = fixture();
    let request = request_for(&fixture.state, false, false);
    assert_eq!(
        preflight(&fixture.state, &request).err().as_deref(),
        Some(SAVE_REQUIRED)
    );
    let request = request_for(&fixture.state, true, false);
    assert_eq!(
        preflight(&fixture.state, &request).err().as_deref(),
        Some(LEVELS_REQUIRED)
    );
    let request = request_for(&fixture.state, true, true);
    assert!(preflight(&fixture.state, &request).is_ok());
    assert!(!fixture.state.config.backups_dir().exists());
    assert!(!fixture.state.config.mod_change_transactions_dir().exists());
}

#[test]
fn orphaned_data_is_not_treated_as_absent() {
    let fixture = fixture();
    put(
        &fixture.game,
        &format!("{OLD}/savefiles/slot.json"),
        b"orphaned save",
    );
    let error = inspect(&fixture.state, false).err().unwrap();
    assert_eq!(
        crate::locale_tag::diagnostic_tag(&error),
        "tools.diyUnlocatedData"
    );
    assert!(!fixture.state.config.backups_dir().exists());
}

#[test]
fn repair_clears_old_plugins_and_only_consumes_restored_trees_from_its_backup() {
    let fixture = fixture();
    old_framework(&fixture);
    let state = &fixture.state;
    let request = request_for(state, false, false);
    let saves = PathBuf::from(backup_saves(state, &request.revision).unwrap().backup_path);
    let initial = preflight(state, &request).unwrap();
    let backup = backup_plugins(state, &initial).unwrap();
    let progress = Reporter::new(|_| {});
    write_repair(state, &initial, &fixture.staged, &backup, &progress).unwrap();
    for step in [REMOVE, INSTALL, SAVES, LEVELS] {
        assert_eq!(progress.finish(true).steps[step], Stage::Applied);
    }
    let backup = backup.path;
    let repaired = fixture.game.join(NEW);
    assert_eq!(
        fs::read(repaired.join("savefiles/slot.json")).unwrap(),
        b"preserved save"
    );
    assert_eq!(
        fs::read(repaired.join("levels/Shared/info")).unwrap(),
        b"local map is authoritative"
    );
    assert!(!repaired.join("levels/Shared/new-only").exists());
    assert!(repaired.join("levels/Example/info").is_file());
    assert!(
        fixture
            .game
            .join("BepInEx/plugins/Web/Loader.dll")
            .is_file()
    );
    assert!(!fixture.game.join(OLD).exists());
    assert!(!fixture.game.join("BepInEx/plugins/Unrelated").exists());
    assert!(
        fixture
            .game
            .join("BepInEx/cache/modmanager_disabled_maps/Disabled/info")
            .is_file()
    );
    assert!(backup.join("plugins/Unrelated/Mod.dll").is_file());
    let former = backup.join("plugins/OldFramework");
    assert!(!former.join("savefiles").exists() && !former.join("levels").exists());
    assert!(former.join("DIYLevel.dll.disabled").is_file());
    assert!(former.join("other.txt").is_file());
    assert!(backup.join("manifests/old.toml").is_file());
    let manifests = state.config.manifests_dir();
    assert!(manifests.join("new.toml").is_file() && manifests.join("outside.toml").is_file());
    assert!(!manifests.join("old.toml").exists());
    assert_eq!(
        fs::read(saves.join("savefiles/slot.json")).unwrap(),
        b"preserved save"
    );
    assert!(guard::list(state).unwrap().is_empty());
}

#[test]
fn changed_game_tree_invalidates_confirmation_before_backup() {
    let fixture = fixture();
    old_framework(&fixture);
    let state = &fixture.state;
    let initial = preflight(state, &request_for(state, false, false)).unwrap();
    put(
        &fixture.game,
        &format!("{OLD}/savefiles/another"),
        b"new save",
    );
    assert_eq!(
        verify_target(state, &initial).err().as_deref(),
        Some(TARGET_CHANGED)
    );
    assert!(!state.config.backups_dir().exists());
}

#[test]
fn late_game_start_rolls_back_plugins_manifests_and_backup_consumption() {
    let fixture = fixture();
    old_framework(&fixture);
    let state = &fixture.state;
    let initial = preflight(state, &request_for(state, false, false)).unwrap();
    let original = Fingerprint::capture(&initial.trees.plugins).unwrap();
    let old_manifest = fs::read(state.config.manifests_dir().join("old.toml")).unwrap();
    let backup = backup_plugins(state, &initial).unwrap();
    let observed = state.clone();
    let progress = Reporter::new(move |value| {
        if value.steps.get(REMOVE) == Some(&Stage::Processed)
            && value.steps.get(SAVES) == Some(&Stage::Applying)
        {
            observed
                .game_running_for_test
                .store(true, Ordering::Relaxed);
        }
    });
    let error = write_repair(state, &initial, &fixture.staged, &backup, &progress).unwrap_err();
    assert_eq!(error, "game.running");
    for step in [REMOVE, INSTALL, SAVES, LEVELS] {
        assert_eq!(progress.finish(false).steps[step], Stage::RolledBack);
    }
    assert_eq!(
        Fingerprint::capture(&initial.trees.plugins).unwrap(),
        original
    );
    let manifests = state.config.manifests_dir();
    assert_eq!(fs::read(manifests.join("old.toml")).unwrap(), old_manifest);
    assert!(!manifests.join("new.toml").exists());
    let backup = backup.path;
    assert_eq!(
        fs::read(backup.join("plugins/OldFramework/savefiles/slot.json")).unwrap(),
        b"preserved save"
    );
    assert!(
        backup
            .join("plugins/OldFramework/levels/Shared/info")
            .is_file()
    );
    assert!(guard::list(state).unwrap().is_empty());
}

#[tokio::test]
#[ignore = "requires the five pinned public releases under OC2_DIY_REPAIR_ASSET_ROOT"]
async fn exact_published_diy_repair_replaces_plugins_and_restores_player_data() {
    let mut fixture = fixture();
    let data = fixture
        ._temp
        .path()
        .canonicalize()
        .unwrap()
        .join("exact-data");
    let (state, server) =
        crate::mod_changes::diy_repair::staging::exact_assets_state(data, &fixture.game);
    fixture.state = state;
    old_framework(&fixture);
    let disabled = crate::level_sets::disabled_root(&fixture.game).join("oc1_story");
    put(
        &disabled,
        "info_oc1_story",
        b"disabled sample must stay disabled",
    );
    let request = request_for(&fixture.state, false, false);
    let saves = PathBuf::from(
        backup_saves(&fixture.state, &request.revision)
            .unwrap()
            .backup_path,
    );
    let result = repair(fixture.state.clone(), request, |_| {}).await;
    assert!(result.ok, "{}", result.message);
    for step in [BACKUP, DOWNLOAD, REMOVE, INSTALL, SAVES, LEVELS] {
        assert_eq!(result.progress.steps[step], Stage::Applied);
    }
    let backup = PathBuf::from(result.backup_path.unwrap());
    assert_eq!(server.request_count(), 5);
    let final_scene = scene(&fixture.state).unwrap();
    let level = final_scene.level.unwrap();
    assert_eq!(level.version.as_deref(), Some("0.11.1"));
    assert_eq!(
        fs::read(final_scene.trees.save_files.unwrap().join("slot.json")).unwrap(),
        b"preserved save"
    );
    let levels = final_scene.trees.levels.unwrap();
    assert_eq!(
        fs::read(levels.join("Shared/info")).unwrap(),
        b"local map is authoritative"
    );
    assert!(!levels.join("oc1_story").exists());
    assert_eq!(
        fs::read(disabled.join("info_oc1_story")).unwrap(),
        b"disabled sample must stay disabled"
    );
    assert!(!fixture.game.join(OLD).exists());
    assert!(!fixture.game.join("BepInEx/plugins/Unrelated").exists());
    assert!(backup.join("plugins/Unrelated/Mod.dll").is_file());
    assert!(!backup.join("plugins/OldFramework/savefiles").exists());
    assert!(!backup.join("plugins/OldFramework/levels").exists());
    assert_eq!(
        fs::read(saves.join("savefiles/slot.json")).unwrap(),
        b"preserved save"
    );
    let manifests_dir = fixture.state.config.manifests_dir();
    assert_eq!(archive::read_manifests(&manifests_dir).len(), 6);
    assert!(!manifests_dir.join("old.toml").exists());
    assert!(guard::list(&fixture.state).unwrap().is_empty());
}
