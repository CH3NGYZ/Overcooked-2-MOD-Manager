use super::*;
use std::io::Read;

const MEMBER: &str = "nested/Inner.dll";
const DISABLED: &str = "nested/Inner.dll.disabled";
const INNER_GUID: &str = "com.example.inner";

fn assert_map_exclusive_resources_recycle_round_trip(
    fixture: &Fixture,
    map_name: &str,
    resources: &[&str],
) {
    let framework = fixture.game.join(format!("BepInEx/plugins/{FRAMEWORK}"));
    let roots = crate::level_sets::LevelSetRoots::new(fixture.game.clone(), Some(framework));
    let map = installed_map(fixture).with_file_name(map_name);
    let manifests = fixture.state.config.manifests_dir();
    let recycle = fixture.state.config.mod_recycle_bin_dir();
    let expected: Vec<_> = resources
        .iter()
        .map(|path| fs::read(fixture.game.join(path)).unwrap())
        .collect();
    let remove = || {
        crate::level_sets::remove_level_set(&recycle, &manifests, &roots, map_name, true, true)
            .unwrap();
        assert!(!map.exists(), "map directory remained after uninstall");
        let entries = crate::recycle_bin::list(&recycle).unwrap();
        let [entry] = entries.as_slice() else {
            panic!("expected the map and its resources in a single recycle entry");
        };
        let payload = recycle.join(&entry.id).join("files");
        assert!(
            payload
                .join(map.strip_prefix(&fixture.game).unwrap())
                .is_dir()
        );
        for (path, bytes) in resources.iter().zip(&expected) {
            assert!(
                !fixture.game.join(path).exists(),
                "map-owned resource remained after uninstall: {path}"
            );
            assert!(
                &fs::read(payload.join(path)).unwrap() == bytes,
                "incorrect recycled resource bytes: {path}"
            );
        }
        entry.id.clone()
    };

    let record = remove();
    crate::recycle_bin::restore(&recycle, &manifests, &fixture.game, &record).unwrap();
    assert!(map.is_dir());
    for (path, bytes) in resources.iter().zip(&expected) {
        assert!(
            &fs::read(fixture.game.join(path)).unwrap() == bytes,
            "incorrect restored resource bytes: {path}"
        );
    }
    assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
    remove();
}

#[tokio::test]
async fn map_exclusive_resources_round_trip_preserves_unrelated_files() {
    let fixture = setup(vec![], vec![]);
    let exclusive = [
        (
            "BepInEx/plugins/OC2DIYLevel/commonFixture",
            b"exclusive bundle".as_slice(),
        ),
        (
            "BepInEx/plugins/FixtureAssets/nested/metadata.dat",
            b"exclusive metadata".as_slice(),
        ),
    ];
    let unrelated = [
        "BepInEx/plugins/OC2DIYLevel/commonOtherMap",
        "BepInEx/plugins/FixtureAssets/nested/unrelated.dat",
    ];
    for path in unrelated {
        write(&fixture.game.join(path), b"unrelated resource");
    }
    let request = import(&fixture, &exclusive);
    let before = snapshot(&fixture);
    let plan = planning::create(&fixture.state, request).unwrap();
    assert_map_only(&plan);
    let prepared = ready(prepare(&fixture, &plan).await);
    assert_eq!(snapshot(&fixture), before);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();
    for (path, bytes) in exclusive {
        assert_eq!(fs::read(fixture.game.join(path)).unwrap(), bytes);
    }

    assert_map_exclusive_resources_recycle_round_trip(
        &fixture,
        MAP_NAME,
        &exclusive.map(|(path, _)| path),
    );
    for path in unrelated {
        assert_eq!(
            fs::read(fixture.game.join(path)).unwrap(),
            b"unrelated resource"
        );
    }
}

