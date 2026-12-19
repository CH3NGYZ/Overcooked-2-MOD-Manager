use super::*;

const GUID: &str = "fixture.bundled-runtime";
const LOOSE_DLL: &str = "BepInEx/plugins/Loose/Runtime.dll";
const NEIGHBOR: &str = "BepInEx/plugins/Loose/config.txt";

fn old_dll(f: &Fixture, version: &str) -> Vec<u8> {
    let old = mods::plugin_blob(GUID, "Standalone Runtime", version);
    write(&f.game.join(LOOSE_DLL), &old);
    old
}

fn bundled_zip(f: &Fixture, filename: &str, external: bool) -> PlanRequest {
    let path = if external {
        EXTERNAL_DLL.to_owned()
    } else {
        format!(
            "{}/levels/{MAP_NAME}/{filename}",
            crate::framework::DIYLEVEL_DIR
        )
    };
    import(
        f,
        &[(&path, &mods::plugin_blob(GUID, "Map Runtime", "1.4.2"))],
    )
}

fn assert_retirement(plan: &ChangePlan) {
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    assert_eq!(plan.retired_mod_copies.len(), 1);
    let [copy] = plan.retired_mod_copies[MAP_ID].as_slice() else {
        panic!("expected one standalone DLL under the map's confirmation row");
    };
    assert_eq!(copy.dll_file, LOOSE_DLL);
    assert_eq!(copy.version, "1.3.3");
    assert!(copy.recycle);
    assert!(copy.resource_files.is_empty());
    assert!(copy.manifest_id.is_none());
    assert!(
        !plan
            .result
            .actions
            .iter()
            .any(|action| action.kind == ActionKind::Disable)
    );
}

fn assert_only_new_provider(f: &Fixture, path: &str) {
    let rescanned = inventory::build(&f.state).unwrap();
    let providers = super::super::super::evaluate::targets(&rescanned.inventory, GUID, false);
    let [(_, plugin)] = providers.as_slice() else {
        panic!("expected exactly one physical copy after installation");
    };
    assert!(plugin.enabled);
    assert_eq!(
        plugin.member_key.as_deref(),
        Some(inventory::key(path).as_str())
    );
    assert_eq!(plugin.version.as_deref(), Some("1.4.2"));
}

#[tokio::test]
async fn explicit_map_recycles_only_the_loose_dll_it_supersedes_after_confirmation() {
    let f = setup(vec![], vec![requires(GUID, ">=1.3.0")]);
    let old = old_dll(&f, "1.3.3");
    write(&f.game.join(NEIGHBOR), b"not part of either package");
    let request = bundled_zip(&f, "nested/Runtime.dll", false);
    let recycle = f.state.config.mod_recycle_bin_dir();
    let before = snapshot(&f);
    let plan = planning::create(&f.state, request.clone()).unwrap();
    assert_retirement(&plan);
    let prepared = ready(prepare(&f, &plan).await);
    assert_retirement(&prepared);
    assert_eq!(snapshot(&f), before);
    assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
    execution::cancel(&f.state, &prepared.plan_id).unwrap();
    assert_eq!(snapshot(&f), before);
    assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());

    let plan = planning::create(&f.state, request).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    assert!(!f.game.join(LOOSE_DLL).exists());
    assert!(!f.game.join(mods::disabled_dll_file(LOOSE_DLL)).exists());
    assert_eq!(
        fs::read(f.game.join(NEIGHBOR)).unwrap(),
        b"not part of either package"
    );
    let entries = crate::recycle_bin::list(&recycle).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("expected one recycled standalone DLL");
    };
    let payload = recycle.join(&entry.id).join("files");
    assert_eq!(fs::read(payload.join(LOOSE_DLL)).unwrap(), old);
    assert_eq!(
        fs::read_dir(payload.join("BepInEx/plugins/Loose"))
            .unwrap()
            .count(),
        1
    );
    let new = installed_map(&f).join("nested/Runtime.dll");
    assert_only_new_provider(&f, &inventory::relative(&f.game, &new).unwrap());
}

