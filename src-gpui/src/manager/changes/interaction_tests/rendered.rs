use super::*;
use crate::manager::Page;
use gpui_kit::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, VisualTestContext, point, px};

mod manifest;
mod recovery;
mod risk;

const CONFIRM: &str = "native.confirmInstall";
const APPLY: &str = "dialog-action-0";
const CLOSE: &str = "dialog-close";

fn frame(desktop: &Desktop, cx: &TestAppContext) -> VisualTestContext {
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    draw(&mut visual);
    visual
}

fn draw(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.update(|w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
}

fn wheel(visual: &mut VisualTestContext, position: gpui_kit::Point<gpui_kit::Pixels>, dy: f32) {
    visual.simulate_mouse_move(position, None, Default::default());
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    draw(visual);
}

fn click(desktop: &Desktop, cx: &mut TestAppContext, selector: &'static str) {
    desktop.click_at(cx, selector, 0.5, 0.5);
}

fn no_action(desktop: &Desktop, cx: &TestAppContext) {
    let mut visual = frame(desktop, cx);
    for selector in [APPLY, "dialog-choice-0"] {
        assert!(
            visual.debug_bounds(selector).is_none(),
            "unexpected {selector}"
        );
    }
    quiet(desktop);
}

fn run_old(desktop: &Desktop, cx: &mut TestAppContext, old: &Handler) {
    desktop.update(cx, |ui, w, c| old(ui, w, c));
    quiet(desktop);
}

fn apply(desktop: &Desktop, cx: &mut TestAppContext, args: Value) -> Request {
    quiet(desktop);
    click(desktop, cx, APPLY);
    expect_request(desktop, "execute_mod_changes", args)
}

#[gpui_kit::test]
fn dropped_map_replaces_same_version_including_resources_and_dll_after_one_confirmation(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    let zip = r"C:\Fixture downloads\Frost Kitchen.zip";
    let map = "map:frost";
    let dll = "BepInEx/plugins/Frost/FrostHelper.dll";
    desktop.update(cx, |ui, w, c| {
        ui.data.insert(
            "get_level_sets",
            json!([{"dir_name":"frost","name":"Frost Kitchen","version":"v1","enabled":true}]),
        );
        ui.navigate(Page::LocalMaps, w, c);
    });
    desktop.requests.try_iter().for_each(drop);
    let mut visual = frame(&desktop, cx);
    let position = point(px(640.), px(360.));
    visual.simulate_event(gpui_kit::FileDropEvent::Entered {
        position,
        paths: gpui_kit::ExternalPaths([zip.into()].into_iter().collect()),
    });
    visual.simulate_event(gpui_kit::FileDropEvent::Submit { position });
    visual.run_until_parked();
    assert_eq!(
        desktop.request("record_file_drop").args["result"],
        "dispatched"
    );
    let classify = expect_request(&desktop, "classify_drop_source", json!({"path":zip}));
    reply(&desktop, cx, classify, Ok(json!({"kind":"map"})));
    let source = expect_request(
        &desktop,
        "stage_map_source",
        json!({"source":{"kind":"local","value":zip}}),
    );
    reply(
        &desktop,
        cx,
        source,
        Ok(json!({
            "path":zip,"staged":false,"sets":[{"dir_name":"frost","name":"Frost Kitchen","version":"v1"}]
        })),
    );
    let planning = expect_request(
        &desktop,
        "plan_mod_changes",
        json!({"request":{
            "roots":[], "map_import":{"zip_path":zip,"selected":["frost"],"origin":null,"download_id":null},
            "map_replacement_path":null
        }}),
    );
    no_action(&desktop, cx);
    let mut map_plan = json!({
        "plan_id":"frost-plan","replan_scope":"frost","status":"ready","prepared":false,
        "nodes":[{"node_id":map,"kind":"map","label":"Frost Kitchen","enabled":true}],
        "actions":[
            {"node_id":map,"kind":"replace","from_tag":"v1","to_tag":"v1","to_candidate_id":"zip:frost"},
            {"node_id":map,"kind":"replace","member_key":"helper","from_tag":"1.2","to_tag":"1.2","to_candidate_id":"zip:frost"}
        ],
        "bundled_dlls":{(map):[{
            "parent_node_id":map,"node_id":map,"member_key":"helper","status_member_key":"helper",
            "action_kind":"replace","candidate_id":"zip:frost","role":"mod","kind":"replace",
            "dll_file":dll,"from_version":"1.2","to_version":"1.2","map_name":{"label":"Frost Kitchen"}
        }]}
    });
    reply(&desktop, cx, planning, Ok(map_plan.clone()));
    let preparing = expect_request(
        &desktop,
        "prepare_mod_changes",
        json!({"plan_id":"frost-plan"}),
    );
    let shell = modal(&desktop, cx, Phase::Preparing);
    no_action(&desktop, cx);
    map_plan["prepared"] = json!(true);
    map_plan["file_changes"] = Value::Array(
        (0..48)
            .map(|i| {
                json!({"node_id":map,"kind":"replaced",
        "path":format!("BepInEx/plugins/CustomLevels/Frost Kitchen/Levels/Service-{i:02}.asset")})
            })
            .collect(),
    );
    reply(&desktop, cx, preparing, Ok(json!({"plan":map_plan})));
    assert_eq!(modal(&desktop, cx, Phase::Reviewing), shell);
    action(&desktop, cx, CONFIRM);
    let mut visual = frame(&desktop, cx);
    let panel = visual.debug_bounds("modal-panel").unwrap();
    let table = visual.debug_bounds("change-table").unwrap();
    let parent = visual.debug_bounds("change-row-0").unwrap();
    let child = visual.debug_bounds("change-row-1").unwrap();
    let resources = visual.debug_bounds("change-resources").unwrap();
    let resource = visual.debug_bounds("change-resource-0-path-0").unwrap();
    assert!(table.contains(&parent.center()) && table.contains(&child.center()));
    assert!(parent.bottom() <= child.top() && child.bottom() <= resources.top());
    assert!(
        visual.debug_bounds("change-row-2").is_none(),
        "resources must not be package rows"
    );
    assert!(resources.contains(&resource.center()));
    let operation = visual.debug_bounds("change-resource-action").unwrap();
    let owner = visual.debug_bounds("change-resource-owner").unwrap();
    let paths = visual.debug_bounds("change-resource-paths").unwrap();
    assert_eq!(operation.top(), owner.top());
    assert_eq!(operation.top(), paths.top());
    assert!(operation.right() <= owner.left() && owner.right() <= paths.left());
    assert!(paths.contains(&resource.center()));
    let button = visual.debug_bounds(APPLY).unwrap();
    assert!(panel.contains(&button.center()) && resources.bottom() > button.bottom());
    wheel(&mut visual, resource.center(), -500.);
    assert!(visual.debug_bounds("change-resources").unwrap().top() < resources.top());
    assert_eq!(visual.debug_bounds(APPLY), Some(button));
    assert!(visual.debug_bounds("dialog-action-1").is_none());
    quiet(&desktop);
    visual.simulate_mouse_move(button.center(), None, Default::default());
    visual.simulate_click(button.center(), Default::default());
    visual.run_until_parked();
    expect_request(
        &desktop,
        "execute_mod_changes",
        json!({"plan_id":"frost-plan"}),
    );
}

#[gpui_kit::test]
fn mod_prepare_failure_retries_and_a_revised_review_requires_the_new_button(
    cx: &mut TestAppContext,
) {
    let desktop = start(cx);
    let preparing = stage(&desktop, cx, "failed");
    let shell = modal(&desktop, cx, Phase::Preparing);
    no_action(&desktop, cx);
    reply(&desktop, cx, preparing, Err("fixture prepare failed"));
    assert_eq!(modal(&desktop, cx, Phase::Failed), shell);
    let retry = action(&desktop, cx, "modChanges.retry");
    desktop.update(cx, |ui, _, _| {
        assert!(
            ui.dialog
                .as_ref()
                .unwrap()
                .body
                .contains("fixture prepare failed")
        )
    });
    quiet(&desktop);
    click(&desktop, cx, APPLY);
    let cancel = expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"failed"}));
    reply(&desktop, cx, cancel, Ok(Value::Null));
    let planning = expect_request(&desktop, "plan_mod_changes", json!({"request":roots()}));
    reply(&desktop, cx, planning, Ok(plan("retry", false)));
    let preparing = expect_request(&desktop, "prepare_mod_changes", json!({"plan_id":"retry"}));
    no_action(&desktop, cx);
    let mut revised = plan("revised", true);
    revised["actions"][0]["to_tag"] = json!("2.1");
    reply(&desktop, cx, preparing, Ok(json!({"plan":revised})));
    assert_eq!(modal(&desktop, cx, Phase::Reviewing), shell);
    let old = action(&desktop, cx, CONFIRM);
    run_old(&desktop, cx, &retry);
    let first = apply(&desktop, cx, json!({"plan_id":"revised"}));
    run_old(&desktop, cx, &old);
    let mut visual = frame(&desktop, cx);
    assert!(visual.debug_bounds(CLOSE).is_none());
    reply(
        &desktop,
        cx,
        first,
        Ok(json!({"ok":false,"message":"modChanges.transactionApplyFailed"})),
    );
    let cancel = desktop.request("cancel_mod_changes");
    assert_eq!(cancel.args, json!({"plan_id":"revised"}));
    let scan = expect_request(&desktop, "get_mod_change_recoveries", Value::Null);
    reply(&desktop, cx, cancel, Ok(Value::Null));
    reply(&desktop, cx, scan, Ok(json!([])));
    desktop.update(cx, |ui, _, _| ui.plan(roots()));
    let preparing = stage(&desktop, cx, "next");
    reply(
        &desktop,
        cx,
        preparing,
        Ok(json!({"plan":plan("next", true)})),
    );
    action(&desktop, cx, CONFIRM);
    run_old(&desktop, cx, &old);
    apply(&desktop, cx, json!({"plan_id":"next"}));
}

