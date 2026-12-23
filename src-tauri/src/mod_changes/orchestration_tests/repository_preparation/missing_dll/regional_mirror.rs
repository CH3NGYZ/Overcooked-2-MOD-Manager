use super::*;

#[path = "regional_mirror/declared_replacement.rs"]
mod declared_replacement;
#[path = "regional_mirror/dependency.rs"]
mod dependency;
#[path = "regional_mirror/explicit_repository.rs"]
mod explicit_repository;
#[path = "regional_mirror/recovery_scope.rs"]
mod recovery_scope;
#[path = "regional_mirror/wloader.rs"]
mod wloader;

const GLOBAL_ID: &str = "608a4a22-c039-4a37-be2f-c6bea98d4ba3";
const CN_ID: &str = "8c5a97dc-48f9-49c4-a1b1-20bc6fe164ee";
const SOURCE_ID: &str = "repositories-arcade-fixture";
const ENTRY: &str = "ArcadeFixture/v2.0.0/Fixture.dll";
const DESTINATION: &str = "BepInEx/plugins/ArcadeFixture/v2.0.0/Fixture.dll";

struct RegionalFixture {
    fixture: Fixture,
    server: Server,
    zip_digest: String,
    old: archive::InstallManifest,
    binding: ModRepositoryBinding,
    target: &'static str,
}

fn regional_fixture(mut repo: ModRepositoryConfig) -> Fixture {
    // Count one GET per loopback asset, independent of bundled HEAD/range policies.
    let direct = PlanReference::Override(PlanOverride {
        release: Some(RouteOverride {
            route: Some(vec![PlanStep::Direct]),
            download_threads: Some(1),
            max_parallelism: Some(1),
            race: Some(false),
            ..Default::default()
        }),
        ..Default::default()
    });
    repo.network_plan = NetworkPlanSelection {
        mainland: Some(direct.clone()),
        international: Some(direct),
    };
    versioned_fixture(repo)
}

fn setup_mirrors() -> RegionalFixture {
    setup_sources(false)
}

fn setup_sources(same_region_different_lines: bool) -> RegionalFixture {
    setup_switch(same_region_different_lines, "BepInEx/plugins", DESTINATION)
}

