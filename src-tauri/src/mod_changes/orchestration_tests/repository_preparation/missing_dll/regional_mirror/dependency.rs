use super::*;
use crate::mod_changes::orchestration_tests::live_game_info;
use std::collections::BTreeSet;

const MAP: &str = "RegionalDependencyMap";
const AUTHOR: &str = "Regional Fixture";
const PRIMARY: &str = "RegionalFixture/Fixture.dll";
const COMPANION: &str = "RegionalFixture/Companion.dll";
const COMPANION_GUID: &str = "com.example.preparation.companion";
const RESOURCE: &str = "RegionalFixture/asset.dat";
const OLD_ONLY: &str = "RegionalFixture/old-only.dat";
const UNRELATED: &str = "RegionalFixture/user.txt";
const PLUGINS: &str = "BepInEx/plugins";

fn regional_repo(china: bool) -> ModRepositoryConfig {
    let mut repo = repository(REPO, GUID, &["1.0.0", "2.0.0"], vec![]);
    let (id, provider, region, owner, endpoint) = if china {
        (CN_ID, Provider::Gitee, "cn", "FixtureMirror", "Mirror")
    } else {
        (
            GLOBAL_ID,
            Provider::Github,
            "global",
            "FixtureAuthor",
            "Original",
        )
    };
    repo.id = id.into();
    repo.provider = provider;
    repo.region = Some(region.into());
    repo.username = owner.into();
    repo.repository = endpoint.into();
    repo.source_id = Some(crate::repository_sources::DEFAULT_INDEX_ID.into());
    repo.install_target = PLUGINS.into();
    repo.channel = Channel::All;
    repo.local_original_filename = DLL.into();
    repo.bundled_plugin_guids = vec![COMPANION_GUID.into()];
    repo.asset_rules[0].value = ASSET.into();
    repo
}

struct RegionalDependency {
    fixture: Fixture,
    server: Server,
    incoming: ModRepositoryBinding,
    incoming_id: &'static str,
    old_id: &'static str,
    map_path: PathBuf,
    request: PlanRequest,
}

// Build the installed state directly. Planning should see a settled tree,
// including a manifest whose primary is disabled or no longer on disk.
#[derive(Clone, Copy)]
enum InstalledDlls {
    Enabled,
    PrimaryDisabled,
    ResourcesOnly,
    Relocated(&'static str),
}

impl RegionalDependency {
    fn new(china: bool, requirement: &str) -> Self {
        Self::with_dlls(china, requirement, InstalledDlls::Enabled)
    }

