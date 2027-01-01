use super::*;
use crate::archive::release_download::tests::{Server, reuse_tests::served};
use std::io::Cursor;

const PARENT: &str = "DependencyMap";
const CHILD: &str = "NestedMap";
const CN_NAME: &str = "测试地图集";
const MOD: &str = "RequiredMod";
const MOD_GUID: &str = "fixture.map-required";
const MOD_DLL: &str = "RequiredMod.dll";
const OLD_FILE: &str = "BepInEx/plugins/Legacy/theme.bank";

fn map_requires(name: &str, version: &str) -> RepositoryRelation {
    RepositoryRelation {
        map_id: Some(format!("fixture.{name}")),
        ..requires("", version)
    }
}

fn map_release(
    id: &str,
    name: &str,
    region: &str,
    tag: &str,
    info_version: &str,
    asset: ReleaseAsset,
    relations: Vec<RepositoryRelation>,
) -> MapRepositoryConfig {
    let mut map: MapRepositoryConfig = serde_json::from_value(serde_json::json!({
        "id": id, "username": "Fixture", "repository": id, "mapid": format!("fixture.{name}"),
        "level_set_name": name, "level_set_name_zh": CN_NAME, "author": AUTHOR,
        "region": region, "asset_rules": [{"type": "exact", "value": asset.name}],
    }))
    .unwrap();
    map.releases_cached_at = Some(1);
    map.asset_versions = vec![AssetVersionEntry {
        mapset_version: tag.into(),
        info_version: info_version.into(),
    }];
    map.relations = relations;
    map.cached_releases = vec![ReleaseInfo {
        release_id: None,
        tag_name: tag.into(),
        version: None,
        name: id.into(),
        body: String::new(),
        published_at: None,
        tag_created_at: None,
        release_published_at: None,
        release_created_at: None,
        shared_release_tag: None,
        api_prerelease: Some(false),
        prerelease: false,
        draft: false,
        assets: vec![asset],
    }];
    map
}

