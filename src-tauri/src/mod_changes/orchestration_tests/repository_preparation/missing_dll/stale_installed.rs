use super::*;
use serde_json::{Value, json};

#[path = "stale_installed/moved.rs"]
mod moved;

const CURRENT: &str = "BepInEx/plugins/FixtureMod/v1.5.0/Fixture.dll";
const RESIDUE: &str = "BepInEx/plugins/FixtureMod/v1.0.0/previous.txt";

fn setup_installed() -> ReinstallFixture {
    with_installed(relocated::setup_relocation())
}

fn with_installed(test: ReinstallFixture) -> ReinstallFixture {
    let mut installed = PE.to_vec();
    installed.extend(mods::plugin_blob(GUID, REPO, "1.5.0"));
    write(&test.fixture.game.join(CURRENT), &installed);
    test
}

fn stale_record(test: &ReinstallFixture) -> archive::InstallManifest {
    archive::InstallManifest {
        files: vec![relocated::PREVIOUS.into()],
        ..test.old_record()
    }
}

fn manifest_path(test: &ReinstallFixture) -> PathBuf {
    test.manifests_dir().join(format!("{REPO}.toml"))
}

fn write_stale_record_with_residue(test: &ReinstallFixture) {
    let mut record = stale_record(test);
    record.files.push(RESIDUE.into());
    write(&test.fixture.game.join(RESIDUE), b"previous resource");
    test.write_record(&record);
}

fn overwrite_offer(outcome: &PreparationOutcome) -> Value {
    serde_json::to_value(outcome).unwrap()["manifestOverwrite"].clone()
}

