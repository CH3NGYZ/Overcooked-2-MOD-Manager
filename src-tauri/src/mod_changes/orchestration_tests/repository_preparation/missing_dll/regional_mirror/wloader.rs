use super::*;
use crate::{file_metadata::FileIdentity, mods::plugin_target::RUNTIME_WLOADER_GUID};

const SOURCE: &str = "repositories-guojia99";
const VERSION: &str = "4.2.1";
const GLOBAL_TAG: &str = "v4.2.1";
const ZIP: &str = "OC2DIYLevelRuntimeWLoader_v4.2.1_fixture.zip";
const GLOBAL_ZIP: &str = "Web._v4.2.1_fixture.zip";
const CORE: &str = "OC2DIYLevelRuntimeWLoader/Loader.dll";
const HELPER: &str = "OC2DIYLevelRuntimeWLoader/debugLog.dll";
const RESOURCE: &str = "OC2DIYLevelRuntimeWLoader/commonW1";
const HELPER_GUID: &str = "oc2.oc2diylevel.debuglog";

fn game_path(entry: &str) -> String {
    format!("BepInEx/plugins/{entry}")
}

fn wloader_repository(china: bool) -> ModRepositoryConfig {
    let mut repo = repository(
        "OC2DIYLevelRuntimeWLoader",
        RUNTIME_WLOADER_GUID,
        &[VERSION],
        vec![],
    );
    let (id, provider, owner, name, region) = if china {
        (
            CN_ID,
            Provider::Gitee,
            "ch3ngyz",
            "Overcooked-2-DIYLevel-Runtime-WLoader",
            "cn",
        )
    } else {
        (
            GLOBAL_ID,
            Provider::Github,
            "guojia99",
            "OC2DIYLevelRuntimeWLoader",
            "global",
        )
    };
    repo.id = id.into();
    repo.provider = provider;
    repo.username = owner.into();
    repo.repository = name.into();
    repo.region = Some(region.into());
    repo.source_id = Some(SOURCE.into());
    repo.channel = Channel::All;
    repo.install_target = "BepInEx/plugins".into();
    repo.local_original_filename = "Loader.dll".into();
    repo.bundled_plugin_guids = vec![HELPER_GUID.into()];
    repo
}

struct WLoaderFixture {
    fixture: Fixture,
    server: Server,
    files: [(String, Vec<u8>); 3],
    old: archive::InstallManifest,
    next: ModRepositoryBinding,
    next_id: &'static str,
    asset: &'static str,
    part_count: usize,
}