#[gpui_kit::test]
fn no_op_does_not_offer_or_send_apply(cx: &mut TestAppContext) {
    let desktop = start(cx);
    let preparing = stage(&desktop, cx, "no-op");
    let mut noop = plan("no-op", true);
    noop["actions"] = json!([]);
    reply(&desktop, cx, preparing, Ok(json!({"plan":noop})));
    let cancel = expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"no-op"}));
    reply(&desktop, cx, cancel, Ok(Value::Null));
    modal(&desktop, cx, Phase::Blocked);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(
            ui.dialog.as_ref().unwrap().body,
            ui.tr("modChanges.noChanges")
        )
    });
    no_action(&desktop, cx);
    click(&desktop, cx, CLOSE);
    quiet(&desktop);
}

#[gpui_kit::test]
fn late_cancelled_plan_is_released_before_another_plan_can_start(cx: &mut TestAppContext) {
    let desktop = start(cx);
    let old = expect_request(&desktop, "plan_mod_changes", json!({"request":roots()}));
    click(&desktop, cx, CLOSE);
    no_action(&desktop, cx);
    desktop.update(cx, |ui, _, _| ui.plan(roots()));
    quiet(&desktop);
    reply(&desktop, cx, old, Ok(plan("late", true)));
    let cleanup = expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"late"}));
    desktop.update(cx, |ui, _, _| ui.plan(roots()));
    no_action(&desktop, cx);
    reply(&desktop, cx, cleanup, Ok(Value::Null));
    desktop.update(cx, |ui, _, _| ui.plan(roots()));
    let next = stage(&desktop, cx, "fresh");
    reply(&desktop, cx, next, Ok(json!({"plan":plan("fresh", true)})));
    action(&desktop, cx, CONFIRM);
    apply(&desktop, cx, json!({"plan_id":"fresh"}));
}