#[tokio::test]
async fn drop_overwrite_map_resource_is_not_kept_in_recycle_payload() {
    use crate::mod_changes::downloaded_source::{DownloadInspection, Source};
    let fixture = setup(vec![], vec![]);
    let resource = "BepInEx/plugins/FixtureAssets/themes/scene.dat";
    let target = fixture.game.join(resource);
    write(&target, b"unrecorded resource");
    for (version, before, after) in [
        (
            "0.9.0",
            b"unrecorded resource".as_slice(),
            b"first source".as_slice(),
        ),
        (
            "1.0.0",
            b"first source".as_slice(),
            b"second source".as_slice(),
        ),
    ] {
        let mut request = import_version(&fixture, version, &[(resource, after)]);
        let map = request.map_import.as_mut().unwrap();
        let path = Path::new(&map.zip_path);
        let reply = crate::commands::drop_source::classify(&fixture.state, &map.zip_path).unwrap();
        assert_eq!(reply.kind, "map");
        let id = uuid::Uuid::parse_str(&reply.drop_id.unwrap()).unwrap();
        let receipts = &fixture.state.downloaded_sources;
        let (path, expected) = receipts
            .take_drop(Some(id), path, Source::DroppedMap)
            .unwrap()
            .unwrap();
        let maps = crate::level_sets::inspect_zip(&path).unwrap();
        receipts
            .record_inspection(
                id,
                &path,
                expected,
                Source::LocalMapStage,
                DownloadInspection {
                    file_name: String::new(),
                    maps: Some(maps),
                },
            )
            .unwrap();
        map.download_id = Some(id);
        fixture.wait_for_external_edit();
        let plan = planning::create(&fixture.state, request).unwrap();
        let prepared = ready(prepare(&fixture, &plan).await);
        let approval = prepared.overwrite_approval.as_ref().unwrap();
        assert_eq!(approval.paths, [resource]);
        assert_eq!(fs::read(&target).unwrap(), before);
        let result = execution::execute(
            None,
            &fixture.state,
            &prepared.plan_id,
            None,
            Some(&approval.token),
            |_| {},
        );
        assert!(result.result.ok, "{}", result.result.message);
        assert_eq!(fs::read(&target).unwrap(), after);
        let recycle = fixture.state.config.mod_recycle_bin_dir();
        let entries = crate::recycle_bin::list(&recycle).unwrap();
        assert_eq!(entries.len(), usize::from(version == "1.0.0"));
        for entry in entries {
            assert!(!recycle.join(entry.id).join("files").join(resource).exists());
        }
        let config_path = fixture.state.config.config_path();
        assert!(
            !config_path
                .parent()
                .unwrap()
                .join("backups/mod-reinstall")
                .exists()
        );
        assert!(!has_retained_material(&journal_root(&fixture)).unwrap());
    }
}

#[tokio::test]
async fn map_upgrade_retires_nested_plugin_conflicting_with_new_version() {
    let path = "BepInEx/plugins/TingyuLevelRuntimeLoader/TingyuHotdog0.4.7.dll";
    let guid = "tingyu.hotdog";
    let f = setup(
        vec![],
        vec![requires(mods::plugin_target::DIYLEVEL_GUID, "")],
    );
    let plugin = mods::plugin_blob(guid, "Hotdog", "0.4.7");
    let old = import_version(&f, "0.2.4", &[(path, &plugin)]);
    let plan = planning::create(&f.state, old).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    assert!(f.game.join(path).is_file());
    let mut config = f.state.config.load_or_default();
    let map = config
        .map_repositories
        .iter_mut()
        .find(|map| map.id == MAP_REPO)
        .unwrap();
    map.relations = vec![RepositoryRelation {
        kind: RelationKind::Conflicts,
        ..requires(guid, "*")
    }];
    f.state.config.save(&config).unwrap();
    let new_path = "BepInEx/plugins/TingyuLevelRuntimeLoader/Overwashed.dll";
    let new_plugin = mods::plugin_blob(EXTRA_GUID, EXTRA, "1.0.0");
    let new = import_version(&f, "0.2.6", &[(new_path, &new_plugin)]);
    let plan = planning::create(&f.state, new).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    assert!(
        plan.result
            .evaluations
            .iter()
            .flat_map(|row| &row.runtime)
            .any(|edge| { edge.relation.guid == guid && edge.targets.is_empty() })
    );
    let prepared = ready(prepare(&f, &plan).await);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    assert!(!f.game.join(path).exists());
    assert_eq!(fs::read(f.game.join(new_path)).unwrap(), new_plugin);
}

