use super::*;
use crate::config::ConfigService;
use crate::mod_changes::transaction::{
    self, FileChange, Fingerprint, Mutation, RootKind, StagedFile, TransactionPath,
    TransactionRoots,
};
use crate::models::{Provider, RelationKind, RepositoryRelation};
use std::fs;

#[test]
fn dependency_snapshot_sync_defers_pending_recovery_without_writes() {
    let temporary = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temporary.path()).unwrap();
    let game = root.join("game");
    fs::create_dir_all(game.join("BepInEx").join("plugins")).unwrap();
    let data = root.join("data");
    let state = AppState::with_config(ConfigService::for_test(data.clone()));
    let mut repository = crate::community::repository_from_coordinates(
        &Provider::Github,
        "Fixture",
        "recovery-relations",
        "",
        "",
    )
    .unwrap();
    repository.id = "recovery-relations".into();
    repository.relations = vec![RepositoryRelation {
        kind: RelationKind::Requires,
        guid: "fixture-dependency".into(),
        map_id: None,
        filename: None,
        hash: None,
        version: ">=2.0.0".into(),
        prerelease: None,
        location: None,
        optional: false,
        group: String::new(),
        install_by_default: false,
    }];
    let mut config = crate::config::default_config();
    config.game.path = game.to_string_lossy().into_owned();
    config.repositories = vec![repository];
    state.config.save(&config).unwrap();
    let manifests = state.config.manifests_dir();
    let mut manifest = archive::new_manifest(
        "recovery-relations",
        "v1.0.0",
        BTreeMap::new(),
        BTreeMap::new(),
        vec!["BepInEx/plugins/fixture.dll".into()],
        vec![],
    );
    archive::write_manifest(&manifests, &manifest).unwrap();
    let target = manifests.join("recovery-relations.toml");
    manifest.release_tag = "v2.0.0".into();
    let source = data.join("replacement.toml");
    fs::write(&source, toml::to_string_pretty(&manifest).unwrap()).unwrap();
    let relative_dll = "BepInEx/plugins/fixture.dll";
    let dll = game.join(relative_dll);
    let replacement_dll = data.join("replacement.dll");
    fs::write(&dll, b"original plugin").unwrap();
    fs::write(&replacement_dll, b"interrupted plugin").unwrap();
    let original_manifest = fs::read(&target).unwrap();
    let journal_root = data.join("mod-change-transactions");
    let pending = transaction::prepare(
        &journal_root,
        &TransactionRoots {
            game_root: game.clone(),
            data_root: data.clone(),
        },
        vec![
            Mutation::File(FileChange {
                target: TransactionPath {
                    root: RootKind::Data,
                    relative: "manifests/recovery-relations.toml".into(),
                },
                source: Some(StagedFile::capture(source.clone()).unwrap()),
                expected: Fingerprint::capture(&target).unwrap(),
                require_single_link: false,
            }),
            Mutation::File(FileChange {
                target: TransactionPath {
                    root: RootKind::Game,
                    relative: relative_dll.into(),
                },
                source: Some(StagedFile::capture(replacement_dll).unwrap()),
                expected: Fingerprint::capture(&dll).unwrap(),
                require_single_link: false,
            }),
        ],
    )
    .unwrap();
    let directory = journal_root.join(pending.id());
    // Interrupt a real publication. Temporarily withhold both originals so the
    // automatic rollback of this test write leaves both records in the journal.
    let held = [
        target.with_file_name(format!(".oc2-batch-{}-0.tmp", pending.id())),
        dll.with_file_name(format!(".oc2-batch-{}-1.tmp", pending.id())),
    ];
    let failure = pending
        .apply_checked(
            || false,
            || Ok(()),
            || {
                for (index, held) in held.iter().enumerate() {
                    fs::remove_file(held).unwrap();
                    fs::rename(
                        directory.join(format!("before/{index}")),
                        root.join(format!("parked-{index}")),
                    )
                    .unwrap();
                }
                Err("modChanges.targetChanged".into())
            },
            |_| {},
        )
        .unwrap_err();
    assert!(transaction::needs_recovery(&failure), "{failure}");
    for index in 0..held.len() {
        fs::rename(
            root.join(format!("parked-{index}")),
            directory.join(format!("before/{index}")),
        )
        .unwrap();
    }
    assert_eq!(fs::read(&dll).unwrap(), b"interrupted plugin");
    assert_eq!(fs::read(&target).unwrap(), fs::read(&source).unwrap());
    let snapshots = manifests.join("map-relations.json");
    let snapshot_bytes = br#"{"schema_version":1,"entries":{"old-map":{"repository_id":"old-map","level_set_name":"Map","level_set_name_zh":"","author":"Fixture","relations":[{"kind":"requires","guid":"fixture-map-dependency"}]}}}"#;
    fs::write(&snapshots, snapshot_bytes).unwrap();
    let live = [&game, &data];
    let before = live.map(|path| Fingerprint::capture(path).unwrap());
    let result = sync_dependency_snapshots_in(&state);
    assert_eq!(
        live.map(|path| Fingerprint::capture(path).unwrap()),
        before,
        "background sync wrote to the game, data or pending journal"
    );
    assert_eq!(result.unwrap_err(), "modChanges.recoveryRequired");

    // The same recovered files can change only via a separately requested Retry.
    let entries = crate::mod_changes::guard::list(&state).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("expected the one interrupted journal");
    };
    let recoveries = crate::mod_changes::guard::decide(
        &state,
        &entry.id,
        &entry.revision,
        crate::mod_changes::guard::Decision::Retry,
    )
    .unwrap();
    assert!(recoveries.is_empty(), "{recoveries:?}");
    assert_eq!(fs::read(&dll).unwrap(), b"original plugin");
    assert_eq!(fs::read(&target).unwrap(), original_manifest);
    assert!(!directory.exists());
    assert_eq!(
        sync_dependency_snapshots_in(&state).unwrap().mods_updated,
        1
    );
}

