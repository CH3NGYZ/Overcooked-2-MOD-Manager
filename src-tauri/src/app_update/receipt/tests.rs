use super::*;

struct Fixture {
    root: tempfile::TempDir,
    source: PathBuf,
    destination: PathBuf,
    attempt: Attempt,
}

impl Fixture {
    fn new(kind: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let executable = match kind {
            "app" => "OC2ModManager.app/Contents/MacOS/OC2ModManager",
            _ => "OC2ModManager.exe",
        };
        let source = base.join("from").join(executable);
        let destination = base.join("to").join(executable);
        let attempt = Attempt::create(
            &base.join("attempts"),
            &source,
            &destination,
            "99.1.0",
            kind,
            true,
        )
        .unwrap();
        Self {
            root,
            source,
            destination,
            attempt,
        }
    }

    fn inspect(
        &self,
        path: &Path,
        kind: &str,
        current: &str,
        boot_time: u64,
    ) -> Option<InstallationState> {
        assert!(self.root.path().exists());
        inspect(
            self.attempt.work.parent().unwrap(),
            path,
            kind,
            &version(current).unwrap(),
            boot_time,
        )
        .unwrap()
    }
}

fn bound(status: Installation) -> Option<InstallationState> {
    Some(InstallationState {
        status,
        version: Some(Version::new(99, 1, 0)),
    })
}

#[test]
fn a_failed_attempt_can_retry_but_a_second_installer_must_not_race_an_active_one() {
    assert_eq!(Installation::Failed.ensure_retryable(), Ok(()));
    for (state, reason) in [
        (Installation::Applying, "update.inProgress"),
        (Installation::RebootRequired, "update.rebootRequired"),
        (
            Installation::RestartFailed("manager".into()),
            "update.restartFailed?reason=manager",
        ),
    ] {
        assert_eq!(state.ensure_retryable().unwrap_err(), reason);
    }
}

#[test]
fn failed_attempt_is_bound_to_installation_and_format_and_clears_after_manual_upgrade() {
    let fixture = Fixture::new("exe");
    fixture.attempt.record_outcome(Outcome::Failed).unwrap();
    fs::write(fixture.attempt.work.join("update.exe"), b"temporary asset").unwrap();
    let boot = fixture.attempt.boot_time;
    let other_executable = fixture.source.with_file_name("other.exe");
    assert_eq!(
        fixture.inspect(&other_executable, "exe", "99.0.9", boot),
        None
    );
    assert_eq!(
        fixture.inspect(&fixture.source, "msi", "99.0.9", boot),
        None
    );
    assert_eq!(
        fixture.inspect(&fixture.source, "exe", "99.0.9", boot),
        bound(Installation::Failed)
    );
    assert_eq!(
        fixture.inspect(&fixture.destination, "exe", "99.1.0-rc.1", boot),
        bound(Installation::Failed)
    );
    assert_eq!(
        fixture.inspect(&fixture.destination, "exe", "99.1.0+manual", boot),
        None
    );
    assert!(!fixture.attempt.work.exists());
}

#[test]
fn a_stale_failure_never_masks_a_completed_install_that_needs_relaunch() {
    let fixture = Fixture::new("exe");
    fixture.attempt.record_outcome(Outcome::Failed).unwrap();
    let retry = Attempt::create(
        fixture.attempt.work.parent().unwrap(),
        &fixture.source,
        &fixture.destination,
        "99.1.0",
        "exe",
        true,
    )
    .unwrap();
    retry.record_outcome(Outcome::RestartFailed).unwrap();
    assert_eq!(
        fixture.inspect(&fixture.source, "exe", "99.0.0", retry.boot_time),
        bound(Installation::RestartFailed(fixture.destination.clone()))
    );
}

#[test]
fn opening_the_repaired_copy_keeps_directions_for_a_surviving_old_shortcut() {
    let fixture = Fixture::new("exe");
    let boot = fixture.attempt.boot_time;
    for image in [&fixture.source, &fixture.destination] {
        fs::create_dir_all(image.parent().unwrap()).unwrap();
        fs::write(image, b"fixture").unwrap();
    }
    fixture.attempt.record_outcome(Outcome::Installed).unwrap();
    let package = fixture.attempt.work.join("update.exe");
    fs::write(&package, b"temporary asset").unwrap();
    assert_eq!(
        fixture.inspect(&fixture.destination, "exe", "99.1.0", boot),
        None
    );
    assert!(!package.exists());
    assert_eq!(
        fixture.inspect(&fixture.source, "exe", "99.0.0", boot),
        bound(Installation::RestartFailed(fixture.destination.clone()))
    );
    fs::remove_file(&fixture.source).unwrap();
    assert_eq!(
        fixture.inspect(&fixture.destination, "exe", "99.1.0", boot),
        None
    );
    assert!(!fixture.attempt.work.exists());
}

