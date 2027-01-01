use super::*;
use crate::archive::release_download::tests::{Server, reuse_tests::served};
use crate::mod_changes::execution;
use std::io::{Cursor, Write};

const FILTER: &str = "BepInEx/patchers/OC2KitchenStyle.PackFilter.dll";
const SCRIPTS: &str = "BepInEx/plugins/JonnyLevelScripts.dll";

const CORE: &str = "BepInEx/plugins/KitchenStyle/KitchenStyle.dll";
const GUID: &str = "com.example.kitchenstyle";
const OLD: &[u8] = include_bytes!("duplicate_release_target/fastinit_version.pe");

fn updated_library() -> Vec<u8> {
    [OLD, b"updated fixture library"].concat()
}

fn companion_fixture(companion: &str, old: &[u8], verified: bool) -> (Fixture, Server) {
    let new_core = mods::plugin_blob(GUID, "KitchenStyle", "2.9.8");
    let library = updated_library();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (path, bytes) in [(CORE, new_core.as_slice()), (companion, library.as_slice())] {
        zip.start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    let server = Server::new(vec![bytes.clone()], false);
    let mut repo = repository("KitchenStyle", GUID, &["2.9.8"], vec![]);
    repo.install_target.clear();
    repo.asset_rules[0].value = "KitchenStyle.zip".into();
    let mut asset = served(&server, 0, "KitchenStyle.zip", &bytes);
    if !verified {
        asset.digest = None;
    }
    repo.cached_releases[0].assets = vec![asset];
    let f = fixture(vec![repo]);
    write(&f.game.join("BepInEx/core/BepInEx.dll"), OLD);
    write(
        &f.game.join(CORE),
        &mods::plugin_blob(GUID, "KitchenStyle", "2.9.6"),
    );
    write(&f.game.join(companion), old);
    (f, server)
}

async fn upgrade_companion(companion: &str, disabled: bool, as_dependency: bool) {
    let (f, server) = companion_fixture(companion, OLD, true);
    let physical = if disabled {
        mods::disabled_dll_file(companion)
    } else {
        companion.to_owned()
    };
    if disabled {
        fs::rename(f.game.join(companion), f.game.join(&physical)).unwrap();
    }
    let unrelated = f
        .game
        .join("BepInEx/plugins/Other")
        .join(Path::new(companion).file_name().unwrap());
    write(&unrelated, b"unrelated same-name file");
    let request = if as_dependency {
        let consumer_guid = "com.example.kitchenstyle.consumer";
        let mut config = f.state.config.load().unwrap();
        config.repositories.push(repository(
            "Consumer",
            consumer_guid,
            &[],
            vec![requires(GUID, ">=2.9.8")],
        ));
        f.state.config.save(&config).unwrap();
        install(&f, "Consumer", consumer_guid, "1.0.0", true);
        PlanRequest {
            repair_dependencies_of: Some("mod:Consumer".into()),
            ..Default::default()
        }
    } else {
        request("KitchenStyle", Some("v2.9.8"), true)
    };
    let before = Fingerprint::capture(&f.game).unwrap();
    let manifest_dir = f.state.config.manifests_dir();
    let old_manifests = Fingerprint::capture(&manifest_dir).unwrap();
    let plan = planning::create(&f.state, request).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    assert!(
        plan.result.actions.iter().any(
            |action| action.node_id == "mod:KitchenStyle" && action.kind == ActionKind::Upgrade
        )
    );
    let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(Fingerprint::capture(&f.game).unwrap(), before);
    assert!(!f.state.config.backups_dir().exists());
    assert_eq!(Fingerprint::capture(&manifest_dir).unwrap(), old_manifests);
    assert_eq!(outcome.error, None, "{physical}");
    let prepared = outcome.plan.unwrap();
    assert!(prepared.prepared);
    let overwrite = prepared
        .untracked_overwrites
        .iter()
        .find(|file| file.path == physical)
        .unwrap();
    assert!(overwrite.unverified_source);
    let backup = f
        .state
        .config
        .config_path()
        .parent()
        .unwrap()
        .join(overwrite.backup_path.as_ref().unwrap());
    let mut session = take(&f, &prepared);
    assert_eq!(
        overwrite.backup_path.as_deref(),
        Some(
            format!(
                "backups/mod-reinstall/{}/{physical}",
                session.operation_id()
            )
            .as_str()
        )
    );
    execution::commit(&f.state, &mut session, |_| {}).unwrap();
    assert_eq!(fs::read(backup).unwrap(), OLD);
    assert_eq!(
        fs::read(f.game.join(CORE)).unwrap(),
        mods::plugin_blob(GUID, "KitchenStyle", "2.9.8")
    );
    assert_eq!(fs::read(f.game.join(companion)).unwrap(), updated_library());
    assert!(!f.game.join(mods::disabled_dll_file(companion)).exists());
    assert_eq!(fs::read(unrelated).unwrap(), b"unrelated same-name file");
    let manifest = archive::read_manifest(&f.state.config.manifests_dir(), "KitchenStyle").unwrap();
    assert!(manifest.files.iter().any(|file| file == companion));
    assert_eq!(server.request_count(), 1);
}

#[tokio::test]
async fn exact_upgrade_backs_up_root_patcher() {
    upgrade_companion(FILTER, false, false).await;
}

#[tokio::test]
async fn exact_upgrade_backs_up_disabled_root_plugin_companion() {
    upgrade_companion(SCRIPTS, true, false).await;
}

#[tokio::test]
async fn identical_root_patcher_is_adopted_without_replacing_it() {
    let (f, _server) = companion_fixture(FILTER, &updated_library(), true);
    let path = f.game.join(FILTER);
    let identity = crate::file_metadata::FileIdentity::capture(&path)
        .unwrap()
        .unwrap();
    let plan = planning::create(&f.state, request("KitchenStyle", Some("v2.9.8"), true)).unwrap();
    let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let prepared = outcome.plan.unwrap();
    assert!(
        !prepared
            .untracked_overwrites
            .iter()
            .any(|file| file.path == FILTER)
    );
    let mut session = take(&f, &prepared);
    execution::commit(&f.state, &mut session, |_| {}).unwrap();
    assert_eq!(
        crate::file_metadata::FileIdentity::capture(&path).unwrap(),
        Some(identity)
    );
    assert_eq!(fs::read(path).unwrap(), updated_library());
    assert!(!f.state.config.backups_dir().exists());
    let manifest = archive::read_manifest(&f.state.config.manifests_dir(), "KitchenStyle").unwrap();
    assert!(manifest.files.iter().any(|file| file == FILTER));
}

fn identical_disabled_companion_fixture() -> (Fixture, Server, String) {
    let (f, server) = companion_fixture(SCRIPTS, &updated_library(), true);
    let disabled = mods::disabled_dll_file(SCRIPTS);
    fs::rename(f.game.join(SCRIPTS), f.game.join(&disabled)).unwrap();
    (f, server, disabled)
}

#[tokio::test]
async fn identical_disabled_companion_is_only_registered() {
    let (f, _server, disabled) = identical_disabled_companion_fixture();
    let path = f.game.join(&disabled);
    let stamp = crate::file_metadata::Stamp::capture(&path).unwrap();
    let scanned = inventory::build(&f.state).unwrap();
    let loose_id = format!("dll:{}", inventory::key(SCRIPTS));
    let loose = &scanned.files[&loose_id];
    assert!(scanned.toggle_unbound_nodes.contains(&loose_id));
    assert!(loose.manifests.is_empty());
    assert!(!loose.summary.enabled);
    assert_eq!(loose.summary.members[0].role, Some(DllRole::Dependency));

    let plan = planning::create(&f.state, request("KitchenStyle", Some("v2.9.8"), true)).unwrap();
    let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let prepared = outcome.plan.unwrap();
    assert!(prepared.prepared);
    for path in [SCRIPTS, disabled.as_str()] {
        assert!(
            !prepared
                .untracked_overwrites
                .iter()
                .any(|file| file.path == path)
        );
        assert!(
            !prepared
                .file_changes
                .iter()
                .any(|change| { change.path == path || change.from_path.as_deref() == Some(path) })
        );
    }
    let mut session = take(&f, &prepared);
    execution::commit(&f.state, &mut session, |_| {}).unwrap();
    assert_eq!(crate::file_metadata::Stamp::capture(&path).unwrap(), stamp);
    assert_eq!(fs::read(&path).unwrap(), updated_library());
    assert!(!f.game.join(SCRIPTS).exists());
    assert!(!f.state.config.backups_dir().exists());
    let manifest = archive::read_manifest(&f.state.config.manifests_dir(), "KitchenStyle").unwrap();
    assert!(manifest.files.iter().any(|file| file == &disabled));
}

#[tokio::test]
async fn identical_disabled_companion_refuses_other_claims_and_switches() {
    for (case, tag) in [
        ("manifest", "modChanges.installTargetClaimedWithManifests"),
        ("both states", "modChanges.installTargetHasBothStates"),
        ("disable", "modChanges.installTargetOwned"),
    ] {
        let (f, _server, disabled) = identical_disabled_companion_fixture();
        let mut request = request("KitchenStyle", Some("v2.9.8"), true);
        match case {
            "manifest" => {
                let record = archive::new_manifest(
                    "Other",
                    "v1",
                    BTreeMap::new(),
                    BTreeMap::new(),
                    vec![disabled],
                    vec![],
                );
                archive::write_manifest(&f.state.config.manifests_dir(), &record).unwrap();
            }
            "both states" => write(&f.game.join(SCRIPTS), &updated_library()),
            "disable" => {
                fs::rename(f.game.join(disabled), f.game.join(SCRIPTS)).unwrap();
                request.roots[0].intent.enabled = false;
            }
            _ => unreachable!(),
        }
        let before = Fingerprint::capture(&f.game).unwrap();
        let plan = planning::create(&f.state, request).unwrap();
        assert_eq!(plan.result.status, SolveStatus::Ready, "{case}");
        let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
        let error = outcome.error.unwrap_or_else(|| panic!("{case} prepared"));
        assert_eq!(crate::locale_tag::diagnostic_tag(&error), tag, "{case}");
        assert_eq!(Fingerprint::capture(&f.game).unwrap(), before, "{case}");
        assert!(!f.state.config.backups_dir().exists(), "{case}");
    }
}

#[tokio::test]
async fn identical_disabled_companion_cannot_satisfy_an_enabled_path_requirement() {
    let (f, _server, _) = identical_disabled_companion_fixture();
    let mut config = f.state.config.load().unwrap();
    config.repositories[0].relations.push(RepositoryRelation {
        filename: Some("JonnyLevelScripts.dll".into()),
        location: Some(vec!["BepInEx/plugins".into()]),
        ..requires("", "")
    });
    f.state.config.save(&config).unwrap();
    let before = Fingerprint::capture(&f.game).unwrap();
    let plan = planning::create(&f.state, request("KitchenStyle", Some("v2.9.8"), true)).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready);
    let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let blocked = outcome.plan.unwrap();
    assert!(!blocked.prepared);
    assert_eq!(blocked.result.status, SolveStatus::Unsatisfiable);
    assert!(blocked.result.blockers.iter().any(|blocker| {
        blocker.code == "required_file_missing"
            && blocker.owner_id.as_deref() == Some("mod:KitchenStyle")
    }));
    assert_eq!(Fingerprint::capture(&f.game).unwrap(), before);
    assert!(!f.state.config.backups_dir().exists());
}