fn overwrite_intent(offer: &Value) -> Value {
    assert_eq!(offer["repositoryId"], REPO);
    assert!(
        offer["fingerprint"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );
    json!({ "repositoryId": REPO, "fingerprint": offer["fingerprint"] })
}

async fn prepare_with_intent(
    test: &ReinstallFixture,
    intent: Value,
) -> Result<PreparationOutcome, String> {
    let mut selection: PlanRequest = serde_json::from_value(json!({ "manifestOverwrite": intent }))
        .expect("the explicit overwrite intent must deserialize");
    let mut roots = request(REPO, Some(TAG), true).roots;
    roots[0].asset_name = Some(ASSET.into());
    selection.roots = roots;
    prepare_selection(test, selection).await
}

async fn prepare_selection(
    test: &ReinstallFixture,
    selection: PlanRequest,
) -> Result<PreparationOutcome, String> {
    let plan = planning::create(&test.fixture.state, selection)?;
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    assert!(!plan.prepared);
    Ok(preparation::prepare(test.fixture.state.clone(), plan.plan_id, |_| {}).await)
}

fn assert_failed(outcome: &PreparationOutcome, case: &str) {
    assert_eq!(outcome.progress.stage, PreparationStage::Failed, "{case}");
    assert!(outcome.plan.is_none(), "{case}");
    assert!(outcome.error.is_some(), "{case}");
}

fn assert_updated(test: &ReinstallFixture) {
    let game = &test.fixture.game;
    assert!(!game.join(CURRENT).exists());
    assert!(!game.join(relocated::PREVIOUS).exists());
    assert_eq!(
        fs::read(game.join(relocated::DESTINATION)).unwrap(),
        mod_dll()
    );
    assert!(manifest_path(test).is_file());
    let records = archive::read_manifests(&test.manifests_dir());
    let [updated] = records.as_slice() else {
        panic!("expected one updated record: {records:?}");
    };
    assert_eq!(updated.repository_id, REPO);
    assert_eq!(updated.release_tag, TAG);
    assert_eq!(updated.repository_binding.as_ref(), Some(&test.binding));
    assert_eq!(updated.files, [relocated::DESTINATION]);
}

#[tokio::test]
async fn installed_update_replaces_stale_same_source_record_in_place() {
    for with_digest in [true, false] {
        let test = with_installed(setup_asset(
            with_digest,
            zip(&[("FixtureMod/v2.0.0/Fixture.dll", &mod_dll())]),
        ));
        test.write_record(&stale_record(&test));
        let before = test.fingerprints();
        let trusted = inventory::build(&test.fixture.state).unwrap();
        let installed = &trusted.files[&format!("mod:{REPO}")];
        assert_eq!(installed.summary.repository_id.as_deref(), Some(REPO));
        assert_eq!(installed.summary.dll_files, [CURRENT]);
        assert!(installed.manifests.is_empty());

        let outcome = test.prepare().await;
        assert_eq!(outcome.error, None, "with_digest={with_digest}");
        let ready = prepared_plan(outcome, TAG);
        assert_eq!(test.fingerprints(), before);
        assert!(ready.untracked_overwrites.is_empty());
        let mut session = take(&test.fixture, &ready);
        execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();

        assert_updated(&test);
    }
}

#[tokio::test]
async fn force_overwrite_retries_read_only_and_never_spends_old_game_file_claims() {
    let test = setup_installed();
    write_stale_record_with_residue(&test);
    let before = test.fingerprints();

    let blocked = test.prepare().await;
    assert_failed(&blocked, "no explicit intent");
    let offer = overwrite_offer(&blocked);
    assert!(offer["manifestPath"].as_str().is_some_and(|path| {
        path.replace('\\', "/")
            .ends_with("manifests/FixtureMod.toml")
    }));
    let mut recorded_paths = offer["recordedPaths"].as_array().unwrap().clone();
    recorded_paths.sort_by(|left, right| left.as_str().cmp(&right.as_str()));
    assert_eq!(recorded_paths, [json!(relocated::PREVIOUS), json!(RESIDUE)]);
    assert_eq!(test.fingerprints(), before);
    let intent = overwrite_intent(&offer);

    for confirm in [false, true] {
        let prepared = prepare_with_intent(&test, intent.clone()).await.unwrap();
        let ready = prepared_plan(prepared, TAG);
        assert!(ready.untracked_overwrites.is_empty());
        assert_eq!(test.fingerprints(), before);
        if !confirm {
            execution::cancel(&test.fixture.state, &ready.plan_id).unwrap();
            assert_eq!(test.fingerprints(), before);
        } else {
            let mut session = take(&test.fixture, &ready);
            execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();
            assert_updated(&test);
        }
        assert_eq!(
            fs::read(test.fixture.game.join(RESIDUE)).unwrap(),
            b"previous resource"
        );
    }
}

#[tokio::test]
async fn stale_record_replacement_requires_each_competing_manifest_and_keeps_completed_writes() {
    for late_change in [false, true] {
        verify_competing_manifest_replacement(late_change).await;
    }
}

async fn verify_competing_manifest_replacement(late_change: bool) {
    let test = setup_installed();
    let stale = stale_record(&test);
    test.write_record(&stale);
    const EXTRA: &str = "BepInEx/plugins/LegacyOnly/extra.dll";
    let old_ids = ["AnotherRepository", "OlderRepository"];
    for id in old_ids {
        let mut competing = stale.clone();
        competing.repository_id = id.into();
        competing.repository_binding = None;
        competing.files.push(EXTRA.into());
        test.write_record(&competing);
    }
    let mut unrelated = stale;
    unrelated.repository_id = "Unrelated".into();
    unrelated.repository_binding = None;
    unrelated.files = vec!["BepInEx/plugins/unrelated.dll".into()];
    test.write_record(&unrelated);
    let before = test.fingerprints();

    let blocked = test.prepare().await;
    assert_failed(&blocked, "old path claimed by two historical manifests");
    let offer = overwrite_offer(&blocked);
    let conflicts = offer["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 2);
    for (record, id) in conflicts.iter().zip(old_ids) {
        assert!(
            record["manifestPath"]
                .as_str()
                .unwrap()
                .ends_with(&format!("{id}.toml"))
        );
        assert_eq!(record["recordedPaths"], json!([relocated::PREVIOUS, EXTRA]));
    }
    let proofs = conflicts
        .iter()
        .map(|record| record["fingerprint"].as_str().unwrap().to_owned())
        .collect::<std::collections::BTreeSet<_>>();
    let mut selection = request(REPO, Some(TAG), true);
    selection.roots[0].asset_name = Some(ASSET.into());
    selection.manifest_conflict_selections = proofs.iter().take(1).cloned().collect();
    let partial = prepare_selection(&test, selection.clone()).await.unwrap();
    assert_failed(&partial, "all actual blockers require consent");
    assert_eq!(test.fingerprints(), before);

    selection.manifest_conflict_selections = proofs;
    let plan = prepared_plan(
        prepare_selection(&test, selection.clone()).await.unwrap(),
        TAG,
    );
    execution::cancel(&test.fixture.state, &plan.plan_id).unwrap();
    assert_eq!(test.fingerprints(), before);

    let plan = prepared_plan(
        prepare_selection(&test, selection.clone()).await.unwrap(),
        TAG,
    );
    let mut session = take(&test.fixture, &plan);
    let old_path = test.manifests_dir().join("AnotherRepository.toml");
    let other_path = test.manifests_dir().join("OlderRepository.toml");
    let original = fs::read(&old_path).unwrap();
    let mut changed = original.clone();
    changed.extend(b"\n# external edit\n");
    fs::write(&old_path, changed).unwrap();
    let changed_snapshot = test.fingerprints();
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap_err();
    assert_eq!(test.fingerprints(), changed_snapshot);
    fs::write(&old_path, original).unwrap();

    let plan = prepared_plan(prepare_selection(&test, selection).await.unwrap(), TAG);
    let mut session = take(&test.fixture, &plan);
    let game = &test.fixture.game;
    let destination = game.join(relocated::DESTINATION);
    let unrelated = test.manifests_dir().join("Unrelated.toml");
    if late_change {
        let disabled = mods::disabled_dll_file(EXTRA);
        let external = game.join(&disabled);
        let current = game.join(CURRENT);
        let previous = game.join(relocated::PREVIOUS);
        let manifest = manifest_path(&test);
        let recycle = test.fixture.state.config.mod_recycle_bin_dir();
        let snapshot = || {
            live_fingerprints([
                &old_path,
                &other_path,
                &unrelated,
                &manifest,
                &destination,
                &current,
                &previous,
                &external,
                &recycle,
            ])
        };
        let mut observed = None;
        let failure = execution::commit(&test.fixture.state, &mut session, |progress| {
            assert!(
                progress
                    .items
                    .iter()
                    .all(|item| item.stage != Stage::RolledBack)
            );
            if observed.is_none()
                && !old_path.exists()
                && !other_path.exists()
                && destination.is_file()
                && progress
                    .items
                    .iter()
                    .any(|item| item.stage == Stage::Processed)
            {
                write(&external, b"externally restored");
                observed = Some(snapshot());
            }
        });
        assert_eq!(
            failure.unwrap_err(),
            crate::locale_tag::with_params(
                "modChanges.installTargetVerificationChanged",
                &[("path", &disabled)],
            )
        );
        assert_eq!(
            snapshot(),
            observed.expect("expected completed live writes")
        );
        assert_no_recovery(&test.fixture);
    } else {
        execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();
    }
    assert!(!old_path.exists() && !other_path.exists());
    assert!(unrelated.is_file());
    assert_eq!(
        archive::read_manifest(&test.manifests_dir(), REPO)
            .unwrap()
            .release_tag,
        TAG
    );
    assert_eq!(fs::read(destination).unwrap(), mod_dll());
}

#[tokio::test]
async fn stale_record_without_binding_requires_explicit_overwrite() {
    let test = setup_installed();
    let mut unbound = stale_record(&test);
    unbound.repository_binding = None;
    test.write_record(&unbound);
    let before = test.fingerprints();

    let blocked = test.prepare().await;
    assert_failed(&blocked, "old record is not bound to a source");
    assert_eq!(test.fingerprints(), before);
    let intent = overwrite_intent(&overwrite_offer(&blocked));
    let ready = prepared_plan(prepare_with_intent(&test, intent).await.unwrap(), TAG);
    assert_eq!(test.fingerprints(), before);

    let mut session = take(&test.fixture, &ready);
    execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap();
    assert_updated(&test);
}

#[tokio::test]
async fn force_overwrite_ties_retry_to_the_offered_record() {
    for change in [
        "different bytes",
        "duplicate record",
        "foreign source",
        "occupied release target",
    ] {
        let test = setup_installed();
        write_stale_record_with_residue(&test);
        let offered = test.prepare().await;
        let intent = overwrite_intent(&overwrite_offer(&offered));
        let mut old = stale_record(&test);
        old.files.push(RESIDUE.into());
        match change {
            "different bytes" => test.write_record(&stale_record(&test)),
            "duplicate record" => write(
                &test.manifests_dir().join("duplicate.toml"),
                toml::to_string(&old).unwrap().as_bytes(),
            ),
            "foreign source" => {
                old.repository_binding.as_mut().unwrap().owner = "OtherOwner".into();
                test.write_record(&old);
            }
            "occupied release target" => write(
                &test.fixture.game.join(relocated::DESTINATION),
                b"unrecognized existing DLL",
            ),
            _ => unreachable!(),
        }
        let before = test.fingerprints();
        match prepare_with_intent(&test, intent).await {
            Ok(outcome) => assert_failed(&outcome, change),
            Err(error) => assert!(!error.is_empty(), "{change}"),
        }
        assert_eq!(test.fingerprints(), before, "{change}");
        assert_eq!(
            test.fixture.game.join(relocated::DESTINATION).exists(),
            change == "occupied release target"
        );
    }
}

#[tokio::test]
async fn approved_stale_record_update_aborts_without_partial_writes_when_endpoints_change() {
    for (force, changed) in [
        (false, "TOML"),
        (false, "old disabled DLL"),
        (true, "TOML"),
        (true, "TOML replaced with same bytes"),
        (true, "release target"),
    ] {
        let test = setup_installed();
        let prepared = if force {
            write_stale_record_with_residue(&test);
            let intent = overwrite_intent(&overwrite_offer(&test.prepare().await));
            prepare_with_intent(&test, intent).await.unwrap()
        } else {
            test.write_record(&stale_record(&test));
            test.prepare().await
        };
        let ready = prepared_plan(prepared, TAG);
        let mut session = take(&test.fixture, &ready);
        match changed {
            "TOML" => write(&manifest_path(&test), b"changed after approval"),
            "TOML replaced with same bytes" => {
                let path = manifest_path(&test);
                let substitute = path.with_extension("tmp");
                fs::copy(&path, &substitute).unwrap();
                fs::remove_file(&path).unwrap();
                fs::rename(substitute, path).unwrap();
            }
            "old disabled DLL" => write(
                &test
                    .fixture
                    .game
                    .join(mods::disabled_dll_file(relocated::PREVIOUS)),
                b"external DLL",
            ),
            "release target" => write(
                &test.fixture.game.join(relocated::DESTINATION),
                b"external target",
            ),
            _ => unreachable!(),
        }
        let before = test.fingerprints();

        execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap_err();

        assert_eq!(test.fingerprints(), before, "{force}: {changed}");
        assert!(test.fixture.game.join(CURRENT).is_file());
        assert!(
            !has_pending(
                &test
                    .manifests_dir()
                    .with_file_name("mod-change-transactions")
            )
            .unwrap()
        );
    }
}

#[tokio::test]
async fn stale_record_update_keeps_live_writes_when_old_dll_returns() {
    let test = setup_installed();
    test.write_record(&stale_record(&test));
    assert_live_writes_kept_on_variant_restore(&test, relocated::PREVIOUS, relocated::DESTINATION)
        .await;
}

async fn assert_live_writes_kept_on_variant_restore(
    test: &ReinstallFixture,
    old: &str,
    target: &str,
) {
    let manifest = manifest_path(test);
    let previous_record = fs::read(&manifest).unwrap();
    let current = test.fixture.game.join(CURRENT);
    let previous = test.fixture.game.join(old);
    let destination = test.fixture.game.join(target);
    let disabled = mods::disabled_dll_file(old);
    let external = test.fixture.game.join(&disabled);
    let recycle = test.fixture.state.config.mod_recycle_bin_dir();
    let ready = prepared_plan(test.prepare().await, TAG);
    let mut session = take(&test.fixture, &ready);
    let snapshot = || {
        live_fingerprints([
            &current,
            &previous,
            &destination,
            &external,
            &manifest,
            &recycle,
        ])
    };
    let mut observed = None;

    let commit = execution::commit(&test.fixture.state, &mut session, |progress| {
        assert!(
            progress
                .items
                .iter()
                .all(|item| item.stage != Stage::RolledBack)
        );
        if observed.is_none()
            && progress
                .items
                .iter()
                .any(|item| item.stage == Stage::Processed && item.key.member_key.is_none())
        {
            assert!(!current.exists());
            assert_eq!(fs::read(&destination).unwrap(), mod_dll());
            assert_ne!(fs::read(&manifest).unwrap(), previous_record);
            write(&external, b"externally restored old DLL");
            observed = Some(snapshot());
        }
    });

    assert_eq!(
        commit.unwrap_err(),
        crate::locale_tag::with_params(
            "modChanges.installTargetVerificationChanged",
            &[("path", &disabled)],
        )
    );
    assert_eq!(
        snapshot(),
        observed.expect("expected completed live writes")
    );
    assert_no_recovery(&test.fixture);
}

#[tokio::test]
async fn stale_record_recovery_rejects_unverifiable_cleanup_of_old_paths() {
    for obstacle in [
        "enabled file",
        "disabled file",
        "linked old file",
        "map registration",
        "duplicate path alias",
        "other source claim",
        "inconsistent tag",
    ] {
        let test = setup_installed();
        let mut old = stale_record(&test);
        let previous = test.fixture.game.join(relocated::PREVIOUS);
        match obstacle {
            "enabled file" => write(&previous, b"retained enabled bytes"),
            "disabled file" => write(
                &test
                    .fixture
                    .game
                    .join(mods::disabled_dll_file(relocated::PREVIOUS)),
                b"retained disabled bytes",
            ),
            "linked old file" => {
                let other = test.fixture.game.join("linked-game-file.bin");
                write(&other, b"retained linked bytes");
                fs::create_dir_all(previous.parent().unwrap()).unwrap();
                fs::hard_link(other, previous).unwrap();
            }
            "map registration" => write(
                &test
                    .manifests_dir()
                    .join(crate::level_sets::LEVEL_SET_PLUGIN_REGISTRY),
                &serde_json::to_vec(&json!({
                    "version": 1,
                    "entries": [{ "dll": relocated::PREVIOUS, "owner": { "name": "Fixture Map" } }],
                }))
                .unwrap(),
            ),
            "duplicate path alias" => old.files.push(relocated::PREVIOUS.to_ascii_lowercase()),
            "other source claim" => test.write_record(&archive::InstallManifest {
                repository_id: "AnotherRepository".into(),
                repository_binding: None,
                ..old.clone()
            }),
            "inconsistent tag" => old.repository_binding.as_mut().unwrap().tag = TAG.into(),
            _ => unreachable!(),
        }
        test.write_record(&old);
        let before = test.fingerprints();
        let mut selection = request(REPO, Some(TAG), true);
        selection.roots[0].asset_name = Some(ASSET.into());
        match prepare_selection(&test, selection).await {
            Ok(outcome) => assert_failed(&outcome, obstacle),
            Err(error) => {
                assert!(
                    matches!(
                        obstacle,
                        "enabled file" | "disabled file" | "linked old file"
                    ),
                    "{obstacle}: {error}"
                );
                assert_eq!(
                    crate::locale_tag::diagnostic_tag(&error),
                    "modChanges.multipleInstalledCopies",
                    "{obstacle}"
                );
            }
        }
        assert_eq!(test.fingerprints(), before, "{obstacle}");
    }
}

#[tokio::test]
async fn unsafe_toml_conflicts_do_not_offer_force_overwrite() {
    for obstacle in [
        "directory",
        "invalid TOML",
        "hard link",
        "noncanonical filename",
        "duplicate same-ID record",
        "foreign binding",
        "different channel",
    ] {
        let test = setup_installed();
        let mut old = stale_record(&test);
        let target = manifest_path(&test);
        match obstacle {
            "directory" => fs::create_dir_all(&target).unwrap(),
            "invalid TOML" => write(&target, b"[invalid TOML"),
            "hard link" => {
                test.write_record(&old);
                fs::hard_link(&target, test.fixture.game.join("linked-record.bin")).unwrap();
            }
            "noncanonical filename" => {
                write(
                    &test
                        .manifests_dir()
                        .join(format!("{}.toml", REPO.to_ascii_lowercase())),
                    toml::to_string(&old).unwrap().as_bytes(),
                );
            }
            "duplicate same-ID record" => {
                test.write_record(&old);
                write(
                    &test.manifests_dir().join("duplicate.toml"),
                    toml::to_string(&old).unwrap().as_bytes(),
                );
            }
            "foreign binding" => {
                old.repository_binding.as_mut().unwrap().owner = "AnotherOwner".into();
                test.write_record(&old);
            }
            "different channel" => {
                old.repository_binding.as_mut().unwrap().channel = match test.binding.channel {
                    Channel::Beta => Channel::Stable,
                    _ => Channel::Beta,
                };
                test.write_record(&old);
            }
            _ => unreachable!(),
        }
        let before = test.fingerprints();

        let outcome = test.prepare().await;

        assert_failed(&outcome, obstacle);
        assert!(overwrite_offer(&outcome).is_null(), "{obstacle}");
        assert_eq!(test.fingerprints(), before, "{obstacle}");
    }
}

#[tokio::test]
async fn stale_record_paths_cannot_authorize_conflicting_release_writes() {
    for (previous, incoming, exists) in [
        (RESIDUE, "FixtureMod/v1.0.0/previous.txt", false),
        (RESIDUE, "FixtureMod/v1.0.0/previous.txt", true),
        (
            "BepInEx/plugins/FixtureMod/v1.0.0/caf\u{e9}.txt",
            "FixtureMod/v1.0.0/cafe\u{301}.txt",
            false,
        ),
    ] {
        let test = with_installed(setup_asset(
            true,
            zip(&[
                ("FixtureMod/v2.0.0/Fixture.dll", &mod_dll()),
                (incoming, b"new resource"),
            ]),
        ));
        let mut record = stale_record(&test);
        record.files.push(previous.into());
        if exists {
            write(&test.fixture.game.join(previous), b"previous resource");
        }
        test.write_record(&record);
        let before = test.fingerprints();

        let outcome = test.prepare().await;

        assert_failed(&outcome, previous);
        assert!(overwrite_offer(&outcome).is_null());
        assert_eq!(test.fingerprints(), before);
    }
}