#[test]
fn pending_is_in_progress_only_while_locked_and_committed_failure_survives_the_lock() {
    let fixture = Fixture::new("exe");
    let boot = fixture.attempt.boot_time;
    let lock = fixture.attempt.lock_work().unwrap();
    assert_eq!(
        fixture.inspect(&fixture.source, "exe", "99.0.0", boot),
        bound(Installation::Applying)
    );
    fixture.attempt.record_outcome(Outcome::Failed).unwrap();
    assert_eq!(
        fixture.inspect(&fixture.source, "exe", "99.0.0", boot),
        bound(Installation::Failed)
    );
    assert_eq!(
        fixture.inspect(&fixture.source, "exe", "99.2.0", boot),
        None
    );
    assert!(fixture.attempt.work.exists());
    drop(lock);
    assert_eq!(
        fixture.inspect(&fixture.source, "exe", "99.2.0", boot),
        None
    );
    assert!(!fixture.attempt.work.exists());
}

#[test]
fn unlocked_pending_detects_interrupted_apply_and_abandoned_stage_is_removed() {
    let fixture = Fixture::new("exe");
    let boot = fixture.attempt.boot_time;
    assert_eq!(
        fixture.inspect(&fixture.source, "exe", "99.0.0", boot),
        bound(Installation::Failed)
    );
    fixture.attempt.record_outcome(Outcome::Abandoned).unwrap();
    assert_eq!(
        fixture.inspect(&fixture.source, "exe", "99.0.0", boot),
        None
    );
    assert!(!fixture.attempt.work.exists());
}

#[test]
fn msi_reboot_required_is_not_marked_as_a_failed_apply_before_reboot() {
    let fixture = Fixture::new("msi");
    fixture
        .attempt
        .record_outcome(Outcome::RebootRequired)
        .unwrap();
    let boot = fixture.attempt.boot_time;
    assert_eq!(
        fixture.inspect(&fixture.source, "msi", "99.0.0", boot),
        bound(Installation::RebootRequired)
    );
    assert_eq!(
        fixture.inspect(&fixture.source, "msi", "99.0.0", boot + 30),
        bound(Installation::Failed)
    );
    assert_eq!(
        fixture.inspect(&fixture.source, "msi", "99.1.0", boot),
        None
    );
    assert!(!fixture.attempt.work.exists());
}

#[test]
fn cleanup_of_a_completed_update_preserves_unrecognized_files() {
    let fixture = Fixture::new("app");
    fixture.attempt.record_outcome(Outcome::Installed).unwrap();
    let work = &fixture.attempt.work;
    let other = work.join("keep.txt");
    fs::write(&other, b"unrelated").unwrap();

    assert_eq!(
        fixture.inspect(
            &fixture.destination,
            "app",
            "99.1.0",
            fixture.attempt.boot_time
        ),
        None
    );
    for name in [LOCK, OUTCOME, ATTEMPT] {
        assert!(!work.join(name).exists());
    }
    assert_eq!(fs::read(other).unwrap(), b"unrelated");
}

#[test]
fn mac_bundle_identity_applies_even_if_the_executable_name_changes() {
    let fixture = Fixture::new("app");
    fixture
        .attempt
        .record_outcome(Outcome::RestartFailed)
        .unwrap();
    let boot = fixture.attempt.boot_time;
    let renamed = fixture.destination.with_file_name("NewManager");
    assert_eq!(
        fixture.inspect(&renamed, "app", "99.0.0", boot),
        bound(Installation::RestartFailed(
            bundle_root(&fixture.destination).unwrap().to_owned()
        ))
    );
    assert_eq!(fixture.inspect(&renamed, "app", "99.2.0", boot), None);
    assert!(!fixture.attempt.work.exists());
}

