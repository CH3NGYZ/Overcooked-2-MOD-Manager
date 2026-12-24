use super::{tests::*, *};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};

fn change(w: &Workspace, target: &str, source: Option<&str>) -> Mutation {
    Mutation::Tree(TreeChange {
        target: game(target),
        source: source.map(|source| StagedTree::capture(w.stage.join(source)).unwrap()),
        expected: Fingerprint::capture(&w.roots.game_root.join(target)).unwrap(),
    })
}

fn staged(w: &Workspace, root: &str, relative: &str, bytes: &[u8]) {
    let path = w.stage.join(root).join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn an_interrupted_chain_is_not_replayed_after_publishing_a_recycle_snapshot() {
    let w = Workspace::new();
    staged(&w, "snapshot", "files/info", b"old map");
    let source = w.stage.join("snapshot");
    let target = w.roots.data_root.join("recycle/entry");
    let mutation = Mutation::Tree(TreeChange {
        target: TransactionPath {
            root: RootKind::Data,
            relative: "recycle/entry".into(),
        },
        source: Some(StagedTree::capture(source.clone()).unwrap()),
        expected: Fingerprint::Missing,
    });
    let mut tx = prepare_with_owned_staging(
        &w.journal_root,
        &w.roots,
        vec![mutation],
        None,
        Vec::new(),
        Some(&w.stage),
    )
    .unwrap();
    assert!(!source.exists());
    tx.journal.state = JournalState::Applying;
    tx.persist().unwrap();
    tx.apply_record(0, || {}).unwrap();
    assert!(!tx.directory.join("after/0").exists());
    assert_eq!(fs::read(target.join("files/info")).unwrap(), b"old map");
    let private_work = tx.directory.clone();
    drop(tx);
    assert!(
        private_work.is_dir(),
        "simulate interruption before cleanup"
    );
    let report = recover_all(&w.journal_root, &w.roots).unwrap();
    assert!(report.recovered.is_empty() && report.blocked.is_empty());
    assert!(!has_retained_material(&w.journal_root).unwrap());
    assert_eq!(fs::read(target.join("files/info")).unwrap(), b"old map");
}

#[cfg(windows)]
#[test]
fn publishing_new_data_tree_waits_for_a_transient_open_child() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::Duration;
    use winapi::um::winnt::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let w = Workspace::new();
    staged(&w, "pending", "files/info", b"old map");
    let source = w.stage.join("pending");
    let target = w.stage.join("published");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(source.join("files/info"))
        .unwrap();
    assert!(durable::rename(&source, &target, false).is_err());
    assert!(source.is_dir());
    assert!(!target.exists());
    let unlock = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        drop(held);
    });
    let result = durable::publish_new_data_tree(&source, &target);
    unlock.join().unwrap();
    result.unwrap();
    assert!(!source.exists());
    assert_eq!(fs::read(target.join("files/info")).unwrap(), b"old map");

    staged(&w, "second", "files/info", b"second map");
    let second = w.stage.join("second");
    assert!(durable::publish_new_data_tree(&second, &target).is_err());
    assert_eq!(fs::read(second.join("files/info")).unwrap(), b"second map");
    assert_eq!(fs::read(target.join("files/info")).unwrap(), b"old map");
}

#[cfg(windows)]
#[test]
fn updating_the_private_journal_waits_for_a_transient_reader() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::Duration;
    use winapi::um::winnt::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let w = Workspace::new();
    let target = w.stage.join(durable::JOURNAL_FILE);
    durable::write_json(&w.stage, durable::JOURNAL_FILE, &"old").unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&target)
        .unwrap();
    let unlock = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        drop(held);
    });
    let result = durable::write_json(&w.stage, durable::JOURNAL_FILE, &"new");
    unlock.join().unwrap();
    result.unwrap();
    assert_eq!(fs::read(target).unwrap(), br#""new""#);
}