#[tokio::test]
async fn map_upgrade_recycles_replaced_and_retired_exclusive_resources() {
    let fixture = setup(vec![], vec![]);
    let shared = "BepInEx/plugins/OC2DIYLevel/commonFixture";
    let retired = "BepInEx/plugins/FixtureAssets/retired.dat";
    let added = "BepInEx/plugins/FixtureAssets/new.dat";
    let plugin = mods::plugin_blob(EXTRA_GUID, EXTRA, "0.9.0");
    let old_files = [
        (shared, b"old bundle".as_slice()),
        (retired, b"retired asset".as_slice()),
        (EXTERNAL_DLL, plugin.as_slice()),
    ];
    let old_request = import_version(&fixture, "0.9.0", &old_files);
    let old_plan = planning::create(&fixture.state, old_request).unwrap();
    let prepared = ready(prepare(&fixture, &old_plan).await);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();
    assert_eq!(fs::read(fixture.game.join(EXTERNAL_DLL)).unwrap(), plugin);

    let new_files = [
        (shared, b"updated bundle".as_slice()),
        (added, b"new asset".as_slice()),
    ];
    let before = snapshot(&fixture);
    let upgrade = planning::create(&fixture.state, import(&fixture, &new_files)).unwrap();
    assert_map_only(&upgrade);
    assert_eq!(upgrade.result.actions[0].kind, ActionKind::Upgrade);
    let prepared = ready(prepare(&fixture, &upgrade).await);
    assert_eq!(snapshot(&fixture), before);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();
    assert!(!fixture.game.join(retired).exists());
    assert!(
        !fixture.game.join(EXTERNAL_DLL).exists(),
        "external DLL omitted by the new ZIP remained after the map upgrade"
    );
    assert!(
        crate::level_sets::read_registered_plugins(&fixture.state.config.manifests_dir())
            .iter()
            .all(|entry| entry.dll != EXTERNAL_DLL),
        "retired external DLL remained in the ownership registry"
    );
    for (path, bytes) in new_files {
        assert_eq!(fs::read(fixture.game.join(path)).unwrap(), bytes);
    }

    let recycle = fixture.state.config.mod_recycle_bin_dir();
    let entries = crate::recycle_bin::list(&recycle).unwrap();
    let [previous] = entries.as_slice() else {
        panic!("expected one complete recycle snapshot for the upgrade");
    };
    let payload = recycle.join(&previous.id).join("files");
    for (path, bytes) in old_files {
        assert_eq!(fs::read(payload.join(path)).unwrap(), bytes);
    }

    let framework = fixture.game.join(format!("BepInEx/plugins/{FRAMEWORK}"));
    let roots = crate::level_sets::LevelSetRoots::new(fixture.game.clone(), Some(framework));
    let manifests = fixture.state.config.manifests_dir();
    crate::level_sets::remove_level_set(&recycle, &manifests, &roots, MAP_NAME, true, true)
        .unwrap();
    assert!(!fixture.game.join(shared).exists());
    assert!(!fixture.game.join(added).exists());
    crate::recycle_bin::restore(&recycle, &manifests, &fixture.game, &previous.id).unwrap();
    let restored =
        crate::level_sets::read_info_metadata(&installed_map(&fixture).join("info")).unwrap();
    assert_eq!(restored.version, "0.9.0");
    for (path, bytes) in old_files {
        assert_eq!(fs::read(fixture.game.join(path)).unwrap(), bytes);
    }
    assert!(!fixture.game.join(added).exists());
}

#[tokio::test]
async fn map_upgrade_recycles_modified_retired_external_dll_with_previous_map_batch() {
    let fixture = setup(vec![], vec![]);
    let plugin = mods::plugin_blob(EXTRA_GUID, EXTRA, "0.9.0");
    let old_request = import_version(&fixture, "0.9.0", &[(EXTERNAL_DLL, plugin.as_slice())]);
    let old_plan = planning::create(&fixture.state, old_request).unwrap();
    let prepared = ready(prepare(&fixture, &old_plan).await);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();

    let modified = mods::plugin_blob(EXTRA_GUID, EXTRA, "local-edit");
    write(&fixture.game.join(EXTERNAL_DLL), &modified);
    let request = import(&fixture, &[]);
    let plan = planning::create(&fixture.state, request).unwrap();
    let prepared = ready(prepare(&fixture, &plan).await);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();

    assert!(
        !fixture.game.join(EXTERNAL_DLL).exists(),
        "retired map DLL must be removed with the previous map batch"
    );
    let recycle = fixture.state.config.mod_recycle_bin_dir();
    let entries = crate::recycle_bin::list(&recycle).unwrap();
    let [previous] = entries.as_slice() else {
        panic!("expected one complete recycle snapshot for the upgrade");
    };
    assert_eq!(
        fs::read(recycle.join(&previous.id).join("files").join(EXTERNAL_DLL)).unwrap(),
        modified,
        "recycle must preserve the exact installed DLL bytes"
    );
    assert!(
        crate::level_sets::read_registered_plugins(&fixture.state.config.manifests_dir())
            .iter()
            .all(|entry| entry.dll != EXTERNAL_DLL),
        "a locally modified file must be detached from the replaced map"
    );
}