fn setup_switch(
    same_region_different_lines: bool,
    install_target: &str,
    target: &'static str,
) -> RegionalFixture {
    let bytes = zip(&[(ENTRY, &mod_dll())]);
    let server = Server::new(vec![bytes.clone()], false);
    let mut global = repository(REPO, GUID, &[], vec![]);
    global.id = GLOBAL_ID.into();
    global.source_id = Some(SOURCE_ID.into());
    global.region = Some("global".into());
    global.username = "Fixture".into();
    global.channel = Channel::All;
    global.install_target = "BepInEx/plugins".into();
    let mut cn = repository(REPO, GUID, &["2.0.0"], vec![]);
    cn.id = CN_ID.into();
    cn.provider = Provider::Gitee;
    cn.source_id = Some(SOURCE_ID.into());
    cn.region = Some("cn".into());
    cn.username = "fixture".into();
    cn.channel = Channel::All;
    cn.install_target = install_target.into();
    cn.asset_rules[0].value = ASSET.into();
    let mut asset = served(&server, 0, ASSET, &bytes);
    // Keep the served ZIP's digest: re-packing the same DLL can change the timestamp.
    let zip_digest = asset.digest.take().unwrap();
    cn.cached_releases[0].assets = vec![asset];
    if same_region_different_lines {
        global.provider = Provider::Gitee;
        global.region = Some("cn".into());
        global.repository = "Fixture-Preview".into();
        global.relations.push(conflicts_with(false));
        cn.repository = "Fixture-Stable".into();
        cn.relations.push(conflicts_with(true));
    }
    let binding = ModRepositoryBinding::from_release(&cn, TAG).unwrap();
    let fixture = regional_fixture(cn);
    let service = &fixture.state.config;
    let mut config = service.load().unwrap();
    let url = config
        .data_provider
        .document("mods/mods-regional-fixture.toml");
    config.repository_sources.push(RepositorySource {
        id: SOURCE_ID.into(),
        nickname: "Arcade fixture".into(),
        nickname_i18n: BTreeMap::new(),
        note_i18n: BTreeMap::new(),
        url,
        region: None,
        builtin: true,
        parent_id: Some(crate::repository_sources::DEFAULT_INDEX_ID.into()),
        network_plan: Default::default(),
    });
    let mut old = archive::new_manifest(
        GLOBAL_ID,
        TAG,
        BTreeMap::new(),
        BTreeMap::new(),
        vec![DESTINATION.into()],
        vec![],
    );
    old.repository_binding = ModRepositoryBinding::from_release(&global, TAG);
    config.repositories.push(global);
    service
        .save_with_selection(&mut config, Some("cn"), None)
        .unwrap();
    crate::repository_sources::replacements::authorize_child_sources(
        &mut config,
        crate::repository_sources::DEFAULT_INDEX_ID,
        &[SOURCE_ID.into()],
        service.data_selection().1,
    );
    service.save(&config).unwrap();
    assert_eq!(config.region, "cn");
    let configured: Vec<_> = config
        .repositories
        .iter()
        .filter(|repo| repo.enabled)
        .collect();
    assert_eq!(configured.len(), 2);
    assert!(configured.iter().any(|repo| repo.id == GLOBAL_ID));
    assert!(configured.iter().any(|repo| repo.id == CN_ID));
    archive::write_manifest(&fixture.state.config.manifests_dir(), &old).unwrap();
    RegionalFixture {
        fixture,
        server,
        zip_digest,
        old,
        binding,
        target,
    }
}

fn conflicts_with(prerelease: bool) -> RepositoryRelation {
    RepositoryRelation {
        kind: RelationKind::Conflicts,
        guid: GUID.into(),
        map_id: None,
        filename: None,
        hash: None,
        version: String::new(),
        prerelease: Some(prerelease),
        location: None,
        optional: false,
        group: String::new(),
        install_by_default: false,
    }
}

impl RegionalFixture {
    fn manifest(&self, repository: &str) -> PathBuf {
        self.fixture
            .state
            .config
            .manifests_dir()
            .join(format!("{repository}.toml"))
    }

    fn fingerprints(&self) -> (Fingerprint, Fingerprint) {
        (
            Fingerprint::capture(&self.fixture.game).unwrap(),
            Fingerprint::capture(&self.fixture.state.config.manifests_dir()).unwrap(),
        )
    }

    fn disabled_dll(&self) -> PathBuf {
        self.fixture.game.join(mods::disabled_dll_file(DESTINATION))
    }

    fn change_old_manifest(&self) {
        let mut old = self.old.clone();
        old.files.push(OLD_RESOURCE.into());
        archive::write_manifest(&self.fixture.state.config.manifests_dir(), &old).unwrap();
    }

    fn replace_old_manifest_with_same_bytes(&self) {
        let manifest = self.manifest(GLOBAL_ID);
        let original = self.fixture.game.parent().unwrap().join("old-toml");
        let before = Fingerprint::capture(&manifest).unwrap();
        fs::rename(&manifest, &original).unwrap();
        write(&manifest, &fs::read(&original).unwrap());
        fs::set_permissions(&manifest, fs::metadata(&original).unwrap().permissions()).unwrap();
        assert_eq!(Fingerprint::capture(&manifest).unwrap(), before);
    }

    fn add_other_claim(&self) {
        archive::write_manifest(
            &self.fixture.state.config.manifests_dir(),
            &archive::InstallManifest {
                repository_id: "AnotherRepository".into(),
                repository_binding: None,
                ..self.old.clone()
            },
        )
        .unwrap();
    }