    fn with_dlls(china: bool, requirement: &str, installed: InstalledDlls) -> Self {
        let region = if china { "cn" } else { "global" };
        let (incoming_id, old_id) = if china {
            (CN_ID, GLOBAL_ID)
        } else {
            (GLOBAL_ID, CN_ID)
        };
        let mut companion = PE.to_vec();
        companion.extend(mods::plugin_blob(
            COMPANION_GUID,
            "Regional Companion",
            "1.0.0",
        ));
        let bytes = zip(&[
            (PRIMARY, &mod_dll()),
            (COMPANION, &companion),
            (RESOURCE, b"new resource"),
        ]);
        let server = Server::new(vec![bytes.clone()], false);
        let mut incoming = regional_repo(china);
        incoming.cached_releases[1].assets = vec![served(&server, 0, ASSET, &bytes)];
        let binding = ModRepositoryBinding::from_release(&incoming, TAG).unwrap();
        let fixture = regional_fixture(incoming);
        let mut config = fixture.state.config.load().unwrap();
        let old_repo = regional_repo(!china);
        config.repositories.push(old_repo.clone());
        let mut map: MapRepositoryConfig = serde_json::from_value(serde_json::json!({
            "id": "regional-dependency-map",
            "username": "Fixture",
            "repository": MAP,
            "level_set_name": MAP,
            "author": AUTHOR,
        }))
        .unwrap();
        map.relations = vec![requires(GUID, requirement)];
        config.map_repositories.push(map);
        fixture
            .state
            .config
            .save_with_selection(&mut config, Some(region), None)
            .unwrap();

        let mut old_primary = PE.to_vec();
        old_primary.extend(mods::plugin_blob(GUID, REPO, "1.0.0"));
        let primary = match installed {
            InstalledDlls::Relocated(path) => path,
            _ => PRIMARY,
        };
        let files =
            [primary, COMPANION, RESOURCE, OLD_ONLY].map(|path| format!("{PLUGINS}/{path}"));
        let plugins = fixture.game.join(PLUGINS);
        if !matches!(installed, InstalledDlls::ResourcesOnly) {
            let target = match installed {
                InstalledDlls::PrimaryDisabled => plugins.join(mods::disabled_dll_file(primary)),
                _ => plugins.join(primary),
            };
            write(&target, &old_primary);
            write(&plugins.join(COMPANION), &companion);
        }
        write(&plugins.join(RESOURCE), b"old resource");
        write(&plugins.join(OLD_ONLY), b"old-only resource");
        write(&plugins.join(UNRELATED), b"user data");
        let mut old = archive::new_manifest(
            old_id,
            OLD_TAG,
            BTreeMap::new(),
            BTreeMap::new(),
            files.into(),
            vec![],
        );
        old.repository_binding = ModRepositoryBinding::from_release(&old_repo, OLD_TAG);
        archive::write_manifest(&fixture.state.config.manifests_dir(), &old).unwrap();

        let diy_dir = crate::framework::DIYLEVEL_DIR;
        write(
            &fixture.game.join(diy_dir).join("OC2DIYLevel.dll"),
            &mods::plugin_blob(mods::plugin_target::DIYLEVEL_GUID, "DIYLevel", "0.11.1"),
        );
        let directory = format!("{diy_dir}/levels/{MAP}");
        let map_path = fixture.game.join(&directory);
        write(
            &map_path.join("info"),
            &live_game_info::bundle(MAP, AUTHOR, "1.0.0"),
        );
        write(&map_path.join("scene"), b"old map");
        let zip_path = fixture.game.parent().unwrap().join("regional-map.zip");
        write(
            &zip_path,
            &zip(&[
                (
                    &format!("{directory}/info"),
                    &live_game_info::bundle(MAP, AUTHOR, "2.0.0"),
                ),
                (&format!("{directory}/scene"), b"new map"),
            ]),
        );
        let request = PlanRequest {
            map_import: Some(MapImport {
                zip_path: zip_path.to_string_lossy().into_owned(),
                download_id: None,
                selected: vec![MAP.into()],
                origin: None,
            }),
            ..Default::default()
        };
        Self {
            fixture,
            server,
            incoming: binding,
            incoming_id,
            old_id,
            map_path,
            request,
        }
    }

    fn snapshot(&self) -> (Fingerprint, Fingerprint) {
        (
            Fingerprint::capture(&self.fixture.game).unwrap(),
            Fingerprint::capture(&self.fixture.state.config.manifests_dir()).unwrap(),
        )
    }

    async fn prepare_map_upgrade(&self) -> PreparationOutcome {
        let state = &self.fixture.state;
        let plan = planning::create(state, self.request.clone()).unwrap();
        assert_eq!(plan.result.status, SolveStatus::Ready, "{:#?}", plan.result);
        let map_node = format!("map:{MAP}");
        let dependency_node = format!("mod:{}", self.incoming_id);
        let release = format!("release:{}:{TAG}", self.incoming_id);
        assert!(
            plan.result
                .actions
                .iter()
                .any(|action| { action.node_id == map_node && action.kind == ActionKind::Upgrade })
        );
        assert!(plan.result.actions.iter().any(|action| {
            action.node_id == dependency_node
                && action.to_candidate_id.as_deref() == Some(release.as_str())
        }));
        assert!(
            plan.result
                .actions
                .iter()
                .all(|action| { action.node_id == map_node || action.node_id == dependency_node })
        );
        preparation::prepare(state.clone(), plan.plan_id, |_| {}).await
    }

    async fn ready_map_upgrade(&self) -> ChangePlan {
        let outcome = self.prepare_map_upgrade().await;
        assert!(outcome.manifest_overwrite.is_none());
        assert_eq!(outcome.error, None);
        assert_eq!(outcome.progress.stage, PreparationStage::Ready);
        let items = &outcome.progress.items;
        assert_eq!(items.len(), 2, "{items:?}");
        assert!(items.iter().all(|item| item.stage == ItemStage::Ready));
        assert!(
            items
                .iter()
                .any(|item| item.node_id == format!("map:{MAP}"))
        );
        assert!(items.iter().any(|item| {
            item.node_id == format!("mod:{}", self.incoming_id) && item.tag.as_deref() == Some(TAG)
        }));
        let ready = outcome.plan.unwrap();
        assert!(ready.prepared);
        assert_eq!(
            ready.result.status,
            SolveStatus::Ready,
            "{:#?}",
            ready.result
        );
        ready
    }