#[tokio::test]
async fn map_uninstall_recycles_modified_registered_dll_with_map_directory() {
    let fixture = setup(vec![], vec![]);
    let original = mods::plugin_blob(EXTRA_GUID, EXTRA, "0.9.0");
    let request = import_version(&fixture, "0.9.0", &[(EXTERNAL_DLL, original.as_slice())]);
    let plan = planning::create(&fixture.state, request).unwrap();
    let prepared = ready(prepare(&fixture, &plan).await);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();

    let modified = mods::plugin_blob(EXTRA_GUID, EXTRA, "local-edit");
    write(&fixture.game.join(EXTERNAL_DLL), &modified);
    let framework = fixture.game.join(format!("BepInEx/plugins/{FRAMEWORK}"));
    let roots = crate::level_sets::LevelSetRoots::new(fixture.game.clone(), Some(framework));
    crate::level_sets::remove_level_set(
        &fixture.state.config.mod_recycle_bin_dir(),
        &fixture.state.config.manifests_dir(),
        &roots,
        MAP_NAME,
        true,
        true,
    )
    .unwrap();

    assert!(!fixture.game.join(EXTERNAL_DLL).exists());
    let recycle = fixture.state.config.mod_recycle_bin_dir();
    let entries = crate::recycle_bin::list(&recycle).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("expected the map directory and DLL in one recycle entry");
    };
    assert_eq!(
        fs::read(recycle.join(&entry.id).join("files").join(EXTERNAL_DLL)).unwrap(),
        modified,
        "uninstall must preserve the exact installed DLL bytes"
    );
}

#[tokio::test]
async fn map_import_rejects_an_unregistered_resource_even_when_its_bytes_match() {
    let fixture = setup(vec![], vec![]);
    let resource = "BepInEx/plugins/OC2DIYLevel/commonFixture";
    let bytes = b"unregistered asset";
    write(&fixture.game.join(resource), bytes);
    let before = snapshot(&fixture);
    let request = import(&fixture, &[(resource, bytes)]);
    let error = match planning::create(&fixture.state, request) {
        Ok(plan) => prepare(&fixture, &plan)
            .await
            .error
            .expect("the existing unregistered path must block install"),
        Err(error) => error,
    };
    assert!(error.contains(resource), "{error}");
    assert_eq!(snapshot(&fixture), before);
    assert!(!installed_map(&fixture).exists());
    assert_eq!(fs::read(fixture.game.join(resource)).unwrap(), bytes);
}

