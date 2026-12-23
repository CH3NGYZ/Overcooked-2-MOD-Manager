use super::{check, durable, tests::Workspace, types::JournalState};
use crate::file_check;
use crate::mod_changes::application_progress::{ChangeApplicationProgress, ItemKey, Recorder};
use serde_json::{Value, json};
use std::cell::Cell;

#[test]
fn a_failed_chain_keeps_first_write_stops_later_writes_and_discards_private_work() {
    use super::{RecordProgress, has_pending, prepare_with_owned_staging};

    let w = Workspace::new();
    for path in ["first.dll", "second.dll", "last.dll"] {
        w.write(path, b"old");
    }
    let pending = prepare_with_owned_staging(
        &w.journal_root,
        &w.roots,
        ["first.dll", "second.dll", "last.dll"]
            .map(|path| w.file(path, Some(b"new")))
            .into(),
        None,
        Vec::new(),
        Some(&w.stage),
    )
    .unwrap();
    let directory = pending.directory.clone();
    let held = super::tests::held_path(&directory, 0);
    let bad_payload = directory.join("after/1");
    let mut processed = Vec::new();
    let error = pending
        .apply_checked(
            || false,
            || Ok(()),
            || panic!("must stop before finalization"),
            |event| {
                if let RecordProgress::Processed(index) = event {
                    processed.push(index);
                    if index == 0 {
                        std::fs::write(&bad_payload, b"corrupt").unwrap();
                    }
                }
            },
        )
        .unwrap_err();
    assert_eq!(
        error,
        file_check::report(check::STAGED, &bad_payload, file_check::CONTENT)
    );
    assert_eq!(processed, [0]);
    assert_eq!(w.read("first.dll"), b"new");
    assert!(
        !w.roots.game_root.join("second.dll").exists(),
        "the failing record had already moved the original aside"
    );
    assert_eq!(w.read("last.dll"), b"old");
    assert!(!held.exists());
    assert!(!directory.exists());
    assert!(!has_pending(&w.journal_root).unwrap());
    assert!(!super::has_retained_material(&w.journal_root).unwrap());

    prepare_with_owned_staging(
        &w.journal_root,
        &w.roots,
        vec![w.file("second.dll", Some(b"fresh"))],
        None,
        Vec::new(),
        Some(&w.stage),
    )
    .unwrap()
    .apply()
    .unwrap();
    assert_eq!(w.read("second.dll"), b"fresh");
}

#[cfg(windows)]
#[test]
fn a_failed_chain_with_locked_scratch_never_enters_recovery() {
    use super::{has_retained_material, list_recoveries, prepare_with_owned_staging, recover_all};
    use std::os::windows::fs::OpenOptionsExt;

    let w = Workspace::new();
    w.write("first.dll", b"old");
    let pending = prepare_with_owned_staging(
        &w.journal_root,
        &w.roots,
        vec![w.file("first.dll", Some(b"new"))],
        None,
        Vec::new(),
        Some(&w.stage),
    )
    .unwrap();
    let directory = pending.directory.clone();
    let journal = directory.join(durable::JOURNAL_FILE);
    let mut lock = None;
    let error = pending
        .apply_checked(
            || false,
            || Ok(()),
            || {
                // Allow reads but deny replacing or deleting the journal.
                lock = Some(
                    std::fs::OpenOptions::new()
                        .read(true)
                        .share_mode(1)
                        .open(&journal)
                        .unwrap(),
                );
                Ok(())
            },
            |_| {},
        )
        .unwrap_err();
    assert_eq!(crate::locale_tag::diagnostic_tag(&error), check::WRITE);
    assert!(!check::needs_recovery(&error));
    assert!(journal.exists(), "cleanup must really fail for the fixture");
    assert!(!has_retained_material(&w.journal_root).unwrap());
    assert!(
        list_recoveries(&w.journal_root, Some(&w.roots))
            .unwrap()
            .is_empty()
    );
    let restart = recover_all(&w.journal_root, &w.roots).unwrap();
    assert!(restart.recovered.is_empty() && restart.blocked.is_empty());
    assert_eq!(w.read("first.dll"), b"new");
    drop(lock);
    super::remove_private_tree(&directory).unwrap();
}

