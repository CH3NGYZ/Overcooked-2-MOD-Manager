use super::*;
use crate::archive::release_download::SplitZipProof;

#[path = "map_companion_resources.rs"]
mod companion_resources;
#[path = "map_library_split_zip.rs"]
mod split_zip;

const JONNY_DLL: &str = "BepInEx/plugins/JonnyLevelScripts.dll";
const OLD_LIBRARY: &[u8] = include_bytes!("../duplicate_release_target/fastinit_version.pe");

fn downloaded_map(f: &Fixture, request: &mut PlanRequest, digest: Option<&str>) {
    catalog_map(f, request, &format!("v{VERSION}"), "map.zip", digest);
}

fn catalog_map(
    f: &Fixture,
    request: &mut PlanRequest,
    tag: &str,
    filename: &str,
    digest: Option<&str>,
) {
    let asset = ReleaseAsset {
        name: filename.into(),
        size: fs::metadata(&request.map_import.as_ref().unwrap().zip_path)
            .unwrap()
            .len(),
        download_url: "https://example.invalid/map.zip".into(),
        digest: digest.map(|digest| format!("sha256:{digest}")),
        created_at: None,
        download_count: None,
    };
    record_catalog_map(f, request, tag, vec![asset], None);
}

fn record_catalog_map(
    f: &Fixture,
    request: &mut PlanRequest,
    tag: &str,
    assets: Vec<ReleaseAsset>,
    split_proof: Option<SplitZipProof>,
) {
    use crate::map_sources::progress::MapReleaseClaim;
    use crate::mod_changes::downloaded_source::{DownloadInspection, MapReleaseReceipt, Source};

    let import = request.map_import.as_mut().unwrap();
    let zip = Path::new(&import.zip_path);
    let fingerprint = Fingerprint::capture(zip).unwrap();
    let sets = crate::level_sets::inspect_zip(zip).unwrap();
    let [set] = sets.as_slice() else {
        panic!("expected a single map");
    };
    let dir_name = set.dir_name.clone();
    let metadata = &set.metadata;
    let asset = assets.last().unwrap().clone();
    let file_name = asset.name.clone();
    let mut config = f.state.config.load().unwrap();
    let mut map: MapRepositoryConfig = serde_json::from_value(serde_json::json!({
        "id": MAP_REPO, "username": "Fixture", "repository": MAP_NAME,
        "level_set_name": metadata.name,
        "level_set_name_zh": metadata.name_zh.as_deref().unwrap_or_default(),
        "author": metadata.author, "asset_rules": [{"type": "exact", "value": file_name}],
    }))
    .unwrap();
    if let Some(previous) = config
        .map_repositories
        .iter()
        .find(|entry| entry.id == MAP_REPO)
    {
        map.relations.clone_from(&previous.relations);
    }
    config.map_repositories.retain(|entry| entry.id != MAP_REPO);
    let release = repository("Fixture", "", &[metadata.version.as_str()], vec![])
        .cached_releases
        .pop()
        .unwrap();
    let release = ReleaseInfo {
        tag_name: tag.into(),
        assets,
        ..release
    };
    map.cached_releases = vec![release.clone()];
    config.map_repositories.push(map.clone());
    f.state.config.save(&config).unwrap();
    let origin = MapInstallOrigin {
        repository_id: Some(MAP_REPO.into()),
        mapid: None,
        level_set_name: metadata.name.clone(),
        level_set_name_zh: metadata.name_zh.clone().unwrap_or_default(),
        author: metadata.author.clone(),
        mapset_version: release.tag_name.clone(),
        release_published_at: None,
    };
    let claim = MapReleaseClaim {
        selection: f.state.config.data_selection(),
        region: config.region,
        map,
        release,
        asset,
        preview: None,
        anchor: None,
    };
    let id = uuid::Uuid::new_v4();
    f.state
        .downloaded_sources
        .record_with_map_release(
            id,
            zip,
            fingerprint,
            Source::Map(Some(origin.clone())),
            DownloadInspection {
                file_name,
                maps: Some(sets),
            },
            Some(MapReleaseReceipt { claim, split_proof }),
        )
        .unwrap();
    import.download_id = Some(id);
    import.selected = vec![dir_name];
    import.origin = Some(origin);
}

