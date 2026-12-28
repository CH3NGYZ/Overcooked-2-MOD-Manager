use super::{local_framework_zip::manual_request, *};
use crate::{commands::drop_source, mod_changes::execution, mod_preview::commands::analyze_local};
use std::io::Write;

const DLL: &str = "BepInEx/plugins/StyleFixture/StyleFixture.dll";
const RESOURCE: &str = "BepInEx/plugins/StyleFixture/Themes/星衡夜航.oc2style";
const OLD: &[u8] = b"unrecorded local theme";
const NEW: &[u8] = b"verified theme from the dropped ZIP";

fn zip(path: &Path, version: &str, resource: &[u8]) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    zip.start_file(DLL, zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&mods::plugin_blob("fixture-style", "StyleFixture", version))
        .unwrap();
    zip.start_file(RESOURCE, zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(resource).unwrap();
    zip.finish().unwrap();
}

fn intake(f: &Fixture, source: &Path, drop: bool) -> PlanRequest {
    let input = source.to_str().unwrap();
    let id = drop.then(|| {
        let reply = drop_source::classify(&f.state, input).unwrap();
        assert_eq!(reply.kind, "mod");
        uuid::Uuid::parse_str(&reply.drop_id.unwrap()).unwrap()
    });
    let preview = analyze_local(&f.state, input, id).unwrap();
    manual_request(format!("preview:{}", preview.preview_id))
}

async fn prepared(f: &Fixture, request: PlanRequest) -> ChangePlan {
    let plan = planning::create(&f.state, request).unwrap();
    let outcome = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let ready = outcome.plan.unwrap();
    assert!(ready.prepared);
    ready
}

fn apply(
    f: &Fixture,
    plan: &ChangePlan,
    token: Option<&str>,
) -> super::super::application_progress::ChangeApplicationOutcome {
    execution::execute(None, &f.state, &plan.plan_id, None, token, |_| {})
}

fn no_backup(f: &Fixture) {
    let data = f.state.config.config_path();
    let recycle = f.state.config.mod_recycle_bin_dir();
    for dir in [
        data.parent().unwrap().join("backups"),
        recycle,
        f.state.config.mod_change_transactions_dir(),
    ] {
        assert!(
            !dir.exists() || fs::read_dir(&dir).unwrap().next().is_none(),
            "retained material: {dir:?}"
        );
    }
}

#[test]
fn drop_receipts_are_single_use_and_only_for_the_classified_zip() {
    let f = fixture(vec![]);
    let input = f._temp.path().join("style.zip");
    let copy = f._temp.path().join("other.zip");
    zip(&input, "2.9.1", NEW);
    fs::copy(&input, &copy).unwrap();
    let reply = drop_source::classify(&f.state, input.to_str().unwrap()).unwrap();
    let id = uuid::Uuid::parse_str(&reply.drop_id.unwrap()).unwrap();
    assert!(analyze_local(&f.state, copy.to_str().unwrap(), Some(id)).is_err());
    assert!(analyze_local(&f.state, input.to_str().unwrap(), Some(id)).is_ok());
    assert!(analyze_local(&f.state, input.to_str().unwrap(), Some(id)).is_err());

    let dll = f._temp.path().join("ordinary.dll");
    fs::write(
        &dll,
        mods::plugin_blob("fixture-style", "StyleFixture", "2.9.1"),
    )
    .unwrap();
    assert!(
        drop_source::classify(&f.state, dll.to_str().unwrap())
            .unwrap()
            .drop_id
            .is_none()
    );
    let unknown = f._temp.path().join("text.zip");
    let mut archive_file = zip::ZipWriter::new(fs::File::create(&unknown).unwrap());
    archive_file
        .start_file("note.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    archive_file.write_all(b"only a note").unwrap();
    archive_file.finish().unwrap();
    let reply = drop_source::classify(&f.state, unknown.to_str().unwrap()).unwrap();
    assert_eq!(reply.kind, "unknown");
    assert!(reply.drop_id.is_none());
}

#[tokio::test]
async fn exact_unowned_resource_needs_confirmation_and_leaves_no_backup() {
    let f = fixture(vec![]);
    let source = f._temp.path().join("style.zip");
    let target = f.game.join(RESOURCE);
    zip(&source, "2.9.1", NEW);
    write(&target, OLD);
    f.wait_for_external_edit();
    let legacy = planning::create(&f.state, intake(&f, &source, false)).unwrap();
    let blocked = preparation::prepare(f.state.clone(), legacy.plan_id, |_| {}).await;
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.starts_with("modChanges.installTargetUnrecognized")),
        "{:?}",
        blocked.error
    );
    let ready = prepared(&f, intake(&f, &source, true)).await;
    let approval = ready.overwrite_approval.as_ref().unwrap();
    assert_eq!(approval.paths, [RESOURCE]);
    let wire = serde_json::to_value(&ready).unwrap();
    assert!(
        wire["file_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["path"] == RESOURCE && row["kind"] == "replaced")
    );
    for token in [None, Some("not-the-reviewed-plan")] {
        assert_eq!(
            apply(&f, &ready, token).result.message,
            "modChanges.overwriteApprovalRequired"
        );
        assert_eq!(fs::read(&target).unwrap(), OLD);
        assert!(!f.game.join(DLL).exists());
        no_backup(&f);
    }
    assert!(apply(&f, &ready, Some(&approval.token)).result.ok);
    assert_eq!(fs::read(&target).unwrap(), NEW);
    assert!(f.game.join(DLL).is_file());
    no_backup(&f);
    assert_eq!(
        apply(&f, &ready, Some(&approval.token)).result.message,
        "modChanges.planExpired"
    );
}