#[tokio::test]
async fn identical_companion_rejects_a_different_original_after_review() {
    let (f, _server) = companion_fixture(FILTER, &updated_library(), true);
    assert_same_byte_swap_is_rejected(&f, FILTER).await;
    let (f, _server, disabled) = identical_disabled_companion_fixture();
    assert_same_byte_swap_is_rejected(&f, &disabled).await;
}

async fn assert_same_byte_swap_is_rejected(f: &Fixture, physical: &str) {
    let plan = planning::create(&f.state, request("KitchenStyle", Some("v2.9.8"), true)).unwrap();
    let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let mut session = take(f, &outcome.plan.unwrap());
    let path = f.game.join(physical);
    fs::rename(&path, f._temp.path().join("previous-original.dll")).unwrap();
    write(&path, &updated_library());
    let before = Fingerprint::capture(&f.game).unwrap();
    let error = execution::commit(&f.state, &mut session, |_| {
        panic!("stale registration started live writes")
    })
    .unwrap_err();
    assert_eq!(
        error,
        format!("modChanges.installTargetVerificationChanged?path={physical}")
    );
    assert_eq!(Fingerprint::capture(&f.game).unwrap(), before);
    assert!(!f.state.config.backups_dir().exists());
    assert!(archive::read_manifest(&f.state.config.manifests_dir(), "KitchenStyle").is_none());
}

