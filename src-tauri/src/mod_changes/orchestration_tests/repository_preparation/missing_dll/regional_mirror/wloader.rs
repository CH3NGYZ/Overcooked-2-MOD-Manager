use super::*;
use crate::{file_metadata::FileIdentity, mods::plugin_target::RUNTIME_WLOADER_GUID};
use std::collections::BTreeSet;

const SOURCE: &str = "repositories-guojia99";
const VERSION: &str = "4.2.1";
const GLOBAL_TAG: &str = "v4.2.1";
const ZIP: &str = "OC2DIYLevelRuntimeWLoader_v4.2.1_fixture.zip";
const GLOBAL_ZIP: &str = "Web._v4.2.1_fixture.zip";
const CORE: &str = "OC2DIYLevelRuntimeWLoader/Loader.dll";
const HELPER: &str = "OC2DIYLevelRuntimeWLoader/debugLog.dll";
const RENAMED_HELPER: &str = "OC2DIYLevelRuntimeWLoader/renamed-debug.dll";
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

enum InstalledLayout {
    Enabled,
    DisabledCore,
    ManifestOnly,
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
        Self::with_helper(china, HELPER)
    }

    fn with_helper(china: bool, incoming_helper: &str) -> Self {
        Self::installed(china, incoming_helper, InstalledLayout::Enabled)
    }

    fn installed(china: bool, incoming_helper: &str, layout: InstalledLayout) -> Self {
        let mut loader = PE.to_vec();
        loader.extend(mods::plugin_blob(
            RUNTIME_WLOADER_GUID,
            "Web Runtime",
            VERSION,
        ));
        let mut helper = PE.to_vec();
        helper.extend(mods::plugin_blob(HELPER_GUID, "Debug Log", VERSION));
        let padding = vec![b'x'; 150_000];
        let core_member = game_path(CORE);
        let helper_member = game_path(incoming_helper);
        let resource_member = game_path(RESOURCE);
        let entries = [
            (core_member.as_str(), loader.as_slice()),
            (helper_member.as_str(), helper.as_slice()),
            (resource_member.as_str(), padding.as_slice()),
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
        let fixture = regional_fixture(repository);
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
            // Keep the manifest's logical name, but create the initial on-disk
            // layout before taking any inventory snapshots.
            match layout {
                InstalledLayout::ManifestOnly => {
                    fs::create_dir_all(fixture.game.join(path).parent().unwrap()).unwrap();
                }
                InstalledLayout::DisabledCore if path == &core_member => {
                    write(&fixture.game.join(mods::disabled_dll_file(path)), contents);
                }
                _ => write(&fixture.game.join(path), contents),
            }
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

    fn plan_switch(&self) -> ChangePlan {
        let mut selection = request(self.next_id, Some(&self.next.tag), true);
        selection.roots[0].asset_name = Some(self.asset.into());
        planning::create(&self.fixture.state, selection).unwrap()
    }

    async fn prepare(&self) -> PreparationOutcome {
        let plan = self.plan_switch();
        preparation::prepare(self.fixture.state.clone(), plan.plan_id, |_| {}).await
    }

    async fn ready_switch(&self) -> ChangePlan {
        let before = self.snapshot();
        let outcome = self.prepare().await;
        assert!(
            outcome.manifest_overwrite.is_none(),
            "{:?}",
            outcome.manifest_overwrite
        );
        assert_eq!(self.server.request_count(), self.part_count);
        let ready = prepared_plan(outcome, &self.next.tag);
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
        assert!(
            crate::recycle_bin::list(&self.fixture.state.config.mod_recycle_bin_dir())
                .unwrap()
                .is_empty()
        );
    }
}

#[path = "wloader/unrecorded.rs"]
mod unrecorded;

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

        let ready = test.ready_switch().await;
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
async fn wloader_mirror_recycles_a_manifest_owned_companion_when_it_moves_directories() {
    assert_wloader_relocation("debugLog.dll", false).await;
}

#[tokio::test]
async fn wloader_mirror_recycles_a_renamed_companion_and_its_proven_package() {
    assert_wloader_relocation(RENAMED_HELPER, false).await;
}

#[tokio::test]
async fn wloader_mirror_recycles_only_the_relocated_dll_when_a_resource_is_unproven() {
    assert_wloader_relocation(RENAMED_HELPER, true).await;
}

async fn assert_wloader_relocation(incoming_helper: &str, unknown_resource: bool) {
    let test = WLoaderFixture::with_helper(true, incoming_helper);
    let destination = game_path(incoming_helper);
    let mut old = test.old.clone();
    let retired_resource = game_path("OC2DIYLevelRuntimeWLoader/commonW-retired");
    let previous_resource = test.fixture.game.join(game_path(RESOURCE));
    write(&previous_resource, b"previous bundle bytes");
    write(
        &test.fixture.game.join(&retired_resource),
        b"retired bundle bytes",
    );
    old.files.push(retired_resource.clone());
    if unknown_resource {
        old.files
            .push(game_path("OC2DIYLevelRuntimeWLoader/missing-resource"));
    }
    test.write_old(&old);
    let user_resource = test
        .fixture
        .game
        .join(game_path("OC2DIYLevelRuntimeWLoader/user.txt"));
    write(&user_resource, b"user data");
    let recycle = test.fixture.state.config.mod_recycle_bin_dir();
    let ready = test.ready_switch().await;
    assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

    assert!(!test.fixture.game.join(game_path(HELPER)).exists());
    assert_eq!(
        fs::read(test.fixture.game.join(&destination)).unwrap(),
        test.files[1].1
    );
    assert_eq!(fs::read(&previous_resource).unwrap(), test.files[2].1);
    assert_eq!(
        test.fixture.game.join(&retired_resource).exists(),
        unknown_resource
    );
    assert_eq!(fs::read(user_resource).unwrap(), b"user data");
    let manifests_dir = test.fixture.state.config.manifests_dir();
    let manifests = archive::read_manifests(&manifests_dir);
    let [installed] = manifests.as_slice() else {
        panic!("expected exactly one replacement manifest: {manifests:?}");
    };
    assert_eq!(installed.repository_binding.as_ref(), Some(&test.next));
    assert!(installed.files.contains(&destination));
    assert!(!installed.files.contains(&game_path(HELPER)));

    let entries = crate::recycle_bin::list(&recycle).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("expected exactly one recycled companion: {entries:?}");
    };
    let mut expected = BTreeMap::from([(game_path(HELPER), test.files[1].1.clone())]);
    if !unknown_resource {
        expected.insert(game_path(CORE), test.files[0].1.clone());
        expected.insert(game_path(RESOURCE), b"previous bundle bytes".to_vec());
        expected.insert(retired_resource, b"retired bundle bytes".to_vec());
    }
    assert_eq!(
        entry.files.iter().collect::<BTreeSet<_>>(),
        expected.keys().collect()
    );
    assert_eq!(entry.package_id.as_deref(), Some(GLOBAL_ID));
    assert_eq!(entry.release_tag.as_deref(), Some(GLOBAL_TAG));
    let records =
        crate::recycle_bin::verified_payload_records(&recycle, &test.fixture.game, |_| true)
            .unwrap();
    let recycled = records[0]
        .files
        .iter()
        .map(|file| (file.relative.clone(), fs::read(&file.path).unwrap()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(recycled, expected);
}

#[tokio::test]
async fn wloader_split_mirror_can_recover_an_install_with_only_the_old_manifest_left() {
    let test = WLoaderFixture::installed(true, HELPER, InstalledLayout::ManifestOnly);
    for (path, _) in &test.files {
        assert!(!test.fixture.game.join(path).exists());
    }

    let ready = test.ready_switch().await;
    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

    for (path, contents) in &test.files {
        assert_eq!(&fs::read(test.fixture.game.join(path)).unwrap(), contents);
    }
    test.assert_manifest();
}

#[tokio::test]
async fn wloader_split_mirror_preserves_a_disabled_core_dll() {
    let test = WLoaderFixture::installed(true, HELPER, InstalledLayout::DisabledCore);
    let core = game_path(CORE);
    let disabled = mods::disabled_dll_file(&core);
    let physical = test.fixture.game.join(&disabled);
    let before = test.snapshot();
    let identity = FileIdentity::capture(&physical).unwrap().unwrap();

    let ready = test.ready_switch().await;
    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

    assert_eq!(test.snapshot().0, before.0);
    assert_eq!(FileIdentity::capture(&physical).unwrap(), Some(identity));
    assert!(!test.fixture.game.join(core).exists());
    test.assert_manifest();
}

#[tokio::test]
async fn wloader_split_mirror_can_restore_or_replace_an_owned_resource() {
    for modified in [false, true] {
        let test = WLoaderFixture::new(true);
        let resource = test.fixture.game.join(game_path(RESOURCE));
        if modified {
            write(&resource, b"edited locally");
        } else {
            fs::remove_file(resource).unwrap();
        }
        let ready = test.ready_switch().await;
        let mut session = take(&test.fixture, &ready);
        execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();
        for (path, contents) in &test.files {
            assert_eq!(&fs::read(test.fixture.game.join(path)).unwrap(), contents);
        }
        test.assert_manifest();
    }
}

#[tokio::test]
async fn wloader_split_mirror_cannot_adopt_an_unclaimed_incoming_path() {
    let test = WLoaderFixture::new(true);
    let mut old = test.old.clone();
    old.files.retain(|path| path != &game_path(RESOURCE));
    test.write_old(&old);
    let before = test.snapshot();

    let outcome = test.prepare().await;
    assert_eq!(outcome.progress.stage, PreparationStage::Failed);
    assert!(outcome.plan.is_none());
    assert!(outcome.manifest_overwrite.is_none());
    assert_eq!(test.server.request_count(), test.part_count);
    assert_eq!(test.snapshot(), before);
}

#[tokio::test]
async fn wloader_gitcode_to_github_same_card_reclaims_the_same_manifest_and_path() {
    let mut test = WLoaderFixture::new(false);
    let state = &test.fixture.state;
    let mut config = state.config.load().unwrap();
    let previous = config
        .repositories
        .iter_mut()
        .find(|repo| repo.id == test.old.repository_id)
        .unwrap();
    previous.provider = Provider::Gitcode;
    previous.username = "CH3NGYZ".into();
    previous.repository_group = Some("wloader-three-way".into());
    previous.cross_region_for = Some("cn".into());
    let target = config
        .repositories
        .iter_mut()
        .find(|repo| repo.id == test.next_id)
        .unwrap();
    target.repository_group = Some("wloader-three-way".into());
    target.cross_region_for = Some("cn".into());
    let mut gitee = wloader_repository(true);
    gitee.id = "wloader-gitee-extra".into();
    gitee.repository_group = Some("wloader-three-way".into());
    gitee.cross_region_for = Some("cn".into());
    config.repositories.push(gitee);
    let mut consumer = repository(
        "WLoaderConsumer",
        "fixture.wloader-consumer",
        &["1.0.0"],
        vec![requires(RUNTIME_WLOADER_GUID, ">=4.2.0,<5")],
    );
    consumer.install_target = "BepInEx/plugins".into();
    config.repositories.push(consumer);
    let binding = test.old.repository_binding.as_mut().unwrap();
    binding.provider = Provider::Gitcode;
    binding.owner = "CH3NGYZ".into();
    state
        .config
        .save_with_selection(&mut config, Some("global"), None)
        .unwrap();
    test.write_old(&test.old);
    install(
        &test.fixture,
        "WLoaderConsumer",
        "fixture.wloader-consumer",
        "1.0.0",
        true,
    );
    let plan = test.plan_switch();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    let outcome = preparation::prepare(state.clone(), plan.plan_id, |_| {}).await;
    assert!(
        outcome.manifest_overwrite.is_none(),
        "{:?}",
        outcome.manifest_overwrite
    );
    let ready = prepared_plan(outcome, &test.next.tag);
    let mut session = take(&test.fixture, &ready);
    execution::commit(state, &mut session, |_| {}).unwrap();

    assert_eq!(test.server.request_count(), test.part_count);
    let manifests = archive::read_manifests(&state.config.manifests_dir());
    assert_eq!(manifests.len(), 2, "{manifests:?}");
    let installed = manifests
        .iter()
        .find(|manifest| manifest.repository_id == test.next_id)
        .unwrap();
    assert_eq!(installed.repository_binding.as_ref(), Some(&test.next));
    assert_eq!(
        installed.files.iter().cloned().collect::<BTreeSet<_>>(),
        test.old.files.iter().cloned().collect()
    );
    assert!(manifests.iter().any(|manifest| {
        manifest.repository_id == "WLoaderConsumer" && manifest.release_tag == "v1.0.0"
    }));
    assert_eq!(
        fs::read(test.fixture.game.join(game_path(CORE))).unwrap(),
        test.files[0].1
    );
}
