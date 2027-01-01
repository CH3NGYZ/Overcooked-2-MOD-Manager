use super::*;
use crate::level_sets::{
    LevelSetPluginOwner,
    map_resources::{MapResource, MapResources},
};
use crate::mod_changes::transaction::{StagedFile, TransactionRoots};
use std::io::Read;

const CORE: &str = "BepInEx/plugins/QiChiLevelRuntimeLoader/QiChiRuntime.dll";
const ASSET: &str = "BepInEx/plugins/QiChiLevelRuntimeLoader/qichi_assets.qichi";
const OLD_ASSET: &[u8] = b"fixture map companion";
const NEW_ASSET: &[u8] = b"new fixture map companion";
const REGISTRY: &str = "level-set-resources.json";

fn core(revision: u8) -> Vec<u8> {
    let mut bytes = OLD_LIBRARY.to_vec();
    bytes.extend(mods::plugin_blob(
        "fixture.qichi-runtime",
        "QiChiRuntime",
        "1.0.0",
    ));
    bytes.push(revision);
    bytes
}

fn release(f: &Fixture, version: &str, dll: &[u8], resource: &[u8]) -> PlanRequest {
    let mut request = import_version(f, version, &[(CORE, dll), (ASSET, resource)]);
    let zip = Path::new(&request.map_import.as_ref().unwrap().zip_path);
    let digest = archive::sha256_reader(fs::File::open(zip).unwrap()).unwrap();
    catalog_map(f, &mut request, version, "map.zip", Some(&digest));
    request
}

async fn install_map(f: &Fixture, request: PlanRequest) {
    let plan = planning::create(&f.state, request).unwrap();
    let prepared = ready(prepare(f, &plan).await);
    execution::commit(&f.state, &mut take(f, &prepared), |_| {}).unwrap();
}

async fn disable_map(f: &Fixture, id: &str) {
    install_map(
        f,
        PlanRequest {
            roots: vec![RootRequest {
                intent: RootIntent {
                    node_id: id.into(),
                    candidate_id: None,
                    enabled: false,
                    member_key: None,
                },
                asset_name: None,
            }],
            ..Default::default()
        },
    )
    .await;
}

fn assert_disabled(f: &Fixture, dir: &str, version: &str, dll: &[u8]) {
    let enabled = installed_map(f).parent().unwrap().join(dir);
    let disabled = crate::level_sets::disabled_root(&f.game).join(dir);
    assert!(!enabled.exists());
    let info = crate::level_sets::locate_info_file(&disabled).expect("disabled map must have info");
    let info = crate::level_sets::read_info_metadata(&info).unwrap();
    assert_eq!(info.version, version);
    assert!(!f.game.join(CORE).exists());
    assert_eq!(
        fs::read(f.game.join(mods::disabled_dll_file(CORE))).unwrap(),
        dll
    );
}

fn assert_upgrade(plan: &ChangePlan, id: &str) {
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    let action = plan
        .result
        .actions
        .iter()
        .find(|action| action.node_id == id)
        .unwrap();
    assert_eq!(action.kind, ActionKind::Upgrade);
    assert_eq!(action.from_tag.as_deref(), Some("0.7.6"));
    assert_eq!(action.to_tag.as_deref(), Some("0.8.0"));
    let [dll] = plan.bundled_dlls[id].as_slice() else {
        panic!("expected one bundled runtime replacement");
    };
    assert_eq!(dll.parent_node_id, id);
    assert_eq!(dll.dll_file, CORE);
    assert_eq!(dll.kind, Some(ActionKind::Replace));
    assert_eq!(dll.from_version.as_deref(), Some("1.0.0"));
    assert_eq!(dll.to_version.as_deref(), Some("1.0.0"));
}

fn resource_backup(f: &Fixture, plan: &ChangePlan) -> PathBuf {
    let [overwrite] = plan.untracked_overwrites.as_slice() else {
        panic!("expected only the resource overwrite review");
    };
    assert_eq!(overwrite.path, ASSET);
    assert!(!overwrite.unverified_source);
    let path = overwrite.backup_path.as_deref().unwrap();
    assert!(path.starts_with("backups/map-reinstall/"));
    assert!(path.ends_with(ASSET));
    f.state.config.config_path().parent().unwrap().join(path)
}