#[tokio::test]
async fn dependency_upgrade_can_back_up_the_patcher() {
    upgrade_companion(FILTER, false, true).await;
}

#[tokio::test]
async fn companion_backup_refuses_unverified_or_protected_targets() {
    let known = mods::plugin_blob("com.example.other.plugin", "Other", "1.0.0");
    for (old, verified, other_claim, both_states, blocker) in [
        (
            &OLD[..512],
            true,
            false,
            false,
            "modChanges.installTargetPluginIdentityUnknown",
        ),
        (
            OLD,
            false,
            false,
            false,
            "modChanges.installTargetNeedsVerifiedRelease",
        ),
        (
            known.as_slice(),
            true,
            false,
            false,
            "modChanges.installTargetPluginIdentityUnknown",
        ),
        (
            b"not a DLL".as_slice(),
            true,
            false,
            false,
            "modChanges.installTargetPluginIdentityUnknown",
        ),
        (OLD, true, true, false, "modChanges.installTargetClaimed"),
        (
            OLD,
            true,
            false,
            true,
            "modChanges.installTargetHasBothStates",
        ),
    ] {
        let (f, _server) = companion_fixture(FILTER, old, verified);
        if other_claim {
            let record = archive::new_manifest(
                "Other",
                "v1",
                BTreeMap::new(),
                BTreeMap::new(),
                vec![FILTER.into()],
                vec![],
            );
            archive::write_manifest(&f.state.config.manifests_dir(), &record).unwrap();
        }
        if both_states {
            write(&f.game.join(mods::disabled_dll_file(FILTER)), old);
        }
        let before = Fingerprint::capture(&f.game).unwrap();
        let plan =
            planning::create(&f.state, request("KitchenStyle", Some("v2.9.8"), true)).unwrap();
        let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
        let error = outcome
            .error
            .expect("the protected target must block preparation");
        assert!(
            error.starts_with(blocker),
            "expected {blocker}, got {error}"
        );
        assert_eq!(Fingerprint::capture(&f.game).unwrap(), before);
        assert!(!f.state.config.backups_dir().exists());
    }
}