#[cfg(windows)]
#[test]
fn repair_commits_only_one_new_destination_before_installing_and_keeps_the_original_identity() {
    let fixture = Fixture::new("exe");
    let root = fixture.attempt.work.parent().unwrap();
    let mut attempt = Attempt::create(
        root,
        &fixture.source,
        &fixture.source,
        "99.2.0",
        "exe",
        true,
    )
    .unwrap();
    let _lock = attempt.lock_work().unwrap();
    assert!(attempt.retarget(Path::new("other.exe")).is_err());
    assert!(attempt.retarget(&fixture.source).is_err());
    assert_eq!(
        Attempt::read_at(root, attempt.id).unwrap().destination,
        fixture.source
    );
    attempt.retarget(&fixture.destination).unwrap();
    assert!(attempt.retarget(&fixture.source).is_err());
    let persisted = Attempt::read_at(root, attempt.id).unwrap();
    assert_eq!(persisted.source, fixture.source);
    assert_eq!(persisted.destination, fixture.destination);
    assert_eq!(persisted.version, "99.2.0");
    assert_eq!(persisted.outcome().unwrap(), Outcome::Pending);
    let mut msi = Attempt::create(
        root,
        &fixture.source,
        &fixture.source,
        "99.2.0",
        "msi",
        true,
    )
    .unwrap();
    assert!(msi.retarget(&fixture.destination).is_err());
}

#[cfg(windows)]
#[test]
fn elevated_handoff_preserves_a_separate_ordinary_receipt_for_both_restart_choices() {
    for restart in [false, true] {
        let fixture = Fixture::new("exe");
        let ordinary_root = fixture.attempt.work.parent().unwrap();
        let request = Attempt::create(
            ordinary_root,
            &fixture.source,
            &fixture.destination,
            "99.1.1",
            "exe",
            restart,
        )
        .unwrap();
        let protected_root = ordinary_root.with_file_name("protected");
        let elevated = Attempt::create_elevated_handoff(&protected_root, &request).unwrap();
        let elevated = Attempt::read_at(&protected_root, elevated.id).unwrap();
        assert_ne!(elevated.id, request.id);
        assert_eq!(elevated.restart, restart);
        assert!(Attempt::create_elevated_handoff(&protected_root, &elevated).is_err());
        let original = elevated.original_handoff_at(ordinary_root).unwrap();
        assert_eq!(original.id, request.id);

        fixture.attempt.record_outcome(Outcome::Abandoned).unwrap();
        let lock = original.lock_work().unwrap();
        assert_eq!(
            fixture.inspect(&fixture.source, "exe", "99.0.0", request.boot_time),
            Some(InstallationState {
                status: Installation::Applying,
                version: Some(Version::new(99, 1, 1)),
            })
        );
        drop(lock);
        assert_eq!(
            fixture.inspect(&fixture.source, "exe", "99.0.0", request.boot_time),
            Some(InstallationState {
                status: Installation::Failed,
                version: Some(Version::new(99, 1, 1)),
            })
        );
        let outcome = if restart {
            Outcome::RestartFailed
        } else {
            Outcome::Failed
        };
        original.record_outcome(outcome).unwrap();
        assert_eq!(elevated.outcome().unwrap(), Outcome::Pending);
        assert_eq!(
            fixture.inspect(&fixture.source, "exe", "99.0.0", request.boot_time),
            Some(InstallationState {
                status: if restart {
                    Installation::RestartFailed(fixture.destination.clone())
                } else {
                    Installation::Failed
                },
                version: Some(Version::new(99, 1, 1)),
            })
        );
    }
}

#[cfg(windows)]
#[test]
fn elevated_handoff_refuses_a_substituted_ordinary_record() {
    let fixture = Fixture::new("exe");
    let ordinary_root = fixture.attempt.work.parent().unwrap();
    let protected_root = ordinary_root.with_file_name("protected");
    let elevated = Attempt::create_elevated_handoff(&protected_root, &fixture.attempt).unwrap();
    let mut malicious = Attempt::read_at(ordinary_root, fixture.attempt.id).unwrap();
    malicious.destination = fixture.destination.with_file_name("unbound.exe");
    write_json(&malicious.work.join(ATTEMPT), &malicious, true).unwrap();

    assert!(elevated.original_handoff_at(ordinary_root).is_err());
    assert_eq!(malicious.outcome().unwrap(), Outcome::Pending);
}
