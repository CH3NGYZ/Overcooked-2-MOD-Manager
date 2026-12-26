use super::*;

fn without_record_select_the_other_mirror(test: &WLoaderFixture) {
    let service = &test.fixture.state.config;
    let mut config = service.load().unwrap();
    let old_id = &test.old.repository_id;
    let previous_region = config
        .repositories
        .iter()
        .find(|repo| &repo.id == old_id)
        .unwrap()
        .region
        .clone()
        .unwrap();
    for repo in &mut config.repositories {
        repo.repository_group = Some("wloader".into());
    }
    config.repositories.push(repository(
        "RuntimeDependent",
        "fixture.runtime-dependent",
        &["1.0.0"],
        vec![requires(RUNTIME_WLOADER_GUID, ">=4.2.0,<5")],
    ));
    service
        .save_with_selection(&mut config, Some(&previous_region), None)
        .unwrap();
    crate::repository_sources::replacements::authorize_child_sources(
        &mut config,
        crate::repository_sources::DEFAULT_INDEX_ID,
        &[SOURCE.into()],
        service.data_selection().1,
    );
    service.save(&config).unwrap();
    fs::remove_file(service.manifests_dir().join(format!("{old_id}.toml"))).unwrap();
    test.fixture.wait_for_external_edit();
    write(
        &test
            .fixture
            .game
            .join("BepInEx/plugins/RuntimeDependent/RuntimeDependent.dll"),
        &mods::plugin_blob("fixture.runtime-dependent", "RuntimeDependent", "1.0.0"),
    );
    let live = inventory::build(&test.fixture.state).unwrap();
    let previous = live.files.get(&format!("mod:{old_id}")).unwrap();
    assert!(previous.manifests.is_empty());
    assert_eq!(previous.summary.members.len(), 2);
}

#[tokio::test]
async fn wloader_without_a_manifest_can_switch_mirrors_without_rewriting_identical_files() {
    for china in [false, true] {
        let test = WLoaderFixture::new(china);
        without_record_select_the_other_mirror(&test);
        let before = test.snapshot();
        let paths = test
            .files
            .each_ref()
            .map(|(path, _)| test.fixture.game.join(path));
        let identities = paths
            .each_ref()
            .map(|path| FileIdentity::capture(path).unwrap());

        let initial = test.plan_switch();
        assert_eq!(
            initial.result.status,
            SolveStatus::Ready,
            "{:?}",
            initial.result.blockers
        );
        assert!(initial.result.evaluations.iter().any(|node| {
            node.node_id == "mod:RuntimeDependent"
                && node.runtime.iter().any(|edge| {
                    edge.relation.guid == RUNTIME_WLOADER_GUID
                        && edge.state == crate::mod_changes::model::EvaluationState::Satisfied
                        && edge.targets == [format!("mod:{}", test.next_id)]
                })
        }));
        assert_eq!(test.snapshot(), before);
        let outcome =
            preparation::prepare(test.fixture.state.clone(), initial.plan_id, |_| {}).await;
        let ready = prepared_plan(outcome, &test.next.tag);
        assert!(ready.retired_mod_copies.is_empty());
        assert!(ready.untracked_overwrites.is_empty());
        let mut session = take(&test.fixture, &ready);
        execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

        assert_eq!(test.snapshot().0, before.0);
        assert_eq!(
            paths
                .each_ref()
                .map(|path| FileIdentity::capture(path).unwrap()),
            identities
        );
        test.assert_manifest();
    }
}

#[tokio::test]
async fn wloader_without_a_manifest_recycles_only_the_replaced_core_after_confirmation() {
    for apply in [false, true] {
        let test = WLoaderFixture::new(false);
        let core = test.fixture.game.join(game_path(CORE));
        let mut previous = test.files[0].1.clone();
        previous.extend_from_slice(b"different live DLL bytes");
        write(&core, &previous);
        without_record_select_the_other_mirror(&test);
        let user_file = test
            .fixture
            .game
            .join(game_path("OC2DIYLevelRuntimeWLoader/local.txt"));
        write(&user_file, b"user data");
        let recycle = test.fixture.state.config.mod_recycle_bin_dir();
        let before = test.snapshot();
        let helper = test.fixture.game.join(game_path(HELPER));
        let helper_identity = FileIdentity::capture(&helper).unwrap();

        let ready = test.ready_switch().await;
        let copies = &ready.retired_mod_copies[&format!("mod:{}", test.next_id)];
        let [copy] = copies.as_slice() else {
            panic!("{copies:?}")
        };
        assert!(copy.recycle);
        assert_eq!(copy.dll_file, game_path(CORE));
        assert!(copy.resource_files.is_empty());
        assert_eq!(test.snapshot(), before);
        assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
        if !apply {
            execution::cancel(&test.fixture.state, &ready.plan_id).unwrap();
            assert_eq!(test.snapshot(), before);
            assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
            continue;
        }
        let mut session = take(&test.fixture, &ready);
        execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

        let records =
            crate::recycle_bin::verified_payload_records(&recycle, &test.fixture.game, |_| true)
                .unwrap();
        let [record] = records.as_slice() else {
            panic!("expected one recycled DLL")
        };
        let [file] = record.files.as_slice() else {
            panic!("expected only the old core")
        };
        assert_eq!(file.relative, game_path(CORE));
        assert_eq!(fs::read(&file.path).unwrap(), previous);
        assert_eq!(fs::read(&core).unwrap(), test.files[0].1);
        assert_eq!(FileIdentity::capture(&helper).unwrap(), helper_identity);
        assert_eq!(fs::read(&user_file).unwrap(), b"user data");
        let manifests = archive::read_manifests(&test.fixture.state.config.manifests_dir());
        assert_eq!(manifests.len(), 1);
        assert_eq!(manifests[0].repository_binding.as_ref(), Some(&test.next));
    }
}

#[tokio::test]
async fn wloader_without_a_manifest_does_not_infer_sibling_or_resource_ownership() {
    for (incoming_helper, change_resource, error) in [
        (RENAMED_HELPER, false, "modChanges.duplicateReleasePayload"),
        (HELPER, true, "modChanges.installTargetResidueDiffers"),
    ] {
        let test = WLoaderFixture::with_helper(false, incoming_helper);
        without_record_select_the_other_mirror(&test);
        if change_resource {
            write(
                &test.fixture.game.join(game_path(RESOURCE)),
                b"locally modified",
            );
        }
        let before = test.snapshot();
        let result = test.prepare().await;
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|message| message.starts_with(error)),
            "{:?}",
            result.error
        );
        assert_eq!(test.snapshot(), before);
        assert!(
            crate::recycle_bin::list(&test.fixture.state.config.mod_recycle_bin_dir())
                .unwrap()
                .is_empty()
        );
    }
}
