use super::*;

const OWNER: &str = "ConflictOwner";
const OWNER_GUID: &str = "fixture.conflict-owner";
const SIBLING_GUID: &str = "fixture.disabled-sibling";
const OUTBOUND: &str = "OutboundPeer";
const OUTBOUND_GUID: &str = "fixture.outbound-peer";
const INBOUND: &str = "InboundPeer";
const INBOUND_GUID: &str = "fixture.inbound-peer";
const CONSUMER: &str = "PeerConsumer";
const CONSUMER_GUID: &str = "fixture.peer-consumer";
const UNRELATED: &str = "Unrelated";
const UNRELATED_GUID: &str = "com.example.unrelated";
const OTHER: &str = "Other";
const OTHER_GUID: &str = "fixture.other";
const MAP_RUNTIME: &str = "BepInEx/plugins/ConflictOwnerRuntime/Runtime.dll";

fn conflicts(guid: &str, repositories: &[&str]) -> RepositoryRelation {
    RepositoryRelation {
        kind: RelationKind::Conflicts,
        location: Some(
            repositories
                .iter()
                .map(|name| format!("BepInEx/plugins/{name}"))
                .collect(),
        ),
        ..requires(guid, "")
    }
}

#[tokio::test]
async fn repair_enabled_map_keeps_its_files_and_resolves_declared_conflicts() {
    check_conflict_repair(true).await;
}

#[tokio::test]
async fn repair_enabled_mod_keeps_disabled_sibling_and_resolves_declared_conflicts() {
    check_conflict_repair(false).await;
}