    fn install_previous_release(&mut self) -> Vec<u8> {
        let mut old_dll = PE.to_vec();
        old_dll.extend(mods::plugin_blob(GUID, REPO, "1.0.0"));
        self.old.release_tag = OLD_TAG.into();
        self.old.repository_binding.as_mut().unwrap().tag = OLD_TAG.into();
        archive::write_manifest(&self.fixture.state.config.manifests_dir(), &self.old).unwrap();
        write(&self.fixture.game.join(DESTINATION), &old_dll);
        old_dll
    }

    fn install_preview_release(&mut self) {
        const PREVIEW: &str = "v3.0.0-beta.1";
        let mut old_dll = PE.to_vec();
        old_dll.extend(mods::plugin_blob(GUID, REPO, "3.0.0-beta.1"));
        self.old.release_tag = PREVIEW.into();
        self.old.repository_binding.as_mut().unwrap().tag = PREVIEW.into();
        self.old.prerelease = true;
        self.old.relations = vec![conflicts_with(false)];
        archive::write_manifest(&self.fixture.state.config.manifests_dir(), &self.old).unwrap();
        write(&self.fixture.game.join(DESTINATION), &old_dll);
    }

    async fn prepare(
        &self,
        intent: Option<ManifestOverwriteIntent>,
    ) -> Result<PreparationOutcome, String> {
        let mut selection = request(CN_ID, Some(TAG), true);
        selection.roots[0].asset_name = Some(ASSET.into());
        selection.manifest_overwrite = intent;
        let plan = planning::create(&self.fixture.state, selection)?;
        assert!(!plan.prepared);
        Ok(preparation::prepare(self.fixture.state.clone(), plan.plan_id, |_| {}).await)
    }

    async fn offer(&self) -> ManifestOverwriteIntent {
        let before = self.fingerprints();
        let outcome = self.prepare(None).await.unwrap();
        assert_eq!(self.fingerprints(), before);
        self.checked_offer(outcome)
    }

    async fn ready_mirror(&self) -> ChangePlan {
        let before = self.fingerprints();
        let outcome = self.prepare(None).await.unwrap();
        assert!(
            outcome.manifest_overwrite.is_none(),
            "{:?}",
            outcome.manifest_overwrite
        );
        let ready = prepared_plan(outcome, TAG);
        assert!(ready.untracked_overwrites.is_empty());
        assert_eq!(self.fingerprints(), before);
        ready
    }

    fn checked_offer(&self, outcome: PreparationOutcome) -> ManifestOverwriteIntent {
        assert_eq!(outcome.progress.stage, PreparationStage::Failed);
        assert!(outcome.plan.is_none());
        assert!(outcome.error.is_some());
        let evidence = serde_json::to_value(&outcome).unwrap();
        let offer = outcome
            .manifest_overwrite
            .unwrap_or_else(|| panic!("a safe source switch must offer confirmation: {evidence}"));
        let switch = &evidence["manifestOverwrite"]["sourceSwitch"];
        assert_eq!(
            switch["previousSource"],
            serde_json::to_value(&self.old.repository_binding).unwrap()
        );
        assert_eq!(
            switch["nextSource"],
            serde_json::to_value(&self.binding).unwrap()
        );
        assert_eq!(switch["targetPath"], self.target);
        if self.fixture.game.join(DESTINATION).exists() {
            assert_eq!(switch["installedPath"], DESTINATION);
        } else if self.disabled_dll().exists() {
            assert_eq!(
                switch["installedPath"],
                mods::disabled_dll_file(DESTINATION)
            );
        } else {
            assert!(switch.get("installedPath").is_none());
        }
        assert_eq!(offer.repository_id, CN_ID);
        assert!(
            offer
                .manifest_path
                .replace('\\', "/")
                .ends_with(&format!("manifests/{GLOBAL_ID}.toml"))
        );
        assert_eq!(offer.recorded_paths, [DESTINATION]);
        assert!(!offer.fingerprint.is_empty());
        serde_json::from_value(serde_json::json!({
            "repositoryId": offer.repository_id,
            "fingerprint": offer.fingerprint,
        }))
        .unwrap()
    }