impl WLoaderFixture {
    fn new(china: bool) -> Self {
        let mut loader = PE.to_vec();
        loader.extend(mods::plugin_blob(
            RUNTIME_WLOADER_GUID,
            "Web Runtime",
            VERSION,
        ));
        let mut helper = PE.to_vec();
        helper.extend(mods::plugin_blob(HELPER_GUID, "Debug Log", VERSION));
        let padding = vec![b'x'; 150_000];
        let entries = [
            (CORE, loader.as_slice()),
            (HELPER, helper.as_slice()),
            (RESOURCE, padding.as_slice()),
        ];
        let (next_id, tag, asset, region, old_id, old_tag) = if china {
            (CN_ID, VERSION, ZIP, "cn", GLOBAL_ID, GLOBAL_TAG)
        } else {
            (GLOBAL_ID, GLOBAL_TAG, GLOBAL_ZIP, "global", CN_ID, VERSION)
        };
        let (names, parts) = if china {
            let stem = ZIP.strip_suffix(".zip").unwrap();
            (
                vec![format!("{stem}.z01"), format!("{stem}.z02"), ZIP.into()],
                split_zip_parts(&entries),
            )
        } else {
            (vec![GLOBAL_ZIP.into()], vec![zip(&entries)])
        };
        let part_count = parts.len();
        let server = Server::new(parts.clone(), false);
        let files = [
            (game_path(CORE), loader),
            (game_path(HELPER), helper),
            (game_path(RESOURCE), padding),
        ];
        let mut repository = wloader_repository(china);
        repository.asset_rules[0].value = asset.into();
        repository.cached_releases[0].tag_name = tag.into();
        repository.cached_releases[0].assets = names
            .iter()
            .zip(&parts)
            .enumerate()
            .rev()
            .map(|(index, (name, contents))| served(&server, index, name, contents))
            .collect();
        let next = ModRepositoryBinding::from_release(&repository, tag).unwrap();
        let fixture = versioned_fixture(repository);
        let service = &fixture.state.config;
        let mut config = service.load().unwrap();
        service
            .save_with_selection(&mut config, Some(region), None)
            .unwrap();
        config.repositories.push(wloader_repository(!china));
        config
            .repository_sources
            .retain(|source| source.id != SOURCE);
        config.repository_sources.push(RepositorySource {
            id: SOURCE.into(),
            nickname: "嘉吖".into(),
            nickname_i18n: BTreeMap::new(),
            note_i18n: BTreeMap::new(),
            url: config.data_provider.document("mods/mods-guojia99.toml"),
            region: None,
            builtin: true,
            parent_id: Some(crate::repository_sources::DEFAULT_INDEX_ID.into()),
            network_plan: Default::default(),
        });
        crate::repository_sources::replacements::authorize_child_sources(
            &mut config,
            crate::repository_sources::DEFAULT_INDEX_ID,
            &[SOURCE.into()],
            service.data_selection().1,
        );
        service.save(&config).unwrap();
        let mut old = archive::new_manifest(
            old_id,
            old_tag,
            BTreeMap::new(),
            BTreeMap::new(),
            files.iter().map(|(path, _)| path.clone()).collect(),
            vec![],
        );
        old.repository_binding =
            ModRepositoryBinding::from_release(&wloader_repository(!china), old_tag);
        for (path, contents) in &files {
            write(&fixture.game.join(path), contents);
        }
        let test = Self {
            fixture,
            server,
            files,
            old,
            next,
            next_id,
            asset,
            part_count,
        };
        test.write_old(&test.old);
        test
    }

    fn write_old(&self, old: &archive::InstallManifest) {
        archive::write_manifest(&self.fixture.state.config.manifests_dir(), old).unwrap();
    }

    fn snapshot(&self) -> (Fingerprint, Fingerprint) {
        (
            Fingerprint::capture(&self.fixture.game).unwrap(),
            Fingerprint::capture(&self.fixture.state.config.manifests_dir()).unwrap(),
        )
    }

    async fn prepare(
        &self,
        manifest_overwrite: Option<ManifestOverwriteIntent>,
    ) -> PreparationOutcome {
        let mut selection = request(self.next_id, Some(&self.next.tag), true);
        selection.roots[0].asset_name = Some(self.asset.into());
        selection.manifest_overwrite = manifest_overwrite;
        let plan = planning::create(&self.fixture.state, selection).unwrap();
        preparation::prepare(self.fixture.state.clone(), plan.plan_id, |_| {}).await
    }

    async fn confirm_switch(&self, installed: Option<&str>) -> ChangePlan {
        let before = self.snapshot();
        let blocked = self.prepare(None).await;
        assert_eq!(blocked.progress.stage, PreparationStage::Failed);
        let evidence = serde_json::to_value(&blocked).unwrap();
        let offer = blocked
            .manifest_overwrite
            .unwrap_or_else(|| panic!("{evidence}"));
        let switch = offer.source_switch.unwrap();
        assert_eq!(
            Some(&switch.previous_source),
            self.old.repository_binding.as_ref()
        );
        assert_eq!(switch.next_source, self.next);
        assert_eq!(switch.installed_path.as_deref(), installed);
        assert_eq!(self.server.request_count(), self.part_count);
        assert_eq!(self.snapshot(), before);

        let accepted = self
            .prepare(Some(ManifestOverwriteIntent {
                repository_id: offer.repository_id,
                fingerprint: offer.fingerprint,
            }))
            .await;
        let ready = prepared_plan(accepted, &self.next.tag);
        assert!(ready.untracked_overwrites.is_empty());
        assert_eq!(self.snapshot(), before);
        ready
    }