fn archive(
    directory: &str,
    name: &str,
    chinese: &str,
    version: &str,
    files: &[(&str, &[u8])],
) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let info = live_game_info::bundle_with_chinese_name(name, Some(chinese), AUTHOR, version);
    let info_path = format!("{}/levels/{directory}/info", crate::framework::DIYLEVEL_DIR);
    let scene = format!(
        "{}/levels/{directory}/scene",
        crate::framework::DIYLEVEL_DIR
    );
    for (path, data) in [
        (info_path.as_str(), info.as_slice()),
        (scene.as_str(), SCENE),
    ]
    .into_iter()
    .chain(files.iter().copied())
    {
        zip.start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn asset(server: &Server, index: usize, name: &str, bytes: &[u8]) -> ReleaseAsset {
    served(server, index, name, bytes)
}

#[tokio::test]
async fn ordinary_map_receipt_plans_before_catalog_save_and_rejects_changed_asset_on_apply() {
    use crate::map_sources::progress::{MapReleaseClaim, SourceObserver};
    use crate::mod_changes::downloaded_source::{DownloadInspection, MapReleaseReceipt, Source};
    let f = setup(vec![], vec![]);
    let config = f.state.config.load().unwrap();
    let selection = f.state.config.data_selection();
    let registry = &f.state.map_source_registry;
    let observer =
        SourceObserver::with_registry(|_| {}, registry.clone(), "fixture".into(), &config.region)
            .with_catalog_releases(selection, Some("fixture"), None);
    let archive_bytes = archive(PARENT, PARENT, CN_NAME, VERSION, &[]);
    let zip = f.game.parent().unwrap().join("map.zip");
    write(&zip, &archive_bytes);
    let mut map = map_release(
        "fixture-map",
        PARENT,
        &config.region,
        VERSION,
        VERSION,
        ReleaseAsset {
            name: "map.zip".into(),
            created_at: None,
            size: archive_bytes.len() as u64,
            download_count: None,
            download_url: "https://example.invalid/map.zip".into(),
            digest: None,
        },
        vec![],
    );
    let make_claim = |map: &MapRepositoryConfig| {
        observer.publish("fixture", "ready", None, std::slice::from_ref(map));
        let (map, ticket) = registry
            .installation_preview(selection, &config.region, &map.id)
            .unwrap();
        MapReleaseClaim {
            selection,
            region: config.region.clone(),
            release: map.cached_releases[0].clone(),
            asset: map.cached_releases[0].assets[0].clone(),
            map,
            preview: Some(ticket),
            anchor: None,
        }
    };
    assert_eq!(
        make_claim(&map).verify(&f.state).unwrap_err(),
        "modChanges.missingMetadata"
    );
    map.relations_declared = true;
    let claim = make_claim(&map);
    claim.verify(&f.state).unwrap();
    let origin = MapInstallOrigin {
        repository_id: Some(map.id.clone()),
        mapid: map.mapid.clone(),
        level_set_name: PARENT.into(),
        level_set_name_zh: CN_NAME.into(),
        author: AUTHOR.into(),
        mapset_version: VERSION.into(),
        release_published_at: None,
    };
    let sets = crate::level_sets::inspect_zip(&zip).unwrap();
    let selected = sets.iter().map(|set| set.dir_name.clone()).collect();
    let download_id = uuid::Uuid::new_v4();
    f.state
        .downloaded_sources
        .record_with_map_release(
            download_id,
            &zip,
            Fingerprint::capture(&zip).unwrap(),
            Source::Map(Some(origin.clone())),
            DownloadInspection {
                file_name: "map.zip".into(),
                maps: Some(sets),
            },
            Some(MapReleaseReceipt {
                claim,
                split_proof: None,
            }),
        )
        .unwrap();
    assert!(config.map_repositories.is_empty());
    let request = PlanRequest {
        map_import: Some(MapImport {
            zip_path: zip.to_string_lossy().into_owned(),
            download_id: Some(download_id),
            selected,
            origin: Some(origin),
        }),
        ..Default::default()
    };
    let before = snapshot(&f);
    let plan = planning::create(&f.state, request.clone()).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    assert!(plan.dependency_refresh.is_empty());
    let mut current = config.clone();
    current.map_repositories.push(map.clone());
    f.state.config.save(&current).unwrap();
    observer.finish(vec![]);
    let after_save = planning::create(&f.state, request.clone()).unwrap();
    assert_eq!(plan.replan_scope, after_save.replan_scope);
    let prepared = ready(prepare(&f, &plan).await);
    let alternate = ready(prepare(&f, &after_save).await);
    assert_eq!(
        snapshot(&f),
        before,
        "no live write or journal before confirmation"
    );
    current.map_repositories[0].cached_releases[0].assets[0]
        .download_url
        .push_str(".changed");
    f.state.config.save(&current).unwrap();
    let mut session = take(&f, &alternate);
    assert_eq!(
        execution::commit(&f.state, &mut session, |_| {}).unwrap_err(),
        "source.repositoryConfigChanged"
    );
    assert_eq!(snapshot(&f), before, "stale approval cannot write");
    assert!(planning::create(&f.state, request).is_err());
    current.map_repositories[0] = map;
    f.state.config.save(&current).unwrap();
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    assert_ne!(snapshot(&f), before, "valid approval can write after save");
}

#[test]
fn map_solver_refreshes_only_the_unresolved_transitive_release() {
    let direct = repository(
        "direct",
        "com.example.fixture.direct",
        &["1.0.0"],
        vec![requires("com.example.fixture.transitive", ">=2")],
    );
    let mut transitive = repository("transitive", "com.example.fixture.transitive", &[], vec![]);
    let transitive_id = "eeeeeeee-0000-4000-8000-000000000002";
    transitive.id = transitive_id.into();
    transitive.releases_cached_at = None;
    transitive.cached_releases_complete = false;
    let mut unrelated = repository("unrelated", "com.example.fixture.unrelated", &[], vec![]);
    unrelated.cached_releases_complete = false;
    let f = setup(
        vec![direct, transitive, unrelated],
        vec![requires("com.example.fixture.direct", ">=1")],
    );
    let request = import(&f, &[]);
    let first = planning::create(&f.state, request.clone()).unwrap();
    assert_eq!(
        first.result.status,
        SolveStatus::Incomplete,
        "{:?}",
        first.result
    );
    assert_eq!(
        first.dependency_refresh,
        [transitive_id],
        "{:?}",
        first.result.blockers
    );
    execution::cancel(&f.state, &first.plan_id).unwrap();
    let mut config = f.state.config.load().unwrap();
    let transitive = config
        .repositories
        .iter_mut()
        .find(|repo| repo.id == transitive_id)
        .unwrap();
    transitive.releases_cached_at = Some(1);
    transitive.cached_releases_complete = true;
    f.state.config.save(&config).unwrap();
    let second = planning::create(&f.state, request).unwrap();
    assert_eq!(
        second.result.status,
        SolveStatus::Unsatisfiable,
        "{:?}",
        second.result
    );
    assert!(second.dependency_refresh.is_empty());
}

#[test]
fn enabled_developer_source_with_mapid_can_provide_required_map_candidate() {
    let owner = repository(MOD, MOD_GUID, &["1.0.0"], vec![map_requires(PARENT, ">=1")]);
    let f = setup(vec![owner], vec![]);
    let mut trusted = inventory::build(&f.state).unwrap();
    let mut asset = trusted.config.repositories[0].cached_releases[0].assets[0].clone();
    asset.name = "map.zip".into();
    let mut dev = map_release("fixture", PARENT, "global", "v1.0", "1.0", asset, vec![]);
    dev.source_id = Some("dev-fixture".into());
    let mut disabled_dev = dev.clone();
    disabled_dev.id = "disabled-fixture".into();
    disabled_dev.source_id = Some("dev-disabled".into());
    trusted.config.region = "global".into();
    trusted.config.developer.enabled = true;
    trusted.config.developer.sources = vec![
        crate::models::DeveloperSource {
            id: "dev-fixture".into(),
            kind: "local".into(),
            name: "Fixture".into(),
            url: "http://127.0.0.1/maps.txt".into(),
            asset_base: "http://127.0.0.1/maps/".into(),
            watch_directory: String::new(),
            enabled: true,
        },
        crate::models::DeveloperSource {
            id: "dev-disabled".into(),
            kind: "local".into(),
            name: "Disabled fixture".into(),
            url: "http://127.0.0.1/disabled.txt".into(),
            asset_base: "http://127.0.0.1/disabled/".into(),
            watch_directory: String::new(),
            enabled: false,
        },
    ];
    trusted.config.map_repositories = vec![dev, disabled_dev];
    crate::mod_changes::inventory_maps::map_candidates::append(&mut trusted);
    let sources = trusted
        .inventory
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Map)
        .flat_map(|node| &node.candidates)
        .map(|candidate| candidate.source_id.as_deref())
        .collect::<Vec<_>>();
    assert_eq!(sources, [Some("fixture")]);
}

