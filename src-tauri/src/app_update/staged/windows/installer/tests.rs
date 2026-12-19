use super::*;

#[test]
fn classifies_installer_result_separately_from_program_launch() {
    assert_eq!(
        classify("exe", Some(0), Ok(Some("installed")), true),
        Outcome::Installed
    );
    assert_eq!(
        classify("exe", Some(1), Ok(Some("installed")), true),
        Outcome::Failed
    );
    assert_eq!(
        classify("exe", Some(0), Ok(Some("installed")), false),
        Outcome::Failed
    );
    assert_eq!(classify("exe", Some(0), Ok(None), true), Outcome::Failed);
    assert_eq!(classify("exe", Some(1), Ok(None), true), Outcome::Failed);
    assert_eq!(classify("exe", Some(0), Ok(None), false), Outcome::Failed);
    assert_eq!(
        classify("exe", Some(0), Ok(Some("wait_failed")), true),
        Outcome::Failed
    );
    let invalid = io::Error::from(io::ErrorKind::InvalidData);
    assert_eq!(
        classify("exe", Some(0), Err(&invalid), true),
        Outcome::Failed
    );
    assert_eq!(classify("msi", Some(0), Ok(None), true), Outcome::Installed);
    assert_eq!(classify("msi", Some(0), Ok(None), false), Outcome::Failed);
    assert_eq!(classify("msi", Some(1603), Ok(None), true), Outcome::Failed);
    assert_eq!(classify("msi", None, Ok(None), false), Outcome::Failed);
    assert_eq!(
        classify("msi", Some(1641), Ok(None), true),
        Outcome::RebootRequired
    );
    assert_eq!(
        classify("msi", Some(3010), Ok(None), false),
        Outcome::RebootRequired
    );
}

#[test]
fn a_newly_occupied_repair_name_preserves_both_the_old_and_unrelated_images() {
    let work = tempfile::tempdir().unwrap();
    let old = work.path().join("OC2ModManager.exe");
    let folder = work.path().join("new");
    std::fs::create_dir(&folder).unwrap();
    let new = folder.join("OC2ModManager.exe");
    std::fs::write(&old, b"old").unwrap();
    let original = lock_file(&old).unwrap();
    let identity = target::OriginalImage::capture(&original).unwrap();
    let payload = Payload::fixture(work.path(), b"new");
    let attempt = Attempt::create(work.path(), &old, &new, "99.1.0", "exe", false).unwrap();
    std::fs::write(&new, b"other").unwrap();
    assert!(
        publish_repair(
            &attempt,
            &payload,
            original,
            &identity,
            true,
            &mut String::new()
        )
        .is_err()
    );
    assert_eq!(std::fs::read(old).unwrap(), b"old");
    assert_eq!(std::fs::read(new).unwrap(), b"other");
}

#[test]
fn an_occupied_old_exe_does_not_invalidate_an_already_verified_repair() {
    let work = tempfile::tempdir().unwrap();
    let old = work.path().join("OC2ModManager.exe");
    let folder = work.path().join("new");
    std::fs::create_dir(&folder).unwrap();
    let new = folder.join("OC2ModManager.exe");
    std::fs::write(&old, b"old").unwrap();
    let payload = Payload::fixture(work.path(), b"verified new");
    let original = lock_file(&old).unwrap();
    let identity = target::OriginalImage::capture(&original).unwrap();
    let _occupant = lock_file(&old).unwrap();
    let attempt = Attempt::create(work.path(), &old, &new, "99.1.0", "exe", false).unwrap();
    let mut details = String::new();
    let outcome =
        publish_repair(&attempt, &payload, original, &identity, true, &mut details).unwrap();
    assert_eq!(outcome, Outcome::Installed);
    assert!(details.contains("old_image_not_retired"));
    assert_eq!(std::fs::read(old).unwrap(), b"old");
    assert_eq!(std::fs::read(new).unwrap(), b"verified new");
}

#[test]
fn only_an_ordinary_in_place_nsis_attempt_can_change_location_after_io_failure() {
    let work = tempfile::tempdir().unwrap();
    let source = work.path().join("OC2ModManager.exe");
    let mut attempt =
        Attempt::create(work.path(), &source, &source, "99.1.0", "exe", true).unwrap();
    for code in [5, 19, 32, 33, 112, 1224] {
        let error = io::Error::from_raw_os_error(code);
        assert!(may_repair(&attempt, false, &error));
        assert!(!may_repair(&attempt, true, &error));
    }
    assert!(!may_repair(
        &attempt,
        false,
        &io::Error::other("invalid image")
    ));
    let error = io::Error::from_raw_os_error(5);
    let relay = Attempt::create_elevated_handoff(work.path(), &attempt).unwrap();
    assert!(!may_repair(&relay, false, &error));
    attempt.installer_type = "msi".into();
    assert!(!may_repair(&attempt, false, &error));
    attempt.installer_type = "exe".into();
    let _lock = attempt.lock_work().unwrap();
    let repair = work.path().join("another").join("OC2ModManager.exe");
    attempt.retarget(&repair).unwrap();
    assert!(!may_repair(&attempt, false, &error));
    assert_eq!(
        Attempt::read_at(work.path(), attempt.id)
            .unwrap()
            .destination,
        repair
    );
}