    fn assert_manifest(&self) {
        assert_eq!(self.server.request_count(), self.part_count);
        let manifests = archive::read_manifests(&self.fixture.state.config.manifests_dir());
        let [installed] = manifests.as_slice() else {
            panic!("expected exactly one migrated manifest: {manifests:?}");
        };
        assert_eq!(installed.repository_id, self.next_id);
        assert_eq!(installed.repository_binding.as_ref(), Some(&self.next));
        assert_eq!(
            installed
                .files
                .iter()
                .map(|path| mods::canonical_dll_name(path))
                .collect::<std::collections::BTreeSet<_>>(),
            self.old.files.iter().cloned().collect()
        );
    }
}

#[tokio::test]
async fn wloader_mirrors_move_only_the_manifest_in_both_directions() {
    for china in [true, false] {
        let test = WLoaderFixture::new(china);
        let before = test.snapshot();
        let identities = test.files.each_ref().map(|(path, _)| {
            FileIdentity::capture(&test.fixture.game.join(path))
                .unwrap()
                .unwrap()
        });

        let ready = test.confirm_switch(Some(&game_path(CORE))).await;
        let mut session = take(&test.fixture, &ready);
        execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

        assert_eq!(test.snapshot().0, before.0);
        for ((path, contents), saved_identity) in test.files.iter().zip(identities) {
            let path = test.fixture.game.join(path);
            assert_eq!(&fs::read(&path).unwrap(), contents);
            assert_eq!(FileIdentity::capture(&path).unwrap(), Some(saved_identity));
        }
        test.assert_manifest();
    }
}

#[tokio::test]
async fn wloader_split_mirror_can_recover_an_install_with_only_the_old_manifest_left() {
    let test = WLoaderFixture::new(true);
    for (path, _) in &test.files {
        fs::remove_file(test.fixture.game.join(path)).unwrap();
    }

    let ready = test.confirm_switch(None).await;
    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

    for (path, contents) in &test.files {
        assert_eq!(&fs::read(test.fixture.game.join(path)).unwrap(), contents);
    }
    test.assert_manifest();
}

#[tokio::test]
async fn wloader_split_mirror_preserves_a_disabled_core_dll() {
    let test = WLoaderFixture::new(true);
    let core = game_path(CORE);
    let disabled = mods::disabled_dll_file(&core);
    let physical = test.fixture.game.join(&disabled);
    fs::rename(test.fixture.game.join(&core), &physical).unwrap();
    let before = test.snapshot();
    let identity = FileIdentity::capture(&physical).unwrap().unwrap();

    let ready = test.confirm_switch(Some(&disabled)).await;
    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

    assert_eq!(test.snapshot().0, before.0);
    assert_eq!(FileIdentity::capture(&physical).unwrap(), Some(identity));
    assert!(!test.fixture.game.join(core).exists());
    test.assert_manifest();
}

#[tokio::test]
async fn wloader_split_mirror_does_not_offer_a_switch_without_every_claim_and_file() {
    for obstacle in ["missing claim", "missing file", "modified file"] {
        let test = WLoaderFixture::new(true);
        let resource = game_path(RESOURCE);
        match obstacle {
            "missing claim" => {
                let mut old = test.old.clone();
                old.files.retain(|path| path != &resource);
                test.write_old(&old);
            }
            "missing file" => fs::remove_file(test.fixture.game.join(&resource)).unwrap(),
            "modified file" => write(&test.fixture.game.join(&resource), b"edited locally"),
            _ => unreachable!(),
        }
        let before = test.snapshot();

        let outcome = test.prepare(None).await;
        assert_eq!(
            outcome.progress.stage,
            PreparationStage::Failed,
            "{obstacle}"
        );
        assert!(outcome.plan.is_none(), "{obstacle}");
        assert!(outcome.manifest_overwrite.is_none(), "{obstacle}");
        assert_eq!(test.server.request_count(), 3, "{obstacle}");
        assert_eq!(test.snapshot(), before, "{obstacle}");
    }
}