#[tokio::test]
async fn automatic_map_dependency_cannot_replace_a_loose_library() {
    let path = "BepInEx/plugins/JonnyLevelScripts.dll";
    let library = include_bytes!("../duplicate_release_target/fastinit_version.pe");
    let bytes = archive(PARENT, PARENT, CN_NAME, VERSION, &[(path, library)]);
    let server = Server::new(vec![bytes.clone()], false);
    let f = setup(vec![], vec![map_requires(PARENT, ">=1")]);
    write(&f.game.join(path), library);
    let mut config = f.state.config.load().unwrap();
    config.map_repositories.push(map_release(
        "child",
        PARENT,
        "",
        "v1.0.0",
        VERSION,
        asset(&server, 0, "map.zip", &bytes),
        vec![],
    ));
    f.state.config.save(&config).unwrap();
    let before = snapshot(&f);
    let plan = planning::create(&f.state, import(&f, &[])).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    let failure = prepare(&f, &plan).await;
    assert_eq!(
        failure.error.as_deref(),
        Some(format!("modChanges.installTargetOwned?path={path}").as_str())
    );
    assert_eq!(server.request_count(), 1);
    assert_eq!(snapshot(&f), before);
    assert!(!f.state.config.backups_dir().exists());
}

#[tokio::test]
async fn recursive_map_dependencies_commit_only_verified_region_and_version_matches() {
    const REJECTED_DLL: &str = "BepInEx/plugins/MapExtras/Rejected.dll";
    let omitted = mods::plugin_blob("fixture.rejected", "Rejected", "1.0.0");
    let kept = mods::plugin_blob(EXTRA_GUID, EXTRA, "1.0.0");
    let wrong = archive("Wrong", PARENT, "其他地图", "5.0.0", &[]);
    let old = archive(
        "NotSelected",
        PARENT,
        CN_NAME,
        "1.0.0",
        &[(REJECTED_DLL, &omitted)],
    );
    let parent = archive(PARENT, PARENT, CN_NAME, "2.2.0", &[(EXTERNAL_DLL, &kept)]);
    let child = archive(CHILD, CHILD, CN_NAME, "1.2.0", &[]);
    let mut dll = include_bytes!("../duplicate_release_target/fastinit_version.pe").to_vec();
    dll.extend(mods::plugin_blob(MOD_GUID, MOD, "1.0.0"));
    let server = Server::new(
        vec![
            wrong.clone(),
            old.clone(),
            parent.clone(),
            child.clone(),
            dll.clone(),
        ],
        false,
    );
    let mut repo = repository(MOD, MOD_GUID, &["1.0.0"], vec![]);
    repo.cached_releases[0].assets = vec![asset(&server, 4, MOD_DLL, &dll)];
    let mut legacy_requires = map_requires(PARENT, ">=2");
    legacy_requires.map_id = legacy_requires.map_id.map(|id| id.to_ascii_lowercase());
    let f = setup(vec![repo], vec![legacy_requires]);
    write(
        &f.game.join("BepInEx/core/BepInEx.dll"),
        include_bytes!("../duplicate_release_target/fastinit_version.pe"),
    );
    let mut config = f.state.config.load().unwrap();
    let parent_relations = vec![map_requires(CHILD, ">=1.2")];
    config.map_repositories.extend([
        map_release(
            "wrong-identity",
            PARENT,
            "global",
            "v5.0.0",
            "5.0.0",
            asset(&server, 0, "wrong.zip", &wrong),
            vec![],
        ),
        map_release(
            "wrong-version",
            PARENT,
            "global",
            "v4.0.0",
            "4.0.0",
            asset(&server, 1, "old.zip", &old),
            vec![],
        ),
        map_release(
            "out-of-region",
            PARENT,
            "cn",
            "v9.0.0",
            "9.0.0",
            asset(&server, 0, "wrong.zip", &wrong),
            vec![],
        ),
        map_release(
            "parent",
            PARENT,
            "global",
            "v7.0.0",
            "2.0.0",
            asset(&server, 2, "parent.zip", &parent),
            parent_relations,
        ),
        map_release(
            "child",
            CHILD,
            "global",
            "v8.0.0",
            "1.2.0",
            asset(&server, 3, "child.zip", &child),
            vec![
                requires(MOD_GUID, ">=1"),
                RepositoryRelation {
                    kind: RelationKind::Conflicts,
                    filename: Some("theme.bank".into()),
                    location: Some(vec!["BepInEx/plugins/Legacy".into()]),
                    ..requires("", "")
                },
            ],
        ),
    ]);
    // A numerically larger, older asset must not take priority over the table tail.
    let child_source = config
        .map_repositories
        .iter_mut()
        .find(|map| map.id == "child")
        .unwrap();
    child_source.asset_versions.insert(
        0,
        AssetVersionEntry {
            mapset_version: "v9.0.0".into(),
            info_version: "1.69.0".into(),
        },
    );
    let mut older = child_source.cached_releases[0].clone();
    older.tag_name = "v9.0.0".into();
    child_source.cached_releases.push(older);
    f.state.config.save(&config).unwrap();
    let old_child = installed_map(&f).with_file_name("PreviousChildDirectory");
    install_from_source(&f, &old_child, CHILD, "child");
    write(&f.game.join(OLD_FILE), b"old theme");
    let descendant = f.game.join("BepInEx/plugins/Legacy/sub/theme.bank");
    write(&descendant, b"another theme");

    let before = snapshot(&f);
    let plan = planning::create(&f.state, import(&f, &[])).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    let prepared = ready(prepare(&f, &plan).await);
    assert_eq!(server.request_count(), 5);
    assert_eq!(snapshot(&f), before);
    assert_eq!(prepared.file_conflict_removals.len(), 1);
    assert_eq!(prepared.file_conflict_removals[0].path, OLD_FILE);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();

    let manifests = f.state.config.manifests_dir();
    let snapshots = archive::read_map_relation_snapshots(&manifests);
    for (id, directory, tag, version) in [
        ("parent", PARENT, "v7.0.0", "2.2.0"),
        ("child", CHILD, "v8.0.0", "1.2.0"),
    ] {
        assert_eq!(
            snapshots.entries[id].mapid,
            Some(format!("fixture.{directory}"))
        );
        let directory = installed_map(&f).with_file_name(directory);
        let info = crate::level_sets::read_info_metadata(&directory.join("info")).unwrap();
        assert_eq!(info.version, version);
        assert_eq!(snapshots.entries[id].installed_mapset_version, tag);
    }
    assert!(!old_child.exists());
    assert_eq!(
        crate::level_sets::installed_repository_id(&snapshots, CHILD, Some(CN_NAME), AUTHOR),
        Some("child")
    );
    assert!(!snapshots.entries.contains_key("wrong-version"));
    assert!(!snapshots.entries.contains_key("wrong-identity"));
    assert!(!f.game.join(REJECTED_DLL).exists());
    assert_eq!(fs::read(f.game.join(EXTERNAL_DLL)).unwrap(), kept);
    assert_eq!(
        crate::level_sets::read_registered_plugins(&manifests).len(),
        1
    );
    assert!(archive::read_manifest(&manifests, MOD).is_some());
    assert!(!f.game.join(OLD_FILE).exists());
    assert_eq!(fs::read(descendant).unwrap(), b"another theme");
}