#[gpui_kit::test]
fn download_bar_cancel_cannot_confirm_a_late_ready_or_start_another_download_before_ack(
    cx: &mut TestAppContext,
) {
    let desktop = start(cx);
    let preparing = stage(&desktop, cx, "a");
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Progress {
                id: preparing.id,
                value: json!({"plan_id":"a","stage":"downloading","active_node_id":"mod:x","items":[
                    {"node_id":"mod:x","stage":"downloading","download":{
                        "phase":"downloading","file_name":"Example.zip","downloaded":20,"total":100
                    }}
                ]}),
            },
            w,
            c,
        );
    });
    click(&desktop, cx, "download-cancel");
    let ack = expect_request(&desktop, "cancel_download", Value::Null);

    // Prepare wins the race with the unkeyed cancel. A ready reply must not
    // offer an install click (and cannot send execute while cancel is pending).
    reply(
        &desktop,
        cx,
        preparing,
        Ok(json!({"plan":plan("a-ready", true)})),
    );
    assert!(
        frame(&desktop, cx).debug_bounds(APPLY).is_none(),
        "late ready exposed A's install action before the cancel ACK"
    );
    let cleanup = expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"a-ready"}));
    reply(&desktop, cx, cleanup, Ok(Value::Null));
    let b = "https://example.invalid/B.zip";
    desktop.update(cx, |ui, _, _| ui.import_source(true, "url", b.into()));
    no_action(&desktop, cx);
    assert!(frame(&desktop, cx).debug_bounds("busy-shield").is_some());

    reply(&desktop, cx, ack, Ok(json!({"ok":true})));
    desktop.update(cx, |ui, _, _| ui.import_source(true, "url", b.into()));
    expect_request(
        &desktop,
        "stage_map_source",
        json!({"source":{"kind":"url","value":b}}),
    );
}