#[test]
fn copying_a_tree_rejects_a_same_length_source_edit_during_copy() {
    let workspace = Workspace::new();
    staged(&workspace, "source", "nested/info", b"old");
    let source = workspace.stage.join("source");
    let expected = Fingerprint::capture(&source).unwrap();
    let mut copied = 0;
    let error = stage_tree_with_bytes(
        &source,
        &workspace.stage.join("copy"),
        &expected,
        Some(&mut |bytes| {
            copied += bytes;
            fs::write(source.join("nested/info"), b"new").unwrap();
        }),
    )
    .unwrap_err();
    assert_eq!(copied, 3);
    assert!(error.starts_with(check::STAGED), "{error}");
}

#[test]
fn tree_digests_ignore_file_permissions_but_not_bytes() {
    let w = Workspace::new();
    staged(&w, "source", "nested/info", b"same");
    let source = w.stage.join("source");
    let file = source.join("nested/info");
    let before = Fingerprint::capture(&source).unwrap();
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions).unwrap();
    assert_eq!(Fingerprint::capture(&source).unwrap(), before);
    let destination = w.stage.join("destination");
    assert_eq!(
        super::tree::copy_tree(&source, &destination, &before).unwrap(),
        before
    );
    fs::write(destination.join("nested/info"), b"edit").unwrap();
    assert_ne!(Fingerprint::capture(&destination).unwrap(), before);
    super::permissions::make_writable(&file).unwrap();
}

#[test]
fn tree_changed_after_freeze_is_rejected_before_journal_is_ready() {
    let workspace = Workspace::new();
    workspace.write("maps/one/info", b"old");
    staged(&workspace, "one", "info", b"new");
    let frozen = change(&workspace, "maps/one", Some("one"));
    staged(&workspace, "one", "info", b"edit after freeze");
    let error = match prepare(&workspace.journal_root, &workspace.roots, vec![frozen]) {
        Err(error) => error,
        Ok(_) => panic!("journal accepted a tree edited after freeze"),
    };
    assert!(error.starts_with(check::STAGED), "{error}");
    assert_eq!(workspace.read("maps/one/info"), b"old");
    assert!(!has_pending(&workspace.journal_root).unwrap());
}

