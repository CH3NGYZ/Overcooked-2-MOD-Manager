//! Real DLL scans must preserve the same bundled-member declarations as staging.
use super::*;
use std::io::Write;

fn package(secondary_enabled: bool) -> Fixture {
    let mut primary = repository(
        "a",
        "fixture-a",
        &["2.0.0", "1.0.0"],
        vec![requires("fixture-d", ">=99.0.0")],
    );
    primary.release_relations = vec![ReleaseRelationOverride {
        version: ">=1.0.0,<3.0.0".into(),
        file_conflicts: Vec::new(),
        relations: vec![requires("fixture-d", ">=1.0.0")],
    }];
    primary.asset_rules[0].value = "a.zip".into();
    for release in &mut primary.cached_releases {
        release.assets[0].name = "a.zip".into();
    }
    let mut secondary = repository(
        "b",
        "fixture-b",
        &[],
        vec![requires("fixture-c", ">=99.0.0")],
    );
    secondary.release_relations = vec![ReleaseRelationOverride {
        version: "<2.0.0".into(),
        file_conflicts: Vec::new(),
        relations: vec![requires("fixture-c", ">=1.0.0")],
    }];
    let f = fixture(vec![
        primary,
        secondary,
        repository("c", "fixture-c", &["1.0.0"], vec![]),
        repository("d", "fixture-d", &["1.0.0"], vec![]),
    ]);
    let a = install(&f, "a", "fixture-a", "1.0.0", true);
    install(&f, "c", "fixture-c", "1.0.0", secondary_enabled);
    install(&f, "d", "fixture-d", "1.0.0", true);
    let b = "BepInEx/plugins/a/b.dll";
    let physical_b = if secondary_enabled {
        b.into()
    } else {
        mods::disabled_dll_file(b)
    };
    write(
        &f.game.join(&physical_b),
        &mods::plugin_blob("fixture-b", "B", "1.5.0"),
    );
    let mut manifest = archive::read_manifests(&f.state.config.manifests_dir())
        .into_iter()
        .find(|manifest| manifest.repository_id == "a")
        .unwrap();
    let config = f.state.config.load_or_default();
    manifest.files = vec![a, physical_b];
    manifest.relations = mods::effective_relations(&config.repositories[0], Some("v1.0.0"));
    archive::write_manifest(&f.state.config.manifests_dir(), &manifest).unwrap();
    f
}

fn core(inventory: &Inventory) -> &Candidate {
    inventory
        .nodes
        .iter()
        .find(|node| node.id == "mod:a")
        .unwrap()
        .current
        .as_ref()
        .unwrap()
}

fn assert_relations(inventory: &Inventory, secondary_enabled: bool) {
    let node = inventory
        .nodes
        .iter()
        .find(|node| node.id == "mod:a")
        .unwrap();
    let candidate = node.current.as_ref().unwrap();
    assert!(candidate.relations_known);
    let primary = candidate
        .relations
        .iter()
        .find(|owned| owned.relation.guid == "fixture-d")
        .unwrap();
    assert_eq!(primary.relation.version, ">=1.0.0");
    assert_eq!(primary.owner_guid.as_deref(), Some("fixture-a"));
    let secondary = candidate
        .relations
        .iter()
        .filter(|owned| owned.relation.guid == "fixture-c")
        .collect::<Vec<_>>();
    assert_eq!(secondary.len(), 1);
    assert_eq!(secondary[0].relation.version, ">=1.0.0");
    assert_eq!(secondary[0].owner_guid.as_deref(), Some("fixture-b"));
    assert_eq!(
        secondary[0].owner_member_key.as_deref(),
        Some(inventory::key("BepInEx/plugins/a/b.dll").as_str())
    );
    let evaluation = super::super::evaluate(inventory)
        .into_iter()
        .find(|entry| entry.node_id == node.id)
        .unwrap();
    let runtime = evaluation
        .runtime
        .iter()
        .filter(|entry| entry.relation.guid == "fixture-c")
        .collect::<Vec<_>>();
    assert_eq!(runtime.len(), usize::from(secondary_enabled));
    if secondary_enabled {
        assert_eq!(runtime[0].state, EvaluationState::Satisfied);
    }
    let readiness = evaluation
        .readiness
        .iter()
        .find(|entry| entry.relation.guid == "fixture-c")
        .unwrap();
    assert_eq!(
        readiness.state,
        if secondary_enabled {
            EvaluationState::Satisfied
        } else {
            EvaluationState::Disabled
        }
    );
    let target = inventory
        .nodes
        .iter()
        .find(|node| node.id == "mod:c")
        .unwrap();
    assert_eq!(target.enabled, secondary_enabled);
}