fn verified_map(f: &Fixture, new: &[u8]) -> PlanRequest {
    let mut request = import(f, &[(JONNY_DLL, new)]);
    let zip = Path::new(&request.map_import.as_ref().unwrap().zip_path);
    let digest = crate::archive::sha256_reader(fs::File::open(zip).unwrap()).unwrap();
    downloaded_map(f, &mut request, Some(&digest));
    request
}

fn map_without_digest(f: &Fixture, library: &[u8]) -> PlanRequest {
    let mut request = import(f, &[(JONNY_DLL, library)]);
    downloaded_map(f, &mut request, None);
    request
}

fn map_replacement_without_digest(f: &Fixture, library: &[u8]) -> PlanRequest {
    write_manual_map(f, true);
    map_without_digest(f, library)
}

fn reviewed_backup(f: &Fixture, plan: &ChangePlan, physical: &str) -> PathBuf {
    let [overwrite] = plan.untracked_overwrites.as_slice() else {
        panic!("expected just the loose library in overwrite review");
    };
    assert_eq!(overwrite.path, physical);
    assert!(overwrite.unverified_source);
    let path = overwrite
        .backup_path
        .as_deref()
        .expect("backup must be shown in review");
    assert!(path.starts_with("backups/map-reinstall/"));
    assert!(path.ends_with(physical));
    f.state.config.config_path().parent().unwrap().join(path)
}

async fn confirm_map_library(
    f: &Fixture,
    request: PlanRequest,
    physical: &str,
    old: &[u8],
    new: &[u8],
) {
    let target = f.game.join(physical);
    write(&target, old);
    let before = snapshot(f);
    let plan = planning::create(&f.state, request.clone()).expect("map install must reach review");
    let prepared = ready(prepare(f, &plan).await);
    let cancelled_backup = reviewed_backup(f, &prepared, physical);
    assert_eq!(snapshot(f), before);
    assert!(!cancelled_backup.exists());
    execution::cancel(&f.state, &prepared.plan_id).unwrap();
    assert_eq!(snapshot(f), before);
    assert!(!f.state.config.backups_dir().exists());

    let plan = planning::create(&f.state, request).unwrap();
    let prepared = ready(prepare(f, &plan).await);
    let backup = reviewed_backup(f, &prepared, physical);
    assert_eq!(snapshot(f), before);
    assert!(!backup.exists());
    let mut session = take(f, &prepared);
    let roots = super::super::super::mutations::transaction_roots(&f.state, &session).unwrap();
    let writes = session
        .mutations
        .as_ref()
        .unwrap()
        .iter()
        .filter_map(|owned| {
            let Mutation::File(change) = &owned.mutation else {
                return None;
            };
            Some(change.target.resolve(&roots).unwrap())
        })
        .collect::<Vec<_>>();
    let backup_index = writes.iter().position(|path| path == &backup).unwrap();
    let replace_index = writes.iter().position(|path| path == &target).unwrap();
    assert!(backup_index < replace_index);
    execution::commit(&f.state, &mut session, |_| {}).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), old);
    assert_eq!(fs::read(&target).unwrap(), new);
    let counterpart = if physical == JONNY_DLL {
        mods::disabled_dll_file(JONNY_DLL)
    } else {
        JONNY_DLL.into()
    };
    assert!(!f.game.join(counterpart).exists());
    assert!(
        crate::level_sets::read_registered_plugins(&f.state.config.manifests_dir())
            .iter()
            .any(|plugin| plugin.dll == JONNY_DLL)
    );
    let inventory = inventory::build(&f.state).unwrap();
    let node = &inventory.files[&format!("map-dll:{}", inventory::key(JONNY_DLL))];
    assert_eq!(node.summary.enabled, physical == JONNY_DLL);
    assert_eq!(node.summary.members[0].role, Some(DllRole::Dependency));
    assert!(node.summary.bundle_parent_node_id.is_some());
}