#[gpui_kit::test]
fn cancellation_waits_for_global_ack_worker_and_late_plan_cleanup_in_either_order(
    cx: &mut TestAppContext,
) {
    for ack_first in [true, false] {
        let desktop = start(cx);
        let preparing = stage(&desktop, cx, "old");
        click(&desktop, cx, CLOSE);
        let mut cancel = Some(expect_request(&desktop, "cancel_download", Value::Null));
        let shielded = |cx: &mut TestAppContext| {
            let mut visual = frame(&desktop, cx);
            assert!(visual.debug_bounds("busy-shield").is_some());
            assert!(visual.debug_bounds(APPLY).is_none());
            assert!(visual.debug_bounds(CLOSE).is_none());
            desktop.update(cx, |ui, _, _| ui.plan(roots()));
            quiet(&desktop);
        };
        shielded(cx);
        if ack_first {
            reply(&desktop, cx, cancel.take().unwrap(), Ok(json!({"ok":true})));
            shielded(cx);
        }
        reply(
            &desktop,
            cx,
            preparing,
            Ok(json!({"plan":plan("late-revised", true)})),
        );
        let cleanup = expect_request(
            &desktop,
            "cancel_mod_changes",
            json!({"plan_id":"late-revised"}),
        );
        shielded(cx);
        reply(&desktop, cx, cleanup, Ok(Value::Null));
        if let Some(cancel) = cancel {
            // The old worker and its exact plan are gone, but the global
            // unkeyed cancel can still reach the next attempt's download.
            shielded(cx);
            reply(&desktop, cx, cancel, Ok(json!({"ok":true})));
        }
        assert!(frame(&desktop, cx).debug_bounds("busy-shield").is_none());
        desktop.update(cx, |ui, _, _| ui.plan(roots()));
        let next = stage(&desktop, cx, "fresh");
        reply(&desktop, cx, next, Ok(json!({"plan":plan("fresh", true)})));
        apply(&desktop, cx, json!({"plan_id":"fresh"}));
    }
}