async fn review_and_apply(f: &Fixture, request: PlanRequest, id: &str, trims_mod: bool) -> PathBuf {
    let before = snapshot(f);
    for cancel in [true, false] {
        let plan = planning::create(&f.state, request.clone()).unwrap();
        assert_upgrade(&plan, id);
        let prepared = ready(prepare(f, &plan).await);
        assert_upgrade(&prepared, id);
        let backup = resource_backup(f, &prepared);
        assert_eq!(prepared.untracked_overwrites[0].node_id, id);
        assert_eq!(snapshot(f), before);
        assert!(!backup.exists());
        if cancel {
            execution::cancel(&f.state, &prepared.plan_id).unwrap();
            assert_eq!(snapshot(f), before);
            assert!(!f.state.config.backups_dir().exists());
            continue;
        }
        let mut session = take(f, &prepared);
        let roots =
            super::super::super::super::mutations::transaction_roots(&f.state, &session).unwrap();
        let record_index = |path: &Path| {
            session.mutations.as_ref().unwrap().iter().position(|owned| {
                matches!(&owned.mutation, Mutation::File(change) if change.target.resolve(&roots).unwrap() == path)
            }).unwrap_or_else(|| panic!("missing mutation for {}", path.display()))
        };
        let backup_index = record_index(&backup);
        let manifests = f.state.config.manifests_dir();
        let ledger_index = record_index(&manifests.join(REGISTRY));
        let replacement_index = record_index(&f.game.join(ASSET));
        assert!(
            backup_index < replacement_index,
            "backup {backup_index}, replacement {replacement_index}"
        );
        assert!(
            backup_index < ledger_index,
            "backup {backup_index}, ledger {ledger_index}"
        );
        if trims_mod {
            let old_manifest_index = record_index(&manifests.join("Other.toml"));
            assert!(
                backup_index < old_manifest_index,
                "backup {backup_index}, old manifest {old_manifest_index}"
            );
        }
        execution::commit(&f.state, &mut session, |_| {}).unwrap();
        return backup;
    }
    unreachable!("last iteration applies the reviewed plan")
}

fn resource_ledger(f: &Fixture) -> MapResources {
    MapResources::read(&TransactionRoots {
        game_root: f.game.clone(),
        data_root: f.state.config.config_path().parent().unwrap().into(),
    })
    .unwrap()
}

#[tokio::test]
async fn qichi_upgrade_backs_up_untracked_and_other_owned_companions() {
    const KEEP: &str = "BepInEx/plugins/Other/keep.dat";
    const OTHER_MAP: &str = "Another Map";
    for registered_elsewhere in [false, true] {
        let f = setup(
            vec![repository("Other", "fixture.other", &[], vec![])],
            vec![],
        );
        let other_dll = install(&f, "Other", "fixture.other", "1.0.0", true);
        install_map(&f, release(&f, "0.7.6", &core(1), OLD_ASSET)).await;
        disable_map(&f, MAP_ID).await;
        let manifests = f.state.config.manifests_dir();
        let registry = manifests.join(REGISTRY);
        let old_bytes = b"locally edited asset; not the old ZIP member";
        write(&f.game.join(ASSET), old_bytes);
        write(&f.game.join(KEEP), b"another registered resource");
        if registered_elsewhere {
            let other_map = installed_map(&f).with_file_name(OTHER_MAP);
            write(
                &other_map.join("info"),
                &live_game_info::bundle(OTHER_MAP, AUTHOR, VERSION),
            );
            write(&other_map.join("scene"), SCENE);
            let prior = LevelSetPluginOwner {
                name: OTHER_MAP.into(),
                author: AUTHOR.into(),
                ..Default::default()
            };
            let mut ledger = resource_ledger(&f);
            assert_eq!(ledger.entries.len(), 1);
            // If left attached, the other map's old claim could delete the new bytes.
            let previous_source = f._temp.path().join("other-map-resource");
            write(&previous_source, NEW_ASSET);
            ledger.entries[0] = MapResource::capture(
                ASSET.into(),
                prior.clone(),
                &StagedFile::capture(previous_source).unwrap(),
            )
            .unwrap();
            ledger.entries.push(
                MapResource::capture(
                    KEEP.into(),
                    prior,
                    &StagedFile::capture(f.game.join(KEEP)).unwrap(),
                )
                .unwrap(),
            );
            let Mutation::File(change) = ledger.mutation(f._temp.path()).unwrap() else {
                panic!("expected a ledger file write");
            };
            fs::rename(change.source.unwrap().path, &registry).unwrap();
            let mut manifest = archive::read_manifest(&manifests, "Other").unwrap();
            manifest.files.push(ASSET.replace('/', "\\"));
            archive::write_manifest(&manifests, &manifest).unwrap();
        } else {
            fs::remove_file(&registry).unwrap();
        }
        assert_disabled(&f, MAP_NAME, "0.7.6", &core(1));
        let backup = review_and_apply(
            &f,
            release(&f, "0.8.0", &core(2), NEW_ASSET),
            MAP_ID,
            registered_elsewhere,
        )
        .await;
        assert_eq!(fs::read(backup).unwrap(), old_bytes);
        assert_eq!(fs::read(f.game.join(ASSET)).unwrap(), NEW_ASSET);
        assert_disabled(&f, MAP_NAME, "0.8.0", &core(2));
        let entries = resource_ledger(&f).entries;
        assert_eq!(entries.len(), if registered_elsewhere { 2 } else { 1 });
        assert_eq!(
            entries
                .iter()
                .find(|entry| entry.path == ASSET)
                .unwrap()
                .owner
                .name,
            MAP_NAME
        );
        assert_eq!(
            archive::read_manifest(&manifests, "Other").unwrap().files,
            [other_dll.as_str()]
        );
        assert_eq!(
            fs::read(f.game.join(KEEP)).unwrap(),
            b"another registered resource"
        );
        if registered_elsewhere {
            assert!(
                entries
                    .iter()
                    .any(|entry| entry.path == KEEP && entry.owner.name == OTHER_MAP)
            );
            let recycle = f.state.config.mod_recycle_bin_dir();
            crate::recycle_bin::recycle_package(&recycle, &manifests, &f.game, "Other", None)
                .unwrap();
            assert!(!f.game.join(&other_dll).exists());
            assert_eq!(fs::read(f.game.join(ASSET)).unwrap(), NEW_ASSET);
            let roots = crate::level_sets::LevelSetRoots::new(
                f.game.clone(),
                Some(f.game.join(format!("BepInEx/plugins/{FRAMEWORK}"))),
            );
            crate::level_sets::remove_level_set(
                &recycle, &manifests, &roots, OTHER_MAP, true, true,
            )
            .unwrap();
            assert!(!f.game.join(KEEP).exists());
            assert_eq!(fs::read(f.game.join(ASSET)).unwrap(), NEW_ASSET);
        }
    }
}