#[tokio::test]
async fn same_owner_and_version_warn_only_for_changed_bytes() {
    let f = fixture(vec![]);
    let source = f._temp.path().join("style.zip");
    zip(&source, "2.9.1", OLD);
    let first = prepared(&f, intake(&f, &source, true)).await;
    assert!(first.overwrite_approval.is_none());
    assert!(apply(&f, &first, None).result.ok);
    f.wait_for_external_edit();
    let unchanged = prepared(&f, intake(&f, &source, true)).await;
    assert!(unchanged.overwrite_approval.is_none());
    assert!(
        !unchanged
            .file_changes
            .iter()
            .any(|change| change.path == RESOURCE || change.path == DLL)
    );
    execution::cancel(&f.state, &unchanged.plan_id).unwrap();
    zip(&source, "2.9.1", NEW);
    let update = prepared(&f, intake(&f, &source, true)).await;
    let approval = update.overwrite_approval.as_ref().unwrap();
    assert_eq!(approval.paths, [RESOURCE]);
    assert!(apply(&f, &update, Some(&approval.token)).result.ok);
    assert_eq!(fs::read(f.game.join(RESOURCE)).unwrap(), NEW);
    no_backup(&f);

    f.wait_for_external_edit();
    zip(&source, "3.0.0", NEW);
    let next = prepared(&f, intake(&f, &source, true)).await;
    let approval = next.overwrite_approval.as_ref().unwrap();
    assert_eq!(approval.paths, [DLL]);
    assert!(apply(&f, &next, Some(&approval.token)).result.ok);
    assert_eq!(
        fs::read(f.game.join(DLL)).unwrap(),
        mods::plugin_blob("fixture-style", "StyleFixture", "3.0.0")
    );
    no_backup(&f);
}

#[tokio::test]
async fn existing_other_package_claim_is_not_transferred() {
    let owner = "other";
    let f = fixture(vec![repository(owner, "fixture-other", &["1.0.0"], vec![])]);
    let dll = install(&f, owner, "fixture-other", "1.0.0", true);
    let directory = f.state.config.manifests_dir();
    let record = directory.join("other.toml");
    let mut manifest: archive::InstallManifest =
        toml::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    manifest.files.push(RESOURCE.into());
    archive::write_manifest(&directory, &manifest).unwrap();
    let record_before = fs::read(&record).unwrap();
    let source = f._temp.path().join("style.zip");
    zip(&source, "2.9.1", NEW);
    let target = f.game.join(RESOURCE);
    write(&target, OLD);
    f.wait_for_external_edit();
    let plan = planning::create(&f.state, intake(&f, &source, true)).unwrap();
    let blocked = preparation::prepare(f.state.clone(), plan.plan_id, |_| {}).await;
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.starts_with("modChanges.installTargetClaimedWithManifests")),
        "{:?}",
        blocked.error
    );
    assert_eq!(fs::read(&target).unwrap(), OLD);
    assert_eq!(fs::read(&record).unwrap(), record_before);
    assert!(f.game.join(dll).is_file());
    no_backup(&f);
}

#[tokio::test]
async fn target_source_cancellation_and_expiry_never_consume_old_authority() {
    let f = fixture(vec![]);
    let source = f._temp.path().join("style.zip");
    let target = f.game.join(RESOURCE);
    zip(&source, "2.9.1", NEW);
    write(&target, OLD);
    f.wait_for_external_edit();
    let ready = prepared(&f, intake(&f, &source, true)).await;
    let token = &ready.overwrite_approval.as_ref().unwrap().token;
    // The same bytes at the same relative path are still a different file after a swap.
    fs::rename(&target, f._temp.path().join("removed-original")).unwrap();
    write(&target, OLD);
    let blocked = apply(&f, &ready, Some(token));
    assert_eq!(blocked.result.message, "modChanges.targetChanged");
    assert!(blocked.replan_available);
    assert_eq!(fs::read(&target).unwrap(), OLD);
    fs::write(&target, b"externally changed file").unwrap();
    let blocked = apply(&f, &ready, Some(token));
    assert_eq!(blocked.result.message, "modChanges.targetChanged");
    assert!(blocked.replan_available);
    assert_eq!(fs::read(&target).unwrap(), b"externally changed file");
    execution::cancel(&f.state, &ready.plan_id).unwrap();
    assert_eq!(
        apply(&f, &ready, Some(token)).result.message,
        "modChanges.planExpired"
    );
    f.wait_for_external_edit();
    let current = prepared(&f, intake(&f, &source, true)).await;
    let approval = &current.overwrite_approval.as_ref().unwrap().token;
    assert_ne!(approval, token);
    assert_eq!(
        apply(&f, &current, Some(token)).result.message,
        "modChanges.overwriteApprovalRequired"
    );
    zip(&source, "3.0.0", b"different source");
    let blocked = apply(&f, &current, Some(approval));
    assert_eq!(blocked.result.message, "modChanges.targetChanged");
    assert!(blocked.replan_available);
    assert_eq!(fs::read(&target).unwrap(), b"externally changed file");
    let mut sessions = f.state.mod_changes.lock().unwrap();
    sessions.plans.get_mut(&current.plan_id).unwrap().created =
        std::time::Instant::now() - std::time::Duration::from_secs(3601);
    drop(sessions);
    assert_eq!(
        apply(&f, &current, Some(approval)).result.message,
        "modChanges.planExpired"
    );
    assert_eq!(fs::read(&target).unwrap(), b"externally changed file");
    assert!(!f.game.join(DLL).exists());
    no_backup(&f);
}
