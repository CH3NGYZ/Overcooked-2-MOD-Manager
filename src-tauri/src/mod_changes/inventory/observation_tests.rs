use super::*;
use crate::config::ConfigService;
use std::fs;

#[test]
fn cold_inventory_is_rejected_when_disk_changes_after_its_start_observation() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let game = root.join("game");
    let plugins = game.join("BepInEx/plugins");
    fs::create_dir_all(&plugins).unwrap();
    let state = AppState::with_config(ConfigService::for_test(root.join("data")));
    let mut config = crate::config::default_config();
    config.game.path = game.to_string_lossy().into_owned();
    state.config.save(&config).unwrap();

    let before;
    {
        let _operation = state.operation.lock().unwrap();
        let input = InventoryInput::observe(&state).unwrap();
        before = input.stamp.clone();
        // A process outside the manager can still write during a locked cold scan.
        fs::write(plugins.join("external.txt"), b"concurrent change").unwrap();
        assert_eq!(
            build_observed(&state, input).err().as_deref(),
            Some("modChanges.targetChanged")
        );
        assert!(state.mod_changes.lock().unwrap().snapshot.is_none());
    }

    let fresh = cached(&state).unwrap();
    assert_ne!(fresh.revision, before);
    let sessions = state.mod_changes.lock().unwrap();
    assert!(Arc::ptr_eq(sessions.snapshot.as_ref().unwrap(), &fresh));
}