#[tokio::test]
async fn rejected_companion_backup_stops_before_any_install_write() {
    use crate::mod_changes::application_progress::Stage;

    let f = setup(vec![], vec![]);
    write(&f.game.join(ASSET), OLD_ASSET);
    let plan = planning::create(&f.state, import(&f, &[(ASSET, NEW_ASSET)])).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    let backup = resource_backup(&f, &prepared);
    let before = snapshot(&f);
    let mut blocked = false;
    let result = execution::commit(&f.state, &mut take(&f, &prepared), |progress| {
        if !blocked
            && progress
                .items
                .iter()
                .any(|item| item.stage == Stage::Applying)
        {
            write(&backup, b"unexpected file at the backup destination");
            blocked = true;
        }
    });
    assert!(
        blocked && result.is_err(),
        "the backup write must fail during apply"
    );
    assert_eq!(snapshot(&f), before);
    assert_eq!(
        fs::read(backup).unwrap(),
        b"unexpected file at the backup destination"
    );
    assert_eq!(fs::read(f.game.join(ASSET)).unwrap(), OLD_ASSET);
}

#[tokio::test]
async fn companion_changed_after_review_is_not_backed_up_or_overwritten() {
    let f = setup(vec![], vec![]);
    let target = f.game.join(ASSET);
    write(&target, OLD_ASSET);
    let plan = planning::create(&f.state, import(&f, &[(ASSET, NEW_ASSET)])).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    let backup = resource_backup(&f, &prepared);
    write(&target, b"different after review");
    let before = snapshot(&f);
    assert!(execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).is_err());
    assert_eq!(snapshot(&f), before);
    assert_eq!(fs::read(target).unwrap(), b"different after review");
    assert!(!backup.exists());
}

#[tokio::test]
async fn a_directory_or_hard_link_is_not_an_overwritable_map_companion() {
    for hard_link in [false, true] {
        let f = setup(vec![], vec![]);
        let target = f.game.join(ASSET);
        if hard_link {
            write(&target, OLD_ASSET);
            fs::hard_link(&target, f.game.parent().unwrap().join("outside.qichi")).unwrap();
        } else {
            fs::create_dir_all(&target).unwrap();
        }
        let before = snapshot(&f);
        let plan = planning::create(&f.state, import(&f, &[(ASSET, NEW_ASSET)])).unwrap();
        let outcome = prepare(&f, &plan).await;
        assert!(
            outcome
                .error
                .as_deref()
                .is_some_and(|error| error.contains(ASSET)),
            "{:?}",
            outcome.error
        );
        assert!(outcome.plan.is_none());
        assert_eq!(snapshot(&f), before);
        assert!(!f.state.config.backups_dir().exists());
    }
}