#[tokio::test]
async fn explicit_map_recycles_a_matching_filename_conflict_once() {
    let conflict = RepositoryRelation {
        kind: RelationKind::Conflicts,
        filename: Some("Runtime.dll".into()),
        location: Some(vec!["BepInEx/plugins/Loose".into()]),
        ..requires("", "")
    };
    let f = setup(vec![], vec![conflict]);
    let old = old_dll(&f, "1.3.3");
    let plan = planning::create(&f.state, bundled_zip(&f, "Runtime.dll", false)).unwrap();
    assert_retirement(&plan);
    assert!(plan.file_conflict_removals.is_empty());
    let prepared = ready(prepare(&f, &plan).await);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    let recycle = f.state.config.mod_recycle_bin_dir();
    let entries = crate::recycle_bin::list(&recycle).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("expected one recycle record for the same file");
    };
    assert_eq!(
        fs::read(recycle.join(&entry.id).join("files").join(LOOSE_DLL)).unwrap(),
        old
    );
    assert!(!f.game.join(LOOSE_DLL).exists());
}

#[tokio::test]
async fn explicit_map_upgrade_with_relocated_registered_dll_rolls_back_as_one_batch() {
    let f = setup(vec![], vec![]);
    let map = installed_map(&f);
    write(
        &map.join("info"),
        &live_game_info::bundle(MAP_NAME, AUTHOR, "0.9.0"),
    );
    write(&map.join("scene"), b"old map");
    let old = old_dll(&f, "1.3.3");
    let request = bundled_zip(&f, "unused", true);
    let before = snapshot(&f);
    let recycle = f.state.config.mod_recycle_bin_dir();
    let plan = planning::create(&f.state, request.clone()).unwrap();
    assert_retirement(&plan);
    let prepared = ready(prepare(&f, &plan).await);
    assert_retirement(&prepared);
    assert_eq!(snapshot(&f), before);
    let mut session = take(&f, &prepared);
    let roots = super::super::super::mutations::transaction_roots(&f.state, &session).unwrap();
    let transaction = crate::mod_changes::transaction::prepare(
        &journal_root(&f),
        &roots,
        session
            .mutations
            .take()
            .unwrap()
            .into_iter()
            .map(|owned| owned.mutation)
            .collect(),
    )
    .unwrap();
    assert_eq!(
        transaction
            .apply_checked(
                || false,
                || Ok(()),
                || {
                    assert!(!f.game.join(LOOSE_DLL).exists());
                    assert!(f.game.join(EXTERNAL_DLL).is_file());
                    assert_eq!(fs::read(map.join("scene")).unwrap(), SCENE);
                    let entries = crate::recycle_bin::list(&recycle).unwrap();
                    assert!(entries.iter().any(|entry| {
                        fs::read(recycle.join(&entry.id).join("files").join(LOOSE_DLL))
                            .is_ok_and(|bytes| bytes == old)
                    }));
                    Err("injected map commit failure".into())
                },
                |_| {}
            )
            .unwrap_err(),
        "injected map commit failure"
    );
    assert_eq!(snapshot(&f)[..2], before[..2]);
    assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
    assert!(!has_pending(&journal_root(&f)).unwrap());

    let plan = planning::create(&f.state, request).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    assert_only_new_provider(&f, EXTERNAL_DLL);
    assert!(
        crate::level_sets::read_registered_plugins(&f.state.config.manifests_dir())
            .iter()
            .any(|entry| entry.dll == EXTERNAL_DLL)
    );
}

