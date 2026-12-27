use super::{Message, Value, json};
use crate::manager::{DialogKind, Handler, Request, changes::Phase, interaction_tests::Desktop};
use gpui_kit::TestAppContext;

#[cfg(debug_assertions)]
mod rendered;

fn roots() -> Value {
    json!({"roots":[{"node_id":"mod:x","candidate_id":"release:x:2","enabled":true}]})
}

fn start(cx: &mut TestAppContext) -> Desktop {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, _, _| ui.plan(roots()));
    desktop
}

fn reply(
    desktop: &Desktop,
    cx: &mut TestAppContext,
    request: Request,
    result: Result<Value, &str>,
) {
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: request.id,
                result: result.map_err(str::to_owned),
            },
            w,
            c,
        );
    });
}

fn quiet(desktop: &Desktop) {
    if let Ok(request) = desktop.requests.try_recv() {
        panic!("unexpected request {}: {}", request.command, request.args);
    }
}

fn expect_request(desktop: &Desktop, command: &str, args: Value) -> Request {
    let request = desktop.request(command);
    assert_eq!(request.args, args, "{command}");
    quiet(desktop);
    request
}

fn plan(id: &str, prepared: bool) -> Value {
    json!({
        "plan_id":id, "replan_scope":"scope","status":"ready","prepared":prepared,
        "actions":[{"node_id":"mod:x","kind":"upgrade","from_tag":"1","to_tag":"2","to_candidate_id":"release:x:2","reason":"modChanges.reason.version"}],
        "nodes":[{"node_id":"mod:x","kind":"mod","label":"Example"}]
    })
}

fn stage(desktop: &Desktop, cx: &mut TestAppContext, id: &str) -> Request {
    let planning = expect_request(desktop, "plan_mod_changes", json!({"request":roots()}));
    reply(desktop, cx, planning, Ok(plan(id, false)));
    expect_request(desktop, "prepare_mod_changes", json!({"plan_id":id}))
}

fn action(desktop: &Desktop, cx: &mut TestAppContext, tag: &str) -> Handler {
    let mut result = None;
    desktop.update(cx, |ui, _, _| {
        let actions = &ui.dialog.as_ref().unwrap().actions;
        assert_eq!(actions.len(), 1, "expected one action {tag}");
        assert_eq!(actions[0].0, ui.tr(tag));
        result = Some(actions[0].1.clone());
    });
    result.unwrap()
}

#[cfg(debug_assertions)]
fn modal(desktop: &Desktop, cx: &mut TestAppContext, phase: Phase) -> u64 {
    let mut transaction = None;
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.changes.phase, phase);
        let DialogKind::ChangeTransaction(id) = ui.dialog.as_ref().unwrap().kind else {
            panic!("expected the change transaction modal");
        };
        transaction = Some(id);
    });
    transaction.unwrap()
}

#[gpui_kit::test]
fn missing_approval_cannot_execute_a_prepared_plan(cx: &mut TestAppContext) {
    let desktop = start(cx);
    let mut prepared = plan("p", true);
    prepared["recovery_conflicts"] =
        json!([{"transaction_id":"tx","paths":["BepInEx/plugins/old.dll"]}]);
    desktop.answer(cx, "plan_mod_changes", prepared);
    action(&desktop, cx, "modChanges.retry");
    quiet(&desktop);
    desktop.update(cx, |ui, w, c| ui.dismiss(w, c));
    expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"p"}));
}

#[gpui_kit::test]
fn a_changed_inventory_can_be_replanned_once_but_not_for_a_different_target(
    cx: &mut TestAppContext,
) {
    let desktop = start(cx);
    let preparing = stage(&desktop, cx, "p");
    reply(
        &desktop,
        cx,
        preparing,
        Ok(json!({"error":"modChanges.inventoryChanged"})),
    );
    let cancel = expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"p"}));
    reply(&desktop, cx, cancel, Ok(Value::Null));
    let planning = expect_request(&desktop, "plan_mod_changes", json!({"request":roots()}));
    let mut other = plan("changed", true);
    other["replan_scope"] = json!("other");
    reply(&desktop, cx, planning, Ok(other));
    expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"changed"}));
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.status, ui.tr("modChanges.targetChanged"));
        assert!(ui.dialog.is_none());
    });
}