fn write_manual_map(f: &Fixture, enabled: bool) -> PathBuf {
    let path = if enabled {
        installed_map(f)
    } else {
        crate::level_sets::disabled_root(&f.game).join(MAP_NAME)
    };
    write(
        &path.join("info"),
        &live_game_info::bundle(MAP_NAME, AUTHOR, "0.9.0"),
    );
    write(&path.join("scene"), b"manually installed old scene");
    path
}

#[tokio::test]
async fn manual_map_upgrade_preserves_its_loose_library_without_a_release_digest() {
    let new = [OLD_LIBRARY, b"updated library"].concat();
    for (map_enabled, dll_enabled, info_version) in [
        (true, true, VERSION),
        (true, false, "0.9.0"), // A new release tag can keep the old info version.
        (false, true, VERSION),
        (false, false, VERSION),
    ] {
        let f = setup(vec![], vec![]);
        let map = write_manual_map(&f, map_enabled);
        let unrelated = f.game.join("BepInEx/plugins/unrelated.cfg");
        write(&unrelated, b"keep this file");
        let physical = if dll_enabled {
            JONNY_DLL.to_owned()
        } else {
            mods::disabled_dll_file(JONNY_DLL)
        };
        let manifests = f.state.config.manifests_dir();
        assert!(
            !manifests
                .join(crate::level_sets::LEVEL_SET_PLUGIN_REGISTRY)
                .exists()
        );
        assert!(!manifests.join("map-relations.json").exists());
        let before = inventory::build(&f.state).unwrap();
        let old = &before.files[MAP_ID];
        assert_eq!(old.map_metadata.as_ref().unwrap().version, "0.9.0");
        assert_eq!(old.summary.enabled, map_enabled);

        let mut request = import_version(&f, info_version, &[(JONNY_DLL, &new)]);
        downloaded_map(&f, &mut request, None);
        confirm_map_library(&f, request, &physical, OLD_LIBRARY, &new).await;

        assert_eq!(fs::read(map.join("scene")).unwrap(), SCENE);
        assert_eq!(fs::read(unrelated).unwrap(), b"keep this file");
        let installed = inventory::build(&f.state).unwrap();
        let updated = &installed.files[MAP_ID];
        assert_eq!(updated.map_metadata.as_ref().unwrap().version, info_version);
        assert_eq!(updated.summary.enabled, map_enabled);
        let relations = archive::read_map_relation_snapshots(&manifests);
        assert_eq!(
            relations.entries[MAP_REPO].installed_mapset_version,
            format!("v{VERSION}")
        );
        let library = &installed.files[&format!("map-dll:{}", inventory::key(JONNY_DLL))];
        assert_eq!(
            library.summary.bundle_parent_node_id.as_deref(),
            Some(MAP_ID)
        );
        assert!(!has_pending(&journal_root(&f)).unwrap());
    }
}

#[tokio::test]
async fn downloaded_map_preserves_loose_library_at_jonny_path() {
    let new = [OLD_LIBRARY, b"updated library"].concat();
    let requirement = RepositoryRelation {
        filename: Some("JonnyLevelScripts.dll".into()),
        location: Some(vec!["BepInEx/plugins".into()]),
        hash: Some(crate::archive::sha256_reader(new.as_slice()).unwrap()),
        ..requires("", "")
    };
    let f = setup(vec![], vec![requirement]);
    let request = verified_map(&f, &new);
    confirm_map_library(&f, request, JONNY_DLL, OLD_LIBRARY, &new).await;

    let f = setup(vec![], vec![]);
    let request = verified_map(&f, &new);
    let disabled = mods::disabled_dll_file(JONNY_DLL);
    confirm_map_library(&f, request, &disabled, OLD_LIBRARY, &new).await;
}