fn assert_duplicate_stays(f: &Fixture) {
    let request = bundled_zip(f, "Runtime.dll", false);
    let before = snapshot(f);
    match planning::create(&f.state, request) {
        Err(error) => assert!(
            error.starts_with("modChanges.duplicatePluginRuntime?"),
            "{error}"
        ),
        Ok(plan) => {
            assert_ne!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
            assert!(plan.retired_mod_copies.is_empty());
            execution::cancel(&f.state, &plan.plan_id).unwrap();
        }
    }
    assert_eq!(snapshot(f), before);
    assert!(
        crate::recycle_bin::list(&f.state.config.mod_recycle_bin_dir())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn explicit_map_does_not_recycle_ambiguous_newer_or_owned_dlls() {
    for case in [
        "newer",
        "unknown",
        "other disabled copy",
        "counterpart",
        "manifest",
        "hard link",
    ] {
        let f = setup(vec![], vec![]);
        let old = old_dll(
            &f,
            match case {
                "newer" => concat!("1.4.2", ".1"),
                "unknown" => "999999999999999999999.0.0",
                _ => "1.3.3",
            },
        );
        match case {
            "other disabled copy" => {
                write(&f.game.join("BepInEx/plugins/Second.dll.disabled"), &old)
            }
            "counterpart" => write(
                &f.game.join(mods::disabled_dll_file(LOOSE_DLL)),
                b"occupied",
            ),
            "manifest" => {
                let manifest = archive::new_manifest(
                    "fixture-loose-record",
                    "v1.3.3",
                    BTreeMap::new(),
                    BTreeMap::new(),
                    vec![LOOSE_DLL.into()],
                    vec![],
                );
                archive::write_manifest(&f.state.config.manifests_dir(), &manifest).unwrap();
            }
            "hard link" => {
                fs::hard_link(f.game.join(LOOSE_DLL), f.game.join("runtime-link")).unwrap()
            }
            _ => (),
        }
        assert_duplicate_stays(&f);
    }
}

#[test]
fn explicit_map_does_not_take_over_external_guid_or_filename_requirements() {
    for required in [
        requires(GUID, ">=1.3.0"),
        RepositoryRelation {
            filename: Some("Runtime.dll".into()),
            location: Some(vec!["BepInEx/plugins/Loose".into()]),
            ..requires("", "")
        },
    ] {
        let f = setup(
            vec![repository(EXTRA, EXTRA_GUID, &[VERSION], vec![required])],
            vec![],
        );
        old_dll(&f, "1.3.3");
        install(&f, EXTRA, EXTRA_GUID, VERSION, true);
        assert_duplicate_stays(&f);
    }
}

#[tokio::test]
async fn disabled_map_member_does_not_recycle_a_live_standalone_dll() {
    let f = setup(vec![], vec![]);
    let old = old_dll(&f, "1.3.3");
    let plan = planning::create(&f.state, bundled_zip(&f, "Runtime.dll.disabled", false)).unwrap();
    assert!(plan.retired_mod_copies.is_empty());
    let prepared = ready(prepare(&f, &plan).await);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    assert_eq!(fs::read(f.game.join(LOOSE_DLL)).unwrap(), old);
    assert!(installed_map(&f).join("Runtime.dll.disabled").is_file());
}

#[test]
fn a_map_cannot_retire_a_dll_it_still_requires_at_its_original_location() {
    let requirement = RepositoryRelation {
        location: Some(vec!["BepInEx/plugins/Loose".into()]),
        ..requires(GUID, ">=1.3.0,<1.4.0")
    };
    let f = setup(vec![], vec![requirement]);
    old_dll(&f, "1.3.3");
    assert_duplicate_stays(&f);
}

#[tokio::test]
async fn unselected_map_dll_does_not_authorize_retirement() {
    let f = setup(vec![], vec![]);
    let old = old_dll(&f, "1.3.3");
    let dir = format!("{}/levels/Unselected", crate::framework::DIYLEVEL_DIR);
    let info = live_game_info::bundle("Unselected", AUTHOR, VERSION);
    let incoming = mods::plugin_blob(GUID, "Unselected Runtime", "1.4.2");
    let request = import(
        &f,
        &[
            (&format!("{dir}/info"), &info),
            (&format!("{dir}/Runtime.dll"), &incoming),
        ],
    );
    let plan = planning::create(&f.state, request).unwrap();
    assert_map_only(&plan);
    assert!(plan.retired_mod_copies.is_empty());
    let prepared = ready(prepare(&f, &plan).await);
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    assert!(installed_map(&f).is_dir());
    assert!(!installed_map(&f).with_file_name("Unselected").exists());
    assert_eq!(fs::read(f.game.join(LOOSE_DLL)).unwrap(), old);
}

#[tokio::test]
async fn new_counterpart_after_preparation_invalidates_the_retirement() {
    let f = setup(vec![], vec![]);
    old_dll(&f, "1.3.3");
    let plan = planning::create(&f.state, bundled_zip(&f, "Runtime.dll", false)).unwrap();
    let prepared = ready(prepare(&f, &plan).await);
    assert_retirement(&prepared);
    write(
        &f.game.join(mods::disabled_dll_file(LOOSE_DLL)),
        b"appeared after preparation",
    );
    let before = snapshot(&f);
    let error = execution::commit(&f.state, &mut take(&f, &prepared), |_| {
        panic!("live write started")
    })
    .unwrap_err();
    assert!(
        error == "modChanges.targetChanged"
            || error.starts_with("modChanges.fileOwnershipConflict?"),
        "{error}"
    );
    assert_eq!(snapshot(&f), before);
    assert!(
        crate::recycle_bin::list(&f.state.config.mod_recycle_bin_dir())
            .unwrap()
            .is_empty()
    );
}