async fn check_conflict_repair(map: bool) {
    let framework = mods::plugin_target::DIYLEVEL_GUID;
    let declarations = vec![conflicts(OUTBOUND_GUID, &[OUTBOUND])];
    let reverse = RepositoryRelation {
        kind: RelationKind::Compatible,
        ..requires(OWNER_GUID, ">=2.0.0")
    };
    let mut repositories = vec![
        repository("DIYLevel", framework, &["0.11.1"], vec![]),
        repository(OUTBOUND, OUTBOUND_GUID, &["1.0.0"], vec![]),
        repository(INBOUND, INBOUND_GUID, &["1.0.0"], vec![reverse]),
        repository(
            CONSUMER,
            CONSUMER_GUID,
            &["1.0.0"],
            vec![requires(OUTBOUND_GUID, "")],
        ),
        repository(
            UNRELATED,
            UNRELATED_GUID,
            &["1.0.0"],
            vec![conflicts(OTHER_GUID, &[OTHER])],
        ),
        repository(OTHER, OTHER_GUID, &["1.0.0"], vec![]),
    ];
    if !map {
        let mut owner = repository(OWNER, OWNER_GUID, &["1.0.0"], declarations.clone());
        owner.bundled_plugin_guids = vec![SIBLING_GUID.into()];
        repositories.push(owner);
    }
    let fixture = fixture(repositories);
    install(&fixture, "DIYLevel", framework, "0.11.1", true);
    let obsolete = [
        (
            OUTBOUND,
            install(&fixture, OUTBOUND, OUTBOUND_GUID, "1.0.0", true),
        ),
        (
            INBOUND,
            install(&fixture, INBOUND, INBOUND_GUID, "1.0.0", true),
        ),
        (
            CONSUMER,
            install(&fixture, CONSUMER, CONSUMER_GUID, "1.0.0", true),
        ),
    ];
    let unrelated = install(&fixture, UNRELATED, UNRELATED_GUID, "1.0.0", true);
    let other = install(&fixture, OTHER, OTHER_GUID, "1.0.0", true);
    let manifests = fixture.state.config.manifests_dir();
    let (owner_id, owner_folder) = if map {
        (format!("map:{OWNER}"), install_map(&fixture, declarations))
    } else {
        let folder = fixture.game.join("BepInEx/plugins/ConflictOwner");
        write(
            &folder.join("ConflictOwner.dll"),
            &mods::plugin_blob(OWNER_GUID, OWNER, "1.0.0"),
        );
        write(
            &folder.join("Sibling.dll.disabled"),
            &mods::plugin_blob(SIBLING_GUID, "Sibling", "1.0.0"),
        );
        (format!("mod:{OWNER}"), folder)
    };

    let request = PlanRequest {
        repair_dependencies_of: Some(owner_id.clone()),
        ..Default::default()
    };
    let before_game = Fingerprint::capture(&fixture.game).unwrap();
    let before_manifests = Fingerprint::capture(&manifests).unwrap();
    let before_owner = Fingerprint::capture(&owner_folder).unwrap();
    let before_map_runtime = Fingerprint::capture(&fixture.game.join(MAP_RUNTIME)).unwrap();
    let assert_actions = |plan: &ChangePlan| {
        assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
        assert_eq!(plan.roots[0].node_id, owner_id);
        assert_eq!(
            plan.result.actions.len(),
            obsolete.len(),
            "{:?}",
            plan.result.actions
        );
        for (name, _) in &obsolete {
            assert!(plan.result.actions.iter().any(|action| {
                action.node_id == format!("mod:{name}") && action.kind == ActionKind::Disable
            }));
        }
    };
    for cancel in [true, false] {
        let plan = planning::create(&fixture.state, request.clone()).unwrap();
        assert_actions(&plan);
        let outcome = preparation::prepare(fixture.state.clone(), plan.plan_id, |_| {}).await;
        assert_eq!(outcome.error, None);
        let prepared = outcome.plan.unwrap();
        assert!(prepared.prepared);
        assert_actions(&prepared);
        assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before_game);
        assert_eq!(Fingerprint::capture(&manifests).unwrap(), before_manifests);
        if cancel {
            super::super::execution::cancel(&fixture.state, &prepared.plan_id).unwrap();
            assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before_game);
            assert_eq!(Fingerprint::capture(&manifests).unwrap(), before_manifests);
        } else {
            let mut session = take(&fixture, &prepared);
            super::super::execution::commit(&fixture.state, &mut session, |_| {}).unwrap();
        }
    }
    assert_eq!(Fingerprint::capture(&owner_folder).unwrap(), before_owner);
    assert_eq!(
        Fingerprint::capture(&fixture.game.join(MAP_RUNTIME)).unwrap(),
        before_map_runtime
    );
    assert!(fixture.game.join(unrelated).is_file() && fixture.game.join(other).is_file());
    for (_, dll) in obsolete {
        assert!(!fixture.game.join(&dll).exists());
        assert!(fixture.game.join(mods::disabled_dll_file(&dll)).is_file());
    }
}

fn install_map(fixture: &Fixture, relations: Vec<RepositoryRelation>) -> std::path::PathBuf {
    install_map_with_files(fixture, relations, Vec::new())
}

fn install_map_with_files(
    fixture: &Fixture,
    relations: Vec<RepositoryRelation>,
    file_conflicts: Vec<MapFileConflict>,
) -> std::path::PathBuf {
    let folder = fixture
        .game
        .join("BepInEx/plugins/DIYLevel/levels/ConflictOwner");
    let author = "Integration";
    let version = "1.0.0";
    write(
        &folder.join("info"),
        &live_game_info::bundle(OWNER, author, version),
    );
    write(
        &fixture.game.join(MAP_RUNTIME),
        &mods::plugin_blob(OWNER_GUID, OWNER, version),
    );
    let manifests = fixture.state.config.manifests_dir();
    write(
        &manifests.join(crate::level_sets::LEVEL_SET_PLUGIN_REGISTRY),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "entries": [{"dll": MAP_RUNTIME, "owner": {"name": OWNER, "author": author}}],
        }))
        .unwrap(),
    );
    archive::write_map_relation_snapshots(
        &manifests,
        &MapRelationSnapshots {
            schema_version: default_snapshot_schema_version(),
            entries: BTreeMap::from([(
                OWNER.into(),
                MapRelationSnapshot {
                    repository_id: OWNER.into(),
                    mapid: None,
                    level_set_name: OWNER.into(),
                    level_set_name_zh: String::new(),
                    author: author.into(),
                    group: String::new(),
                    group_i18n: BTreeMap::new(),
                    relations,
                    file_conflicts,
                    release_relations: vec![],
                    installed_release_published_at: None,
                    installed_mapset_version: version.into(),
                },
            )]),
        },
    )
    .unwrap();
    folder
}