    fn assert_new_install(&self) {
        assert_eq!(
            fs::read(self.fixture.game.join(self.target)).unwrap(),
            mod_dll()
        );
        if self.target != DESTINATION {
            assert!(!self.fixture.game.join(DESTINATION).exists());
        }
        assert!(!self.disabled_dll().exists());
        self.assert_new_manifest();
    }

    fn assert_new_manifest(&self) {
        assert!(!self.manifest(GLOBAL_ID).exists());
        assert!(self.manifest(CN_ID).is_file());
        let manifests = archive::read_manifests(&self.fixture.state.config.manifests_dir());
        let [installed] = manifests.as_slice() else {
            panic!("expected exactly one migrated record: {manifests:?}");
        };
        assert_eq!(installed.repository_id, CN_ID);
        assert_eq!(installed.release_tag, TAG);
        assert_eq!(installed.repository_binding.as_ref(), Some(&self.binding));
        assert_eq!(
            installed
                .files
                .iter()
                .map(|path| mods::canonical_dll_name(path))
                .collect::<Vec<_>>(),
            [self.target]
        );
    }
}

#[tokio::test]
async fn regional_mirror_reinstall_with_only_the_old_manifest_uses_final_confirmation() {
    let test = setup_mirrors();
    let before = test.fingerprints();
    let canceled = test.ready_mirror().await;
    assert_eq!(test.server.request_count(), 1);
    execution::cancel(&test.fixture.state, &canceled.plan_id).unwrap();
    assert_eq!(
        execution::cancel(&test.fixture.state, &canceled.plan_id),
        Err("modChanges.planExpired".into())
    );
    assert_eq!(test.fingerprints(), before);

    let ready = test.ready_mirror().await;
    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

    test.assert_new_install();
    assert_eq!(test.server.request_count(), 2);
}

#[tokio::test]
async fn regional_mirror_can_switch_an_installed_release_without_manually_removing_the_dll() {
    let mut test = setup_mirrors();
    let old_dll = test.install_previous_release();
    let before = test.fingerprints();

    let ready = test.ready_mirror().await;
    execution::cancel(&test.fixture.state, &ready.plan_id).unwrap();
    assert_eq!(test.fingerprints(), before);
    assert_eq!(
        fs::read(test.fixture.game.join(DESTINATION)).unwrap(),
        old_dll
    );

    let ready = test.ready_mirror().await;
    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();
    test.assert_new_install();
}

#[tokio::test]
async fn regional_mirror_can_switch_from_preview_to_older_stable_in_the_same_region() {
    let mut test = setup_sources(true);
    test.install_preview_release();
    let before = test.fingerprints();

    let intent = test.offer().await;
    let ready = prepared_plan(test.prepare(Some(intent)).await.unwrap(), TAG);
    assert!(ready.untracked_overwrites.is_empty());
    assert_eq!(test.fingerprints(), before);
    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

    test.assert_new_install();
}

#[tokio::test]
async fn regional_mirror_preserves_a_disabled_same_version_dll() {
    let test = setup_mirrors();
    let disabled = test.disabled_dll();
    write(&disabled, &mod_dll());
    let before = test.fingerprints();
    let identity = crate::file_metadata::FileIdentity::capture(&disabled).unwrap();

    let ready = test.ready_mirror().await;
    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();
    assert_eq!(test.fingerprints().0, before.0);
    assert_eq!(
        crate::file_metadata::FileIdentity::capture(&disabled).unwrap(),
        identity
    );
    assert!(!test.fixture.game.join(DESTINATION).exists());
    test.assert_new_manifest();
}

