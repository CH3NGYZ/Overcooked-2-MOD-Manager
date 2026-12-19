use super::*;

#[test]
fn staged_installer_is_locked_against_write_and_rename() {
    let work = tempfile::tempdir().unwrap();
    let stage = work.path().join("stage");
    fs::create_dir(&stage).unwrap();
    let path = package_path(&stage, "exe").unwrap();
    write_new(&path, &mut &b"signed package"[..]).unwrap();
    assert!(write_new(&path, &mut &b"replacement"[..]).is_err());
    let digest = archive::sha256_reader(&b"signed package"[..]).unwrap();
    let (directory, file) = lock_verified(&stage, &path, &digest).unwrap();

    assert!(std::fs::write(&path, b"replacement").is_err());
    assert!(std::fs::rename(&path, stage.join("other.exe")).is_err());
    assert!(std::fs::rename(&stage, work.path().join("other")).is_err());

    drop((directory, file));
    std::fs::write(&path, b"replacement").unwrap();
    assert!(lock_verified(&stage, &path, &digest).is_err());
}

#[test]
fn validates_only_declared_attempt_tokens() {
    let id = Uuid::new_v4();
    assert_eq!(parse_attempt_id(Some(id.to_string().into())).unwrap(), id);
    assert!(parse_attempt_id(Some(Uuid::nil().to_string().into())).is_err());
    assert!(parse_attempt_id(Some("C:\\outside".into())).is_err());
}

#[test]
fn standalone_installers_cannot_overlap_and_do_not_reuse_existing_mutexes() {
    let name = format!(r"Global\OC2ModManager-installer-test-{}", Uuid::new_v4());
    let name = OsStr::new(&name);
    assert!(!InstallerSlot::visible(name));
    let first = InstallerSlot::open(name).unwrap();
    assert!(InstallerSlot::visible(name));
    assert!(matches!(InstallerSlot::open(name), Err(error) if error == "update.inProgress"));
    drop(first);
    assert!(!InstallerSlot::visible(name));
    assert!(InstallerSlot::open(name).is_ok());
}

#[test]
fn does_not_overwrite_a_renamed_manager() {
    let work = tempfile::tempdir().unwrap();
    let renamed = work.path().join("other.exe");
    assert!(
        matches!(target::select(&renamed, "exe", false), Err(reason) if reason == "update.formatUnsupported")
    );
}

#[test]
fn install_mode_only_needs_a_known_package_and_interactive_token() {
    use AppUpdateInstallMode::{Administrator, Deferred, Unavailable};
    for kind in ["exe", "msi"] {
        assert_eq!(mode_for(kind, PermissionRoute::User), Deferred);
        assert_eq!(
            mode_for(kind, PermissionRoute::Administrator),
            Administrator
        );
        assert_eq!(mode_for(kind, PermissionRoute::Unsupported), Unavailable);
    }
    assert_eq!(mode_for("app", PermissionRoute::Administrator), Unavailable);
}

#[test]
fn a_restricted_attempt_must_be_a_direct_child_of_its_trusted_root() {
    let work = tempfile::tempdir().unwrap();
    let source = work.path().join(MANAGER_EXECUTABLE);
    let attempt = Attempt::create(work.path(), &source, &source, "99.1.0", "exe", false).unwrap();
    assert!(administrator::check_work(work.path(), &attempt).is_ok());
    assert!(administrator::check_work(&work.path().join("unrelated"), &attempt).is_err());
}

#[test]
fn installation_retries_transient_locks_but_not_invalid_input() {
    let mut calls = 0;
    retry_io(|| {
        calls += 1;
        if calls == 1 {
            Err(io::Error::from_raw_os_error(32))
        } else {
            Ok(())
        }
    })
    .unwrap();
    assert_eq!(calls, 2);
    let mut calls = 0;
    let result: io::Result<()> = retry_io(|| {
        calls += 1;
        Err(io::Error::new(io::ErrorKind::InvalidData, "invalid image"))
    });
    assert!(result.is_err());
    assert_eq!(calls, 1);
}

#[test]
fn native_success_and_repair_messages_are_distinct_from_errors() {
    let message = crate::app_update::staged::native_message;
    for locale in [
        "zh-CN", "zh-TW", "en", "de", "fr", "it", "es-ES", "ko", "ja", "pl", "ru", "pt-BR",
    ] {
        for key in ["adminInstalled", "repairInstalled", "repairInstallConfirm"] {
            let text = message(key, locale);
            assert!(text.contains("{path}"), "{key}/{locale}");
            assert_ne!(text, message("restartFailed", locale));
            assert_ne!(text, message("installFailed", locale));
        }
        assert!(message("repairInstallConfirm", locale).contains("{source}"));
    }
}

#[test]
fn administrator_success_is_a_notice_not_a_restart_failure() {
    let work = tempfile::tempdir().unwrap();
    let source = work.path().join(MANAGER_EXECUTABLE);
    for restart in [false, true] {
        let attempt =
            Attempt::create(work.path(), &source, &source, "99.1.0", "exe", restart).unwrap();
        assert!(!restart::should_reopen(&attempt, true));
        assert_eq!(restart::should_reopen(&attempt, false), restart);
        let relay = Attempt::create_elevated_handoff(work.path(), &attempt).unwrap();
        assert_eq!(restart::should_reopen(&relay, true), restart);
    }
}