#[test]
fn repair_disables_every_matching_active_peer_without_selecting_one_by_guid() {
    let duplicate = "AnotherOutboundPeer";
    let fixture = fixture(vec![
        repository(
            OWNER,
            OWNER_GUID,
            &["1.0.0"],
            vec![conflicts(OUTBOUND_GUID, &[OUTBOUND, duplicate])],
        ),
        repository(OUTBOUND, OUTBOUND_GUID, &["1.0.0"], vec![]),
        repository(duplicate, OUTBOUND_GUID, &["2.0.0"], vec![]),
    ]);
    install(&fixture, OWNER, OWNER_GUID, "1.0.0", true);
    let paths = [
        install(&fixture, OUTBOUND, OUTBOUND_GUID, "1.0.0", true),
        install(&fixture, duplicate, OUTBOUND_GUID, "2.0.0", true),
    ];
    let plan = planning::create(&fixture.state, repair_owner_mod()).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    assert_eq!(plan.result.actions.len(), 2, "{:?}", plan.result.actions);
    for name in [OUTBOUND, duplicate] {
        assert!(plan.result.actions.iter().any(|action| {
            action.node_id == format!("mod:{name}") && action.kind == ActionKind::Disable
        }));
    }
    assert!(paths.iter().all(|path| fixture.game.join(path).is_file()));
}

#[test]
fn repair_rejects_conflicts_that_cannot_preserve_a_required_provider() {
    let fixture = fixture(vec![
        repository(
            OWNER,
            OWNER_GUID,
            &["1.0.0"],
            vec![
                conflicts(OUTBOUND_GUID, &[OUTBOUND]),
                requires(OUTBOUND_GUID, ">=1.0.0"),
            ],
        ),
        repository(OUTBOUND, OUTBOUND_GUID, &["1.0.0"], vec![]),
    ]);
    install(&fixture, OWNER, OWNER_GUID, "1.0.0", true);
    install(&fixture, OUTBOUND, OUTBOUND_GUID, "1.0.0", true);
    let before_game = Fingerprint::capture(&fixture.game).unwrap();
    let plan = planning::create(&fixture.state, repair_owner_mod()).unwrap();
    assert_eq!(
        plan.result.status,
        SolveStatus::Unsatisfiable,
        "{:?}",
        plan.result
    );
    assert!(plan.result.actions.is_empty());
    assert!(plan.result.blockers.iter().any(|blocker| {
        blocker.owner_id.as_deref() == Some("mod:ConflictOwner")
            && blocker.target_guid.as_deref() == Some(OUTBOUND_GUID)
    }));
    assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before_game);
}

#[test]
fn conflict_repair_cannot_succeed_with_duplicate_active_copies_of_the_kept_mod() {
    let fixture = fixture(vec![
        repository(
            OWNER,
            OWNER_GUID,
            &["1.0.0"],
            vec![conflicts(OUTBOUND_GUID, &[OUTBOUND])],
        ),
        repository(OUTBOUND, OUTBOUND_GUID, &["1.0.0"], vec![]),
        repository(OTHER, OWNER_GUID, &["0.9.0"], vec![]),
    ]);
    install(&fixture, OWNER, OWNER_GUID, "1.0.0", true);
    install(&fixture, OUTBOUND, OUTBOUND_GUID, "1.0.0", true);
    install(&fixture, OTHER, OWNER_GUID, "0.9.0", true);
    let before_game = Fingerprint::capture(&fixture.game).unwrap();
    let error = planning::create(&fixture.state, repair_owner_mod()).unwrap_err();
    assert!(
        error.starts_with("modChanges.duplicatePluginRuntime?"),
        "{error}"
    );
    assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before_game);
}