#[test]
fn snapshot_projects_real_conflicts_emitted_by_a_scanned_package_member() {
    let mut primary = repository("a", "fixture-a", &["1.0.0"], vec![]);
    primary.asset_rules[0].value = "a.zip".into();
    primary.cached_releases[0].assets[0].name = "a.zip".into();
    let mut rule = requires("fixture-c", "==1.0.0");
    rule.kind = RelationKind::Conflicts;
    rule.location = Some(vec!["BepInEx/plugins/c".into()]);
    let group = ["fixture-c", "fixture-b"].map(|guid| {
        let mut entry = requires(guid, ">=2");
        entry.group = "fixture-runtime".into();
        entry
    });
    let f = fixture(vec![
        primary,
        repository("b", "fixture-b", &[], vec![rule]),
        repository("c", "fixture-c", &["1.0.0"], vec![]),
        repository("options", "fixture-options", &["1.0.0"], group.into()),
    ]);
    install(&f, "a", "fixture-a", "1.0.0", true);
    install(&f, "c", "fixture-c", "1.0.0", true);
    let secondary = "BepInEx/plugins/a/b.dll";
    write(
        &f.game.join(secondary),
        &mods::plugin_blob("fixture-b", "B", "1.0.0"),
    );
    let mut manifest = archive::read_manifests(&f.state.config.manifests_dir())
        .into_iter()
        .find(|manifest| manifest.repository_id == "a")
        .unwrap();
    manifest.files.push(secondary.into());
    archive::write_manifest(&f.state.config.manifests_dir(), &manifest).unwrap();

    let snapshot = planning::evaluate(
        &f.state,
        vec![planning::EvaluationSubject {
            repository_id: Some("options".into()),
            tag: Some("v1.0.0".into()),
            ..Default::default()
        }],
    )
    .unwrap();
    let options = snapshot
        .evaluations
        .iter()
        .find(|node| node.node_id == "subject:options:v1.0.0")
        .unwrap();
    assert!(options.runtime.is_empty());
    let row = &options.readiness[0];
    assert_eq!(row.state, EvaluationState::VersionMismatch);
    let [victim, emitter] = row.group_members.as_slice() else {
        panic!("expected both declared members: {row:?}");
    };
    assert_eq!(victim.relation.guid, "fixture-c");
    assert_eq!(victim.installed_enabled, Some(true));
    assert_eq!(victim.conflicts_with, ["fixture-b"]);
    assert_eq!(emitter.relation.guid, "fixture-b");
    assert_eq!(emitter.installed_enabled, Some(true));
    assert_eq!(emitter.conflicts_with, ["fixture-c"]);
}

