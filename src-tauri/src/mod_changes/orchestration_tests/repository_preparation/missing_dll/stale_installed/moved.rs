use super::*;
use crate::mod_changes::orchestration_tests::local_framework_zip::{manual_request, stage_preview};

async fn local(test: &ReinstallFixture, path: &str, dll: &[u8]) -> PreparationOutcome {
    let preview = stage_preview(&test.fixture, ASSET, &zip(&[(path, dll)]));
    prepare_selection(test, manual_request(preview))
        .await
        .unwrap()
}

#[tokio::test]
async fn moved_guid_returns_to_the_recorded_path_for_release_and_local_zip() {
    for manual in [false, true] {
        let test = with_installed(setup(true));
        test.write_record(&test.old_record());
        let f = &test.fixture;
        let before = test.fingerprints();
        let moved = fs::read(f.game.join(CURRENT)).unwrap();
        let outcome = if manual {
            local(&test, DLL, &mod_dll()).await
        } else {
            test.prepare().await
        };
        assert_eq!(outcome.error, None, "manual={manual}");
        assert!(outcome.manifest_overwrite.is_none());
        let plan = outcome.plan.unwrap();
        assert!(plan.prepared);
        assert_eq!(test.fingerprints(), before);
        let copies = plan
            .retired_mod_copies
            .values()
            .flatten()
            .collect::<Vec<_>>();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].dll_file, CURRENT);
        assert!(copies[0].recycle);
        execution::commit(&f.state, &mut take(f, &plan), |_| {}).unwrap();
        assert!(!f.game.join(CURRENT).exists());
        assert_eq!(fs::read(f.game.join(TARGET)).unwrap(), mod_dll());
        let manifests = archive::read_manifests(&test.manifests_dir());
        assert_eq!(manifests.len(), 1);
        let record = &manifests[0];
        assert_eq!(record.repository_id, REPO);
        assert_eq!(record.files, [TARGET]);
        assert_eq!(record.is_manual(), manual);
        assert_eq!(record.repository_binding.is_none(), manual);
        let recycled = crate::recycle_bin::verified_payload_records(
            &f.state.config.mod_recycle_bin_dir(),
            &f.game,
            |_| true,
        )
        .unwrap();
        assert!(
            recycled
                .iter()
                .flat_map(|entry| &entry.files)
                .any(|file| { file.relative == CURRENT && fs::read(&file.path).unwrap() == moved })
        );
    }
}

#[tokio::test]
async fn moved_guid_local_zip_can_choose_a_third_path_without_leaving_a_stale_record() {
    let test = with_installed(setup(true));
    test.write_record(&test.old_record());
    let outcome = local(&test, "FixtureMod/v2.0.0/Fixture.dll", &mod_dll()).await;
    assert_eq!(outcome.error, None);
    let f = &test.fixture;
    execution::commit(&f.state, &mut take(f, &outcome.plan.unwrap()), |_| {}).unwrap();
    let records = archive::read_manifests(&test.manifests_dir());
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].repository_id, REPO);
    assert_eq!(records[0].files, [relocated::DESTINATION]);
    assert!(records[0].is_manual());
}

#[tokio::test]
async fn moved_guid_cannot_authorize_an_unrelated_dll_or_resource() {
    let other = mods::plugin_blob("other", "Unrelated", "1.0.0");
    for resource in [false, true] {
        let test = with_installed(setup(true));
        let mut record = test.old_record();
        let extra = if resource {
            record.files.push(RESIDUE.into());
            (RESIDUE, b"new".as_slice())
        } else {
            (TARGET, other.as_slice())
        };
        test.write_record(&record);
        let before = test.fingerprints();
        let bytes = zip(&[("BepInEx/plugins/Package/new.dll", &mod_dll()), extra]);
        let conflict_path = extra.0;
        let preview = stage_preview(&test.fixture, ASSET, &bytes);
        let outcome = prepare_selection(&test, manual_request(preview))
            .await
            .unwrap();
        assert_failed(&outcome, conflict_path);
        assert!(
            outcome.error.as_deref().unwrap().contains(conflict_path),
            "{:?}",
            outcome.error
        );
        assert!(outcome.manifest_overwrite.is_none());
        assert_eq!(test.fingerprints(), before);
    }
}

#[tokio::test]
async fn moved_guid_keeps_live_writes_if_the_opposite_variant_appears_during_commit() {
    let test = with_installed(setup(true));
    test.write_record(&test.old_record());
    assert_live_writes_kept_on_variant_restore(&test, TARGET, TARGET).await;
}

#[tokio::test]
async fn moved_guid_recognizes_a_disabled_and_renamed_dll() {
    let test = with_installed(setup(true));
    let f = &test.fixture;
    let disabled = "BepInEx/plugins/Renamed.dll.disabled";
    fs::rename(f.game.join(CURRENT), f.game.join(disabled)).unwrap();
    test.fixture.wait_for_external_edit();
    let mut record = test.old_record();
    record.files = vec![mods::disabled_dll_file(TARGET)];
    test.write_record(&record);
    let outcome = local(&test, DLL, &mod_dll()).await;
    assert_eq!(outcome.error, None);
    let ready = outcome.plan.unwrap();
    assert!(
        ready
            .retired_mod_copies
            .values()
            .flatten()
            .any(|copy| copy.dll_file == disabled)
    );
    execution::commit(&f.state, &mut take(f, &ready), |_| {}).unwrap();
    assert!(!f.game.join(disabled).exists());
    let saved = archive::read_manifest(&test.manifests_dir(), REPO).unwrap();
    assert_eq!(saved.files.len(), 1);
    assert_eq!(mods::canonical_dll_name(&saved.files[0]), TARGET);
    assert_eq!(fs::read(f.game.join(&saved.files[0])).unwrap(), mod_dll());
    assert_ne!(
        f.game.join(TARGET).exists(),
        f.game.join(mods::disabled_dll_file(TARGET)).exists()
    );
}

#[tokio::test]
async fn moved_guid_rechecks_both_target_variants_before_commit() {
    for path in [TARGET.to_owned(), mods::disabled_dll_file(TARGET)] {
        let test = with_installed(setup(true));
        test.write_record(&test.old_record());
        let plan = prepared_plan(test.prepare().await, TAG);
        let f = &test.fixture;
        write(&f.game.join(&path), b"external file");
        let before = test.fingerprints();
        execution::commit(&f.state, &mut take(f, &plan), |_| {}).unwrap_err();
        assert_eq!(test.fingerprints(), before);
    }
}