#[test]
fn conflict_repair_cannot_succeed_with_a_duplicate_of_the_kept_maps_plugin() {
    let framework = mods::plugin_target::DIYLEVEL_GUID;
    let fixture = fixture(vec![
        repository("DIYLevel", framework, &["0.11.1"], vec![]),
        repository(OUTBOUND, OUTBOUND_GUID, &["1.0.0"], vec![]),
        repository(OTHER, OWNER_GUID, &["0.9.0"], vec![]),
    ]);
    install(&fixture, "DIYLevel", framework, "0.11.1", true);
    install(&fixture, OUTBOUND, OUTBOUND_GUID, "1.0.0", true);
    install(&fixture, OTHER, OWNER_GUID, "0.9.0", true);
    install_map(&fixture, vec![conflicts(OUTBOUND_GUID, &[OUTBOUND])]);
    let before_game = Fingerprint::capture(&fixture.game).unwrap();
    let request = PlanRequest {
        repair_dependencies_of: Some(format!("map:{OWNER}")),
        ..Default::default()
    };
    let error = planning::create(&fixture.state, request).unwrap_err();
    assert!(
        error.starts_with("modChanges.duplicatePluginRuntime?"),
        "{error}"
    );
    assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before_game);
}

fn repair_owner_mod() -> PlanRequest {
    PlanRequest {
        repair_dependencies_of: Some(format!("mod:{OWNER}")),
        ..Default::default()
    }
}

fn map_file_fixture(rules: Vec<MapFileConflict>) -> Fixture {
    let guid = mods::plugin_target::DIYLEVEL_GUID;
    let fixture = fixture(vec![repository("DIYLevel", guid, &["0.11.1"], vec![])]);
    install(&fixture, "DIYLevel", guid, "0.11.1", true);
    install_map_with_files(&fixture, Vec::new(), rules);
    fixture
}

fn map_file_rule(filename: &str, filepath: &str, hash: Option<String>) -> MapFileConflict {
    MapFileConflict {
        filename: filename.into(),
        filepath: filepath.into(),
        hash,
    }
}

fn repair_map_files(fixture: &Fixture) -> ChangePlan {
    planning::create(
        &fixture.state,
        PlanRequest {
            repair_dependencies_of: Some(format!("map:{OWNER}")),
            ..Default::default()
        },
    )
    .unwrap()
}

