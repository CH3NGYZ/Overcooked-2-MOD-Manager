use super::{engine::RecordProgress, tests::Workspace, *};
use crate::file_metadata::FileIdentity;
use std::cell::Cell;
use std::fs;
use std::path::PathBuf;

fn new_manifest(workspace: &Workspace) -> (Mutation, PathBuf) {
    let mut manifest = workspace.file("unused.toml", Some(b"proposed manifest"));
    let Mutation::File(change) = &mut manifest else {
        unreachable!();
    };
    change.target = TransactionPath {
        root: RootKind::Data,
        relative: "manifests/new.toml".into(),
    };
    change.require_single_link = true;
    let target = change.target.resolve(&workspace.roots).unwrap();
    (manifest, target)
}

#[test]
fn cancellation_after_the_last_live_write_rolls_back_before_the_durable_commit() {
    let workspace = Workspace::new();
    let (manifest, target) = new_manifest(&workspace);
    let pending = workspace.prepare(vec![manifest]);
    let cancelled = Cell::new(false);
    let result = pending.apply_with_cancel(
        || cancelled.get(),
        |event| {
            if matches!(event, RecordProgress::Processed(0)) {
                assert_eq!(fs::read(&target).unwrap(), b"proposed manifest");
                cancelled.set(true);
            }
        },
    );
    assert_eq!(result.unwrap_err(), "download.cancelled");
    assert!(!target.exists());
    assert!(!target.parent().unwrap().exists());
    assert!(!has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn collision_with_identical_file_preserves_it_and_rolls_back_earlier_writes() {
    let workspace = Workspace::new();
    workspace.write("prior.dll", b"old");
    let (manifest, target) = new_manifest(&workspace);
    fs::create_dir(target.parent().unwrap()).unwrap();
    let pending = workspace.prepare(vec![workspace.file("prior.dll", Some(b"new")), manifest]);
    let result = pending.apply_with_cancel(
        || false,
        |event| {
            if matches!(event, RecordProgress::Applying(1)) {
                fs::write(&target, b"proposed manifest").unwrap();
            }
        },
    );
    assert!(result.is_err());
    assert_eq!(fs::read(target).unwrap(), b"proposed manifest");
    assert_eq!(workspace.read("prior.dll"), b"old");
    assert!(!has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn replacing_an_approved_target_with_identical_bytes_aborts_and_rolls_back_earlier_writes() {
    for start_record in [false, true] {
        let workspace = Workspace::new();
        workspace.write("prior.dll", b"old");
        workspace.write("manifest.toml", b"old manifest");
        let mut manifest = workspace.file("manifest.toml", Some(b"updated manifest"));
        let Mutation::File(change) = &mut manifest else {
            unreachable!();
        };
        change.require_single_link = true;
        let target = change.target.resolve(&workspace.roots).unwrap();
        let original = FileIdentity::capture(&target).unwrap().unwrap();
        let before = change.expected.clone();
        let guards = vec![(change.target.clone(), original.clone())];
        let pending = prepare_for_operation(
            &workspace.journal_root,
            &workspace.roots,
            vec![workspace.file("prior.dll", Some(b"new")), manifest],
            None,
            guards,
        )
        .unwrap();
        let external = workspace.roots.game_root.join("external.toml");
        fs::write(&external, b"old manifest").unwrap();
        let external_identity = FileIdentity::capture(&external).unwrap().unwrap();
        assert_ne!(original, external_identity);
        let id = pending.id().to_owned();
        let result = pending.apply_with_cancel(
            || false,
            |event| {
                if (!start_record && matches!(event, RecordProgress::Processed(0)))
                    || (start_record && matches!(event, RecordProgress::Applying(1)))
                {
                    assert_eq!(workspace.read("prior.dll"), b"new");
                    fs::rename(&target, workspace.roots.game_root.join("original.toml")).unwrap();
                    fs::rename(&external, &target).unwrap();
                    assert_eq!(Fingerprint::capture(&target).unwrap(), before);
                }
            },
        );
        assert!(result.is_err());
        assert_eq!(
            FileIdentity::capture(&target).unwrap(),
            Some(external_identity)
        );
        assert_eq!(workspace.read("prior.dll"), b"old");
        assert_eq!(workspace.read("manifest.toml"), b"old manifest");
        assert_eq!(has_pending(&workspace.journal_root).unwrap(), start_record);
        if !start_record {
            continue; // This record never started; it has nothing to recover.
        }
        let displaced = target.with_extension("external-preserved");
        fs::rename(&target, &displaced).unwrap();
        let recovered = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
        assert_eq!(recovered.recovered, [id]);
        assert_eq!(workspace.read("manifest.toml"), b"old manifest");
        assert_eq!(fs::read(displaced).unwrap(), b"old manifest");
        assert!(!has_pending(&workspace.journal_root).unwrap());
    }
}

fn prepare_guarded_removal(workspace: &Workspace) -> (PreparedTransaction, PathBuf, FileIdentity) {
    workspace.write("prior.dll", b"old");
    workspace.write("manifest.toml", b"old manifest");
    let mut removal = workspace.file("manifest.toml", None);
    let Mutation::File(change) = &mut removal else {
        unreachable!();
    };
    change.require_single_link = true;
    let target = change.target.resolve(&workspace.roots).unwrap();
    let original = FileIdentity::capture(&target).unwrap().unwrap();
    let guards = vec![(change.target.clone(), original.clone())];
    let pending = prepare_for_operation(
        &workspace.journal_root,
        &workspace.roots,
        vec![workspace.file("prior.dll", Some(b"new")), removal],
        None,
        guards,
    )
    .unwrap();
    (pending, target, original)
}

#[test]
fn guarded_removal_preserves_an_identical_external_file_and_rolls_back_prior_writes() {
    let workspace = Workspace::new();
    let (pending, target, original) = prepare_guarded_removal(&workspace);
    let before = Fingerprint::capture(&target).unwrap();
    let external = target.with_extension("external");
    fs::write(&external, b"old manifest").unwrap();
    let external_identity = FileIdentity::capture(&external).unwrap().unwrap();
    assert_ne!(original, external_identity);

    let result = pending.apply_with_cancel(
        || false,
        |event| {
            if matches!(event, RecordProgress::Applying(1)) {
                assert_eq!(workspace.read("prior.dll"), b"new");
                fs::rename(&target, target.with_extension("original")).unwrap();
                fs::rename(&external, &target).unwrap();
                assert_eq!(Fingerprint::capture(&target).unwrap(), before);
            }
        },
    );

    assert!(result.is_err());
    assert_eq!(
        FileIdentity::capture(&target).unwrap(),
        Some(external_identity)
    );
    assert_eq!(workspace.read("prior.dll"), b"old");
    assert_eq!(workspace.read("manifest.toml"), b"old manifest");
    assert!(has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn guarded_removal_restores_the_original_file_when_cancelled_after_removal() {
    let workspace = Workspace::new();
    let (pending, target, original) = prepare_guarded_removal(&workspace);
    let cancelled = Cell::new(false);

    let result = pending.apply_with_cancel(
        || cancelled.get(),
        |event| {
            if matches!(event, RecordProgress::Processed(1)) {
                assert!(!target.exists());
                cancelled.set(true);
            }
        },
    );

    assert_eq!(result.unwrap_err(), "download.cancelled");
    assert_eq!(FileIdentity::capture(&target).unwrap(), Some(original));
    assert_eq!(workspace.read("prior.dll"), b"old");
    assert_eq!(workspace.read("manifest.toml"), b"old manifest");
    assert!(!has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn guarded_removal_preserves_original_until_recovery_can_restore_it() {
    let workspace = Workspace::new();
    let (pending, target, original) = prepare_guarded_removal(&workspace);
    let id = pending.id().to_owned();
    let occupied = b"external file after removal";
    let result = pending.apply_with_cancel(
        || false,
        |event| {
            if matches!(event, RecordProgress::Processed(1)) {
                assert!(!target.exists());
                fs::write(&target, occupied).unwrap();
            }
        },
    );
    assert!(result.is_err());
    assert_eq!(fs::read(&target).unwrap(), occupied);
    assert_eq!(workspace.read("prior.dll"), b"old");
    assert!(has_pending(&workspace.journal_root).unwrap());

    let other = target.with_extension("external");
    fs::rename(&target, &other).unwrap();
    let recovered = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
    assert_eq!(recovered.recovered, [id]);
    assert_eq!(FileIdentity::capture(&target).unwrap(), Some(original));
    assert_eq!(workspace.read("manifest.toml"), b"old manifest");
    assert_eq!(fs::read(other).unwrap(), occupied);
    assert!(!has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn direct_file_update_holds_the_original_and_restores_its_identity_on_rollback() {
    let workspace = Workspace::new();
    workspace.write("manifest.toml", b"old manifest");
    let target = workspace.roots.game_root.join("manifest.toml");
    let original = FileIdentity::capture(&target).unwrap().unwrap();
    let pending = workspace.prepare(vec![workspace.file("manifest.toml", Some(b"new manifest"))]);
    let types::RecordedMutation::File { temporary, .. } = &pending.journal.records[0].operation
    else {
        unreachable!();
    };
    let held = temporary.resolve(&workspace.roots).unwrap();

    let result = pending.apply_checked(
        || false,
        || Ok(()),
        || {
            assert_eq!(fs::read(&target).unwrap(), b"new manifest");
            assert_eq!(fs::read(&held).unwrap(), b"old manifest");
            Err("fixture: rollback after direct publication".into())
        },
        |_| {},
    );

    assert_eq!(
        result.unwrap_err(),
        "fixture: rollback after direct publication"
    );
    assert_eq!(fs::read(&target).unwrap(), b"old manifest");
    assert_eq!(FileIdentity::capture(&target).unwrap(), Some(original));
    assert!(!held.exists());
    assert!(!has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn direct_file_rollback_preserves_an_identical_external_replacement_until_recovery() {
    let workspace = Workspace::new();
    workspace.write("manifest.toml", b"old manifest");
    let target = workspace.roots.game_root.join("manifest.toml");
    let original = FileIdentity::capture(&target).unwrap().unwrap();
    let pending = workspace.prepare(vec![workspace.file("manifest.toml", Some(b"new manifest"))]);
    let id = pending.id().to_owned();
    let types::RecordedMutation::File { temporary, .. } = &pending.journal.records[0].operation
    else {
        unreachable!();
    };
    let held = temporary.resolve(&workspace.roots).unwrap();
    let external = target.with_extension("external");
    let result = pending.apply_with_cancel(
        || false,
        |event| {
            if matches!(event, RecordProgress::Processed(0)) {
                let installed = Fingerprint::capture(&target).unwrap();
                fs::write(&external, b"new manifest").unwrap();
                fs::remove_file(&target).unwrap();
                fs::rename(&external, &target).unwrap();
                assert_eq!(Fingerprint::capture(&target).unwrap(), installed);
            }
        },
    );

    assert!(result.is_err());
    assert_eq!(fs::read(&target).unwrap(), b"new manifest");
    assert_ne!(
        FileIdentity::capture(&target).unwrap().as_ref(),
        Some(&original)
    );
    assert_eq!(fs::read(&held).unwrap(), b"old manifest");
    assert!(has_pending(&workspace.journal_root).unwrap());

    let external = target.with_extension("external");
    fs::rename(&target, &external).unwrap();
    let report = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
    assert_eq!(report.recovered, [id]);
    assert_eq!(fs::read(&target).unwrap(), b"old manifest");
    assert_eq!(FileIdentity::capture(&target).unwrap(), Some(original));
    assert_eq!(fs::read(external).unwrap(), b"new manifest");
    assert!(!has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn guarded_removal_cleans_the_held_original_after_commit() {
    let workspace = Workspace::new();
    let (pending, target, _) = prepare_guarded_removal(&workspace);
    let types::RecordedMutation::File { temporary, .. } = &pending.journal.records[1].operation
    else {
        unreachable!();
    };
    let held = temporary.resolve(&workspace.roots).unwrap();
    pending
        .apply_with_cancel(
            || false,
            |event| {
                if matches!(event, RecordProgress::Processed(1)) {
                    assert_eq!(fs::read(&held).unwrap(), b"old manifest");
                }
            },
        )
        .unwrap();
    assert!(!target.exists());
    assert!(!held.exists());
    assert_eq!(workspace.read("prior.dll"), b"new");
    assert!(!has_pending(&workspace.journal_root).unwrap());
}

fn prepare_guarded_manifest_update(workspace: &Workspace) -> (PreparedTransaction, PathBuf) {
    workspace.write("prior.dll", b"old");
    let target = workspace.roots.data_root.join("manifest.toml");
    fs::write(&target, b"old manifest").unwrap();
    let mut manifest = workspace.file("unused.toml", Some(b"updated manifest"));
    let Mutation::File(change) = &mut manifest else {
        unreachable!();
    };
    change.target = TransactionPath {
        root: RootKind::Data,
        relative: "manifest.toml".into(),
    };
    change.expected = Fingerprint::capture(&target).unwrap();
    change.require_single_link = true;
    let guards = vec![(
        change.target.clone(),
        FileIdentity::capture(&target).unwrap().unwrap(),
    )];
    let pending = prepare_for_operation(
        &workspace.journal_root,
        &workspace.roots,
        vec![
            workspace.file("prior.dll", Some(b"new")),
            workspace.file("new.dll", Some(b"new")),
            manifest,
        ],
        None,
        guards,
    )
    .unwrap();
    (pending, target)
}

#[test]
fn tampering_with_a_guarded_manifest_does_not_leave_partial_game_writes() {
    for tamper in [
        "directory before publication",
        "edited after publication",
        "replaced after publication",
        "hard linked after publication",
    ] {
        let workspace = Workspace::new();
        let (pending, target) = prepare_guarded_manifest_update(&workspace);
        let id = pending.id().to_owned();
        let alias = target.with_extension("alias");
        let result = pending.apply_with_cancel(
            || false,
            |event| match (tamper, event) {
                ("directory before publication", RecordProgress::Applying(2)) => {
                    fs::remove_file(&target).unwrap();
                    fs::create_dir(&target).unwrap();
                }
                ("edited after publication", RecordProgress::Processed(2)) => {
                    assert_eq!(fs::read(&target).unwrap(), b"updated manifest");
                    fs::write(&target, b"external edit").unwrap();
                }
                ("replaced after publication", RecordProgress::Processed(2)) => {
                    let external = target.with_extension("external");
                    let installed = Fingerprint::capture(&target).unwrap();
                    fs::write(&external, b"updated manifest").unwrap();
                    fs::remove_file(&target).unwrap();
                    fs::rename(external, &target).unwrap();
                    assert_eq!(Fingerprint::capture(&target).unwrap(), installed);
                }
                ("hard linked after publication", RecordProgress::Processed(2)) => {
                    fs::hard_link(&target, &alias).unwrap();
                }
                _ => (),
            },
        );

        assert!(result.is_err(), "{tamper}");
        assert_eq!(workspace.read("prior.dll"), b"old", "{tamper}");
        assert!(
            !workspace.roots.game_root.join("new.dll").exists(),
            "{tamper}"
        );
        if tamper == "directory before publication" {
            assert!(target.is_dir());
            assert!(fs::read(workspace.journal_root.join(&id).join("before/2")).is_ok());
            assert!(has_pending(&workspace.journal_root).unwrap());
            fs::remove_dir(&target).unwrap();
            let recovered = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
            assert_eq!(recovered.recovered, [id.clone()]);
            assert_eq!(fs::read(&target).unwrap(), b"old manifest");
            assert_eq!(workspace.read("prior.dll"), b"old");
            assert!(!has_pending(&workspace.journal_root).unwrap());
        } else {
            let expected: &[u8] = if tamper == "edited after publication" {
                b"external edit"
            } else {
                b"updated manifest"
            };
            assert_eq!(fs::read(&target).unwrap(), expected);
            assert_eq!(
                fs::read(workspace.journal_root.join(&id).join("before/2")).unwrap(),
                b"old manifest"
            );
            assert!(has_pending(&workspace.journal_root).unwrap());
        }
        if tamper == "hard linked after publication" {
            let blocked = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
            assert_eq!(blocked.blocked, [id.clone()]);
            assert_eq!(fs::read(&alias).unwrap(), b"updated manifest");
            assert_eq!(fs::read(&target).unwrap(), b"updated manifest");

            fs::remove_file(alias).unwrap();
            let recovered = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
            assert_eq!(recovered.recovered, [id]);
            assert_eq!(fs::read(&target).unwrap(), b"old manifest");
            assert_eq!(workspace.read("prior.dll"), b"old");
            assert!(!workspace.roots.game_root.join("new.dll").exists());
            assert!(!has_pending(&workspace.journal_root).unwrap());
        }
    }
}

#[test]
fn restart_resumes_an_interrupted_guarded_manifest_restore() {
    let workspace = Workspace::new();
    let (mut pending, target) = prepare_guarded_manifest_update(&workspace);
    let manifest = 2;
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    for index in 0..=manifest {
        pending.apply_record(index, || {}).unwrap();
    }
    let record = &mut pending.journal.records[manifest];
    let types::RecordedMutation::File { temporary, .. } = &record.operation else {
        unreachable!();
    };
    let temporary = temporary.resolve(&workspace.roots).unwrap();
    fs::remove_file(&target).unwrap();
    fs::write(&target, b"old").unwrap();
    record.publication = Some(types::FilePublication::RestoringDirect(
        FileIdentity::capture(&target).unwrap().unwrap(),
    ));
    record.phase = types::RecordPhase::Reverting;
    pending.journal.state = JournalState::RecoveryRequired;
    pending.persist().unwrap();
    let id = pending.id().to_owned();
    drop(pending);

    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert_eq!(workspace.read("prior.dll"), b"new");
    assert_eq!(workspace.read("new.dll"), b"new");
    let report = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
    assert_eq!(report.recovered, [id]);
    assert!(report.blocked.is_empty());
    assert_eq!(fs::read(target).unwrap(), b"old manifest");
    assert_eq!(workspace.read("prior.dll"), b"old");
    assert!(!workspace.roots.game_root.join("new.dll").exists());
    assert!(!temporary.exists());
    assert!(!has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn exclusive_rename_never_replaces_an_existing_target() {
    let workspace = Workspace::new();
    workspace.write("staged.toml", b"new");
    workspace.write("target.toml", b"external");
    let source = workspace.roots.game_root.join("staged.toml");
    let target = workspace.roots.game_root.join("target.toml");
    assert!(matches!(
        durable::rename_durable(&source, &target, false, check::WRITE),
        Err(durable::RenameFailure::Unchanged(_))
    ));
    assert_eq!(workspace.read("staged.toml"), b"new");
    assert_eq!(workspace.read("target.toml"), b"external");
}

#[test]
fn restart_keeps_an_unowned_partial_direct_file_and_its_journal() {
    let workspace = Workspace::new();
    let mut pending = workspace.prepare(vec![workspace.file("new.dll", Some(b"payload"))]);
    pending.journal.state = JournalState::Applying;
    pending.journal.records[0].phase = types::RecordPhase::Applying;
    pending.persist().unwrap();
    let id = pending.id().to_owned();
    let target = workspace.roots.game_root.join("new.dll");
    let payload = pending.directory.join("after/0");
    let fingerprint = Fingerprint::capture(&payload).unwrap();
    assert_eq!(
        pending
            .publish_file_direct(0, &payload, &target, &fingerprint, |_, _| {
                Err("fixture: failed to register file ownership".into())
            })
            .unwrap_err(),
        "fixture: failed to register file ownership"
    );
    drop(pending);

    let report = recover_all(&workspace.journal_root, &workspace.roots).unwrap();

    assert_eq!(report.blocked, [id.clone()]);
    assert_eq!(fs::read(&target).unwrap(), b"");
    assert!(workspace.journal_root.join(id).join("after/0").is_file());
    assert!(has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn restart_uses_file_identity_to_recover_the_rename_gap() {
    for replace_with_identical_file in [false, true] {
        let workspace = Workspace::new();
        let mut pending = workspace.prepare(vec![workspace.file("new.dll", Some(b"payload"))]);
        pending.journal.state = JournalState::Applying;
        pending.persist().unwrap();
        pending.apply_record(0, || {}).unwrap();
        pending.journal.records[0].phase = types::RecordPhase::Applying;
        pending.persist().unwrap();
        let id = pending.id().to_owned();
        let target = workspace.roots.game_root.join("new.dll");
        if replace_with_identical_file {
            let external = workspace.roots.game_root.join("external.dll");
            let permissions = Fingerprint::capture(&target).unwrap();
            fs::write(&external, b"payload").unwrap();
            fs::rename(&target, workspace.roots.game_root.join("away.dll")).unwrap();
            fs::rename(external, &target).unwrap();
            assert_eq!(Fingerprint::capture(&target).unwrap(), permissions);
        }
        drop(pending);

        let report = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
        if replace_with_identical_file {
            assert_eq!(report.blocked, [id.clone()]);
            assert!(workspace.journal_root.join(id).join("after/0").is_file());
            assert_eq!(fs::read(&target).unwrap(), b"payload");
        } else {
            assert_eq!(report.recovered, [id]);
            assert!(!target.exists());
        }
    }
}

#[test]
fn completed_file_truncated_to_a_prefix_is_not_removed_by_rollback() {
    let workspace = Workspace::new();
    workspace.write("new.dll", b"old");
    let mut pending = workspace.prepare(vec![workspace.file("new.dll", Some(b"payload"))]);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    let id = pending.id().to_owned();
    drop(pending);
    workspace.write("new.dll", b"pay");
    let report = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
    assert_eq!(report.blocked, [id.clone()]);
    assert_eq!(workspace.read("new.dll"), b"pay");
    assert_eq!(
        fs::read(workspace.journal_root.join(id).join("before/0")).unwrap(),
        b"old"
    );
}

#[test]
fn ambiguous_legacy_journal_keeps_live_file_and_recovery_material() {
    let workspace = Workspace::new();
    let mut pending = workspace.prepare(vec![workspace.file("new.dll", Some(b"payload"))]);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    pending.journal.version = 1;
    let types::RecordedMutation::File { direct_write, .. } =
        &mut pending.journal.records[0].operation
    else {
        unreachable!()
    };
    *direct_write = false;
    pending.journal.records[0].publication = None;
    pending.persist().unwrap();
    let id = pending.id().to_owned();
    drop(pending);

    let report = recover_all(&workspace.journal_root, &workspace.roots).unwrap();
    assert_eq!(report.blocked, [id.clone()]);
    assert!(workspace.journal_root.join(id).join("after/0").is_file());
    assert_eq!(workspace.read("new.dll"), b"payload");
}
