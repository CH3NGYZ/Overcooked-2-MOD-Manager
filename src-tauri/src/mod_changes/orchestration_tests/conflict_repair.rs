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

fn conflicts(guid: &str) -> RepositoryRelation {
    RepositoryRelation {
        kind: RelationKind::Conflicts,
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
    let declarations = vec![conflicts(OUTBOUND_GUID)];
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
            vec![conflicts(OTHER_GUID)],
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
                    level_set_name: OWNER.into(),
                    level_set_name_zh: String::new(),
                    author: author.into(),
                    group: String::new(),
                    group_i18n: BTreeMap::new(),
                    relations,
                    release_relations: vec![],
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
            vec![conflicts(OUTBOUND_GUID)],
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
            vec![conflicts(OUTBOUND_GUID), requires(OUTBOUND_GUID, ">=1.0.0")],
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
            vec![conflicts(OUTBOUND_GUID)],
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
    install_map(&fixture, vec![conflicts(OUTBOUND_GUID)]);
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