#[tokio::test]
async fn map_file_conflicts_are_confirmed_recycled_and_restorable_without_mod_actions() {
    use sha2::{Digest, Sha256};

    let expected = [
        (
            "BepInEx/plugins/OldFiles/common",
            b"match exact path".as_slice(),
        ),
        (
            "BepInEx/plugins/OldFiles/renamed-info",
            b"match by hash".as_slice(),
        ),
    ];
    let preserved = [
        (
            "BepInEx/plugins/Elsewhere/common",
            b"same name elsewhere".as_slice(),
        ),
        (
            "BepInEx/plugins/Elsewhere/legacy-info",
            b"different content".as_slice(),
        ),
        ("BepInEx/config/legacy-info", expected[1].1),
    ];
    let fixture = map_file_fixture(vec![
        map_file_rule("common", expected[0].0, None),
        map_file_rule(
            "legacy-info",
            "BepInEx/plugins/Elsewhere/legacy-info",
            Some(format!("{:X}", Sha256::digest(expected[1].1))),
        ),
    ]);
    for (path, contents) in expected.iter().chain(&preserved) {
        write(&fixture.game.join(path), contents);
    }
    let snapshot = planning::evaluate(&fixture.state, vec![]).unwrap();
    let evaluation = snapshot
        .evaluations
        .iter()
        .find(|node| node.node_id == format!("map:{OWNER}"))
        .unwrap();
    assert_eq!(evaluation.file_conflicts.len(), 2);
    for (row, (path, _)) in evaluation.file_conflicts.iter().zip(expected) {
        assert_eq!(row.state, EvaluationState::Conflict);
        assert_eq!(row.paths, [path]);
    }
    let recycle = fixture.state.config.mod_recycle_bin_dir();
    let before = Fingerprint::capture(&fixture.game).unwrap();
    for cancel in [true, false] {
        let plan = repair_map_files(&fixture);
        assert_eq!(plan.result.status, SolveStatus::Ready);
        assert!(plan.result.actions.is_empty());
        assert_eq!(
            plan.file_conflict_removals
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            expected.map(|(path, _)| path)
        );
        let outcome = preparation::prepare(fixture.state.clone(), plan.plan_id, |_| {}).await;
        assert_eq!(outcome.error, None);
        let prepared = outcome.plan.unwrap();
        assert!(prepared.prepared);
        assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before);
        assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
        if cancel {
            super::super::execution::cancel(&fixture.state, &prepared.plan_id).unwrap();
            assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before);
        } else {
            let mut session = take(&fixture, &prepared);
            super::super::execution::commit(&fixture.state, &mut session, |_| {}).unwrap();
        }
    }
    for (path, _) in expected {
        assert!(!fixture.game.join(path).exists());
    }
    for (path, contents) in preserved {
        assert_eq!(fs::read(fixture.game.join(path)).unwrap(), contents);
    }
    let entries = crate::recycle_bin::list(&recycle).unwrap();
    assert_eq!(entries.len(), 1);
    crate::recycle_bin::restore(
        &recycle,
        &fixture.state.config.manifests_dir(),
        &fixture.game,
        &entries[0].id,
    )
    .unwrap();
    assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
    for (path, contents) in expected {
        assert_eq!(fs::read(fixture.game.join(path)).unwrap(), contents);
    }
}

#[test]
fn map_file_conflict_uses_exact_path_when_its_hash_matches() {
    use sha2::{Digest, Sha256};

    let declared_path = "BepInEx/plugins/OldFiles/common";
    let contents = b"same resource in two locations";
    let fixture = map_file_fixture(vec![map_file_rule(
        "old-name",
        declared_path,
        Some(format!("{:x}", Sha256::digest(contents))),
    )]);
    write(&fixture.game.join(declared_path), contents);
    write(
        &fixture.game.join("BepInEx/plugins/Elsewhere/copy"),
        contents,
    );
    let plan = repair_map_files(&fixture);
    assert_eq!(plan.file_conflict_removals.len(), 1);
    assert_eq!(plan.file_conflict_removals[0].path, declared_path);
}