#[test]
fn installed_secondary_declarations_survive_actual_prepare_commit_and_rescan() {
    for secondary_enabled in [true, false] {
        let f = package(secondary_enabled);
        let before = inventory::build(&f.state).unwrap();
        assert_relations(&before.inventory, secondary_enabled);
        let plan = planning::create(&f.state, request("a", Some("v2.0.0"), true)).unwrap();
        assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
        let mut session = take(&f, &plan);
        let candidate = session
            .solved
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|node| node.id == "mod:a")
            .unwrap()
            .current
            .clone()
            .unwrap();
        let preview_id = uuid::Uuid::new_v4().to_string();
        let directory = crate::mod_preview::staging::preview_root(&f.state).join(&preview_id);
        fs::create_dir_all(&directory).unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(directory.join("a.zip")).unwrap());
        for (file, guid, version) in [
            ("a.dll", "fixture-a", "9.0.0"),
            ("b.dll", "fixture-b", "1.5.0"),
        ] {
            zip.start_file(file, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&mods::plugin_blob(guid, file, version))
                .unwrap();
        }
        zip.start_file("library.dll", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"no BepInPlugin version").unwrap();
        zip.finish().unwrap();
        write(
            &directory.join(crate::mod_preview::staging::ORIGIN_FILE),
            &serde_json::to_vec(&crate::mod_preview::staging::PreviewOriginRecord {
                repository_id: "a".into(),
                release_tag: "v2.0.0".into(),
                prerelease: false,
            })
            .unwrap(),
        );
        let payload = super::super::payload::from_preview(
            &f.state,
            &session.trusted,
            &preview_id,
            "mod:a",
            &candidate,
            None,
            None,
            &session.staging.join("verified-a"),
        )
        .unwrap();
        let node = session
            .trusted
            .inventory
            .nodes
            .iter_mut()
            .find(|node| node.id == "mod:a")
            .unwrap();
        *node
            .candidates
            .iter_mut()
            .find(|entry| entry.id == candidate.id)
            .unwrap() = payload.candidate.clone();
        session.payloads.insert("mod:a".into(), payload);
        planning::resolve(&f.state, &mut session).unwrap();
        assert_eq!(
            session.plan.result.status,
            SolveStatus::Ready,
            "{:?}",
            session.plan.result
        );
        assert_relations(session.solved.as_ref().unwrap(), secondary_enabled);
        preparation::finish(&f.state, &mut session).unwrap();
        assert_relations(
            &inventory::build(&f.state).unwrap().inventory,
            secondary_enabled,
        );
        session.plan.prepared = true;
        super::super::execution::commit(&f.state, &mut session, |_| {}).unwrap();
        let actual = inventory::build(&f.state).unwrap();
        assert_relations(&actual.inventory, secondary_enabled);
        let current = core(&actual.inventory);
        assert_eq!(current.tag.as_deref(), Some("v2.0.0"));
        assert_eq!(
            current
                .provides
                .iter()
                .find(|member| member.guid == "fixture-a")
                .unwrap()
                .version
                .as_deref(),
            Some("9.0.0")
        );
        let manifest_dir = f.state.config.manifests_dir();
        let manifest = archive::read_manifest(&manifest_dir, "a").unwrap();
        let installed_versions = BTreeMap::from([
            ("bepinex/plugins/a/a.dll".into(), "9.0.0".into()),
            ("bepinex/plugins/a/b.dll".into(), "1.5.0".into()),
            ("bepinex/plugins/a/library.dll".into(), String::new()),
        ]);
        assert_eq!(manifest.installed_dll_versions, installed_versions);
        let local = |inventory: &inventory::TrustedInventory| {
            inventory
                .installed_mods
                .iter()
                .find(|item| item.guid.as_deref() == Some("fixture-a"))
                .unwrap()
                .clone()
        };
        assert_eq!(local(&actual).status, "latest");
        assert_eq!(mods::local_update_version(&local(&actual)), Some("v2.0.0"));

        // Same path and unchanged manifest; the lower core DLL is now the
        // actual relation provider, regardless of the companion's Release tag.
        let core_path = f.game.join(&local(&actual).dll_file);
        write(
            &core_path,
            &mods::plugin_blob("fixture-a", "a.dll", "0.5.0"),
        );
        crate::metadata_read::invalidate_dll_details_under(&f.game.join("BepInEx/plugins"));
        let actual = inventory::build(&f.state).unwrap();
        let installed_core = local(&actual);
        assert_eq!(installed_core.version.as_deref(), Some("0.5.0"));
        assert_eq!(mods::local_update_version(&installed_core), Some("0.5.0"));
        assert_eq!(installed_core.status, "update_available");
        let summary = mods::status::collect_update_status(&actual.config, &actual.installed_mods);
        let primary = summary
            .iter()
            .find(|item| item.repository_id == "a")
            .unwrap();
        assert_eq!(primary.local_version.as_deref(), Some("0.5.0"));
        assert_eq!(primary.state, "update_available");
        assert!(actual.installed_mods.iter().any(|item| {
            item.guid.as_deref() == Some("fixture-b")
                && item.release_companion
                && !item.update_available
        }));
        let candidate = core(&actual.inventory);
        assert_eq!(candidate.tag, None);
        assert!(candidate.relations.iter().any(|item| {
            item.relation.guid == "fixture-d" && item.relation.version == ">=99.0.0"
        }));
        assert_eq!(
            archive::read_manifest(&manifest_dir, "a")
                .unwrap()
                .release_tag,
            "v2.0.0"
        );
    }
}

#[test]
fn contradictory_installed_secondary_sources_remain_unknown_instead_of_choosing_one() {
    let f = package(true);
    let mut config = f.state.config.load_or_default();
    config.repositories.push(repository(
        "b-other",
        "fixture-b",
        &[],
        vec![requires("fixture-c", ">=2.0.0")],
    ));
    f.state.config.save(&config).unwrap();
    let actual = inventory::build(&f.state).unwrap();
    let current = actual
        .inventory
        .nodes
        .iter()
        .find(|node| node.id == "mod:a")
        .unwrap()
        .current
        .as_ref()
        .unwrap();
    assert!(!current.relations_known);
    assert!(
        !current
            .relations
            .iter()
            .any(|owned| owned.owner_guid.as_deref() == Some("fixture-b"))
    );
    let plan = planning::create(
        &f.state,
        PlanRequest {
            roots: vec![RootRequest {
                intent: RootIntent {
                    node_id: "mod:a".into(),
                    candidate_id: Some(current.id.clone()),
                    enabled: true,
                    member_key: None,
                },
                asset_name: None,
            }],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        plan.result.status,
        SolveStatus::Incomplete,
        "{:?}",
        plan.result
    );
}