#[tokio::test]
async fn downloaded_map_only_registers_an_identical_disabled_library() {
    use crate::file_metadata::FileIdentity;

    let disabled = mods::disabled_dll_file(JONNY_DLL);
    let digest = crate::archive::sha256_reader(OLD_LIBRARY).unwrap();
    let requirement = RepositoryRelation {
        filename: Some(disabled.rsplit('/').next().unwrap().into()),
        location: Some(vec!["BepInEx/plugins".into()]),
        hash: Some(digest.clone()),
        ..requires("", "")
    };
    let f = setup(vec![], vec![requirement]);
    let path = f.game.join(&disabled);
    let active = f.game.join(JONNY_DLL);
    write(&path, OLD_LIBRARY);
    let identity = FileIdentity::capture(&path).unwrap().unwrap();
    let before = snapshot(&f);
    let plan = planning::create(&f.state, verified_map(&f, OLD_LIBRARY)).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    assert_eq!(snapshot(&f), before);
    assert!(prepared.untracked_overwrites.is_empty());
    assert!(
        prepared
            .result
            .evaluations
            .iter()
            .flat_map(|node| &node.runtime)
            .any(|row| {
                row.relation.hash.as_deref() == Some(digest.as_str())
                    && row.state == super::super::super::model::EvaluationState::Satisfied
                    && row.paths.contains(&disabled)
            })
    );

    let mut session = take(&f, &prepared);
    let roots = super::super::super::mutations::transaction_roots(&f.state, &session).unwrap();
    for owned in session.mutations.as_ref().unwrap() {
        let untouched = |target: &super::super::super::transaction::TransactionPath| {
            let target = target.resolve(&roots).unwrap();
            assert!(!path.starts_with(&target) && !active.starts_with(&target));
        };
        match &owned.mutation {
            Mutation::File(change) => untouched(&change.target),
            Mutation::Tree(change) => untouched(&change.target),
            Mutation::Move(change) => {
                untouched(&change.from);
                untouched(&change.to);
            }
        }
    }
    execution::commit(&f.state, &mut session, |_| {}).unwrap();
    assert_eq!(FileIdentity::capture(&path).unwrap(), Some(identity));
    assert_eq!(fs::read(&path).unwrap(), OLD_LIBRARY);
    assert!(!active.exists());
    assert!(!f.state.config.backups_dir().exists());
    assert_eq!(fs::read(installed_map(&f).join("scene")).unwrap(), SCENE);
    assert!(
        crate::level_sets::read_registered_plugins(&f.state.config.manifests_dir())
            .iter()
            .any(|plugin| plugin.dll == JONNY_DLL)
    );
    let installed = inventory::build(&f.state).unwrap();
    let node = &installed.files[&format!("map-dll:{}", inventory::key(JONNY_DLL))];
    assert!(!node.summary.enabled);
    assert_eq!(node.summary.members[0].role, Some(DllRole::Dependency));
    assert_eq!(node.summary.bundle_parent_node_id.as_deref(), Some(MAP_ID));
}