#[test]
fn map_file_conflict_lists_all_hash_matches_after_path_miss() {
    use sha2::{Digest, Sha256};

    let paths = [
        "BepInEx/plugins/Elsewhere/first-copy",
        "BepInEx/plugins/OldFiles/second-copy",
    ];
    let contents = b"same resource in two locations";
    let fixture = map_file_fixture(vec![map_file_rule(
        "common",
        "BepInEx/plugins/OldFiles/common",
        Some(format!("{:x}", Sha256::digest(contents))),
    )]);
    for path in paths {
        write(&fixture.game.join(path), contents);
    }
    let plan = repair_map_files(&fixture);
    let removals = plan
        .file_conflict_removals
        .iter()
        .map(|file| file.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(removals, paths);
}

#[test]
fn map_file_conflict_falls_back_to_matching_name_at_declared_path_after_hash_miss() {
    use sha2::{Digest, Sha256};

    let path = "BepInEx/plugins/OldFiles/common";
    let hash = format!("{:x}", Sha256::digest(b"original package content"));
    let fixture = map_file_fixture(vec![
        map_file_rule("common", path, Some(hash.clone())),
        map_file_rule("wrong-name", "BepInEx/plugins/Elsewhere/common", Some(hash)),
    ]);
    for path in [path, "BepInEx/plugins/Elsewhere/common"] {
        write(&fixture.game.join(path), b"changed resource");
    }
    let plan = repair_map_files(&fixture);
    assert_eq!(plan.file_conflict_removals.len(), 1);
    assert_eq!(plan.file_conflict_removals[0].path, path);
}

#[tokio::test]
async fn map_file_conflict_refuses_content_changed_after_confirmation() {
    let path = "BepInEx/plugins/OldFiles/common";
    let fixture = map_file_fixture(vec![map_file_rule("common", path, None)]);
    let target = fixture.game.join(path);
    write(&target, b"before confirmation");
    let plan = repair_map_files(&fixture);
    let outcome = preparation::prepare(fixture.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let mut session = take(&fixture, &outcome.plan.unwrap());
    write(&target, b"different file contents");
    assert!(super::super::execution::commit(&fixture.state, &mut session, |_| {}).is_err());
    assert_eq!(fs::read(target).unwrap(), b"different file contents");
    assert!(
        crate::recycle_bin::list(&fixture.state.config.mod_recycle_bin_dir())
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn map_file_conflict_rejects_path_fallback_when_hash_appears_after_confirmation() {
    use sha2::{Digest, Sha256};

    let path = "BepInEx/plugins/OldFiles/common";
    let hash_path = "BepInEx/plugins/Elsewhere/renamed-common";
    let original = b"original package content";
    let previous = b"unrelated file at launch";
    let replacement = b"path fallback content";
    let fixture = map_file_fixture(vec![map_file_rule(
        "common",
        path,
        Some(format!("{:x}", Sha256::digest(original))),
    )]);
    write(&fixture.game.join(path), replacement);
    let alternate = fixture.game.join(hash_path);
    write(&alternate, previous);
    let plan = repair_map_files(&fixture);
    assert_eq!(plan.file_conflict_removals[0].path, path);
    let outcome = preparation::prepare(fixture.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let mut session = take(&fixture, &outcome.plan.unwrap());

    let modified = alternate.metadata().unwrap().modified().unwrap();
    assert_eq!(previous.len(), original.len());
    fs::write(&alternate, original).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&alternate)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let config = fixture.state.config.load().unwrap();
    assert_eq!(
        inventory::revision(&fixture.state, &fixture.game, &config).unwrap(),
        session.trusted.revision
    );
    let result = super::super::execution::commit(&fixture.state, &mut session, |_| {});
    assert_eq!(result.unwrap_err(), "modChanges.targetChanged");
    assert_eq!(fs::read(fixture.game.join(path)).unwrap(), replacement);
    assert_eq!(fs::read(fixture.game.join(hash_path)).unwrap(), original);
    assert!(
        crate::recycle_bin::list(&fixture.state.config.mod_recycle_bin_dir())
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn map_file_conflict_refuses_removal_when_an_installed_mod_owns_the_file() {
    let path = "BepInEx/plugins/DIYLevel/common";
    let fixture = map_file_fixture(vec![map_file_rule("common", path, None)]);
    let target = fixture.game.join(path);
    write(&target, b"required runtime asset");
    let manifests = fixture.state.config.manifests_dir();
    let mut manifest = archive::read_manifest(&manifests, "DIYLevel").unwrap();
    manifest.files.push(path.into());
    archive::write_manifest(&manifests, &manifest).unwrap();
    let plan = repair_map_files(&fixture);
    let prepared = preparation::prepare(fixture.state.clone(), plan.plan_id, |_| {}).await;
    let error = prepared.error.unwrap();
    assert!(
        error.starts_with("modChanges.installTargetOwned?"),
        "{error}"
    );
    assert_eq!(fs::read(target).unwrap(), b"required runtime asset");
}