    fn assert_switched(&self, recycled_dll: Option<&str>) {
        let directory = self.fixture.state.config.manifests_dir();
        assert!(!directory.join(format!("{}.toml", self.old_id)).exists());
        let installed = archive::read_manifest(&directory, self.incoming_id).unwrap();
        assert_eq!(installed.repository_id, self.incoming_id);
        assert_eq!(installed.repository_binding.as_ref(), Some(&self.incoming));
        assert_eq!(
            fs::read(self.fixture.game.join(format!("{PLUGINS}/{PRIMARY}"))).unwrap(),
            mod_dll()
        );
        for (path, contents) in [
            (RESOURCE, b"new resource".as_slice()),
            (UNRELATED, b"user data"),
        ] {
            assert_eq!(
                fs::read(self.fixture.game.join(format!("{PLUGINS}/{path}"))).unwrap(),
                contents
            );
        }
        let retired_resource = self.fixture.game.join(format!("{PLUGINS}/{OLD_ONLY}"));
        let expected_recycled = if let Some(dll) = recycled_dll {
            assert!(!retired_resource.exists());
            BTreeSet::from([
                dll.to_owned(),
                format!("{PLUGINS}/{COMPANION}"),
                format!("{PLUGINS}/{RESOURCE}"),
                format!("{PLUGINS}/{OLD_ONLY}"),
            ])
        } else {
            assert_eq!(fs::read(retired_resource).unwrap(), b"old-only resource");
            BTreeSet::new()
        };
        let bin = self.fixture.state.config.mod_recycle_bin_dir();
        let recycled = crate::recycle_bin::list(&bin).unwrap();
        let old_package_paths = recycled
            .iter()
            .flat_map(|entry| {
                entry.files.iter().filter(|path| {
                    entry.package_id.as_deref() == Some(self.old_id)
                        || path
                            .replace('\\', "/")
                            .starts_with(&format!("{PLUGINS}/RegionalFixture/"))
                })
            })
            .cloned()
            .collect::<BTreeSet<_>>();
        assert_eq!(old_package_paths, expected_recycled);
    }
}

#[tokio::test]
async fn map_upgrade_switches_generic_dependency_to_current_region_after_confirmation() {
    for china in [true, false] {
        let test = RegionalDependency::new(china, ">=2.0.0");
        let before = test.snapshot();
        for confirm in [false, true] {
            let state = &test.fixture.state;
            let ready = test.ready_map_upgrade().await;
            assert_eq!(ready.result.actions.len(), 2, "{:?}", ready.result.actions);
            assert!(ready.result.actions.iter().any(|action| {
                action.kind == ActionKind::Upgrade
                    && action.node_id == format!("mod:{}", test.incoming_id)
                    && action.from_tag.as_deref() == Some(OLD_TAG)
            }));
            assert_eq!(test.snapshot(), before);
            if confirm {
                execution::commit(state, &mut take(&test.fixture, &ready), |_| {}).unwrap();
            } else {
                execution::cancel(state, &ready.plan_id).unwrap();
                assert_eq!(test.snapshot(), before);
            }
        }
        assert_eq!(test.server.request_count(), 1);
        test.assert_switched(None);
        assert_eq!(fs::read(test.map_path.join("scene")).unwrap(), b"new map");
    }
}

#[tokio::test]
async fn map_upgrade_recovers_regional_manifest_when_only_owned_resources_remain() {
    const FOREIGN: &str = "3bacf782-c615-4c46-930f-ed9cad9ae034";
    const FOREIGN_PATH: &str = "BepInEx/plugins/RegionalFixture/foreign.dat";
    let test = RegionalDependency::with_dlls(true, ">=2.0.0", InstalledDlls::ResourcesOnly);
    let state = &test.fixture.state;
    let game = &test.fixture.game;
    write(&game.join(FOREIGN_PATH), b"independent package data");
    let directory = state.config.manifests_dir();
    archive::write_manifest(
        &directory,
        &archive::new_manifest(
            FOREIGN,
            "v1.0.0",
            BTreeMap::new(),
            BTreeMap::new(),
            vec![FOREIGN_PATH.into()],
            vec![],
        ),
    )
    .unwrap();
    let foreign_manifest = directory.join(format!("{FOREIGN}.toml"));
    let foreign_before = Fingerprint::capture(&foreign_manifest).unwrap();
    let before = test.snapshot();
    let ready = test.ready_map_upgrade().await;
    assert!(ready.result.actions.iter().any(|action| {
        action.kind == ActionKind::Install && action.node_id == format!("mod:{}", test.incoming_id)
    }));
    assert_eq!(test.snapshot(), before);
    execution::commit(state, &mut take(&test.fixture, &ready), |_| {}).unwrap();
    test.assert_switched(None);
    assert_eq!(
        Fingerprint::capture(&foreign_manifest).unwrap(),
        foreign_before
    );
    assert_eq!(
        fs::read(game.join(FOREIGN_PATH)).unwrap(),
        b"independent package data"
    );
    assert!(game.join(PLUGINS).join(COMPANION).is_file());
    assert_eq!(fs::read(test.map_path.join("scene")).unwrap(), b"new map");
    assert_eq!(test.server.request_count(), 1);
}

#[tokio::test]
async fn map_upgrade_activates_the_new_release_when_the_old_primary_was_disabled() {
    let test = RegionalDependency::with_dlls(false, ">=2.0.0", InstalledDlls::PrimaryDisabled);
    let state = &test.fixture.state;
    let game = &test.fixture.game;
    let primary = format!("{PLUGINS}/{PRIMARY}");
    let disabled = game.join(mods::disabled_dll_file(&primary));
    assert!(disabled.is_file());
    assert!(!game.join(&primary).exists());
    let before = test.snapshot();
    let ready = test.ready_map_upgrade().await;
    assert_eq!(test.snapshot(), before);
    execution::commit(state, &mut take(&test.fixture, &ready), |_| {}).unwrap();
    test.assert_switched(None);
    assert!(game.join(&primary).is_file());
    assert!(!disabled.exists());
    assert_eq!(fs::read(test.map_path.join("scene")).unwrap(), b"new map");
    assert_eq!(test.server.request_count(), 1);
}

#[tokio::test]
async fn map_upgrade_rejects_a_conflicting_manifest_on_a_live_regional_resource() {
    const FOREIGN: &str = "2c55eb71-36e5-4584-b328-ed8fa0b9085f";
    let test = RegionalDependency::new(true, ">=2.0.0");
    let path = format!("{PLUGINS}/{RESOURCE}");
    let directory = test.fixture.state.config.manifests_dir();
    archive::write_manifest(
        &directory,
        &archive::new_manifest(
            FOREIGN,
            "v3.0.0",
            BTreeMap::new(),
            BTreeMap::new(),
            vec![path.clone()],
            vec![],
        ),
    )
    .unwrap();
    let before = test.snapshot();
    let outcome = test.prepare_map_upgrade().await;
    assert_eq!(outcome.progress.stage, PreparationStage::Failed);
    assert_eq!(
        outcome.error,
        Some(install_claim_error(
            &path,
            &format!("manifests/{FOREIGN}.toml")
        ))
    );
    assert!(outcome.plan.is_none() && outcome.manifest_overwrite.is_none());
    assert_eq!(test.snapshot(), before);
    assert_eq!(test.server.request_count(), 1);
}

#[tokio::test]
async fn map_upgrade_does_not_overwrite_a_registered_external_map_resource() {
    use crate::level_sets::map_resources::{MapResource, MapResources};
    use crate::mod_changes::transaction::{Mutation, StagedFile, TransactionRoots};

    let test = RegionalDependency::new(true, ">=2.0.0");
    let path = format!("{PLUGINS}/{RESOURCE}");
    let roots = TransactionRoots {
        game_root: test.fixture.game.clone(),
        data_root: test.fixture.game.with_file_name("data"),
    };
    let mut ledger = MapResources::read(&roots).unwrap();
    let source = StagedFile::capture(roots.game_root.join(&path)).unwrap();
    ledger.entries.push(
        MapResource::capture(
            path.clone(),
            crate::level_sets::LevelSetPluginOwner {
                name: "IndependentMap".into(),
                ..Default::default()
            },
            &source,
        )
        .unwrap(),
    );
    let Mutation::File(change) = ledger.mutation(roots.game_root.parent().unwrap()).unwrap() else {
        panic!("expected a map resource ledger mutation");
    };
    write(
        &change.target.resolve(&roots).unwrap(),
        &fs::read(change.source.unwrap().path).unwrap(),
    );
    let before = test.snapshot();
    let outcome = test.prepare_map_upgrade().await;
    assert_eq!(outcome.progress.stage, PreparationStage::Failed);
    assert_eq!(
        outcome.error,
        Some(
            crate::mod_changes::mutations::InstallBlock::MapProtected
                .report(&format!("mod:{}", test.incoming_id), &path)
        )
    );
    assert!(outcome.plan.is_none() && outcome.manifest_overwrite.is_none());
    assert_eq!(test.snapshot(), before);
}

#[tokio::test]
async fn map_upgrade_retires_a_managed_old_dll_at_another_path() {
    const LEGACY: &str = "RegionalFixture/legacy/Fixture.dll";
    let test = RegionalDependency::with_dlls(false, ">=2.0.0", InstalledDlls::Relocated(LEGACY));
    let old = format!("{PLUGINS}/{LEGACY}");
    let state = &test.fixture.state;
    let game = &test.fixture.game;
    assert!(game.join(&old).is_file());
    let before = test.snapshot();
    let ready = test.ready_map_upgrade().await;
    assert_eq!(test.snapshot(), before);
    execution::commit(state, &mut take(&test.fixture, &ready), |_| {}).unwrap();
    assert!(!game.join(&old).exists());
    assert!(!game.join(mods::disabled_dll_file(&old)).exists());
    test.assert_switched(Some(&old));
    assert_eq!(fs::read(test.map_path.join("scene")).unwrap(), b"new map");
    assert_eq!(test.server.request_count(), 1);
}

#[tokio::test]
async fn map_upgrade_keeps_a_compatible_dependency_from_the_old_region() {
    let test = RegionalDependency::new(true, ">=1.0.0");
    let state = &test.fixture.state;
    let old_manifest = state
        .config
        .manifests_dir()
        .join(format!("{}.toml", test.old_id));
    let before = test.snapshot();
    let old_bytes = fs::read(&old_manifest).unwrap();
    let package = test.fixture.game.join(PLUGINS).join("RegionalFixture");
    let package_before = Fingerprint::capture(&package).unwrap();
    let plan = planning::create(state, test.request.clone()).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    let [action] = plan.result.actions.as_slice() else {
        panic!("{:?}", plan.result.actions);
    };
    assert_eq!(action.node_id, format!("map:{MAP}"));
    let outcome = preparation::prepare(state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let ready = outcome.plan.unwrap();
    assert!(ready.prepared);
    assert_eq!(ready.result.actions, [action.clone()]);
    assert_eq!(test.snapshot(), before);
    execution::commit(state, &mut take(&test.fixture, &ready), |_| {}).unwrap();
    assert_eq!(fs::read(test.map_path.join("scene")).unwrap(), b"new map");
    assert_eq!(fs::read(old_manifest).unwrap(), old_bytes);
    assert_eq!(Fingerprint::capture(&package).unwrap(), package_before);
    assert!(archive::read_manifest(&state.config.manifests_dir(), test.incoming_id).is_none());
    assert_eq!(test.server.request_count(), 0);
}

#[test]
fn map_upgrade_cannot_take_over_with_a_pin_below_its_dependency_range() {
    let test = RegionalDependency::new(true, ">=2.0.0");
    let state = &test.fixture.state;
    let mut config = state.config.load().unwrap();
    config
        .repositories
        .iter_mut()
        .find(|repo| repo.id == test.incoming_id)
        .unwrap()
        .pinned_version = Some(OLD_TAG.into());
    state.config.save(&config).unwrap();
    let before = test.snapshot();
    let plan = planning::create(state, test.request.clone()).unwrap();
    assert_ne!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    assert!(plan.result.actions.is_empty(), "{:?}", plan.result.actions);
    assert_eq!(test.snapshot(), before);
    assert_eq!(test.server.request_count(), 0);
}

#[tokio::test]
async fn selected_newer_regional_release_switches_as_a_normal_mod_upgrade() {
    let test = RegionalDependency::new(true, ">=1.0.0");
    let state = &test.fixture.state;
    let before = test.snapshot();
    let plan = select_plan(&test.fixture, test.incoming_id, TAG, ASSET);
    let outcome = preparation::prepare(state.clone(), plan.plan_id, |_| {}).await;
    assert!(outcome.manifest_overwrite.is_none());
    let ready = prepared_plan(outcome, TAG);
    let [action] = ready.result.actions.as_slice() else {
        panic!("{:?}", ready.result.actions);
    };
    assert_eq!(action.kind, ActionKind::Upgrade);
    assert_eq!(action.from_tag.as_deref(), Some(OLD_TAG));
    assert_eq!(action.to_tag.as_deref(), Some(TAG));
    assert_eq!(test.snapshot(), before);
    execution::commit(state, &mut take(&test.fixture, &ready), |_| {}).unwrap();
    test.assert_switched(None);
    assert_eq!(fs::read(test.map_path.join("scene")).unwrap(), b"old map");
    assert_eq!(test.server.request_count(), 1);
}
