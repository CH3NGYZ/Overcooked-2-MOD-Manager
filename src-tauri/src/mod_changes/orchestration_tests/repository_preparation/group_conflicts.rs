use super::*;

#[tokio::test]
async fn confirmed_group_conflict_disables_the_manual_dll_without_uninstalling_it() {
    const DEFAULT: &str = "DefaultMember";
    const DEFAULT_GUID: &str = "fixture.default-member";
    const MANUAL_GUID: &str = "fixture.unlisted-member";
    const MANUAL_DLL: &str = "BepInEx/plugins/Unlisted.dll";
    let asset = "Selected.zip";
    let bytes = zip(&[(DLL, &mod_dll())]);
    let server = Server::new(vec![bytes.clone()], false);
    let choices = [(MANUAL_GUID, false), (DEFAULT_GUID, true)]
        .into_iter()
        .map(|(guid, install_by_default)| RepositoryRelation {
            group: "alternatives".into(),
            optional: true,
            install_by_default,
            ..requires(guid, ">=1")
        })
        .collect();
    let mut owner = repository(REPO, GUID, &["2.0.0"], choices);
    owner.asset_rules[0].value = asset.into();
    owner.cached_releases[0].assets = vec![served(&server, 0, asset, &bytes)];
    let conflict = RepositoryRelation {
        kind: RelationKind::Conflicts,
        ..requires(MANUAL_GUID, "")
    };
    let f = fixture(vec![
        owner,
        repository(DEFAULT, DEFAULT_GUID, &[], vec![conflict]),
    ]);
    write(&f.game.join("BepInEx/core/BepInEx.dll"), PE);
    let default = install(&f, DEFAULT, DEFAULT_GUID, "2.0.0", true);
    let manual_bytes = mods::plugin_blob(MANUAL_GUID, "Unlisted", "1.0.0");
    write(&f.game.join(MANUAL_DLL), &manual_bytes);
    let before = Fingerprint::capture(&f.game).unwrap();

    let assert_plan = |plan: &ChangePlan| {
        assert_eq!(plan.result.actions.len(), 2, "{:?}", plan.result);
        assert!(
            plan.result
                .actions
                .iter()
                .any(|action| action.kind == ActionKind::Disable)
        );
        assert!(plan.result.default_installs.is_empty());
    };
    let plan = select_plan(&f, REPO, TAG, asset);
    assert_plan(&plan);
    let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    assert_eq!(outcome.progress.stage, PreparationStage::Ready);
    let items = &outcome.progress.items;
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|item| item.stage == ItemStage::Ready));
    assert_eq!(
        items.iter().filter(|item| item.download.is_some()).count(),
        1
    );
    let ready = outcome.plan.unwrap();
    assert!(ready.prepared);
    assert_eq!(ready.result.status, SolveStatus::Ready);
    assert_plan(&ready);
    assert_eq!(Fingerprint::capture(&f.game).unwrap(), before);
    let mut session = take(&f, &ready);
    super::super::super::execution::commit(&f.state, &mut session, |_| {}).unwrap();
    assert_eq!(server.request_count(), 1);
    assert!(f.game.join(default).is_file());
    assert!(!f.game.join(MANUAL_DLL).exists());
    assert_eq!(
        fs::read(f.game.join(mods::disabled_dll_file(MANUAL_DLL))).unwrap(),
        manual_bytes
    );
}