#[test]
fn whole_tree_replacement_and_deletion_commit_as_one_batch() {
    let w = Workspace::new();
    w.write("maps/one/info", b"old");
    w.write("maps/one/user.txt", b"old user");
    w.write("maps/two/info", b"delete");
    staged(&w, "one", "info", b"new");
    staged(&w, "one", "nested/plugin.dll.disabled", b"new plugin");
    let old_info = w.roots.game_root.join("maps/one/info");
    let mut permissions = fs::metadata(&old_info).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&old_info, permissions).unwrap();
    let changes = vec![
        change(&w, "maps/one", Some("one")),
        change(&w, "maps/two", None),
    ];
    let prepared = w.prepare(changes);
    assert_eq!(w.read("maps/one/user.txt"), b"old user");
    prepared.apply().unwrap();
    assert_eq!(w.read("maps/one/info"), b"new");
    assert!(!w.roots.game_root.join("maps/one/user.txt").exists());
    assert!(!w.roots.game_root.join("maps/two").exists());
    assert!(!has_pending(&w.journal_root).unwrap());
    assert_eq!(
        fs::read_dir(w.roots.game_root.join("maps"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn directory_replacement_restart_restores_members_and_permissions() {
    let w = Workspace::new();
    w.write("map/info", b"old");
    w.write("map/nested/user", b"user");
    let user = w.roots.game_root.join("map/nested/user");
    let mut permissions = fs::metadata(&user).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&user, permissions).unwrap();
    let before = Fingerprint::capture(&w.roots.game_root.join("map")).unwrap();
    staged(&w, "map", "info", b"new");
    let mut pending = w.prepare(vec![change(&w, "map", Some("map"))]);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    drop(pending);
    let report = recover_all(&w.journal_root, &w.roots).unwrap();
    assert_eq!(report.recovered.len(), 1);
    assert!(report.blocked.is_empty());
    assert_eq!(
        Fingerprint::capture(&w.roots.game_root.join("map")).unwrap(),
        before
    );
    assert!(
        recover_all(&w.journal_root, &w.roots)
            .unwrap()
            .recovered
            .is_empty()
    );
}

#[test]
fn interrupted_after_old_tree_rename_is_recovered() {
    let w = Workspace::new();
    w.write("map/info", b"old");
    staged(&w, "map", "info", b"new");
    let mut pending = w.prepare(vec![change(&w, "map", Some("map"))]);
    pending.journal.state = JournalState::Applying;
    pending.journal.records[0].phase = types::RecordPhase::Applying;
    pending.persist().unwrap();
    let types::RecordedMutation::Tree { target, backup, .. } =
        &pending.journal.records[0].operation
    else {
        panic!()
    };
    durable::rename(
        &target.resolve(&w.roots).unwrap(),
        &backup.resolve(&w.roots).unwrap(),
        false,
    )
    .unwrap();
    drop(pending);
    assert!(
        recover_all(&w.journal_root, &w.roots)
            .unwrap()
            .blocked
            .is_empty()
    );
    assert_eq!(w.read("map/info"), b"old");
}

#[test]
fn user_edit_in_applied_tree_blocks_recovery_and_retains_both_trees() {
    let w = Workspace::new();
    w.write("map/info", b"old");
    staged(&w, "map", "info", b"new");
    let mut pending = w.prepare(vec![change(&w, "map", Some("map"))]);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    let types::RecordedMutation::Tree { backup, .. } = &pending.journal.records[0].operation else {
        panic!()
    };
    let backup = backup.resolve(&w.roots).unwrap();
    drop(pending);
    w.write("map/user.txt", b"new user");
    assert_eq!(
        recover_all(&w.journal_root, &w.roots)
            .unwrap()
            .blocked
            .len(),
        1
    );
    assert_eq!(w.read("map/user.txt"), b"new user");
    assert_eq!(fs::read(backup.join("info")).unwrap(), b"old");
}

#[test]
fn tree_cancel_reverses_preceding_file_and_committed_restart_only_cleans() {
    let w = Workspace::new();
    w.write("first.dll", b"old");
    w.write("map/info", b"old map");
    staged(&w, "map", "info", b"new map");
    let pending = w.prepare(vec![
        w.file("first.dll", Some(b"new")),
        change(&w, "map", Some("map")),
    ]);
    let calls = AtomicUsize::new(0);
    assert!(
        pending
            .apply_with_cancel(|| calls.fetch_add(1, Ordering::SeqCst) >= 2, |_| {})
            .is_err()
    );
    assert_eq!(w.read("first.dll"), b"old");
    assert_eq!(w.read("map/info"), b"old map");
    let mut pending = w.prepare(vec![change(&w, "map", Some("map"))]);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    pending.journal.state = JournalState::Committed;
    pending.persist().unwrap();
    drop(pending);
    assert_eq!(
        recover_all(&w.journal_root, &w.roots)
            .unwrap()
            .cleaned
            .len(),
        1
    );
    assert_eq!(w.read("map/info"), b"new map");
}

#[test]
fn changed_committed_backup_is_retained_and_partial_purge_resumes() {
    let w = Workspace::new();
    w.write("map/info", b"old");
    staged(&w, "map", "info", b"new");
    let mut pending = w.prepare(vec![change(&w, "map", Some("map"))]);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    pending.journal.state = JournalState::Committed;
    pending.persist().unwrap();
    let types::RecordedMutation::Tree { backup, .. } = &pending.journal.records[0].operation else {
        panic!()
    };
    let backup = backup.resolve(&w.roots).unwrap();
    fs::write(backup.join("user.txt"), b"later user").unwrap();
    drop(pending);
    assert_eq!(
        recover_all(&w.journal_root, &w.roots)
            .unwrap()
            .blocked
            .len(),
        1
    );
    assert_eq!(fs::read(backup.join("user.txt")).unwrap(), b"later user");
    fs::remove_file(backup.join("user.txt")).unwrap();
    let directory = fs::read_dir(&w.journal_root)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut journal = durable::read_journal(&directory).unwrap();
    journal.records[0].phase = types::RecordPhase::Purging;
    durable::write_journal(&directory, &journal).unwrap();
    fs::remove_file(backup.join("info")).unwrap();
    assert_eq!(
        recover_all(&w.journal_root, &w.roots)
            .unwrap()
            .cleaned
            .len(),
        1
    );
    assert_eq!(w.read("map/info"), b"new");
}

const MAP_TARGET: &str = "BepInEx/plugins/OC2DIYLevel/levels/Selected Map";

#[test]
fn direct_map_publishes_only_final_name_in_live_levels() {
    let w = Workspace::new();
    w.write(&format!("{MAP_TARGET}/info"), b"old");
    staged(&w, "replacement", "info", b"new");
    staged(&w, "replacement", "sub/plugin.dll.disabled", b"assets");
    let mut pending = w.prepare(vec![change(&w, MAP_TARGET, Some("replacement"))]);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    let types::RecordedMutation::Tree {
        target,
        backup,
        direct_map,
        ..
    } = &pending.journal.records[0].operation
    else {
        panic!()
    };
    assert!(direct_map);
    let target = target.resolve(&w.roots).unwrap();
    let backup = backup.resolve(&w.roots).unwrap();
    let visible: Vec<_> = fs::read_dir(target.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(visible, [target]);
    assert_eq!(fs::read(backup.join("info")).unwrap(), b"old");
    assert_eq!(w.read(&format!("{MAP_TARGET}/info")), b"new");
    pending.journal.state = JournalState::Committed;
    pending.persist().unwrap();
    drop(pending);
    let report = recover_all(&w.journal_root, &w.roots).unwrap();
    assert_eq!(report.cleaned.len(), 1);
    assert!(!backup.exists());
}

#[test]
fn direct_map_rollback_keeps_same_bytes_foreign_replacement() {
    let w = Workspace::new();
    w.write(&format!("{MAP_TARGET}/info"), b"old");
    staged(&w, "replacement", "info", b"new");
    let mut pending = w.prepare(vec![change(&w, MAP_TARGET, Some("replacement"))]);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    let types::RecordedMutation::Tree { backup, .. } = &pending.journal.records[0].operation else {
        panic!()
    };
    let backup = backup.resolve(&w.roots).unwrap();
    drop(pending);
    fs::rename(
        w.roots.game_root.join(MAP_TARGET).join("info"),
        w.stage.join("held"),
    )
    .unwrap();
    w.write(&format!("{MAP_TARGET}/info"), b"new");
    let report = recover_all(&w.journal_root, &w.roots).unwrap();
    assert_eq!(report.blocked.len(), 1);
    assert_eq!(w.read(&format!("{MAP_TARGET}/info")), b"new");
    assert_eq!(fs::read(backup.join("info")).unwrap(), b"old");
}

#[test]
fn v4_tree_journal_recovers_using_the_original_digest_format() {
    let w = Workspace::new();
    w.write("map/nested/info", b"old map");
    staged(&w, "replacement", "info", b"new map");
    let mut pending = w.prepare(vec![change(&w, "map", Some("replacement"))]);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    let types::RecordedMutation::Tree {
        target,
        backup,
        before,
        after,
        ..
    } = &mut pending.journal.records[0].operation
    else {
        unreachable!()
    };
    *before = Fingerprint::capture_legacy_tree(&backup.resolve(&w.roots).unwrap()).unwrap();
    *after = Fingerprint::capture_legacy_tree(&target.resolve(&w.roots).unwrap()).unwrap();
    pending.journal.version = 4;
    pending.persist().unwrap();
    let id = pending.id().to_owned();
    drop(pending);
    let report = recover_all(&w.journal_root, &w.roots).unwrap();
    assert_eq!(report.recovered, [id]);
    assert_eq!(w.read("map/nested/info"), b"old map");
}

#[test]
fn failed_map_rename_copies_verifies_and_records_backup_before_removing_source() {
    let w = Workspace::new();
    staged(&w, "source", "nested/info", b"old map");
    let source = w.stage.join("source");
    let backup = w.stage.join("backup");
    let log = w.stage.join("backup.ownership");
    let before = Fingerprint::capture(&source).unwrap();
    super::direct_tree::move_or_copy_original_tree(
        &source,
        &backup,
        &before,
        &log,
        |_, _, _, _, _| {
            Err(durable::RenameFailure::Unchanged(
                "fixture: rename unavailable".into(),
            ))
        },
    )
    .unwrap();
    assert!(!source.exists());
    assert_eq!(Fingerprint::capture(&backup).unwrap(), before);
    super::direct_tree::verify_backup(&log, &backup).unwrap();
    let file = backup.join("nested/info");
    fs::rename(&file, w.stage.join("original-info")).unwrap();
    fs::write(&file, b"old map").unwrap();
    assert_eq!(Fingerprint::capture(&backup).unwrap(), before);
    assert!(super::direct_tree::verify_backup(&log, &backup).is_err());
}

#[test]
fn direct_map_partial_copy_recovers_original() {
    let w = Workspace::new();
    w.write(&format!("{MAP_TARGET}/info"), b"old");
    staged(&w, "replacement", "info", b"new map");
    let mut pending = w.prepare(vec![change(&w, MAP_TARGET, Some("replacement"))]);
    pending.journal.state = JournalState::Applying;
    pending.journal.records[0].phase = types::RecordPhase::Applying;
    pending.persist().unwrap();
    let types::RecordedMutation::Tree {
        target,
        backup,
        payload,
        ..
    } = &pending.journal.records[0].operation
    else {
        panic!()
    };
    let target = target.resolve(&w.roots).unwrap();
    let backup = backup.resolve(&w.roots).unwrap();
    let ownership = pending
        .directory
        .join(format!("{}.ownership", payload.as_ref().unwrap()));
    fs::rename(&target, &backup).unwrap();
    let backup_log = pending.directory.join("before").join(format!(
        "{}.ownership",
        backup.file_name().unwrap().to_str().unwrap()
    ));
    let mut old = fs::File::create(&backup_log).unwrap();
    super::direct_tree::register(&mut old, &backup_log, &backup, &backup, None).unwrap();
    let old_info = backup.join("info");
    let old_file = fs::File::open(&old_info).unwrap();
    super::direct_tree::register(&mut old, &backup_log, &backup, &old_info, Some(&old_file))
        .unwrap();
    std::io::Write::write_all(&mut old, b"null\n").unwrap();
    drop((old, old_file));
    fs::create_dir(&target).unwrap();
    let mut log = fs::File::create(&ownership).unwrap();
    super::direct_tree::register(&mut log, &ownership, &target, &target, None).unwrap();
    let info = target.join("info");
    let mut file = fs::File::create_new(&info).unwrap();
    super::direct_tree::register(&mut log, &ownership, &target, &info, Some(&file)).unwrap();
    std::io::Write::write_all(&mut file, b"new").unwrap();
    drop((file, log, pending));
    let report = recover_all(&w.journal_root, &w.roots).unwrap();
    assert!(report.blocked.is_empty(), "{:?}", report.blocked);
    assert_eq!(report.recovered.len(), 1);
    assert_eq!(w.read(&format!("{MAP_TARGET}/info")), b"old");
    assert!(!ownership.exists());
}