#[tokio::test]
#[ignore = "requires OC2_MYKITCHEN_REPLAY_ZIP, the local mykitchen.zip"]
async fn real_mykitchen_map_exclusive_resources_round_trip() {
    let fixture = setup(vec![], vec![]);
    let zip_path = PathBuf::from(
        std::env::var_os("OC2_MYKITCHEN_REPLAY_ZIP").expect("set OC2_MYKITCHEN_REPLAY_ZIP"),
    );
    let maps = crate::level_sets::inspect_zip(&zip_path).unwrap();
    let [map] = maps.as_slice() else {
        panic!("expected a one-map mykitchen.zip");
    };
    let plan = planning::create(
        &fixture.state,
        PlanRequest {
            map_import: Some(MapImport {
                zip_path: zip_path.to_string_lossy().into_owned(),
                download_id: None,
                selected: vec![map.dir_name.clone()],
                origin: None,
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let prepared = ready(prepare(&fixture, &plan).await);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();
    let recompressed_path = "BepInEx/plugins/OC2DIYLevel/commonmk02";
    let resources = [
        "BepInEx/plugins/OC2DIYLevel/commonmk01",
        recompressed_path,
        "BepInEx/plugins/OC2DIYLevel/commonmk03",
    ];
    let mut zip = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
    for path in resources {
        let mut original = Vec::new();
        zip.by_name(path)
            .unwrap()
            .read_to_end(&mut original)
            .unwrap();
        assert!(
            fs::read(fixture.game.join(path)).unwrap() == original,
            "installed resource differs from the archive: {path}"
        );
    }
    let bundle = fixture.game.join(recompressed_path);
    let original = fs::read(&bundle).unwrap();
    let recompressed = crate::asset_bundle::recompress::to_lz4hc3(&original, &|_, _| {}, &|| true)
        .unwrap()
        .expect("commonmk02 must have an LZMA block to optimize");
    assert!(original != recompressed, "commonmk02 did not change bytes");
    assert_eq!(
        crate::asset_bundle::recompress::content_digest(&original).unwrap(),
        crate::asset_bundle::recompress::content_digest(&recompressed).unwrap(),
    );
    fs::write(bundle, recompressed).unwrap();
    assert_map_exclusive_resources_recycle_round_trip(&fixture, &map.dir_name, &resources);
}

#[tokio::test]
#[ignore = "requires OC2_MYKITCHEN_OLD_ZIP and OC2_MYKITCHEN_NEW_ZIP from the release cache"]
async fn cached_mykitchen_update_retires_files_removed_from_new_zip() {
    let fixture = setup(vec![], vec![]);
    let old_zip = PathBuf::from(
        std::env::var_os("OC2_MYKITCHEN_OLD_ZIP").expect("set OC2_MYKITCHEN_OLD_ZIP"),
    );
    let new_zip = PathBuf::from(
        std::env::var_os("OC2_MYKITCHEN_NEW_ZIP").expect("set OC2_MYKITCHEN_NEW_ZIP"),
    );
    let old_sets = crate::level_sets::inspect_zip(&old_zip).unwrap();
    let new_sets = crate::level_sets::inspect_zip(&new_zip).unwrap();
    let [old_set] = old_sets.as_slice() else {
        panic!("expected one level set in the old cached ZIP");
    };
    let [new_set] = new_sets.as_slice() else {
        panic!("expected one level set in the new cached ZIP");
    };
    let files = [
        "BepInEx/plugins/OC2DIYLevel/commonmk01",
        "BepInEx/plugins/OC2DIYLevel/commonmk02",
        "BepInEx/plugins/OC2DIYLevel/commonmk03",
        "BepInEx/plugins/XiaojiLevelRuntimeLoader/CleanPlates.dll",
        "BepInEx/plugins/XiaojiLevelRuntimeLoader/MusicSync.dll",
        "BepInEx/plugins/XiaojiLevelRuntimeLoader/PlatePartialPlating.dll",
    ];
    let mut old_archive = zip::ZipArchive::new(fs::File::open(&old_zip).unwrap()).unwrap();
    let expected = files
        .iter()
        .map(|path| {
            let mut bytes = Vec::new();
            old_archive
                .by_name(path)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            ((*path).to_owned(), bytes)
        })
        .collect::<Vec<_>>();

    let plan =
        planning::create(&fixture.state, request_for_zip(&old_zip, &old_set.dir_name)).unwrap();
    let prepared = ready(prepare(&fixture, &plan).await);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();
    for (path, bytes) in &expected {
        assert_eq!(fs::read(fixture.game.join(path)).unwrap(), *bytes);
    }

    let plan =
        planning::create(&fixture.state, request_for_zip(&new_zip, &new_set.dir_name)).unwrap();
    let prepared = ready(prepare(&fixture, &plan).await);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();
    for (path, _) in &expected {
        assert!(
            !fixture.game.join(path).exists(),
            "retired file remained: {path}"
        );
    }
    assert!(
        crate::level_sets::read_registered_plugins(&fixture.state.config.manifests_dir())
            .iter()
            .all(|entry| !files.contains(&entry.dll.as_str())),
        "retired DLL registration remained after the update"
    );

    let recycle = fixture.state.config.mod_recycle_bin_dir();
    let entries = crate::recycle_bin::list(&recycle).unwrap();
    let [previous] = entries.as_slice() else {
        panic!("expected one complete recycle snapshot for the real ZIP update");
    };
    let payload = recycle.join(&previous.id).join("files");
    for (path, bytes) in &expected {
        assert_eq!(fs::read(payload.join(path)).unwrap(), *bytes);
    }

    let roots = crate::level_sets::LevelSetRoots::new(
        fixture.game.clone(),
        Some(fixture.game.join(format!("BepInEx/plugins/{FRAMEWORK}"))),
    );
    crate::level_sets::remove_level_set(
        &recycle,
        &fixture.state.config.manifests_dir(),
        &roots,
        &new_set.dir_name,
        true,
        true,
    )
    .unwrap();
    crate::recycle_bin::restore(
        &recycle,
        &fixture.state.config.manifests_dir(),
        &fixture.game,
        &previous.id,
    )
    .unwrap();
    for (path, bytes) in expected {
        assert_eq!(fs::read(fixture.game.join(path)).unwrap(), bytes);
    }
}

#[test]
fn nested_map_directories_keep_their_own_resources() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("Mixed.zip");
    let parent = live_game_info::bundle("Parent", AUTHOR, "1.0.0");
    let child = live_game_info::bundle("Child", AUTHOR, "1.0.0");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    for (name, bytes) in [
        ("wrapper/info_parent", parent.as_slice()),
        ("wrapper/assets/parent.bundle", SCENE),
        ("wrapper/nested/info_child", child.as_slice()),
        ("wrapper/nested/resources/child.bundle", SCENE),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, bytes).unwrap();
    }
    zip.finish().unwrap();

    let sets = crate::level_sets::inspect_zip(&path).unwrap();
    assert_eq!(sets.len(), 2);
    for (name, paths) in [
        ("Parent", ["assets/parent.bundle", "info_parent"]),
        ("Child", ["info_child", "resources/child.bundle"]),
    ] {
        let set = sets.iter().find(|set| set.metadata.name == name).unwrap();
        let mut relative = set
            .files
            .iter()
            .map(|(_, path)| path.as_str())
            .collect::<Vec<_>>();
        relative.sort_unstable();
        assert_eq!(relative, paths);
    }
}

#[tokio::test]
#[ignore = "requires the original Hogwaffles archive"]
async fn real_hogwaffles_preserves_the_mixed_archive_tree() {
    let zip =
        PathBuf::from(std::env::var_os("OC2_HOGWAFFLES_ZIP").expect("set OC2_HOGWAFFLES_ZIP"));
    let fixture = setup(vec![], vec![]);
    let maps = crate::level_sets::inspect_zip(&zip).unwrap();
    let [map] = maps.as_slice() else {
        panic!("expected one map")
    };
    let dll = "SHZ_ModCollection/SHZTargetDrop/SHZTargetDrop.dll";
    assert_eq!(map.dir_name, "Hogwaffles_v0.4");
    assert!(
        map.plugins
            .iter()
            .any(|plugin| plugin.file_name == "SHZTargetDrop.dll")
    );

    let plan = planning::create(&fixture.state, request_for_zip(&zip, &map.dir_name)).unwrap();
    let prepared = ready(prepare(&fixture, &plan).await);
    execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {}).unwrap();

    let installed = installed_map(&fixture).with_file_name(&map.dir_name);
    let mut source = zip::ZipArchive::new(fs::File::open(&zip).unwrap()).unwrap();
    assert_eq!(map.files.len(), source.len() - 3);
    for (entry, relative) in &map.files {
        let disk_name = if relative == "info_shz_custommaps" {
            "info"
        } else {
            relative
        };
        let mut expected = Vec::new();
        source
            .by_name(entry)
            .unwrap()
            .read_to_end(&mut expected)
            .unwrap();
        assert_eq!(
            fs::read(installed.join(disk_name)).unwrap(),
            expected,
            "{relative}"
        );
    }
    assert!(installed.join(dll).is_file());
    let roots = crate::level_sets::LevelSetRoots::new(
        fixture.game.clone(),
        installed.parent().unwrap().parent().map(Path::to_path_buf),
    );
    let scan = crate::level_sets::scan_level_sets(&roots);
    assert!(scan.iter().any(|entry| {
        entry.dir_name == map.dir_name
            && entry
                .plugins
                .iter()
                .any(|plugin| plugin.file_name == "SHZTargetDrop.dll")
    }));
}

fn request_for_zip(zip: &Path, selected: &str) -> PlanRequest {
    PlanRequest {
        map_import: Some(MapImport {
            zip_path: zip.to_string_lossy().into_owned(),
            download_id: None,
            selected: vec![selected.to_owned()],
            origin: None,
        }),
        ..Default::default()
    }
}

#[tokio::test]
#[ignore = "requires the original Mianhua archive"]
async fn real_mianhua_reinstall_reuses_private_recycle_snapshot() {
    let zip = PathBuf::from(std::env::var_os("OC2_LEVEL_SET_REAL_ZIP").unwrap());
    let before = Fingerprint::capture(&zip).unwrap();
    let fixture = setup(vec![], vec![]);
    let sets = crate::level_sets::inspect_zip(&zip).unwrap();
    let [set] = sets.as_slice() else {
        panic!("expected one map")
    };
    assert_eq!(set.metadata.levels.len(), 22);
    use crate::mod_changes::downloaded_source::{DownloadInspection, Source};
    let receipt = uuid::Uuid::new_v4();
    fixture
        .state
        .downloaded_sources
        .record_inspection(
            receipt,
            &zip,
            before.clone(),
            Source::Map(None),
            DownloadInspection {
                file_name: zip.file_name().unwrap().to_string_lossy().into_owned(),
                maps: Some(sets.clone()),
            },
        )
        .unwrap();
    for expected in [ActionKind::Install, ActionKind::Replace] {
        let started = std::time::Instant::now();
        let mut request = request_for_zip(&zip, &set.dir_name);
        request.map_import.as_mut().unwrap().download_id = Some(receipt);
        let plan = planning::create(&fixture.state, request).unwrap();
        assert_eq!(plan.result.actions[0].kind, expected);
        let planning = started.elapsed();
        let started = std::time::Instant::now();
        let prepared = ready(prepare(&fixture, &plan).await);
        let preparation = started.elapsed();
        let mut session = take(&fixture, &prepared);
        let started = std::time::Instant::now();
        execution::commit(&fixture.state, &mut session, |_| {}).unwrap();
        eprintln!(
            "mianhua {expected:?}: plan_ms={} check_ms={} apply_ms={}",
            planning.as_millis(),
            preparation.as_millis(),
            started.elapsed().as_millis()
        );
    }
    assert_eq!(Fingerprint::capture(&zip).unwrap(), before);
    let entries = crate::recycle_bin::list(&fixture.state.config.mod_recycle_bin_dir()).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].files.len(), set.files.len());
}