#[tokio::test]
async fn downloaded_map_refuses_an_identical_library_swapped_before_or_during_apply() {
    use crate::{file_metadata::FileIdentity, mod_changes::application_progress::Stage};

    for during_apply in [false, true] {
        let f = setup(vec![], vec![]);
        let disabled = mods::disabled_dll_file(JONNY_DLL);
        let target = f.game.join(&disabled);
        write(&target, OLD_LIBRARY);
        let original = FileIdentity::capture(&target).unwrap().unwrap();
        let plan = planning::create(&f.state, verified_map(&f, OLD_LIBRARY)).unwrap();
        let prepared = ready(prepare(&f, &plan).await);
        assert!(prepared.untracked_overwrites.is_empty());
        let before = snapshot(&f);
        let displaced = f.game.parent().unwrap().join("confirmed-original.dll");
        let swap = || {
            fs::rename(&target, &displaced).unwrap();
            write(&target, OLD_LIBRARY);
            let replacement = FileIdentity::capture(&target).unwrap().unwrap();
            assert_ne!(replacement, original);
            replacement
        };
        let mut replacement = (!during_apply).then(swap);
        let mut map_processed = false;
        let error = execution::commit(&f.state, &mut take(&f, &prepared), |progress| {
            for item in progress.items {
                if item.stage == Stage::Applying {
                    assert!(during_apply, "stale registration started live writes");
                    replacement.get_or_insert_with(swap);
                }
                map_processed |= item.key.node_id == MAP_ID && item.stage == Stage::Processed;
            }
        })
        .unwrap_err();
        assert_eq!(
            error,
            format!("modChanges.installTargetVerificationChanged?path={disabled}")
        );
        let replacement = replacement.expect("the swap must run");
        assert_eq!(FileIdentity::capture(&target).unwrap(), Some(replacement));
        assert_eq!(FileIdentity::capture(&displaced).unwrap(), Some(original));
        assert_eq!(fs::read(&target).unwrap(), OLD_LIBRARY);
        assert_eq!(fs::read(&displaced).unwrap(), OLD_LIBRARY);
        assert!(!f.game.join(JONNY_DLL).exists());
        assert!(!f.state.config.backups_dir().exists());
        assert!(!has_pending(&journal_root(&f)).unwrap());

        let manifests = f.state.config.manifests_dir();
        let registry = crate::level_sets::checked_registered_plugins(&manifests, true).unwrap();
        let relations = archive::read_map_relation_snapshots(&manifests);
        let after = snapshot(&f);
        assert_eq!(after[2], before[2], "no transaction records are retained");
        if during_apply {
            // The final registration guard fails after the writes. Whole-chain
            // application stops without rolling back the records it processed.
            assert!(map_processed);
            let map = installed_map(&f);
            assert_eq!(fs::read(map.join("scene")).unwrap(), SCENE);
            assert_eq!(
                fs::read(map.join("info")).unwrap(),
                live_game_info::bundle(MAP_NAME, AUTHOR, VERSION)
            );
            let [registered] = registry.as_slice() else {
                panic!("expected the applied map plugin registration");
            };
            assert_eq!(registered.dll, JONNY_DLL);
            assert_eq!(registered.owner.name, MAP_NAME);
            assert_eq!(registered.owner.author, AUTHOR);
            assert_eq!(
                relations.entries[MAP_REPO].installed_mapset_version,
                format!("v{VERSION}")
            );
        } else {
            assert!(!map_processed);
            assert_eq!(after, before);
            assert!(!installed_map(&f).exists());
            assert!(registry.is_empty());
            assert!(!manifests.join("map-relations.json").exists());
        }
    }
}

#[test]
fn downloaded_map_does_not_ignore_an_explicit_enable_of_the_loose_library() {
    for make_request in [
        verified_map as fn(&Fixture, &[u8]) -> PlanRequest,
        map_replacement_without_digest,
    ] {
        let f = setup(vec![], vec![]);
        write(
            &f.game.join(mods::disabled_dll_file(JONNY_DLL)),
            OLD_LIBRARY,
        );
        let scanned = inventory::build(&f.state).unwrap();
        let (id, _) = scanned
            .files
            .iter()
            .find(|(_, files)| {
                files
                    .summary
                    .members
                    .iter()
                    .any(|member| member.dll_file == JONNY_DLL)
            })
            .unwrap();
        let mut request = make_request(&f, OLD_LIBRARY);
        request.roots.push(RootRequest {
            intent: RootIntent {
                node_id: id.clone(),
                candidate_id: None,
                enabled: true,
                member_key: None,
            },
            asset_name: None,
        });
        assert_map_library_blocked(&f, request, "modChanges.installTargetOwned", JONNY_DLL);
    }
}