fn install_from_old_source(f: &Fixture, directory: &Path, name: &str) {
    let mut config = f.state.config.load().unwrap();
    let id = format!("{name}-old-cn");
    config.map_repositories.push(
        serde_json::from_value(serde_json::json!({
            "id": &id, "region": "cn", "level_set_name": name, "level_set_name_zh": CN_NAME,
            "author": AUTHOR,
        }))
        .unwrap(),
    );
    f.state.config.save(&config).unwrap();
    install_from_source(f, directory, name, &id);
}

fn install_from_source(f: &Fixture, directory: &Path, name: &str, source_id: &str) {
    write(
        &directory.join("info"),
        &live_game_info::bundle_with_chinese_name(name, Some(CN_NAME), AUTHOR, "1.0.0"),
    );
    write(&directory.join("previous-scene"), b"previous map data");
    let manifests = f.state.config.manifests_dir();
    let mut snapshots = archive::read_map_relation_snapshots(&manifests);
    snapshots.entries.insert(
        format!("installed:{name}"),
        serde_json::from_value(serde_json::json!({
            "repository_id": source_id, "level_set_name": name, "level_set_name_zh": CN_NAME,
            "author": AUTHOR, "installed_mapset_version": "v1.0.0", "mapid": format!("fixture.{name}"),
        }))
        .unwrap(),
    );
    archive::write_map_relation_snapshots(&manifests, &snapshots).unwrap();
}