fn replacing_disabled_member(f: &Fixture, incoming: &[u8]) -> (PathBuf, PlanRequest) {
    let old_map = installed_map(f);
    write(
        &old_map.join("info"),
        &live_game_info::bundle(MAP_NAME, AUTHOR, "0.9.0"),
    );
    write(&old_map.join("scene"), b"previous map data");
    write(
        &old_map.join(DISABLED),
        &mods::plugin_blob(INNER_GUID, "Inner", "0.9.0"),
    );
    let entry = format!(
        "{}/levels/{MAP_NAME}/{MEMBER}",
        crate::framework::DIYLEVEL_DIR
    );
    let request = import(f, &[(&entry, incoming)]);
    (old_map, request)
}

#[tokio::test]
async fn map_update_preserves_a_disabled_inner_dll_without_changing_the_verified_inputs() {
    let f = setup(vec![], vec![]);
    let incoming = mods::plugin_blob(INNER_GUID, "Inner", "0.8.0");
    let (old_map, request) = replacing_disabled_member(&f, &incoming);
    let zip = PathBuf::from(&request.map_import.as_ref().unwrap().zip_path);
    let zip_before = Fingerprint::capture(&zip).unwrap();
    let live_before = snapshot(&f);

    let plan = planning::create(&f.state, request).unwrap();
    assert_map_only(&plan);
    assert_eq!(plan.result.actions[0].kind, ActionKind::Upgrade);
    let prepared = ready(prepare(&f, &plan).await);
    let [bundled] = prepared.bundled_dlls[MAP_ID].as_slice() else {
        panic!("the changed map must list its verified inner DLL");
    };
    assert_eq!(bundled.kind, Some(ActionKind::Downgrade));
    assert_eq!(bundled.from_version.as_deref(), Some("0.9.0"));
    assert_eq!(bundled.to_version.as_deref(), Some("0.8.0"));
    assert!(bundled.dll_file.ends_with(MEMBER), "{}", bundled.dll_file);
    assert_eq!(bundled.node_id, MAP_ID);
    assert_eq!(bundled.parent_node_id, MAP_ID);
    assert_eq!(snapshot(&f), live_before);
    let mut session = take(&f, &prepared);
    let batch = session
        .map_payload
        .as_ref()
        .unwrap()
        .explicit
        .as_ref()
        .unwrap();
    let staged_map = batch.stage_root.join(format!(
        "{}/levels/{MAP_NAME}",
        crate::framework::DIYLEVEL_DIR
    ));
    assert_eq!(fs::read(staged_map.join(MEMBER)).unwrap(), incoming);
    assert!(!staged_map.join(DISABLED).exists());

    execution::commit(&f.state, &mut session, |_| {}).unwrap();
    assert_eq!(Fingerprint::capture(&zip).unwrap(), zip_before);
    assert_eq!(fs::read(old_map.join("scene")).unwrap(), SCENE);
    assert_eq!(fs::read(old_map.join(DISABLED)).unwrap(), incoming);
    assert!(!old_map.join(MEMBER).exists());
    let bin = f.state.config.mod_recycle_bin_dir();
    let entries = crate::recycle_bin::list(&bin).unwrap();
    let [recycled] = entries.as_slice() else {
        panic!("expected the previous same-name directory in the recycle bin");
    };
    let old_path = old_map.strip_prefix(&f.game).unwrap();
    let payload = bin.join(&recycled.id).join("files").join(old_path);
    assert_eq!(
        fs::read(payload.join("scene")).unwrap(),
        b"previous map data"
    );
    assert_eq!(
        fs::read(payload.join(DISABLED)).unwrap(),
        mods::plugin_blob(INNER_GUID, "Inner", "0.9.0")
    );
    let restore = || {
        crate::recycle_bin::restore(&bin, &f.state.config.manifests_dir(), &f.game, &recycled.id)
    };
    assert!(restore().is_err());
    assert_eq!(fs::read(old_map.join(DISABLED)).unwrap(), incoming);
    assert!(payload.is_dir());
    fs::rename(&old_map, f.game.join("new-map-held-outside-levels")).unwrap();
    restore().unwrap();
    assert_eq!(
        fs::read(old_map.join("scene")).unwrap(),
        b"previous map data"
    );
    assert_eq!(
        fs::read(old_map.join(DISABLED)).unwrap(),
        mods::plugin_blob(INNER_GUID, "Inner", "0.9.0")
    );
    assert!(crate::recycle_bin::list(&bin).unwrap().is_empty());
}

