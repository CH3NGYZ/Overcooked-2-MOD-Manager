use super::{Message, Value, json};
use crate::manager::interaction_tests::Desktop;
use gpui_kit::TestAppContext;

fn start(cx: &mut TestAppContext) -> Desktop {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, _, _| {
        ui.plan(json!({"roots":[{"node_id":"mod:x","candidate_id":"release:x:2","enabled":true}]}))
    });
    desktop
}

fn plan(prepared: bool) -> Value {
    json!({
        "plan_id":"p", "replan_scope":"scope","status":"ready","prepared":prepared,
        "actions":[{"node_id":"mod:x","kind":"upgrade","from_tag":"1","to_tag":"2","reason":"modChanges.reason.version"}],
        "nodes":[{"node_id":"mod:x","label":"Example"}]
    })
}

fn stage(desktop: &Desktop, cx: &mut TestAppContext) {
    desktop.answer(cx, "plan_mod_changes", plan(false));
    desktop.choose(cx, "modChanges.confirmPreparation");
}

#[gpui_kit::test]
fn approval_is_specific_to_the_reviewed_paths_and_never_survives_a_recovery_event(
    cx: &mut TestAppContext,
) {
    let desktop = start(cx);
    stage(&desktop, cx);
    let mut prepared = plan(true);
    prepared["recovery_conflicts"] = json!([{"transaction_id":"tx","paths":["plugins/old.dll"]}]);
    prepared["recovery_approval"] = json!("approval");
    prepared["untracked_overwrites"] =
        json!([{"path":"plugins/new.dll","backup_path":"backups/new.dll"}]);
    desktop.answer(cx, "prepare_mod_changes", json!({"plan":prepared}));
    desktop.choose(cx, "modChanges.confirm");
    desktop.update(cx,|ui,w,c|{
        let body=&ui.dialog.as_ref().unwrap().body;
        assert!(body.contains("plugins/old.dll") && body.contains("backups/new.dll"));
        ui.receive(Message::Event{name:"mod-change-recovery-changed".into(),value:Value::Null},w,c);
        assert!(ui.dialog.as_ref().unwrap().actions.iter().all(|(label,_)|label!=&ui.tr("modChanges.transactionRecovery.confirmConflict")));
    });
    desktop.request("get_mod_change_recoveries");
    desktop.choose(cx, "modChanges.retry");
    desktop.answer(cx, "cancel_mod_changes", Value::Null);
    desktop.answer(cx, "plan_mod_changes", prepared);
    desktop.choose(cx, "modChanges.confirm");
    desktop.choose(cx, "modChanges.transactionRecovery.confirmConflict");
    let request = desktop.request("execute_mod_changes");
    assert_eq!(
        request.args,
        json!({"plan_id":"p","recovery_approval":"approval"})
    );
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn missing_approval_cannot_execute_a_prepared_plan(cx: &mut TestAppContext) {
    let desktop = start(cx);
    let mut prepared = plan(true);
    prepared["recovery_conflicts"] = json!([{"transaction_id":"tx","paths":["plugins/old.dll"]}]);
    desktop.answer(cx, "plan_mod_changes", prepared);
    desktop.update(cx, |ui, w, c| {
        assert_eq!(
            ui.dialog.as_ref().unwrap().actions[0].0,
            ui.tr("modChanges.retry")
        );
        ui.dismiss(w, c);
    });
    desktop.request("cancel_mod_changes");
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn manifest_review_requires_every_fingerprint_and_a_separate_confirmation(cx: &mut TestAppContext) {
    let desktop = start(cx);
    stage(&desktop, cx);
    desktop.answer(
        cx,
        "prepare_mod_changes",
        json!({
            "error":"modChanges.manifestOverwrite.conflict",
            "manifestOverwrite":{"repositoryId":"x","fingerprint":"root","manifestPath":"x.toml",
                "conflicts":[
                    {"fingerprint":"a","manifestPath":"a.toml","recordedPaths":["first.dll"]},
                    {"fingerprint":"b","manifestPath":"b.toml","recordedPaths":["second.dll"]}
                ]
            }
        }),
    );
    desktop.choose(cx, "☐  b.toml");
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.dialog.as_ref().unwrap().actions.len(), 2)
    });
    desktop.choose(cx, "☑  b.toml");
    desktop.choose(cx, "☐  a.toml");
    desktop.choose(cx, "☐  b.toml");
    desktop.choose(cx, "modChanges.manifestOverwrite.action");
    desktop.update(cx, |ui, _, _| {
        let body = &ui.dialog.as_ref().unwrap().body;
        assert!(body.contains("first.dll") && body.contains("second.dll"));
    });
    assert!(desktop.requests.try_recv().is_err());
    desktop.choose(cx, "common.action.ok");
    desktop.answer(cx, "cancel_mod_changes", Value::Null);
    let next = desktop.request("plan_mod_changes");
    assert_eq!(
        next.args["request"]["manifestConflictSelections"],
        json!(["a", "b"])
    );
    assert_eq!(
        next.args["request"]["manifestOverwrite"],
        json!({"repositoryId":"x","fingerprint":"root"})
    );
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn a_changed_inventory_can_be_replanned_once_but_not_for_a_different_target(
    cx: &mut TestAppContext,
) {
    let desktop = start(cx);
    stage(&desktop, cx);
    desktop.answer(
        cx,
        "prepare_mod_changes",
        json!({"error":"modChanges.inventoryChanged"}),
    );
    desktop.answer(cx, "cancel_mod_changes", Value::Null);
    let mut other = plan(true);
    other["replan_scope"] = json!("other");
    other["plan_id"] = json!("changed");
    desktop.answer(cx, "plan_mod_changes", other);
    assert_eq!(
        desktop.request("cancel_mod_changes").args["plan_id"],
        "changed"
    );
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.status, ui.tr("modChanges.targetChanged"));
        assert!(ui.dialog.is_none());
    });
    assert!(desktop.requests.try_recv().is_err());
}