#[test]
fn only_a_catalog_receipt_and_the_same_map_allow_a_claim_without_a_digest() {
    use crate::mod_changes::downloaded_source::Source;

    let unknown = "modChanges.installTargetPluginIdentityUnknown";
    let owned = "modChanges.installTargetOwned";
    for (case, tag) in [
        ("catalog first install", unknown),
        ("different map with the same name", unknown),
        ("local first install", owned),
        ("local replacement", owned),
        ("direct replacement", unknown),
    ] {
        let f = setup(vec![], vec![]);
        write(&f.game.join(JONNY_DLL), OLD_LIBRARY);
        let mut request = import(&f, &[(JONNY_DLL, OLD_LIBRARY)]);
        match case {
            "catalog first install" => downloaded_map(&f, &mut request, None),
            "different map with the same name" => {
                let other = installed_map(&f).with_file_name("OtherMapDirectory");
                write(
                    &other.join("info"),
                    &live_game_info::bundle(MAP_NAME, "Different author", "0.9.0"),
                );
                write(&other.join("scene"), SCENE);
                downloaded_map(&f, &mut request, None);
            }
            "local first install" => (),
            "local replacement" => {
                write_manual_map(&f, true);
            }
            "direct replacement" => {
                write_manual_map(&f, true);
                let import = request.map_import.as_mut().unwrap();
                let path = Path::new(&import.zip_path);
                let id = uuid::Uuid::new_v4();
                f.state
                    .downloaded_sources
                    .record(
                        id,
                        path,
                        Fingerprint::capture(path).unwrap(),
                        Source::Map(None),
                        "map.zip",
                    )
                    .unwrap();
                import.download_id = Some(id);
            }
            _ => unreachable!(),
        }
        assert_map_library_blocked(&f, request, tag, JONNY_DLL);
    }
}

#[test]
fn map_replacement_does_not_treat_a_bad_digest_as_missing() {
    let wrong = "0".repeat(64);
    for digest in [wrong.as_str(), "malformed"] {
        let f = setup(vec![], vec![]);
        write_manual_map(&f, true);
        write(&f.game.join(JONNY_DLL), OLD_LIBRARY);
        let mut request = import(&f, &[(JONNY_DLL, OLD_LIBRARY)]);
        let zip = fs::File::open(&request.map_import.as_ref().unwrap().zip_path).unwrap();
        let actual = archive::sha256_reader(zip).unwrap();
        downloaded_map(&f, &mut request, Some(digest));
        let before = snapshot(&f);
        let error = planning::create(&f.state, request).unwrap_err();
        let expected = if digest == wrong {
            crate::locale_tag::with_params(
                "download.checksumMismatch",
                &[("expected", wrong.as_str()), ("actual", &actual)],
            )
        } else {
            "download.checksumFailed".into()
        };
        assert_eq!(error, expected);
        assert_eq!(snapshot(&f), before);
        assert!(!f.state.config.backups_dir().exists());
    }
}