#[test]
fn another_programs_uninstaller_is_not_overwritten_by_an_ordinary_update() {
    let work = tempfile::tempdir().unwrap();
    let destination = work.path().join("OC2ModManager.exe");
    let unrelated = work.path().join("uninstall.exe");
    std::fs::write(work.path().join("desktop.ini"), b"keep").unwrap();
    let other = work.path().join("new").join("OC2ModManager.exe");
    assert!(!can_run_nsis(&destination, &other));
    assert!(can_run_nsis(&destination, &destination));
    let long = work.path().join("x".repeat(230)).join("OC2ModManager.exe");
    assert!(!can_run_nsis(&long, &long));
    std::fs::write(&unrelated, b"not a manager uninstaller").unwrap();
    assert!(!can_run_nsis(&destination, &destination));
    assert_eq!(
        std::fs::read(&unrelated).unwrap(),
        b"not a manager uninstaller"
    );
    std::fs::remove_file(&unrelated).unwrap();
    std::fs::create_dir(&unrelated).unwrap();
    assert!(!can_run_nsis(&destination, &destination));
}

#[test]
fn msi_busy_retries_are_bounded_and_other_codes_are_not_replayed() {
    let mut calls = 0;
    assert_eq!(
        retry_msi(
            || {
                calls += 1;
                Ok(1618)
            },
            |_| {}
        )
        .unwrap(),
        1618
    );
    assert_eq!(calls, 4);
    for status in [0, 1603, 1641, 3010] {
        let mut calls = 0;
        assert_eq!(
            retry_msi(
                || {
                    calls += 1;
                    Ok(status)
                },
                |_| panic!()
            )
            .unwrap(),
            status
        );
        assert_eq!(calls, 1);
    }
}

#[test]
fn msi_refuses_an_executable_or_short_file_even_if_renamed() {
    let work = tempfile::tempdir().unwrap();
    let package = work.path().join("update.msi");
    for bytes in [&b"MZnot an installer"[..], &[0xd0, 0xcf][..]] {
        std::fs::write(&package, bytes).unwrap();
        assert!(verify_msi(&package).is_err());
    }
}

#[test]
fn msi_quotes_real_paths_without_enabling_autolaunch() {
    let destination = Path::new(r"C:\用户 Name\测试\OC2ModManager.exe");
    let package = Path::new(r"C:\用户 Name\update.msi");
    let log = Path::new(r"C:\用户 Name\update-msi.log");
    assert_eq!(
        msi_parameters(destination, package, log).unwrap(),
        r#"/i "C:\用户 Name\update.msi" /quiet /norestart INSTALLDIR="C:\用户 Name\测试" /L*v "C:\用户 Name\update-msi.log""#
    );
    assert_eq!(quote_path(Path::new(r"C:\")).unwrap(), r#""C:\\""#);
    assert!(quote_path(Path::new(r#"C:\invalid"path"#)).is_err());
    assert!(quote_path(Path::new("relative package.msi")).is_err());
}

#[test]
fn nsis_accepts_the_v1_receipt_only_for_the_target_attempt() {
    let work = tempfile::tempdir().unwrap();
    let target = work.path().join("测试 User");
    std::fs::create_dir(&target).unwrap();
    let report = work.path().join(NSIS_RESULT);
    assert_eq!(read_nsis_outcome(&report, "9.8.7", &target).unwrap(), None);
    let probe = |record: &str| {
        let bytes = record
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        std::fs::write(&report, bytes).unwrap();
        read_nsis_outcome(&report, "9.8.7", &target)
    };
    assert_eq!(probe("").unwrap(), None);
    let directory = target.display();

    assert_eq!(
        probe(&format!(
            "\u{feff}9.8.7|installed|{directory}|restart=0\r\n"
        ))
        .unwrap()
        .as_deref(),
        Some("installed")
    );
    assert_eq!(
        probe(&format!("9.8.7|wait_failed|{directory}|restart=0\r\n"))
            .unwrap()
            .as_deref(),
        Some("wait_failed")
    );
    assert!(probe(&format!("9.8.6|installed|{directory}|restart=0\r\n")).is_err());
    assert!(
        probe(&format!(
            "9.8.7|installed|{}|restart=0\r\n",
            work.path().display()
        ))
        .is_err()
    );
    assert!(probe(&format!("9.8.7|installed|{directory}|restart=1\r\n")).is_err());
    assert!(probe(&format!("9.8.7|installed|{directory}|restart=0|extra\r\n")).is_err());
}

#[test]
fn resolves_the_system_msi_launcher() {
    let launcher = system_directory().unwrap().join("msiexec.exe");
    assert!(launcher.is_absolute());
    assert!(launcher.is_file());
    assert_eq!(launcher.file_name().unwrap(), "msiexec.exe");
}