fn switch_request(f: &Fixture, directory: &Path, source_id: &str) -> PlanRequest {
    use crate::mod_changes::downloaded_source::{DownloadInspection, Source};
    let zip = f.game.parent().unwrap().join(format!("{source_id}.zip"));
    write(
        &zip,
        &archive("DifferentZipDirectory", MAP_NAME, CN_NAME, "2.0.0", &[]),
    );
    let sets = crate::level_sets::inspect_zip(&zip).unwrap();
    let selected = vec![sets[0].dir_name.clone()];
    let origin = MapInstallOrigin {
        repository_id: Some(source_id.into()),
        mapid: Some(format!("fixture.{MAP_NAME}")),
        level_set_name: MAP_NAME.into(),
        level_set_name_zh: CN_NAME.into(),
        author: AUTHOR.into(),
        release_published_at: None,
        mapset_version: "v2.0.0".into(),
    };
    let receipt = uuid::Uuid::new_v4();
    f.state
        .downloaded_sources
        .record_inspection(
            receipt,
            &zip,
            Fingerprint::capture(&zip).unwrap(),
            Source::Map(Some(origin.clone())),
            DownloadInspection {
                file_name: "mirror.zip".into(),
                maps: Some(sets),
            },
        )
        .unwrap();
    PlanRequest {
        map_replacement_path: Some(crate::display_path::display_path(directory)),
        map_import: Some(MapImport {
            zip_path: zip.to_string_lossy().into_owned(),
            download_id: Some(receipt),
            selected,
            origin: Some(origin),
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn explicit_map_source_switch_and_dependency_mirror_share_one_transaction() {
    let f = setup(vec![], vec![]);
    let old_root = installed_map(&f).with_file_name("CustomRootDirectory");
    let old_dependency = installed_map(&f).with_file_name("CustomDependencyDirectory");
    install_from_old_source(&f, &old_root, MAP_NAME);
    install_from_old_source(&f, &old_dependency, PARENT);
    let child_zip = archive("MirrorDependency", PARENT, CN_NAME, "2.0.0", &[]);
    let server = Server::new(vec![child_zip.clone()], false);
    let served_zip = asset(&server, 0, "mirror.zip", &child_zip);
    let mut config = f.state.config.load().unwrap();
    let removed_source = format!("{PARENT}-old-cn");
    config
        .map_repositories
        .retain(|map| map.id != removed_source);
    config.map_repositories.extend([
        map_release(
            "explicit-global",
            MAP_NAME,
            "global",
            "v2.0.0",
            "2.0.0",
            served_zip.clone(),
            vec![map_requires(PARENT, ">=2")],
        ),
        map_release(
            "dependency-global",
            PARENT,
            "global",
            "v2.0.0",
            "2.0.0",
            served_zip,
            vec![],
        ),
    ]);
    f.state
        .config
        .save_with_selection(&mut config, Some("global"), None)
        .unwrap();

    let request = switch_request(&f, &old_root, "explicit-global");
    let before = snapshot(&f);
    let plan = planning::create(&f.state, request.clone()).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    let prepared = ready(prepare(&f, &plan).await);
    assert_eq!(
        server.request_count(),
        1,
        "only the dependency uses the download queue"
    );
    assert_eq!(snapshot(&f), before);
    assert!(
        prepared
            .result
            .notices
            .iter()
            .any(|notice| notice.starts_with("mapVersion.sourceSwitchPlan?"))
    );
    assert!(prepared.result.actions.iter().any(|action| {
        action.node_id == "map:CustomDependencyDirectory"
            && action.to_candidate_id.as_deref() == Some("map-release:dependency-global:v2.0.0")
    }));
    let mut session = take(&f, &prepared);
    let roots = super::super::super::mutations::transaction_roots(&f.state, &session).unwrap();
    let transaction = crate::mod_changes::transaction::prepare(
        &journal_root(&f),
        &roots,
        session
            .mutations
            .take()
            .unwrap()
            .into_iter()
            .map(|owned| owned.mutation)
            .collect(),
    )
    .unwrap();
    let manifests = f.state.config.manifests_dir();
    let sources = || archive::read_map_relation_snapshots(&manifests);
    let verify_new_maps = || {
        let snapshots = sources();
        for (directory, name, id) in [
            (&old_root, MAP_NAME, "explicit-global"),
            (&old_dependency, PARENT, "dependency-global"),
        ] {
            assert_eq!(fs::read(directory.join("scene")).unwrap(), SCENE);
            assert_eq!(
                crate::level_sets::installed_repository_id(&snapshots, name, Some(CN_NAME), AUTHOR),
                Some(id)
            );
        }
    };
    assert_eq!(
        transaction
            .apply_checked(
                || false,
                || Ok(()),
                || {
                    verify_new_maps();
                    Err("injected map commit failure".into())
                },
                |_| {}
            )
            .unwrap_err(),
        "injected map commit failure"
    );
    assert_eq!(snapshot(&f)[..2], before[..2]);
    assert!(
        crate::recycle_bin::list(&f.state.config.mod_recycle_bin_dir())
            .unwrap()
            .is_empty()
    );
    assert!(!has_pending(&journal_root(&f)).unwrap());

    let plan = planning::create(&f.state, request).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    verify_new_maps();
    assert!(
        !installed_map(&f)
            .with_file_name("DifferentZipDirectory")
            .exists()
    );
    assert!(
        !installed_map(&f)
            .with_file_name("MirrorDependency")
            .exists()
    );
    let bin = f.state.config.mod_recycle_bin_dir();
    let entries = crate::recycle_bin::list(&bin).unwrap();
    for directory in [&old_root, &old_dependency] {
        let scene = directory
            .strip_prefix(&f.game)
            .unwrap()
            .join("previous-scene");
        assert!(entries.iter().any(|entry| {
            fs::read(bin.join(&entry.id).join("files").join(&scene))
                .is_ok_and(|bytes| bytes == b"previous map data")
        }));
    }
}

#[tokio::test]
async fn cross_region_choice_retains_local_directory_and_binding_on_failure() {
    let f = setup(vec![], vec![]);
    let directory = installed_map(&f).with_file_name("RegionalMap");
    install_from_source(&f, &directory, MAP_NAME, "home");
    let mut config = f.state.config.load().unwrap();
    let mut local = map_release(
        "home",
        MAP_NAME,
        "cn",
        "v1.0.0",
        "1.0.0",
        serde_json::from_value(serde_json::json!({
            "name": "home.zip", "size": 1, "download_url": "https://example.invalid/home.zip"
        }))
        .unwrap(),
        vec![],
    );
    local.mapid = Some(format!("FIXTURE.{MAP_NAME}"));
    let mirror = map_release(
        "mirror",
        MAP_NAME,
        "global",
        "v2.0.0",
        "2.0.0",
        serde_json::from_value(serde_json::json!({
            "name": "mirror.zip", "size": 1, "download_url": "https://example.invalid/mirror.zip"
        }))
        .unwrap(),
        vec![],
    );
    config.map_repositories = vec![local, mirror];
    f.state
        .config
        .save_with_selection(&mut config, Some("cn"), None)
        .unwrap();
    let before = snapshot(&f);
    let request = switch_request(&f, &directory, "mirror");
    let plan = planning::create(&f.state, request.clone()).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    assert!(
        prepared
            .result
            .notices
            .iter()
            .any(|n| n.starts_with("mapVersion.sourceSwitchPlan?"))
    );
    let mut session = take(&f, &prepared);
    let roots = super::super::super::mutations::transaction_roots(&f.state, &session).unwrap();
    let transaction = crate::mod_changes::transaction::prepare(
        &journal_root(&f),
        &roots,
        session
            .mutations
            .take()
            .unwrap()
            .into_iter()
            .map(|owned| owned.mutation)
            .collect(),
    )
    .unwrap();
    let installed = || {
        let snapshots = archive::read_map_relation_snapshots(&f.state.config.manifests_dir());
        crate::level_sets::installed_repository_id(&snapshots, MAP_NAME, Some(CN_NAME), AUTHOR)
            .unwrap()
            .to_string()
    };
    assert_eq!(installed(), "home");
    let failure = transaction
        .apply_checked(
            || false,
            || Ok(()),
            || {
                assert_eq!(installed(), "mirror");
                Err("injected cross-region failure".into())
            },
            |_| {},
        )
        .unwrap_err();
    assert_eq!(failure, "injected cross-region failure");
    assert_eq!(installed(), "home");
    assert_eq!(snapshot(&f)[..2], before[..2]);
    let plan = planning::create(&f.state, request).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    assert_eq!(installed(), "mirror");
    assert_eq!(fs::read(directory.join("scene")).unwrap(), SCENE);
}

#[test]
fn explicit_map_switch_rejects_conflicting_installed_mapid_even_after_source_is_withdrawn() {
    let f = setup(vec![], vec![]);
    let directory = installed_map(&f).with_file_name("OldDirectory");
    install_from_source(&f, &directory, MAP_NAME, "withdrawn");
    let manifests = f.state.config.manifests_dir();
    let mut snapshots = archive::read_map_relation_snapshots(&manifests);
    snapshots
        .entries
        .get_mut(&format!("installed:{MAP_NAME}"))
        .unwrap()
        .mapid = Some("com.example.other.author".into());
    archive::write_map_relation_snapshots(&manifests, &snapshots).unwrap();
    let mut config = f.state.config.load().unwrap();
    config.map_repositories.push(serde_json::from_value(serde_json::json!({
        "id": "new", "region": "global", "level_set_name": MAP_NAME, "level_set_name_zh": CN_NAME,
        "author": AUTHOR, "mapid": format!("fixture.{MAP_NAME}"),
    })).unwrap());
    f.state
        .config
        .save_with_selection(&mut config, Some("global"), None)
        .unwrap();
    let before = snapshot(&f);
    assert_eq!(
        planning::create(&f.state, switch_request(&f, &directory, "new")).unwrap_err(),
        "modChanges.targetChanged"
    );
    assert_eq!(snapshot(&f), before);
}

#[tokio::test]
async fn explicit_map_source_switch_rejects_wrong_region_identity_and_directory() {
    let f = setup(vec![], vec![]);
    let directory = crate::level_sets::disabled_root(&f.game).join("CustomDisabledMap");
    install_from_old_source(&f, &directory, MAP_NAME);
    let mut config = f.state.config.load().unwrap();
    for (id, region, chinese, enabled) in [
        ("valid", "global", CN_NAME, true),
        ("wrong-region", "cn", CN_NAME, true),
        ("wrong-name", "global", "另一个地图集", true),
        ("legacy-name", "global", "", true),
        ("disabled", "global", CN_NAME, false),
    ] {
        config.map_repositories.push(serde_json::from_value(serde_json::json!({
            "id": id, "region": region, "level_set_name": MAP_NAME, "level_set_name_zh": chinese,
            "author": AUTHOR, "enabled": enabled, "mapid": format!("fixture.{MAP_NAME}"),
        })).unwrap());
    }
    f.state
        .config
        .save_with_selection(&mut config, Some("global"), None)
        .unwrap();
    let before = snapshot(&f);
    for (id, path) in [
        ("wrong-region", directory.clone()),
        ("wrong-name", directory.clone()),
        ("legacy-name", directory.clone()),
        ("disabled", directory.clone()),
        ("valid", directory.with_file_name("StaleDirectory")),
        ("valid", directory.join("previous-scene")),
    ] {
        assert_eq!(
            planning::create(&f.state, switch_request(&f, &path, id)).unwrap_err(),
            "modChanges.targetChanged",
            "{id}"
        );
        assert_eq!(snapshot(&f), before);
    }
    let mut missing_directory = switch_request(&f, &directory, "valid");
    missing_directory.map_replacement_path = None;
    assert_eq!(
        planning::create(&f.state, missing_directory).unwrap_err(),
        "modChanges.targetChanged"
    );
    let request = switch_request(&f, &directory, "valid");
    let plan = planning::create(&f.state, request.clone()).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    assert_eq!(snapshot(&f), before);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    assert_eq!(fs::read(directory.join("scene")).unwrap(), SCENE);
    assert!(!directory.join("previous-scene").exists());
    assert!(
        !installed_map(&f)
            .with_file_name("CustomDisabledMap")
            .exists()
    );
    let committed = snapshot(&f);
    assert_eq!(
        planning::create(&f.state, request).unwrap_err(),
        "modChanges.targetChanged"
    );
    assert_eq!(snapshot(&f), committed);
}
