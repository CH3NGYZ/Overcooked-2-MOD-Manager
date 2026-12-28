use super::Workspace;
use crate::{
    asset_bundle::LevelSetMetadata,
    level_sets::{
        LevelSetPluginOwner, RegisteredLevelSetPlugin, checked_registered_plugins,
        map_resources::{MapResource, MapResources},
        seed_info_metadata,
    },
    mod_changes::transaction::{Fingerprint, StagedFile, TransactionRoots},
    recycle_bin::{
        records::{load_record, save_record},
        restore, stage_directory_snapshot,
    },
};
use std::{fs, path::PathBuf};

const MAP: &str = "BepInEx/plugins/OC2DIYLevel/levels/mykitchen";
const INFO: &str = "BepInEx/plugins/OC2DIYLevel/levels/mykitchen/info";
const COMMON: &str = "BepInEx/plugins/OC2DIYLevel/commonmk01";
const PLUGIN_CANONICAL: &str = "BepInEx/plugins/Example.dll";
const PLUGIN: &str = "BepInEx/plugins/Example.dll.disabled";

fn metadata() -> LevelSetMetadata {
    LevelSetMetadata {
        name: "mykitchen".into(),
        name_zh: Some("纪念屋".into()),
        author: "fixture author".into(),
        version: "1.0.0".into(),
        ..Default::default()
    }
}

fn snapshot(workspace: &Workspace, include_resource: bool) -> (String, PathBuf) {
    workspace.write(INFO, b"info fixture");
    workspace.write(PLUGIN, b"map plugin");
    fs::create_dir(&workspace.recycle).unwrap();
    let owner = LevelSetPluginOwner::from_metadata(&metadata());
    let mut staged = vec![StagedFile::capture(workspace.game.join(PLUGIN)).unwrap()];
    let mut resources = Vec::new();
    if include_resource {
        workspace.write(COMMON, b"map material");
        let common = StagedFile::capture(workspace.game.join(COMMON)).unwrap();
        resources.push(MapResource::capture(COMMON.into(), owner.clone(), &common).unwrap());
        staged.push(common);
    }
    let (id, record) = stage_directory_snapshot(
        &workspace.recycle,
        &workspace.game,
        MAP,
        "纪念屋".into(),
        &Fingerprint::capture(&workspace.game.join(MAP)).unwrap(),
        &staged,
        &resources,
        &[RegisteredLevelSetPlugin {
            dll: PLUGIN_CANONICAL.into(),
            owner,
        }],
    )
    .unwrap();
    seed_info_metadata(&record.join("files").join(INFO), metadata());
    fs::remove_file(workspace.game.join(INFO)).unwrap();
    for file in staged {
        fs::remove_file(file.path).unwrap();
    }
    fs::remove_dir(workspace.game.join(MAP)).unwrap();
    (id, record)
}

#[test]
fn restores_map_resources_and_mixed_external_plugin_together() {
    let workspace = Workspace::new();
    let (id, record) = snapshot(&workspace, true);
    use crate::recycle_bin::test_support::{OLD_MARKER, edit_journal};
    edit_journal(&workspace.recycle, &id, |journal| {
        journal[OLD_MARKER] = false.into()
    });
    let claims = load_record(&record, &id).unwrap();
    assert!(crate::recycle_bin::preflight_restore(&workspace.recycle, &id).is_ok());
    restore(
        &workspace.recycle,
        &workspace.manifests,
        &workspace.game,
        &id,
    )
    .unwrap();
    assert!(!record.exists());
    assert_eq!(
        fs::read(workspace.game.join(INFO)).unwrap(),
        b"info fixture"
    );
    assert_eq!(
        fs::read(workspace.game.join(COMMON)).unwrap(),
        b"map material"
    );
    assert_eq!(
        fs::read(workspace.game.join(PLUGIN)).unwrap(),
        b"map plugin"
    );
    let roots = TransactionRoots {
        game_root: workspace.game.clone(),
        data_root: workspace.manifests.parent().unwrap().to_path_buf(),
    };
    assert_eq!(
        MapResources::read(&roots).unwrap().entries,
        claims.map_resources
    );
    assert_eq!(
        checked_registered_plugins(&workspace.manifests, true).unwrap(),
        claims.map_plugins
    );
}

#[test]
fn rejects_map_resource_already_claimed_by_a_mod_without_restoring_any_file() {
    let workspace = Workspace::new();
    let (id, directory) = snapshot(&workspace, true);
    workspace.manifest("another-package", &[COMMON]);
    let error = restore(
        &workspace.recycle,
        &workspace.manifests,
        &workspace.game,
        &id,
    )
    .unwrap_err();
    assert_eq!(
        crate::locale_tag::diagnostic_tag(&error),
        "modChanges.installTargetPathCollision"
    );
    assert!(error.contains("commonmk01"), "{error}");
    assert!(directory.join("files").join(COMMON).is_file());
    for path in [INFO, COMMON, PLUGIN] {
        assert!(!workspace.game.join(path).exists());
    }
}

#[test]
fn rejects_map_resource_claim_with_a_different_map_identity() {
    let workspace = Workspace::new();
    let (id, directory) = snapshot(&workspace, true);
    let mut record = load_record(&directory, &id).unwrap();
    record.map_resources[0].owner.name = "another-map".into();
    save_record(&directory, &record).unwrap();
    let error = restore(
        &workspace.recycle,
        &workspace.manifests,
        &workspace.game,
        &id,
    )
    .unwrap_err();
    assert_eq!(error, "recycle.invalidRecord");
    assert!(directory.join("files").join(COMMON).is_file());
    for path in [INFO, COMMON, PLUGIN] {
        assert!(!workspace.game.join(path).exists());
    }
}

#[test]
fn restores_bundle_registration_from_a_dll_only_map_record() {
    let workspace = Workspace::new();
    let (id, directory) = snapshot(&workspace, false);
    let claims = load_record(&directory, &id).unwrap();
    restore(
        &workspace.recycle,
        &workspace.manifests,
        &workspace.game,
        &id,
    )
    .unwrap();
    assert!(workspace.game.join(PLUGIN).is_file());
    assert!(!workspace.game.join(PLUGIN_CANONICAL).exists());
    assert_eq!(
        checked_registered_plugins(&workspace.manifests, true).unwrap(),
        claims.map_plugins
    );
}

#[test]
fn rejects_absent_plugin_claimed_by_a_different_mod_manifest() {
    let workspace = Workspace::new();
    let (id, directory) = snapshot(&workspace, false);
    workspace.manifest("another-plugin", &[PLUGIN]);
    let error = restore(
        &workspace.recycle,
        &workspace.manifests,
        &workspace.game,
        &id,
    )
    .unwrap_err();
    assert_eq!(
        crate::locale_tag::diagnostic_tag(&error),
        "modChanges.installTargetPathCollision"
    );
    assert!(!workspace.game.join(PLUGIN).exists());
    assert!(!workspace.game.join(INFO).exists());
    assert!(directory.is_dir());
}
