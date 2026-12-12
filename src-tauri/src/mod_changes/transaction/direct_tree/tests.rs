use super::*;
use crate::mod_changes::transaction::{
    recover_all,
    tests::{Workspace, game},
};

const MAP: &str = "BepInEx/plugins/OC2DIYLevel/levels/Selected Map";

#[test]
fn interrupted_map_backup_with_unregistered_root_is_retained() {
    let w = Workspace::new();
    w.write(&format!("{MAP}/info"), b"old map");
    let mut pending = w.prepare(vec![Mutation::Tree(TreeChange {
        target: game(MAP),
        source: None,
        expected: Fingerprint::capture(&w.roots.game_root.join(MAP)).unwrap(),
    })]);
    pending.journal.state = JournalState::Applying;
    pending.journal.records[0].phase = RecordPhase::Applying;
    pending.persist().unwrap();
    let RecordedMutation::Tree { target, backup, .. } = &pending.journal.records[0].operation
    else {
        unreachable!()
    };
    let target = target.resolve(&w.roots).unwrap();
    let backup = backup.resolve(&w.roots).unwrap();
    let log = pending.directory.join("before").join(format!(
        "{}.ownership",
        backup.file_name().unwrap().to_str().unwrap()
    ));
    write_source_ownership(&log, &target, &capture_identities(&target).unwrap()).unwrap();
    fs::create_dir(&backup).unwrap();
    let id = pending.id().to_owned();
    drop(pending);

    let report = recover_all(&w.journal_root, &w.roots).unwrap();
    assert_eq!(report.blocked, [id]);
    assert_eq!(fs::read(target.join("info")).unwrap(), b"old map");
    assert!(backup.is_dir());
    assert_eq!(fs::read_dir(backup).unwrap().count(), 0);
}

#[test]
fn interrupted_map_backup_copy_discards_only_owned_entries() {
    for foreign_file in [false, true] {
        let w = Workspace::new();
        w.write(&format!("{MAP}/info"), b"old map");
        let mut pending = w.prepare(vec![Mutation::Tree(TreeChange {
            target: game(MAP),
            source: None,
            expected: Fingerprint::capture(&w.roots.game_root.join(MAP)).unwrap(),
        })]);
        pending.journal.state = JournalState::Applying;
        pending.journal.records[0].phase = RecordPhase::Applying;
        pending.persist().unwrap();
        let RecordedMutation::Tree { target, backup, .. } = &pending.journal.records[0].operation
        else {
            unreachable!()
        };
        let target = target.resolve(&w.roots).unwrap();
        let backup = backup.resolve(&w.roots).unwrap();
        let log = pending.directory.join("before").join(format!(
            "{}.ownership",
            backup.file_name().unwrap().to_str().unwrap()
        ));
        write_source_ownership(&log, &target, &capture_identities(&target).unwrap()).unwrap();
        fs::create_dir(&backup).unwrap();
        let mut journal = File::create(&log).unwrap();
        register(&mut journal, &log, &backup, &backup, None).unwrap();
        let info = backup.join("info");
        let mut file = File::create_new(&info).unwrap();
        register(&mut journal, &log, &backup, &info, Some(&file)).unwrap();
        file.write_all(b"old").unwrap();
        drop((file, journal));
        if foreign_file {
            fs::rename(&info, w.stage.join("original-copy")).unwrap();
            fs::write(&info, b"old").unwrap();
        }
        let id = pending.id().to_owned();
        drop(pending);
        let report = recover_all(&w.journal_root, &w.roots).unwrap();
        assert_eq!(fs::read(target.join("info")).unwrap(), b"old map");
        if foreign_file {
            assert_eq!(report.blocked, [id]);
            assert_eq!(fs::read(info).unwrap(), b"old");
        } else {
            assert_eq!(report.recovered, [id]);
            assert!(!backup.exists());
        }
    }
}

#[test]
fn interrupted_map_source_removal_preserves_same_bytes_replacement() {
    let w = Workspace::new();
    w.write(&format!("{MAP}/info"), b"old map");
    let mut pending = w.prepare(vec![Mutation::Tree(TreeChange {
        target: game(MAP),
        source: None,
        expected: Fingerprint::capture(&w.roots.game_root.join(MAP)).unwrap(),
    })]);
    pending.journal.state = JournalState::Applying;
    pending.journal.records[0].phase = RecordPhase::Applying;
    pending.persist().unwrap();
    let RecordedMutation::Tree {
        target,
        backup,
        before,
        ..
    } = &pending.journal.records[0].operation
    else {
        unreachable!()
    };
    let target = target.resolve(&w.roots).unwrap();
    let backup = backup.resolve(&w.roots).unwrap();
    let log = pending.directory.join("before").join(format!(
        "{}.ownership",
        backup.file_name().unwrap().to_str().unwrap()
    ));
    write_source_ownership(&log, &target, &capture_identities(&target).unwrap()).unwrap();
    let mut journal = File::create(&log).unwrap();
    tree::copy_directory(
        &target,
        &backup,
        &mut |path, file| register(&mut journal, &log, &backup, path, file),
        &mut None,
    )
    .unwrap();
    check::expect(&backup, check::BACKUP, before).unwrap();
    finish_log(&mut journal, &log).unwrap();
    drop(journal);
    mark_source_removal(&log).unwrap();
    let info = target.join("info");
    fs::rename(&info, w.stage.join("preserved-info")).unwrap();
    fs::write(&info, b"old map").unwrap();
    let id = pending.id().to_owned();
    drop(pending);

    let report = recover_all(&w.journal_root, &w.roots).unwrap();
    assert_eq!(report.blocked, [id]);
    assert_eq!(fs::read(&info).unwrap(), b"old map");
    assert!(backup.is_dir());
    assert_eq!(fs::read(backup.join("info")).unwrap(), b"old map");
}

