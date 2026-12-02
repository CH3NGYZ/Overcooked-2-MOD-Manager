use super::*;
use crate::bepinex::install::BEPINEX_MANIFEST_ID;
use crate::diy_maintenance::progress::FINALIZE;
use std::time::Instant;

const FRAMEWORK_CORE: &str = "BepInEx/core/BepInEx.dll";
const FRAMEWORK_LOADER: &str = "winhttp.dll";
const FRAMEWORK_LOADER_BYTES: &[u8] = b"framework loader";
const BUNDLED_PLUGIN: &str = "BepInEx/plugins/Unrelated/Mod.dll";

async fn repair_from_assets(state: &AppState, cache: &str) -> PathBuf {
    let request = request_for(state, false, false);
    let started = Instant::now();
    let snapshots = Arc::new(Mutex::new(Vec::new()));
    let observed = snapshots.clone();
    let result = repair(state.clone(), request, move |progress| {
        observed
            .lock()
            .unwrap()
            .push(serde_json::to_value(progress).unwrap());
    })
    .await;
    eprintln!(
        "pinned_diy_repair cache={cache} elapsed_ms={} success={}",
        started.elapsed().as_millis(),
        result.ok
    );
    assert!(result.ok, "{cache}: {}", result.message);
    for step in [
        BACKUP, DOWNLOAD, PREPARE, REMOVE, INSTALL, SAVES, LEVELS, FINALIZE,
    ] {
        assert_eq!(
            result.progress.steps[step],
            Stage::Applied,
            "{cache}: {step}"
        );
    }
    assert_eq!(
        result.progress.amounts[DOWNLOAD],
        Amount {
            completed: 5,
            total: 5,
            unit: Unit::Items
        }
    );
    let snapshots = snapshots.lock().unwrap();
    let phase_after = |step: &str, phase: &str, start: usize| {
        snapshots
            .iter()
            .enumerate()
            .skip(start)
            .find_map(|(index, snapshot)| {
                (snapshot["activity"]["step"] == step
                    && snapshot["activity"]["phase"] == phase
                    && snapshot["steps"][step] == "applying")
                    .then_some(index)
            })
            .unwrap_or_else(|| panic!("{cache}: missing active {step}/{phase}"))
    };
    let staging = phase_after(PREPARE, "stage_packages", 0);
    let committing = phase_after(FINALIZE, "commit", staging + 1);
    let cleaning = phase_after(FINALIZE, "cleanup", committing + 1);
    assert!(
        snapshots[cleaning + 1..]
            .iter()
            .any(|snapshot| snapshot["steps"][FINALIZE] == "applied"
                && snapshot["activity"].is_null()),
        "{cache}: final success after cleaning"
    );
    for snapshot in &snapshots[staging..] {
        let packages = snapshot["packages"].as_array().unwrap();
        assert_eq!(
            snapshot["steps"][DOWNLOAD], "applied",
            "{cache}: download step regressed"
        );
        assert_eq!(packages.len(), 5);
        assert!(
            packages.iter().all(|package| package["stage"] == "ready"),
            "{cache}: package verification regressed"
        );
    }
    let backup = PathBuf::from(result.backup_path.unwrap());
    assert!(backup.join(storage::REPAIR_BACKUP_MARKER).is_file());
    backup
}

fn assert_repair_preserved_data(
    state: &AppState,
    game: &Path,
    disabled: &Path,
    saves: &Path,
    expected_framework: &archive::InstallManifest,
) -> PathBuf {
    let final_scene = scene(state).unwrap();
    let level = final_scene.level.unwrap();
    assert_eq!(level.version.as_deref(), Some("0.11.1"));
    let live_saves = final_scene.trees.save_files.unwrap();
    assert_eq!(
        fs::read(live_saves.join("slot.json")).unwrap(),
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
    assert_eq!(
        fs::read(saves.join("savefiles/slot.json")).unwrap(),
        b"preserved save"
    );
    let manifests_dir = state.config.manifests_dir();
    assert_eq!(archive::read_manifests(&manifests_dir).len(), 7);
    let framework = archive::read_manifest(&manifests_dir, BEPINEX_MANIFEST_ID).unwrap();
    assert_eq!(
        serde_json::to_value(framework).unwrap(),
        serde_json::to_value(expected_framework).unwrap()
    );
    assert_eq!(fs::read(game.join(FRAMEWORK_CORE)).unwrap(), LOADER);
    assert_eq!(
        fs::read(game.join(FRAMEWORK_LOADER)).unwrap(),
        FRAMEWORK_LOADER_BYTES
    );
    assert!(!game.join(BUNDLED_PLUGIN).exists());
    assert!(!manifests_dir.join("old.toml").exists());
    assert!(guard::list(state).unwrap().is_empty());
    live_saves
        .parent()
        .unwrap()
        .strip_prefix(final_scene.trees.plugins)
        .unwrap()
        .to_path_buf()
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
    put(&fixture.game, FRAMEWORK_LOADER, FRAMEWORK_LOADER_BYTES);
    let expected_framework = archive::new_manifest(
        BEPINEX_MANIFEST_ID,
        "5.4.23.5",
        archive::single_language("BepInEx"),
        Default::default(),
        vec![FRAMEWORK_CORE.into(), FRAMEWORK_LOADER.into()],
        Vec::new(),
    );
    let mut installed_framework = expected_framework.clone();
    installed_framework.files.push(BUNDLED_PLUGIN.into());
    archive::write_manifest(&fixture.state.config.manifests_dir(), &installed_framework).unwrap();
    let disabled = crate::level_sets::disabled_root(&fixture.game).join("oc1_story");
    put(
        &disabled,
        "info_oc1_story",
        b"disabled sample must stay disabled",
    );
    let state = &fixture.state;
    let request = request_for(state, false, false);
    let saves = PathBuf::from(backup_saves(state, &request.revision).unwrap().backup_path);
    let cold_backup = repair_from_assets(state, "cold").await;
    assert_eq!(server.request_count(), 5);
    let installed_package =
        assert_repair_preserved_data(state, &fixture.game, &disabled, &saves, &expected_framework);
    assert!(!fixture.game.join(OLD).exists());
    assert!(!fixture.game.join("BepInEx/plugins/Unrelated").exists());
    assert_eq!(
        fs::read(cold_backup.join("plugins/Unrelated/Mod.dll")).unwrap(),
        b"unrelated plugin"
    );
    assert!(!cold_backup.join("plugins/OldFramework/savefiles").exists());
    assert!(!cold_backup.join("plugins/OldFramework/levels").exists());

    if std::env::var_os("OC2_DIY_REPAIR_VERIFY_WARM_CACHE").is_some_and(|value| value == "1") {
        let warm_backup = repair_from_assets(state, "warm").await;
        assert_eq!(
            server.request_count(),
            5,
            "the warm repair must use only cached assets"
        );
        assert_eq!(
            assert_repair_preserved_data(
                state,
                &fixture.game,
                &disabled,
                &saves,
                &expected_framework
            ),
            installed_package
        );
        assert_ne!(warm_backup, cold_backup);
        assert!(!cold_backup.exists());
        let snapshot = warm_backup.join("plugins").join(installed_package);
        assert!(snapshot.is_dir());
        assert!(!snapshot.join(storage::SAVE_FILES).exists());
        assert!(!snapshot.join(storage::LEVELS).exists());
    }
}