#[test]
fn downloaded_map_refuses_uncertain_or_managed_libraries() {
    let known = mods::plugin_blob("com.example.plugin", "Plugin", VERSION);
    let unknown = [OLD_LIBRARY, b"BepInPlugin"].concat();
    for make_request in [
        verified_map as fn(&Fixture, &[u8]) -> PlanRequest,
        map_replacement_without_digest,
    ] {
        for (old, new) in [
            (known.as_slice(), OLD_LIBRARY),
            (OLD_LIBRARY, known.as_slice()),
            (unknown.as_slice(), OLD_LIBRARY),
            (OLD_LIBRARY, b"not a PE DLL".as_slice()),
        ] {
            let f = setup(vec![], vec![]);
            write(&f.game.join(JONNY_DLL), old);
            let request = make_request(&f, new);
            assert_map_library_blocked(
                &f,
                request,
                "modChanges.installTargetPluginIdentityUnknown",
                JONNY_DLL,
            );
        }
        for (case, tag) in [
            ("manifest", "modChanges.installTargetOwned"),
            ("map registry", "modChanges.installTargetMapProtected"),
            ("hard link", "modChanges.installTargetAliasesOrLink"),
            ("both states", "modChanges.installTargetHasBothStates"),
        ] {
            let f = setup(vec![], vec![]);
            let target = f.game.join(JONNY_DLL);
            write(&target, OLD_LIBRARY);
            match case {
                "manifest" => {
                    let manifest = archive::new_manifest(
                        "Other",
                        "v1",
                        BTreeMap::new(),
                        BTreeMap::new(),
                        vec![JONNY_DLL.into()],
                        vec![],
                    );
                    archive::write_manifest(&f.state.config.manifests_dir(), &manifest).unwrap();
                }
                "map registry" => write(
                    &f.state
                        .config
                        .manifests_dir()
                        .join(crate::level_sets::LEVEL_SET_PLUGIN_REGISTRY),
                    br#"{"version":1,"entries":[{"dll":"BepInEx/plugins/JonnyLevelScripts.dll","owner":{"name":"Other","author":"Other"}}]}"#,
                ),
                "hard link" => fs::hard_link(&target, f.game.join("other.dll")).unwrap(),
                "both states" => {
                    write(&f.game.join(mods::disabled_dll_file(JONNY_DLL)), OLD_LIBRARY);
                }
                _ => unreachable!(),
            }
            let request = make_request(&f, OLD_LIBRARY);
            let path = if case == "both states" {
                format!("{JONNY_DLL}%0A{JONNY_DLL}.disabled")
            } else {
                JONNY_DLL.into()
            };
            assert_map_library_blocked(&f, request, tag, &path);
        }
    }
}

fn assert_map_library_blocked(f: &Fixture, request: PlanRequest, tag: &str, path: &str) {
    let before = snapshot(f);
    let error = planning::create(&f.state, request).unwrap_err();
    let param = if tag == "modChanges.installTargetHasBothStates" {
        "paths"
    } else {
        "path"
    };
    assert_eq!(error, format!("{tag}?{param}={path}"));
    assert_eq!(snapshot(f), before);
    assert!(!f.state.config.backups_dir().exists());
}

#[test]
fn downloaded_map_cannot_replace_a_library_required_by_hash() {
    let guid = "com.example.consumer";
    let requirement = RepositoryRelation {
        filename: Some("JonnyLevelScripts.dll".into()),
        location: Some(vec!["BepInEx/plugins".into()]),
        hash: Some(crate::archive::sha256_reader(OLD_LIBRARY).unwrap()),
        ..requires("", "")
    };
    for make_request in [
        verified_map as fn(&Fixture, &[u8]) -> PlanRequest,
        map_replacement_without_digest,
    ] {
        let f = setup(
            vec![repository(
                "Consumer",
                guid,
                &[VERSION],
                vec![requirement.clone()],
            )],
            vec![],
        );
        install(&f, "Consumer", guid, VERSION, true);
        write(&f.game.join(JONNY_DLL), OLD_LIBRARY);
        let new = [OLD_LIBRARY, b"updated library"].concat();
        let request = make_request(&f, &new);
        let before = snapshot(&f);
        let plan = planning::create(&f.state, request).unwrap();
        assert_eq!(
            plan.result.status,
            SolveStatus::Unsatisfiable,
            "{:?}",
            plan.result
        );
        assert!(plan.result.blockers.iter().any(|blocker| {
            blocker.code == "required_file_missing"
                && blocker.owner_id.as_deref() == Some("mod:Consumer")
        }));
        assert_eq!(snapshot(&f), before);
        assert!(!f.state.config.backups_dir().exists());
    }
}