#[test]
fn dependency_snapshot_sync_keeps_explicit_map_origin_without_an_asset_version() {
    use crate::level_sets::{self, LevelSetOnDisk, view};

    let temp = tempfile::tempdir().unwrap();
    let state = AppState::with_config(ConfigService::for_test(temp.path().join("data")));
    let mut config = crate::config::default_config();
    config.map_repositories.clear();
    state.config.save(&config).unwrap();
    let manifests = state.config.manifests_dir();
    let mut snapshots = MapRelationSnapshots::default();
    let origin = MapRelationSnapshot {
        repository_id: "removed-source".into(),
        mapid: None,
        level_set_name: "Map".into(),
        level_set_name_zh: String::new(),
        author: "Fixture".into(),
        group_i18n: BTreeMap::new(),
        group: String::new(),
        relations: vec![],
        file_conflicts: Vec::new(),
        release_relations: vec![],
        installed_mapset_version: String::new(),
        installed_release_published_at: None,
    };
    let id = format!("{}map", level_sets::INSTALLED_PREFIX);
    let cleared = format!("{}cleared", level_sets::INSTALLED_PREFIX);
    snapshots.entries.insert(
        cleared.clone(),
        MapRelationSnapshot {
            repository_id: String::new(),
            ..origin.clone()
        },
    );
    // A legacy catalog snapshot can have no fields beyond its identity and source ID.
    snapshots
        .entries
        .insert(origin.repository_id.clone(), origin.clone());
    let map_info = || {
        view::level_set_to_info(LevelSetOnDisk {
            dir_name: "Map".into(),
            enabled: true,
            path: temp.path().join("Map"),
            metadata: Some(crate::asset_bundle::LevelSetMetadata {
                name: "Map".into(),
                author: "Fixture".into(),
                ..Default::default()
            }),
            error: None,
            required_runtime: None,
            plugins: vec![],
        })
    };
    let mut info = map_info();
    view::bind_map_relation_snapshot(&mut info, &config, &snapshots);
    assert!(info.has_map_source_snapshot);

    snapshots.entries.insert(id.clone(), origin.clone());
    archive::write_map_relation_snapshots(&manifests, &snapshots).unwrap();
    sync_dependency_snapshots_in(&state).unwrap();
    let retained = archive::read_map_relation_snapshots(&manifests);
    assert_eq!(retained.entries.get(&id), Some(&origin));
    assert!(!retained.entries.contains_key(&cleared));
    let mut info = map_info();
    view::bind_map_relation_snapshot(&mut info, &config, &retained);
    assert!(info.map_id.is_none());
    assert!(info.installed_mapset_version.is_empty());
    assert_eq!(
        serde_json::to_value(&info).unwrap()["has_map_source_snapshot"],
        true
    );
}