#[tokio::test]
async fn map_companion_cannot_write_through_a_linked_parent() {
    let f = setup(vec![], vec![]);
    let target = f.game.join(ASSET);
    let outside = f._temp.path().join("outside-companion");
    let old = outside.join(target.file_name().unwrap());
    write(&old, OLD_ASSET);
    let parent = target.parent().unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, parent).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(parent)
            .arg(&outside)
            .output()
            .unwrap()
            .status
            .success()
    );

    let request = import(&f, &[(ASSET, NEW_ASSET)]);
    if let Ok(plan) = planning::create(&f.state, request) {
        let outcome = prepare(&f, &plan).await;
        assert!(outcome.error.is_some() && outcome.plan.is_none());
    }
    assert_eq!(fs::read(old).unwrap(), OLD_ASSET);
    assert!(!installed_map(&f).exists());
    assert!(!f.state.config.backups_dir().exists());
    fs::remove_dir(parent)
        .or_else(|_| fs::remove_file(parent))
        .unwrap();
}

const QICHI_076: &str = "f3ef24554e5f44141b2904f3ff659b5bcdb8bbd189e7354b0a69ebb149910d3e";
const QICHI_080: &str = "4218fad53545a72e5a8ed5fe2d73c1e91f0bb1c51749cba89722ca423447ba14";

fn real_release(f: &Fixture, version: &str, digest: &str) -> PlanRequest {
    let base = std::env::var_os("OC2_QICHI_RELEASE_ZIPS").expect("set OC2_QICHI_RELEASE_ZIPS");
    let name = format!("qichi_v{version}.zip");
    let path = PathBuf::from(base).join(&name);
    assert_eq!(
        archive::sha256_reader(fs::File::open(&path).unwrap()).unwrap(),
        digest,
        "exact published {version} archive"
    );
    let mut request = PlanRequest {
        map_import: Some(MapImport {
            zip_path: path.to_string_lossy().into_owned(),
            download_id: None,
            selected: Vec::new(),
            origin: None,
        }),
        ..Default::default()
    };
    catalog_map(f, &mut request, version, &name, Some(digest));
    request
}

fn read_member(request: &PlanRequest, name: &str) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(
        fs::File::open(&request.map_import.as_ref().unwrap().zip_path).unwrap(),
    )
    .unwrap();
    let mut bytes = Vec::new();
    zip.by_name(name).unwrap().read_to_end(&mut bytes).unwrap();
    bytes
}

#[tokio::test]
#[ignore = "requires the exact 0.7.6 and 0.8.0 archives in OC2_QICHI_RELEASE_ZIPS"]
async fn real_qichi_release_backs_up_legacy_companion_while_disabled() {
    let f = setup(vec![], vec![]);
    let old = real_release(&f, "0.7.6", QICHI_076);
    let old_dir = old.map_import.as_ref().unwrap().selected[0].clone();
    let id = format!("map:{old_dir}");
    let old_asset = read_member(&old, ASSET);
    let old_runtime = read_member(&old, CORE);
    install_map(&f, old).await;
    disable_map(&f, &id).await;
    fs::remove_file(f.state.config.manifests_dir().join(REGISTRY)).unwrap();
    assert_disabled(&f, &old_dir, "0.7.6", &old_runtime);
    assert_eq!(fs::read(f.game.join(ASSET)).unwrap(), old_asset);

    let new = real_release(&f, "0.8.0", QICHI_080);
    let new_dir = new.map_import.as_ref().unwrap().selected[0].clone();
    let new_asset = read_member(&new, ASSET);
    let new_runtime = read_member(&new, CORE);
    assert_ne!(old_asset, new_asset);
    assert_ne!(old_runtime, new_runtime);
    let backup = review_and_apply(&f, new, &id, false).await;
    assert_eq!(fs::read(backup).unwrap(), old_asset);
    assert_eq!(fs::read(f.game.join(ASSET)).unwrap(), new_asset);
    assert_disabled(&f, &new_dir, "0.8.0", &new_runtime);
    assert!(
        !crate::level_sets::disabled_root(&f.game)
            .join(&old_dir)
            .exists()
    );
    let ledger = resource_ledger(&f);
    let [resource] = ledger.entries.as_slice() else {
        panic!("expected one new companion claim");
    };
    assert_eq!(resource.path, ASSET);
    let disabled = crate::level_sets::disabled_root(&f.game).join(new_dir);
    let info_path = crate::level_sets::locate_info_file(&disabled).unwrap();
    let info = crate::level_sets::read_info_metadata(&info_path).unwrap();
    assert!(resource.owner.matches_install(&info));
    let registered = crate::level_sets::read_registered_plugins(&f.state.config.manifests_dir());
    assert!(
        registered
            .iter()
            .any(|record| record.dll == CORE && record.owner.matches_install(&info))
    );
}