#[tokio::test]
async fn downloaded_map_library_replacement_rechecks_identity_after_prepare() {
    let f = setup(vec![], vec![]);
    let target = f.game.join(JONNY_DLL);
    write(&target, OLD_LIBRARY);
    let new = [OLD_LIBRARY, b"updated library"].concat();
    let request = map_replacement_without_digest(&f, &new);
    let plan = planning::create(&f.state, request).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    let backup = reviewed_backup(&f, &prepared, JONNY_DLL);
    fs::rename(&target, f.game.join("original.dll")).unwrap();
    write(&target, OLD_LIBRARY);
    let before = snapshot(&f);
    let error = execution::commit(&f.state, &mut take(&f, &prepared), |_| {
        panic!("stale confirmation started live writes")
    })
    .unwrap_err();
    assert_eq!(
        error,
        format!("modChanges.installTargetVerificationChanged?path={JONNY_DLL}")
    );
    assert_eq!(snapshot(&f), before);
    assert!(!backup.exists());
}

#[cfg(windows)]
#[tokio::test]
async fn downloaded_map_cannot_replace_a_library_that_becomes_unreadable() {
    use std::os::windows::fs::OpenOptionsExt;

    let f = setup(vec![], vec![]);
    let target = f.game.join(JONNY_DLL);
    write(&target, OLD_LIBRARY);
    let request = map_replacement_without_digest(&f, OLD_LIBRARY);
    let plan = planning::create(&f.state, request).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    assert!(prepared.untracked_overwrites.is_empty());
    let before = snapshot(&f);
    let exclusive = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(target)
        .unwrap();
    let error = execution::commit(&f.state, &mut take(&f, &prepared), |_| {
        panic!("unreadable original allowed live writes")
    })
    .unwrap_err();
    drop(exclusive);
    assert_eq!(
        error,
        format!("modChanges.installTargetUnreadable?path={JONNY_DLL}")
    );
    assert_eq!(snapshot(&f), before);
    assert!(!f.state.config.backups_dir().exists());
    assert!(crate::level_sets::read_registered_plugins(&f.state.config.manifests_dir()).is_empty());
}

#[tokio::test]
#[ignore = "requires the original OC2_JONNY_3610_ZIP"]
async fn downloaded_map_preserves_the_real_jonny_3610_library() {
    use std::io::Read;

    let source = PathBuf::from(std::env::var_os("OC2_JONNY_3610_ZIP").unwrap());
    let f = setup(vec![], vec![]);
    let zip = f._temp.path().join("jonny-3.6.10.zip");
    fs::copy(&source, &zip).unwrap();
    let digest = "4ea14fdc299b2c07208cf80f1347d09a57cd15e19ce1eefbf5b04cbdbda37bdb";
    assert_eq!(
        Fingerprint::capture(&zip).unwrap(),
        Fingerprint::File {
            size: 29_666_265,
            sha256: digest.to_owned(),
        }
    );
    let mut archive = zip::ZipArchive::new(fs::File::open(&zip).unwrap()).unwrap();
    let mut read_entry = |name: &str| {
        let mut bytes = Vec::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        bytes
    };
    let new = read_entry(JONNY_DLL);
    let loader = "BepInEx/plugins/JonnyLevelLoaderPlugin.dll";
    let expected_loader = read_entry(loader);
    assert!(mods::parse_bepin_plugin_metadata(&new).is_none());
    assert!(mods::parse_bepin_plugin_metadata(&expected_loader).is_some());
    let mut request = PlanRequest {
        map_import: Some(MapImport {
            zip_path: zip.to_string_lossy().into_owned(),
            download_id: None,
            selected: vec![],
            origin: None,
        }),
        ..Default::default()
    };
    catalog_map(
        &f,
        &mut request,
        "3.6.10",
        "jonnylevelset_v3.6.10.zip",
        Some(digest),
    );
    let old = [new.as_slice(), b"prior fixture"].concat();
    confirm_map_library(&f, request, JONNY_DLL, &old, &new).await;
    assert_eq!(fs::read(f.game.join(loader)).unwrap(), expected_loader);
    let installed = inventory::build(&f.state).unwrap();
    assert!(installed.files.values().any(|files| {
        files.summary.enabled
            && files.map_metadata.as_ref().is_some_and(|metadata| {
                metadata.name == "JonnyLevelSet"
                    && metadata.author == "Jonny"
                    && metadata.version == "0.42"
            })
    }));
}