#[test]
fn fresh_map_plan_lists_a_new_bundled_dll_as_an_install() {
    let f = setup(vec![], vec![]);
    let entry = format!(
        "{}/levels/{MAP_NAME}/{MEMBER}",
        crate::framework::DIYLEVEL_DIR
    );
    let incoming = mods::plugin_blob(INNER_GUID, "Inner", "2.1.0");
    let request = import(&f, &[(&entry, &incoming)]);
    let plan = planning::create(&f.state, request).unwrap();
    let [bundled] = plan.bundled_dlls[MAP_ID].as_slice() else {
        panic!("expected exactly one inner DLL");
    };
    assert_eq!(bundled.kind, Some(ActionKind::Install));
    assert_eq!(bundled.from_version, None);
    assert_eq!(bundled.to_version.as_deref(), Some("2.1.0"));
    assert!(bundled.dll_file.ends_with(MEMBER), "{}", bundled.dll_file);
}

#[tokio::test]
async fn changes_to_a_map_zip_or_its_verified_stage_stop_preparation() {
    for input in ["zip", "map", "registry"] {
        let f = setup(vec![], vec![]);
        let incoming = mods::plugin_blob(INNER_GUID, "Inner", VERSION);
        let (_, request) = replacing_disabled_member(&f, &incoming);
        let plan = planning::create(&f.state, request).unwrap();
        assert_map_only(&plan);
        let forked_path = {
            let manager = f.state.mod_changes.lock().unwrap();
            let batch = manager.plans[&plan.plan_id]
                .map_payload
                .as_ref()
                .unwrap()
                .explicit
                .as_ref()
                .unwrap();
            match input {
                "zip" => batch.source_path.clone(),
                "map" => batch.stage_root.join(format!(
                    "{}/levels/{MAP_NAME}/{MEMBER}",
                    crate::framework::DIYLEVEL_DIR
                )),
                "registry" => batch
                    .manifests_root
                    .join(crate::level_sets::LEVEL_SET_PLUGIN_REGISTRY),
                _ => unreachable!(),
            }
        };
        let live_before = snapshot(&f);
        fs::write(forked_path, b"external edit after planning").unwrap();
        let outcome = prepare(&f, &plan).await;
        assert_eq!(
            outcome.error.as_deref(),
            Some("modChanges.payloadChanged"),
            "{input}"
        );
        assert!(outcome.plan.is_none(), "{input}");
        assert_eq!(snapshot(&f), live_before, "{input}");
    }
}

#[tokio::test]
async fn changing_the_prepared_map_tree_prevents_commit() {
    let f = setup(vec![], vec![]);
    let incoming = mods::plugin_blob(INNER_GUID, "Inner", VERSION);
    let (_, request) = replacing_disabled_member(&f, &incoming);
    let plan = planning::create(&f.state, request).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    let mut session = take(&f, &prepared);
    let batch = session
        .map_payload
        .as_ref()
        .unwrap()
        .explicit
        .as_ref()
        .unwrap();
    let output = session
        .payload_fingerprints
        .keys()
        .find(|path| !path.starts_with(&batch.stage_root) && path.join(DISABLED).is_file())
        .expect("the prepared tree has its own fingerprint");
    let live_before = snapshot(&f);
    fs::write(output.join(DISABLED), b"external edit after approval").unwrap();
    let error =
        execution::commit(&f.state, &mut session, |_| panic!("live write started")).unwrap_err();
    assert_eq!(error, "modChanges.payloadChanged");
    assert_eq!(snapshot(&f), live_before);
}