#[tokio::test]
async fn regional_mirror_rechecks_old_dll_and_manifest_while_switching_directories() {
    const RELOCATED: &str = "BepInEx/plugins/Next/ArcadeFixture/v2.0.0/Fixture.dll";
    for race in [None, Some(DESTINATION), Some("manifest")] {
        let mut test = setup_switch(false, "BepInEx/plugins/Next", RELOCATED);
        let old_dll = test.install_previous_release();
        let before = test.fingerprints();
        let intent = test.offer().await;
        let ready = prepared_plan(test.prepare(Some(intent)).await.unwrap(), TAG);
        assert_eq!(test.fingerprints(), before);
        let mut session = take(&test.fixture, &ready);
        let old_target = test.fixture.game.join(DESTINATION);
        let new_target = test.fixture.game.join(RELOCATED);
        let old_manifest = test.manifest(GLOBAL_ID);
        let original_record = Fingerprint::capture(&old_manifest).unwrap();
        let new_manifest = test.manifest(CN_ID);
        let new_relative = format!("manifests/{CN_ID}.toml");
        let staged_record = session
            .mutations
            .as_ref()
            .unwrap()
            .iter()
            .find_map(|owned| match &owned.mutation {
                Mutation::File(change) if change.target.relative == new_relative => change
                    .source
                    .as_ref()
                    .map(|source| source.fingerprint.clone()),
                _ => None,
            })
            .unwrap();
        let mut intervened = None;
        let replacement_at = race.map(|path| {
            if path == "manifest" {
                &old_manifest
            } else {
                &old_target
            }
        });
        let result = execution::commit(&test.fixture.state, &mut session, |progress| {
            assert!(
                progress
                    .items
                    .iter()
                    .all(|item| item.stage != Stage::RolledBack)
            );
            let Some(path) = replacement_at else { return };
            if intervened.is_none()
                && progress
                    .items
                    .iter()
                    .any(|item| item.stage == Stage::Applying)
            {
                assert_eq!(test.fingerprints(), before);
                let old = test
                    .fixture
                    .game
                    .parent()
                    .unwrap()
                    .join("untouched-original");
                fs::rename(path, &old).unwrap();
                write(path, &fs::read(&old).unwrap());
                fs::set_permissions(path, fs::metadata(&old).unwrap().permissions()).unwrap();
                intervened = crate::file_metadata::FileIdentity::capture(path).unwrap();
            }
        });
        if let Some(path) = replacement_at {
            assert!(intervened.is_some(), "race was not reached: {race:?}");
            assert_eq!(
                result.unwrap_err(),
                crate::file_check::report(
                    "modChanges.verifyInstallTarget",
                    path,
                    crate::file_check::CONTENT,
                )
            );
            assert_eq!(
                crate::file_metadata::FileIdentity::capture(path).unwrap(),
                intervened
            );
            if race == Some("manifest") {
                // The old manifest is removed last, so its identity failure leaves the new install.
                assert!(!old_target.exists());
                assert_eq!(fs::read(&new_target).unwrap(), mod_dll());
                assert_eq!(Fingerprint::capture(&new_manifest).unwrap(), staged_record);
                assert_eq!(
                    Fingerprint::capture(&old_manifest).unwrap(),
                    original_record
                );
            } else {
                assert_eq!(fs::read(&old_target).unwrap(), old_dll);
                assert!(!new_target.exists() && !new_manifest.exists());
                assert_eq!(test.fingerprints(), before);
            }
            assert_no_recovery(&test.fixture);
        } else {
            result.unwrap();
            test.assert_new_install();
        }
    }
}

