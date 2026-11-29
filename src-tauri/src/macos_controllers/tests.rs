use super::*;

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let assembly = root.path().join(GAME_ASSEMBLY);
    fs::create_dir_all(assembly.parent().unwrap()).unwrap();
    fs::write(assembly, b"MZ\0original assembly\0").unwrap();
    let core = root.path().join("BepInEx/core");
    fs::create_dir_all(&core).unwrap();
    fs::write(core.join("BepInEx.dll"), []).unwrap();
    root
}

#[test]
fn install_layout_and_uninstall_leave_game_and_maps_untouched() {
    let root = fixture();
    let game = root.path();
    let maps = game.join("BepInEx/plugins/OC2DIYLevel/levels");
    fs::create_dir_all(&maps).unwrap();
    fs::write(maps.join("custom-map"), b"map").unwrap();
    let original = fs::read(game.join(GAME_ASSEMBLY)).unwrap();

    assert_eq!(status(game).unwrap().installation, Installation::Missing);
    assert_eq!(install(game).unwrap().layout, Layout::Switch);
    assert_eq!(
        set_layout(game, Layout::Stock).unwrap().layout,
        Layout::Stock
    );
    assert_eq!(install(game).unwrap().layout, Layout::Stock);
    assert_eq!(uninstall(game).unwrap().installation, Installation::Missing);
    assert_eq!(fs::read(maps.join("custom-map")).unwrap(), b"map");
    assert_eq!(fs::read(game.join(GAME_ASSEMBLY)).unwrap(), original);
}

#[test]
fn legacy_game_assembly_blocks_a_second_input_bridge() {
    let root = fixture();
    fs::write(root.path().join(GAME_ASSEMBLY), b"MZ\0OC2MacPads\0").unwrap();
    assert!(status(root.path()).unwrap().legacy_patch);
    assert_eq!(
        install(root.path()).unwrap_err(),
        "settings.macControllersLegacy"
    );
    assert!(!root.path().join(PLUGIN_PATH).exists());
}

#[test]
fn unowned_folder_cannot_be_overwritten_or_removed() {
    let root = fixture();
    let plugin = root.path().join(PLUGIN_PATH);
    fs::create_dir_all(&plugin).unwrap();
    fs::write(plugin.join("custom-file"), b"keep").unwrap();

    assert_eq!(
        status(root.path()).unwrap().installation,
        Installation::Conflict
    );
    assert!(install(root.path()).is_err());
    assert!(uninstall(root.path()).is_err());
    assert_eq!(fs::read(plugin.join("custom-file")).unwrap(), b"keep");
}

#[test]
fn incomplete_payload_can_be_removed_and_reinstalled() {
    let root = fixture();
    install(root.path()).unwrap();
    fs::remove_file(root.path().join(PLUGIN_PATH).join(NATIVE_NAME)).unwrap();
    assert_eq!(
        status(root.path()).unwrap().installation,
        Installation::Incomplete
    );
    assert!(set_layout(root.path(), Layout::Stock).is_err());
    uninstall(root.path()).unwrap();
    assert_eq!(
        install(root.path()).unwrap().installation,
        Installation::Installed
    );
}

#[test]
fn install_requires_bepinex() {
    let root = fixture();
    fs::remove_file(root.path().join("BepInEx/core/BepInEx.dll")).unwrap();
    assert_eq!(
        install(root.path()).unwrap_err(),
        "settings.macControllersFramework"
    );
    assert!(!root.path().join(PLUGIN_PATH).exists());
}

#[test]
fn settings_plugin_is_excluded_from_the_ordinary_mod_list() {
    let root = fixture();
    let game = root.path();
    install(game).unwrap();
    let scan =
        || crate::mods::scan_mods_with_manifests(game, &crate::config::default_config(), None);
    assert!(scan().is_empty());

    let dll = game.join(PLUGIN_PATH).join(MANAGED_NAME);
    fs::rename(&dll, dll.with_extension("dll.disabled")).unwrap();
    assert!(scan().is_empty());
}

#[test]
fn bepinex_six_is_not_treated_as_compatible() {
    let root = fixture();
    fs::remove_file(root.path().join("BepInEx/core/BepInEx.dll")).unwrap();
    fs::write(root.path().join("BepInEx/core/BepInEx.Core.dll"), []).unwrap();
    assert_eq!(
        install(root.path()).unwrap_err(),
        "settings.macControllersFramework"
    );
}

#[test]
fn an_interrupted_stage_is_outside_bepinex_plugin_discovery() {
    let root = fixture();
    let game = root.path();
    let stage = stage_outside_plugins(game).unwrap();
    fs::write(stage.path().join(MANAGED_NAME), PAYLOAD[0].1).unwrap();
    assert!(
        stage
            .path()
            .starts_with(game.canonicalize().unwrap().join("BepInEx"))
    );
    assert!(
        !stage
            .path()
            .starts_with(game.canonicalize().unwrap().join("BepInEx/plugins"))
    );
    assert_eq!(status(game).unwrap().installation, Installation::Missing);
}
