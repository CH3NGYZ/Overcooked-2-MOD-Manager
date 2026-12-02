use super::*;

const TARGET: &str = "BepInEx/plugins/OC2ModSettings.dll";
const INSTALLED: &str = "BepInEx/plugins/OC2ModSettings/OC2ModSettings.dll";
const CORE: &str = "BepInEx/core/BepInEx.dll";
const OTHER_PLUGIN: &str = "BepInEx/plugins/Unrelated.dat";
const OLD_TAG: &str = "v1.2.1";
const PREVIOUS_SUCCESSOR_TAG: &str = "v1.3.0";
const NEXT_TAG: &str = "v1.3.2";

#[tokio::test]
async fn installed_successor_reclaims_old_flat_path_from_both_records_on_commit() {
    run_upgrade(true, false).await;
}

#[tokio::test]
async fn installed_successor_without_release_record_can_roll_back_and_retry() {
    run_upgrade(false, false).await;
}

#[tokio::test]
async fn installed_successor_cannot_displace_another_package_claim() {
    run_upgrade(false, true).await;
}

async fn run_upgrade(has_current_manifest: bool, competing_claim: bool) {
    let case = SETTINGS;
    let asset = "OC2ModSettings-v1.3.2.zip";
    let package = |version| plugin_zip(case.dll, case.guid, "MOD Settings", version);
    let payload = package("1.3.2");
    let server = Server::new(vec![payload.clone()], false);
    let mut next = repository(case.new_repo, case.guid, &["1.3.2", "1.3.1"], vec![]);
    next.id = case.new_id.into();
    next.username = "CH3NGY2".into();
    next.channel = Channel::All;
    next.install_target = "BepInEx/plugins".into();
    next.asset_rules[0].value = asset.into();
    next.cached_releases[0].assets = vec![served(&server, 0, asset, &payload)];
    next.source_id = Some(crate::repository_sources::DEFAULT_INDEX_ID.into());
    next.version_regex = r"^v?1\.\d+\.\d+$".into();
    let fixture = versioned_fixture(next.clone());
    let mut config = fixture.state.config.load().unwrap();
    config.repositories[0].replaces = official_replacements(&case);
    config.repositories[0].replaces_revision = Some(fixture.state.config.data_selection().1);
    fixture.state.config.save(&config).unwrap();

    let root = fixture.state.config.manifests_dir();
    let mut old = archive::new_manifest(
        case.old_id,
        OLD_TAG,
        BTreeMap::new(),
        BTreeMap::new(),
        vec![TARGET.into()],
        vec![],
    );
    old.repository_binding = Some(ModRepositoryBinding {
        provider: Provider::Github,
        owner: case.old_owner.into(),
        repository: case.old_repo.into(),
        channel: Channel::All,
        tag: OLD_TAG.into(),
    });
    old.installed_dll_versions
        .insert(mods::manifest_dll_key(TARGET), "1.2.1".into());
    archive::write_manifest(&root, &old).unwrap();

    if has_current_manifest {
        let mut current = archive::new_manifest(
            case.new_id,
            PREVIOUS_SUCCESSOR_TAG,
            BTreeMap::new(),
            BTreeMap::new(),
            vec![INSTALLED.into()],
            vec![],
        );
        current.repository_binding =
            ModRepositoryBinding::from_release(&next, PREVIOUS_SUCCESSOR_TAG);
        current
            .installed_dll_versions
            .insert(mods::manifest_dll_key(INSTALLED), "1.3.0".into());
        archive::write_manifest(&root, &current).unwrap();
    }
    write(
        &fixture.game.join(INSTALLED),
        &zip_dll(&package("1.3.1"), case.dll),
    );

    let framework_id = crate::bepinex::install::BEPINEX_MANIFEST_ID;
    let mut framework = archive::new_manifest(
        framework_id,
        "5.4.23.5",
        archive::single_language("BepInEx"),
        BTreeMap::new(),
        vec![CORE.into(), OTHER_PLUGIN.into(), TARGET.into()],
        vec![],
    );
    framework
        .installed_dll_versions
        .insert(mods::manifest_dll_key(TARGET), "1.2.1".into());
    framework
        .installed_dll_versions
        .insert(mods::manifest_dll_key(CORE), "5.4.23.5".into());
    archive::write_manifest(&root, &framework).unwrap();
    assert!(
        crate::bepinex::installed(&fixture.game),
        "{:?}",
        fixture.game
    );
    write(&fixture.game.join(OTHER_PLUGIN), b"unrelated plugin data");
    const OTHER_ID: &str = "f7705000-0000-4000-8000-000000000007";
    if competing_claim {
        let unrelated = archive::new_manifest(
            OTHER_ID,
            "v1.0.0",
            BTreeMap::new(),
            BTreeMap::new(),
            vec![TARGET.into()],
            vec![],
        );
        archive::write_manifest(&root, &unrelated).unwrap();
    }
    let inventory = crate::mod_changes::inventory::build(&fixture.state).unwrap();
    let installed = inventory
        .inventory
        .nodes
        .iter()
        .filter_map(|node| node.current.as_ref())
        .find(|candidate| candidate.source_id.as_deref() == Some(case.new_id))
        .unwrap();
    assert_eq!(installed.tag, None);
    assert_eq!(installed.version.as_deref(), Some("1.3.1"));
    let snapshots = || {
        (
            Fingerprint::capture(&fixture.game).unwrap(),
            Fingerprint::capture(&root).unwrap(),
        )
    };
    let original = snapshots();
    let prepare = || {
        let draft =
            planning::create(&fixture.state, request(case.new_id, Some(NEXT_TAG), true)).unwrap();
        preparation::prepare(fixture.state.clone(), draft.plan_id, |_| {})
    };
    let first = prepare().await;
    if competing_claim {
        let error = first.error.unwrap();
        assert!(error.starts_with("modChanges.installTargetClaimedWithManifests"));
        assert!(error.contains(OTHER_ID));
        assert_eq!(snapshots(), original);
        return;
    }
    assert_eq!(first.error, None);
    assert_eq!(snapshots(), original);
    execution::cancel(&fixture.state, &first.plan.unwrap().plan_id).unwrap();
    assert_eq!(snapshots(), original);

    if !has_current_manifest {
        let prepared = prepare().await;
        assert_eq!(prepared.error, None);
        let changes = take(&fixture, &prepared.plan.unwrap())
            .mutations
            .unwrap()
            .into_iter()
            .map(|owned| owned.mutation)
            .collect();
        let journal = fixture.state.config.mod_change_transactions_dir();
        let roots = TransactionRoots {
            game_root: fixture.game.clone(),
            data_root: root.parent().unwrap().to_path_buf(),
        };
        let error = super::prepare(&journal, &roots, changes)
            .unwrap()
            .apply_checked(
                || false,
                || Ok(()),
                || {
                    assert!(fixture.game.join(TARGET).is_file());
                    assert!(!fixture.game.join(INSTALLED).exists());
                    assert!(!root.join(format!("{}.toml", case.old_id)).exists());
                    assert_eq!(
                        archive::read_manifest(&root, framework_id).unwrap().files,
                        [CORE, OTHER_PLUGIN]
                    );
                    Err("injected before commit".into())
                },
                |_| {},
            )
            .unwrap_err();
        assert_eq!(error, "injected before commit");
        assert_eq!(snapshots(), original);
    }

    let outcome = prepare().await;
    assert_eq!(outcome.error, None);
    let plan = outcome.plan.unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready);
    assert!(
        plan.result
            .notices
            .iter()
            .any(|notice| { notice == "modChanges.manifestOverwrite.replaceInstalled" })
    );
    let mut session = take(&fixture, &plan);
    execution::commit(&fixture.state, &mut session, |_| {}).unwrap();
    assert!(!root.join(format!("{}.toml", case.old_id)).exists());
    assert!(!fixture.game.join(INSTALLED).exists());
    assert_eq!(
        fs::read(fixture.game.join(TARGET)).unwrap(),
        zip_dll(&payload, case.dll)
    );
    assert_eq!(fs::read(fixture.game.join(CORE)).unwrap(), PE);
    assert_eq!(
        fs::read(fixture.game.join(OTHER_PLUGIN)).unwrap(),
        b"unrelated plugin data"
    );
    let records = archive::read_manifests(&root);
    assert_eq!(records.len(), 2);
    let next = records
        .iter()
        .find(|record| record.repository_id == case.new_id)
        .unwrap();
    assert_eq!(next.release_tag, NEXT_TAG);
    assert_eq!(next.files, [TARGET]);
    let framework_after = records
        .iter()
        .find(|record| record.repository_id == framework_id)
        .unwrap();
    assert_eq!(framework_after.files, [CORE, OTHER_PLUGIN]);
    assert_eq!(framework_after.release_tag, framework.release_tag);
    assert_eq!(framework_after.installed_at, framework.installed_at);
    assert_eq!(framework_after.installed_dll_versions.len(), 1);
    assert_eq!(
        framework_after.installed_dll_versions[&mods::manifest_dll_key(CORE)],
        "5.4.23.5"
    );
}