#[test]
fn interrupted_map_source_removal_restores_before_replacement_publication() {
    let w = Workspace::new();
    w.write(&format!("{MAP}/info"), b"old map");
    let staged = w.stage.join("replacement");
    fs::create_dir(&staged).unwrap();
    fs::write(staged.join("info"), b"new map").unwrap();
    let mut pending = w.prepare(vec![Mutation::Tree(TreeChange {
        target: game(MAP),
        source: Some(StagedTree::capture(staged).unwrap()),
        expected: Fingerprint::capture(&w.roots.game_root.join(MAP)).unwrap(),
    })]);
    pending.journal.state = JournalState::Applying;
    pending.journal.records[0].phase = RecordPhase::Applying;
    pending.persist().unwrap();
    let RecordedMutation::Tree {
        target,
        backup,
        before,
        ..
    } = &pending.journal.records[0].operation
    else {
        unreachable!()
    };
    let target = target.resolve(&w.roots).unwrap();
    let backup = backup.resolve(&w.roots).unwrap();
    let log = pending.directory.join("before").join(format!(
        "{}.ownership",
        backup.file_name().unwrap().to_str().unwrap()
    ));
    write_source_ownership(&log, &target, &capture_identities(&target).unwrap()).unwrap();
    let mut journal = File::create(&log).unwrap();
    tree::copy_directory(
        &target,
        &backup,
        &mut |path, file| register(&mut journal, &log, &backup, path, file),
        &mut None,
    )
    .unwrap();
    check::expect(&backup, check::BACKUP, before).unwrap();
    finish_log(&mut journal, &log).unwrap();
    drop(journal);
    mark_source_removal(&log).unwrap();
    fs::remove_dir_all(&target).unwrap();
    let id = pending.id().to_owned();
    drop(pending);
    let report = recover_all(&w.journal_root, &w.roots).unwrap();
    assert_eq!(report.recovered, [id], "blocked: {:?}", report.blocked);
    assert_eq!(fs::read(target.join("info")).unwrap(), b"old map");
    assert!(!backup.exists());
}

#[test]
fn interrupted_map_source_removal_resumes_only_after_durable_intent() {
    for removal_started in [false, true] {
        let w = Workspace::new();
        w.write(&format!("{MAP}/info"), b"old map");
        w.write(&format!("{MAP}/nested/data"), b"other");
        let mut pending = w.prepare(vec![Mutation::Tree(TreeChange {
            target: game(MAP),
            source: None,
            expected: Fingerprint::capture(&w.roots.game_root.join(MAP)).unwrap(),
        })]);
        pending.journal.state = JournalState::Applying;
        pending.journal.records[0].phase = RecordPhase::Applying;
        pending.persist().unwrap();
        let RecordedMutation::Tree {
            target,
            backup,
            before,
            ..
        } = &pending.journal.records[0].operation
        else {
            unreachable!()
        };
        let target = target.resolve(&w.roots).unwrap();
        let backup = backup.resolve(&w.roots).unwrap();
        let log = pending.directory.join("before").join(format!(
            "{}.ownership",
            backup.file_name().unwrap().to_str().unwrap()
        ));
        write_source_ownership(&log, &target, &capture_identities(&target).unwrap()).unwrap();
        let mut journal = File::create(&log).unwrap();
        tree::copy_directory(
            &target,
            &backup,
            &mut |path, file| register(&mut journal, &log, &backup, path, file),
            &mut None,
        )
        .unwrap();
        check::expect(&backup, check::BACKUP, before).unwrap();
        finish_log(&mut journal, &log).unwrap();
        drop(journal);
        if removal_started {
            mark_source_removal(&log).unwrap();
        }
        fs::remove_file(target.join("info")).unwrap();
        let id = pending.id().to_owned();
        drop(pending);
        let report = recover_all(&w.journal_root, &w.roots).unwrap();
        assert_eq!(fs::read(target.join("nested/data")).unwrap(), b"other");
        if removal_started {
            assert_eq!(report.recovered, [id]);
            assert_eq!(fs::read(target.join("info")).unwrap(), b"old map");
            assert!(!backup.exists());
        } else {
            assert_eq!(report.blocked, [id]);
            assert!(!target.join("info").exists());
            assert_eq!(fs::read(backup.join("info")).unwrap(), b"old map");
        }
    }
}