fn event(node_id: &str, member_key: Option<&str>, stage: &str) -> Value {
    json!({ "plan_id": "fixture", "items": [{ "node_id": node_id, "member_key": member_key, "stage": stage }] })
}

#[test]
fn progress_uses_exact_member_and_waits_for_all_records_and_durable_commit() {
    let w = Workspace::new();
    w.write("one.dll", b"old #1");
    w.write("two.dll", b"old #2");
    w.write("extra.dll", b"old extra");
    let pending = w.prepare(vec![
        w.file("one.dll", Some(b"new #1")),
        w.file("extra.dll", Some(b"new extra")),
        w.file("two.dll", Some(b"new #2")),
    ]);
    let journal = w.journal_root.join(pending.id());
    let package = ItemKey::new("package", None);
    let extra = ItemKey::new("package", Some("extra.dll"));
    let mut updates = vec![];
    let mut progress = Recorder::new(
        "fixture",
        [
            ItemKey::new("package", None),
            ItemKey::new("package", Some("extra.dll")),
            ItemKey::new("package", Some("unrelated.dll")),
        ],
        vec![[package.clone()].into(), [extra].into(), [package].into()],
        |update| {
            let update = serde_json::to_value(update).unwrap();
            if update == event("package", None, "processed") {
                assert_eq!(w.read("one.dll"), b"new #1");
                assert_eq!(w.read("two.dll"), b"new #2");
                assert_eq!(
                    durable::read_journal(&journal).unwrap().state,
                    JournalState::Applying
                );
            }
            if update["items"][0]["stage"] == "applied" {
                assert_eq!(
                    durable::read_journal(&journal).unwrap().state,
                    JournalState::Committed
                );
            }
            updates.push(update);
        },
    );
    pending
        .apply_with_cancel(|| false, |event| progress.observe(event))
        .unwrap();
    assert_eq!(
        updates,
        vec![
            event("package", None, "applying"),
            event("package", Some("extra.dll"), "applying"),
            event("package", Some("extra.dll"), "processed"),
            event("package", None, "processed"),
            json!({ "plan_id": "fixture", "items": [
            { "node_id": "package", "member_key": null, "stage": "applied" },
            { "node_id": "package", "member_key": "extra.dll", "stage": "applied" }
        ] }),
        ]
    );
    assert!(!journal.exists());
    assert_eq!(w.read("extra.dll"), b"new extra");
}