#[tokio::test]
async fn regional_mirror_does_not_offer_overwrite_for_unproven_or_competing_claims() {
    for obstacle in [
        "unrecognized enabled file",
        "unrecognized disabled file",
        "third-party claim",
        "different source leaf",
        "different owner",
    ] {
        let mut test = setup_mirrors();
        match obstacle {
            "unrecognized enabled file" => {
                write(&test.fixture.game.join(DESTINATION), b"external file")
            }
            "unrecognized disabled file" => write(&test.disabled_dll(), b"external disabled file"),
            "third-party claim" => test.add_other_claim(),
            "different source leaf" => {
                let mut config = test.fixture.state.config.load().unwrap();
                let mut other_source = config
                    .repository_sources
                    .iter()
                    .find(|source| source.id == SOURCE_ID)
                    .unwrap()
                    .clone();
                other_source.id = "other-fixture".into();
                config
                    .repositories
                    .iter_mut()
                    .find(|repo| repo.id == GLOBAL_ID)
                    .unwrap()
                    .source_id = Some(other_source.id.clone());
                config.repository_sources.push(other_source);
                test.fixture.state.config.save(&config).unwrap();
            }
            "different owner" => {
                test.old.repository_binding.as_mut().unwrap().owner = "UnrelatedOwner".into();
                archive::write_manifest(&test.fixture.state.config.manifests_dir(), &test.old)
                    .unwrap();
            }
            _ => unreachable!(),
        }
        let before = test.fingerprints();
        if let Ok(outcome) = test.prepare(None).await {
            assert_eq!(
                outcome.progress.stage,
                PreparationStage::Failed,
                "{obstacle}"
            );
            assert!(outcome.plan.is_none(), "{obstacle}");
            assert!(outcome.manifest_overwrite.is_none(), "{obstacle}");
        }
        assert_eq!(test.fingerprints(), before, "{obstacle}");
    }
}

#[tokio::test]
async fn regional_mirror_confirmation_rechecks_the_old_manifest_and_vacant_paths() {
    for changed in [
        "enabled DLL",
        "disabled DLL",
        "restored enabled DLL",
        "third-party claim",
        "changed TOML",
        "replacement TOML",
    ] {
        let test = setup_mirrors();
        let ready = test.ready_mirror().await;
        let mut session = take(&test.fixture, &ready);
        match changed {
            "enabled DLL" => write(&test.fixture.game.join(DESTINATION), b"external file"),
            "disabled DLL" => write(&test.disabled_dll(), b"external disabled file"),
            "restored enabled DLL" => write(&test.fixture.game.join(DESTINATION), &mod_dll()),
            "third-party claim" => test.add_other_claim(),
            "changed TOML" => test.change_old_manifest(),
            "replacement TOML" => test.replace_old_manifest_with_same_bytes(),
            _ => unreachable!(),
        }
        let before = test.fingerprints();

        execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap_err();

        assert_eq!(test.fingerprints(), before, "{changed}");
        assert!(test.manifest(GLOBAL_ID).is_file(), "{changed}");
        assert!(!test.manifest(CN_ID).exists(), "{changed}");
    }
}

#[tokio::test]
async fn regional_mirror_keeps_live_writes_if_a_disabled_dll_reappears_afterward() {
    let test = setup_mirrors();
    let ready = test.ready_mirror().await;
    let mut session = take(&test.fixture, &ready);
    let old = test.manifest(GLOBAL_ID);
    let new = test.manifest(CN_ID);
    let target = test.fixture.game.join(DESTINATION);
    let restored = test.disabled_dll();
    let snapshot = || live_fingerprints([&old, &new, &target, &restored]);
    let mut observed = None;

    let result = execution::commit(&test.fixture.state, &mut session, |progress| {
        assert!(
            progress
                .items
                .iter()
                .all(|item| item.stage != Stage::RolledBack)
        );
        if observed.is_none()
            && progress
                .items
                .iter()
                .any(|item| item.stage == Stage::Processed)
        {
            test.assert_new_install();
            write(&restored, b"external disabled DLL");
            observed = Some(snapshot());
        }
    });

    assert_eq!(
        result.unwrap_err(),
        crate::locale_tag::with_params(
            "modChanges.installTargetVerificationChanged",
            &[("path", &mods::disabled_dll_file(DESTINATION))],
        ),
    );
    assert_eq!(
        snapshot(),
        observed.expect("expected completed live writes")
    );
    assert_no_recovery(&test.fixture);
}
