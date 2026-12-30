use super::Workspace;
use crate::file_check;
use crate::recycle_bin::errors::{INVALID_RECORD, VERIFY_FILES};
use crate::recycle_bin::records::{RecordState, load_record, save_record};
use crate::recycle_bin::test_support::{LegacyRecord, OLD_MARKER, edit_journal};
use crate::recycle_bin::{
    delete, list, preflight_restore, restore, stage, verified_payload_records,
};
use std::fs;

const FILE: &str = "BepInEx/plugins/Fixture.dll";

fn stage_fixture(workspace: &Workspace) -> String {
    workspace.write(FILE, b"fixture dll");
    stage(
        &workspace.recycle,
        &workspace.manifests,
        &workspace.game,
        "ordinary fixture".into(),
        None,
        None,
        Vec::new(),
        vec![FILE.into()],
        None,
        &mut || Ok(()),
    )
    .unwrap()
    .id
}

#[test]
fn verified_payload_records_require_canonical_game_root_match() {
    let workspace = Workspace::new();
    let id = stage_fixture(&workspace);
    let records = verified_payload_records(&workspace.recycle, &workspace.game, |_| true).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, id);
    assert_eq!(
        records[0].game_path,
        fs::canonicalize(&workspace.game).unwrap()
    );
    assert_eq!(records[0].files.len(), 1);
    assert_eq!(records[0].files[0].relative, FILE);
    assert_eq!(fs::read(&records[0].files[0].path).unwrap(), b"fixture dll");
    assert_eq!(
        verified_payload_records(
            &workspace.recycle,
            &fs::canonicalize(&workspace.game).unwrap(),
            |_| true
        )
        .unwrap()
        .len(),
        1
    );

    let other_game = workspace.directory.join("other-game");
    fs::create_dir_all(&other_game).unwrap();
    assert!(
        verified_payload_records(&workspace.recycle, &other_game, |_| true)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn changed_payload_fingerprint_is_not_exposed() {
    let workspace = Workspace::new();
    let id = stage_fixture(&workspace);
    for changed in [b"changed".as_slice(), b"FIXTURE DLL".as_slice()] {
        fs::write(
            workspace.recycle.join(&id).join("files").join(FILE),
            changed,
        )
        .unwrap();

        assert!(
            verified_payload_records(&workspace.recycle, &workspace.game, |_| true)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn restore_logs_expected_and_actual_fingerprints_without_logging_payload_bytes() {
    let workspace = Workspace::new();
    let id = stage_fixture(&workspace);
    let record_dir = workspace.recycle.join(&id);
    let staged = record_dir.join("files").join(FILE);
    let record = load_record(&record_dir, &id).unwrap();
    let replacement = b"private test fixture contents";
    fs::write(&staged, replacement).unwrap();
    let (actual_size, actual_hash) =
        crate::recycle_bin::file_io::fingerprint(&staged, None).unwrap();
    let captured = crate::http_diagnostics::capture_test_logs("app_lib::recycle_bin::file_io", &id);

    assert_eq!(
        restore(
            &workspace.recycle,
            &workspace.manifests,
            &workspace.game,
            &id
        )
        .unwrap_err(),
        file_check::report(VERIFY_FILES, &staged, file_check::CONTENT)
    );
    let messages = captured.messages();
    assert_eq!(messages.len(), 1);
    let message = &messages[0];
    assert!(message.contains(VERIFY_FILES));
    assert!(message.contains("Fixture.dll"));
    assert!(message.contains(&format!("预期字节数={}", record.files[0].size)));
    assert!(message.contains(&format!("实际字节数={actual_size}")));
    assert!(message.contains(&record.files[0].sha256));
    assert!(message.contains(&actual_hash));
    assert!(!message.contains(std::str::from_utf8(replacement).unwrap()));
    assert_eq!(fs::read(staged).unwrap(), replacement);
    assert!(!workspace.game.join(FILE).exists());
}

#[test]
fn missing_or_undeclared_payload_files_are_not_exposed() {
    let workspace = Workspace::new();
    let id = stage_fixture(&workspace);
    let payload = workspace.recycle.join(&id).join("files");
    fs::remove_file(payload.join(FILE)).unwrap();
    assert!(
        verified_payload_records(&workspace.recycle, &workspace.game, |_| true)
            .unwrap()
            .is_empty()
    );

    fs::write(payload.join(FILE), b"fixture dll").unwrap();
    fs::write(payload.join("unrecorded.obj"), b"undeclared resource").unwrap();
    assert!(
        verified_payload_records(&workspace.recycle, &workspace.game, |_| true)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        fs::read(payload.join("unrecorded.obj")).unwrap(),
        b"undeclared resource"
    );
}

#[test]
fn missing_or_wrong_type_payload_reports_the_exact_staged_file() {
    let workspace = Workspace::new();
    let id = stage_fixture(&workspace);
    let staged = workspace.recycle.join(&id).join("files").join(FILE);
    fs::remove_file(&staged).unwrap();
    for reason in [file_check::MISSING, file_check::TYPE] {
        assert_eq!(
            restore(
                &workspace.recycle,
                &workspace.manifests,
                &workspace.game,
                &id
            )
            .unwrap_err(),
            file_check::report(VERIFY_FILES, &staged, reason)
        );
        assert!(!workspace.game.join(FILE).exists());
        assert_eq!(
            load_record(&workspace.recycle.join(&id), &id)
                .unwrap()
                .state,
            RecordState::Ready
        );
        if reason == file_check::MISSING {
            fs::create_dir(&staged).unwrap();
        }
    }
}

#[test]
fn case_only_extra_payload_file_is_rejected_on_case_sensitive_volumes() {
    let workspace = Workspace::new();
    let id = stage_fixture(&workspace);
    let payload = workspace.recycle.join(&id).join("files");
    let alias = payload.join("BepInEx/plugins/fixture.dll");
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&alias)
    {
        Ok(file) => drop(file),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            eprintln!("case-sensitive payload assertion skipped: fixture volume ignores case");
            return;
        }
        Err(error) => panic!("cannot create case-only payload fixture: {error}"),
    }
    assert!(
        verified_payload_records(&workspace.recycle, &workspace.game, |_| true)
            .unwrap()
            .is_empty()
    );
    assert!(
        restore(
            &workspace.recycle,
            &workspace.manifests,
            &workspace.game,
            &id
        )
        .is_err()
    );
    assert!(alias.exists());
    assert!(payload.join(FILE).exists());
}

#[test]
fn non_ready_records_are_not_exposed() {
    let workspace = Workspace::new();
    let id = stage_fixture(&workspace);
    let directory = workspace.recycle.join(&id);
    let mut record = load_record(&directory, &id).unwrap();
    for state in [RecordState::Preparing, RecordState::Restored] {
        record.state = state;
        save_record(&directory, &record).unwrap();
        assert!(
            verified_payload_records(&workspace.recycle, &workspace.game, |_| true)
                .unwrap()
                .is_empty()
        );
        assert_eq!(load_record(&directory, &id).unwrap().state, state);
    }
}

#[test]
fn invalid_records_do_not_hide_valid_siblings() {
    let workspace = Workspace::new();
    let invalid_id = stage_fixture(&workspace);
    fs::write(
        workspace.recycle.join(&invalid_id).join("record.json"),
        b"invalid json",
    )
    .unwrap();
    let valid_id = stage_fixture(&workspace);

    let records = verified_payload_records(&workspace.recycle, &workspace.game, |_| true).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, valid_id);
}

#[test]
fn relative_path_filter_selects_candidates_before_complete_payload_verification() {
    let workspace = Workspace::new();
    let id = stage_fixture(&workspace);
    assert!(
        verified_payload_records(&workspace.recycle, &workspace.game, |relative| {
            relative.ends_with("Unrelated.dll")
        })
        .unwrap()
        .is_empty()
    );
    assert_eq!(
        verified_payload_records(&workspace.recycle, &workspace.game, |relative| relative
            == FILE)
        .unwrap()
        .len(),
        1
    );

    // A matching DLL does not exempt the rest of its journal from verification.
    fs::write(
        workspace.recycle.join(&id).join("files/unrecorded.obj"),
        b"unrecorded resource",
    )
    .unwrap();
    assert!(
        verified_payload_records(&workspace.recycle, &workspace.game, |relative| relative
            == FILE)
        .unwrap()
        .is_empty()
    );
}

#[test]
fn records_are_sorted_by_newest_instant_then_id() {
    let workspace = Workspace::new();
    let mut ids = (0..3)
        .map(|_| stage_fixture(&workspace))
        .collect::<Vec<_>>();
    ids.sort();
    for (id, deleted_at) in [
        (&ids[0], "2026-11-15T01:00:00Z"),
        (&ids[1], "2026-11-15T09:00:00+08:00"),
        (&ids[2], "2026-11-15T02:00:00Z"),
    ] {
        let directory = workspace.recycle.join(id);
        let mut record = load_record(&directory, id).unwrap();
        record.deleted_at = deleted_at.into();
        save_record(&directory, &record).unwrap();
    }

    let records = verified_payload_records(&workspace.recycle, &workspace.game, |_| true).unwrap();
    assert_eq!(
        records.iter().map(|record| &record.id).collect::<Vec<_>>(),
        vec![&ids[2], &ids[0], &ids[1]]
    );
    assert_eq!(records[0].deleted_at, "2026-11-15T02:00:00Z");
}

#[test]
fn ordinary_records_with_or_without_the_old_false_marker_list_restore_and_delete() {
    for with_marker in [false, true] {
        let workspace = Workspace::new();
        for should_restore in [true, false] {
            let id = stage_fixture(&workspace);
            edit_journal(&workspace.recycle, &id, |journal| {
                assert!(
                    journal.get(OLD_MARKER).is_none(),
                    "new records must omit the retired field"
                );
                if with_marker {
                    journal[OLD_MARKER] = false.into();
                }
            });
            assert_eq!(list(&workspace.recycle).unwrap()[0].id, id);
            assert!(preflight_restore(&workspace.recycle, &id).is_ok());
            if should_restore {
                restore(
                    &workspace.recycle,
                    &workspace.manifests,
                    &workspace.game,
                    &id,
                )
                .unwrap();
                assert_eq!(fs::read(workspace.game.join(FILE)).unwrap(), b"fixture dll");
            } else {
                delete(&workspace.recycle, &id).unwrap();
                assert!(!workspace.game.join(FILE).exists());
            }
            assert!(!workspace.recycle.join(id).exists());
        }
    }
}

#[test]
fn old_marker_neither_allows_unknown_fields_nor_out_of_bounds_paths() {
    let workspace = Workspace::new();
    let id = stage_fixture(&workspace);
    edit_journal(&workspace.recycle, &id, |journal| {
        journal[OLD_MARKER] = false.into();
        journal["unknown_field"] = true.into();
    });
    assert_eq!(
        preflight_restore(&workspace.recycle, &id).unwrap_err(),
        INVALID_RECORD
    );
    edit_journal(&workspace.recycle, &id, |journal| {
        journal.as_object_mut().unwrap().remove("unknown_field");
        journal["files"][0]["relative"] = "../outside.dll".into();
    });
    assert!(preflight_restore(&workspace.recycle, &id).is_err());
    assert!(list(&workspace.recycle).unwrap().is_empty());
    assert!(delete(&workspace.recycle, &id).is_err());
    assert!(
        workspace
            .recycle
            .join(&id)
            .join("files")
            .join(FILE)
            .is_file()
    );
    assert!(!workspace.game.join(FILE).exists());
}

#[test]
fn lower_level_restore_also_refuses_both_legacy_formats_without_moving_files() {
    for case in [LegacyRecord::Archive, LegacyRecord::PackageWithExtraModel] {
        let workspace = Workspace::new();
        let id = case.write_fixture(&workspace.recycle, &workspace.manifests, &workspace.game);
        let entry = workspace.recycle.join(&id);
        let fingerprint = crate::mod_changes::transaction::Fingerprint::capture;
        let paths = [
            workspace.game.as_path(),
            workspace.manifests.as_path(),
            entry.as_path(),
        ];
        let before = paths.map(|path| fingerprint(path).unwrap());
        assert_eq!(
            preflight_restore(&workspace.recycle, &id).unwrap_err(),
            INVALID_RECORD
        );
        assert_eq!(
            restore(
                &workspace.recycle,
                &workspace.manifests,
                &workspace.game,
                &id
            )
            .unwrap_err(),
            INVALID_RECORD
        );
        assert_eq!(paths.map(|path| fingerprint(path).unwrap()), before);
        assert!(
            case.files()
                .iter()
                .all(|file| !workspace.game.join(file).exists())
        );
    }
}