#[test]
fn later_write_failure_retracts_processed_items_and_leaves_unstarted_items_unmarked() {
    let w = Workspace::new();
    for file in ["first.dll", "failed.dll", "last.dll"] {
        w.write(file, b"old");
    }
    let pending = w.prepare(vec![
        w.file("first.dll", Some(b"new")),
        w.file("failed.dll", Some(b"new")),
        w.file("last.dll", Some(b"new")),
    ]);
    let journal = w.journal_root.join(pending.id());
    let mut updates = vec![];
    let fail_next = Cell::new(false);
    let mut terminal = ChangeApplicationProgress::new("fixture");
    let mut progress = Recorder::new(
        "fixture",
        [
            ItemKey::new("first", None),
            ItemKey::new("failing", None),
            ItemKey::new("last", None),
        ],
        vec![
            [ItemKey::new("first", None)].into(),
            [ItemKey::new("failing", None)].into(),
            [ItemKey::new("last", None)].into(),
        ],
        |update| {
            terminal.retain_terminal(&update);
            let update = serde_json::to_value(update).unwrap();
            if update == event("first", None, "processed") {
                assert_eq!(w.read("first.dll"), b"new");
                fail_next.set(true);
            }
            updates.push(update);
        },
    );
    let error = pending
        .apply_with_cancel(
            || {
                if fail_next.replace(false) {
                    // Corrupt only the next private payload after the first live write.
                    std::fs::write(journal.join("after/1"), b"broken").unwrap();
                }
                false
            },
            |event| progress.observe(event),
        )
        .unwrap_err();
    assert_eq!(
        error,
        file_check::report(check::STAGED, &journal.join("after/1"), file_check::CONTENT)
    );
    assert_eq!(w.read("first.dll"), b"old");
    assert_eq!(w.read("failed.dll"), b"old");
    assert_eq!(w.read("last.dll"), b"old");
    progress.failed(true);
    assert_eq!(
        updates,
        vec![
            event("first", None, "applying"),
            event("first", None, "processed"),
            event("failing", None, "applying"),
            event("failing", None, "failed"),
            event("first", None, "rolled_back"),
        ]
    );
    assert!(!journal.exists());
    assert_eq!(
        serde_json::to_value(terminal).unwrap(),
        json!({ "plan_id": "fixture", "items": [
        { "node_id": "failing", "member_key": null, "stage": "failed" },
        { "node_id": "first", "member_key": null, "stage": "rolled_back" },
    ] })
    );
}

#[test]
fn an_external_preflight_change_marks_the_exact_blocking_row_before_any_write() {
    let w = Workspace::new();
    for file in ["first.dll", "changed.dll", "last.dll"] {
        w.write(file, b"old");
    }
    let pending = w.prepare(vec![
        w.file("first.dll", Some(b"new")),
        w.file("changed.dll", Some(b"new")),
        w.file("last.dll", Some(b"new")),
    ]);
    w.write("changed.dll", b"external");
    let keys = ["first", "changed", "last"].map(|id| ItemKey::new(id, None));
    let mut updates = vec![];
    let mut progress = Recorder::new(
        "fixture",
        keys.clone(),
        keys.into_iter().map(|key| [key].into()).collect(),
        |update| updates.push(serde_json::to_value(update).unwrap()),
    );
    let error = pending
        .apply_with_cancel(|| false, |event| progress.observe(event))
        .unwrap_err();
    assert_eq!(
        error,
        file_check::report(
            check::TARGET,
            &w.roots.game_root.join("changed.dll"),
            file_check::CONTENT
        )
    );
    progress.failed(!check::needs_recovery(&error));
    assert_eq!(updates, vec![event("changed", None, "failed")]);
    assert_eq!(w.read("first.dll"), b"old");
    assert_eq!(w.read("changed.dll"), b"external");
    assert_eq!(w.read("last.dll"), b"old");
}

#[test]
fn missing_backup_retains_transaction_and_returns_actionable_recovery_error() {
    let workspace = Workspace::new();
    workspace.write("first.dll", b"old");
    workspace.write("second.dll", b"old");
    let pending = workspace.prepare(vec![
        workspace.file("first.dll", Some(b"new")),
        workspace.file("second.dll", Some(b"new")),
    ]);
    let journal = workspace.journal_root.join(pending.id());
    let backup = journal.join("before/0");
    let error = pending
        .apply_with_cancel(
            || false,
            |event| {
                if matches!(event, super::RecordProgress::Processed(0)) {
                    std::fs::remove_file(super::tests::held_path(&journal, 0)).unwrap();
                    std::fs::remove_file(&backup).unwrap();
                    std::fs::remove_file(journal.join("after/1")).unwrap();
                }
            },
        )
        .unwrap_err();
    assert_eq!(
        error,
        check::recovery_pending(&file_check::report(
            check::BACKUP,
            &backup,
            file_check::MISSING
        ))
    );
    assert!(check::needs_recovery(&error));
    assert_eq!(workspace.read("first.dll"), b"new");
    assert_eq!(workspace.read("second.dll"), b"old");
    assert!(journal.join("journal.json").is_file());
}