#[tokio::test]
async fn companion_replaced_after_review_needs_a_new_confirmation() {
    let (f, _server) = companion_fixture(FILTER, OLD, true);
    let plan = planning::create(&f.state, request("KitchenStyle", Some("v2.9.8"), true)).unwrap();
    let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let mut session = take(&f, &outcome.plan.unwrap());
    let path = f.game.join(FILTER);
    fs::rename(&path, f._temp.path().join("old-patcher.dll")).unwrap();
    write(&path, OLD);
    let error = execution::commit(&f.state, &mut session, |_| {}).unwrap_err();
    assert!(
        error.starts_with("modChanges.installTargetVerificationChanged"),
        "{error}"
    );
    assert_eq!(fs::read(path).unwrap(), OLD);
    assert!(!f.state.config.backups_dir().exists());
}

#[tokio::test]
#[ignore = "requires the independently verified OC2_KITCHENSTYLE_FIXTURES ZIPs"]
async fn upstream_kitchenstyle_release_backs_up_the_actual_patcher() {
    use std::io::Read;

    let source = std::path::PathBuf::from(std::env::var_os("OC2_KITCHENSTYLE_FIXTURES").unwrap());
    let old = fs::read(source.join("OC2kitchenstyle-v2.9.6.zip")).unwrap();
    let name = "OC2kitchenstyle-v2.9.8.zip";
    let new = fs::read(source.join(name)).unwrap();
    let server = Server::new(vec![new.clone()], false);
    let mut repo = repository(
        "OC2kitchenstyle",
        "liangcheng.oc2.kitchenstyle",
        &["2.9.8"],
        vec![],
    );
    repo.username = "smilecoldcity".into();
    repo.install_target.clear();
    repo.asset_rules[0].value = name.into();
    repo.cached_releases[0].assets = vec![served(&server, 0, name, &new)];
    let f = fixture(vec![repo]);
    write(&f.game.join("BepInEx/core/BepInEx.dll"), OLD);
    let read_files = |bytes: Vec<u8>| {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        (0..zip.len())
            .filter_map(|index| {
                let mut file = zip.by_index(index).unwrap();
                if file.is_dir() {
                    return None;
                }
                let path = file.enclosed_name().unwrap();
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).unwrap();
                Some((path, bytes))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let old_files = read_files(old);
    for (path, bytes) in &old_files {
        write(&f.game.join(path), bytes);
    }
    let before = Fingerprint::capture(&f.game).unwrap();
    let plan =
        planning::create(&f.state, request("OC2kitchenstyle", Some("v2.9.8"), true)).unwrap();
    assert_eq!(plan.result.actions[0].kind, ActionKind::Upgrade);
    let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    assert_eq!(Fingerprint::capture(&f.game).unwrap(), before);
    assert!(!f.state.config.backups_dir().exists());
    let prepared = outcome.plan.unwrap();
    let backup = prepared
        .untracked_overwrites
        .iter()
        .find(|file| file.path == FILTER)
        .unwrap()
        .backup_path
        .as_ref()
        .unwrap();
    let backup = f.state.config.config_path().parent().unwrap().join(backup);
    let mut session = take(&f, &prepared);
    execution::commit(&f.state, &mut session, |_| {}).unwrap();
    assert_eq!(fs::read(backup).unwrap(), old_files[Path::new(FILTER)]);
    for (path, bytes) in read_files(new) {
        assert_eq!(
            fs::read(f.game.join(&path)).unwrap(),
            bytes,
            "{}",
            path.display()
        );
    }
    assert_eq!(server.request_count(), 1);
}
