use super::*;
use crate::manager::demo::change_preview::{self, OVERWRITE_PATH, OVERWRITE_ZIP};
use gpui_kit::{ExternalPaths, FileDropEvent, size};

const OVERWRITE: &str = "modChanges.review.confirmOverwriteInstall";

fn drop_file(desktop: &Desktop, cx: &mut TestAppContext, path: &str) -> Request {
    let mut visual = frame(desktop, cx);
    let position = point(px(380.), px(310.));
    visual.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths([path.into()].into_iter().collect()),
    });
    visual.simulate_event(FileDropEvent::Submit { position });
    visual.run_until_parked();
    assert_eq!(
        desktop.request("record_file_drop").args["result"],
        "dispatched"
    );
    expect_request(desktop, "classify_drop_source", json!({"path":path}))
}

fn open_map_overwrite(desktop: &Desktop, cx: &mut TestAppContext) -> Value {
    let mut request = drop_file(desktop, cx, OVERWRITE_ZIP);
    let mut token = Value::Null;
    for next in [
        Some("stage_map_source"),
        Some("plan_mod_changes"),
        Some("prepare_mod_changes"),
        None,
    ] {
        let response =
            change_preview::reply(&request.command, &request.args).expect("preview response");
        if request.command == "prepare_mod_changes" {
            token = response["plan"]["overwrite_approval"]["token"].clone();
        }
        if matches!(
            request.command.as_str(),
            "plan_mod_changes" | "prepare_mod_changes"
        ) {
            assert!(
                request.args.get("drop_id").is_none()
                    && request.args.get("overwrite_approval").is_none()
            );
        }
        reply(desktop, cx, request, Ok(response));
        if let Some(next) = next {
            request = desktop.request(next);
            quiet(desktop);
        } else {
            break;
        }
    }
    modal(desktop, cx, Phase::Reviewing);
    action(desktop, cx, OVERWRITE);
    quiet(desktop);
    assert!(token.is_string());
    token
}

#[gpui_kit::test]
fn dropped_zip_reviews_paths_only_on_demand_and_cancel_never_installs(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| ui.navigate(Page::LocalMaps, w, c));
    desktop.requests.try_iter().for_each(drop);
    let narrow = size(px(620.), px(430.));
    let mut visual = frame(&desktop, cx);
    visual.simulate_resize(narrow);
    let _ = open_map_overwrite(&desktop, cx);
    draw(&mut visual);
    let path = "change-resource-text: BepInEx/plugins/SnowKitchen/Presets/CommunityWinterFestivalEdition/SeasonalKitchenAccessibilityConfigurationWithAnIntentionallyLongUnbrokenName.json";
    let collapsed = |visual: &mut VisualTestContext| {
        let panel = visual.debug_bounds("modal-panel").unwrap();
        let warning = visual.debug_bounds("change-risk-summary").unwrap();
        let toggle = visual.debug_bounds(RESOURCES).unwrap();
        let button = visual.debug_bounds(APPLY).unwrap();
        assert!(warning.bottom() <= toggle.top() && toggle.bottom() <= button.top());
        assert!(panel.contains(&button.center()) && panel.right() <= narrow.width);
        assert!(panel.bottom() <= narrow.height);
        assert!(visual.debug_bounds("change-resources").is_none());
        assert!(visual.debug_bounds(path).is_none());
    };
    collapsed(&mut visual);
    click(&desktop, cx, RESOURCES);
    draw(&mut visual);
    let panel = visual.debug_bounds("modal-panel").unwrap();
    let button = visual.debug_bounds(APPLY).unwrap();
    let mut scroll = None;
    desktop.update(cx, |ui, _, _| scroll = ui.preview_modal_scroll());
    let scroll = scroll.unwrap();
    let body = scroll.bounds();
    let file = visual.debug_bounds(path).expect("exact overwrite path");
    assert!(file.left() >= body.left() && file.right() <= body.right());
    assert_eq!(scroll.max_offset().x, px(0.));
    assert!(body.bottom() < button.top() && button.bottom() <= panel.bottom());
    assert!(
        file.bottom() > body.bottom(),
        "fixture must need vertical scrolling"
    );
    wheel(
        &mut visual,
        body.center(),
        -f32::from(file.bottom() - body.bottom() + px(8.)),
    );
    let visible = visual.debug_bounds(path).unwrap();
    assert!(scroll.offset().y < px(0.) && visible.top() < file.top());
    assert!(
        visible.top() >= body.top() && visible.bottom() <= body.bottom(),
        "file={visible:?}, viewport={body:?}"
    );
    assert_eq!(visual.debug_bounds(APPLY), Some(button));
    assert!(visual.debug_bounds("change-resource-path-1").is_some());
    assert!(
        visual.debug_bounds("change-resource-path-2").is_none(),
        "overwrite and file_changes must not repeat the same path"
    );
    quiet(&desktop);
    wheel(
        &mut visual,
        body.center(),
        f32::from(scroll.max_offset().y + px(8.)),
    );
    assert_eq!(scroll.offset().y, px(0.));
    click(&desktop, cx, RESOURCES);
    draw(&mut visual);
    collapsed(&mut visual);
    click(&desktop, cx, RESOURCES);
    click(&desktop, cx, "dialog-cancel");
    let cancel = expect_request(
        &desktop,
        "cancel_mod_changes",
        json!({"plan_id":"overwrite-plan"}),
    );
    reply(&desktop, cx, cancel, Ok(Value::Null));
    let expected = open_map_overwrite(&desktop, cx);
    draw(&mut visual);
    collapsed(&mut visual);
    click(&desktop, cx, APPLY);
    let execute = desktop.request("execute_mod_changes");
    assert!(execute.args == json!({"plan_id":"overwrite-plan","overwrite_approval":expected}));
    quiet(&desktop);
    let outcome = change_preview::reply(&execute.command, &execute.args).unwrap();
    assert!(outcome["ok"] == true);
    reply(&desktop, cx, execute, Ok(outcome));
}

fn dropped_mod(
    desktop: &Desktop,
    cx: &mut TestAppContext,
    path: &str,
    receipt_expected: bool,
) -> Request {
    let classify = drop_file(desktop, cx, path);
    let receipt = "local-fixture-receipt";
    reply(
        desktop,
        cx,
        classify,
        Ok(json!({"kind":"mod","drop_id":receipt})),
    );
    let analyze = desktop.request("analyze_mod_source");
    assert_eq!(analyze.args["source"], json!({"kind":"local","value":path}));
    if receipt_expected {
        assert!(analyze.args["drop_id"] == receipt);
    } else {
        assert!(analyze.args.get("drop_id").is_none());
    }
    quiet(desktop);
    reply(
        desktop,
        cx,
        analyze,
        Ok(json!({"preview_id":"fixture-style"})),
    );
    expect_request(
        desktop,
        "plan_mod_changes",
        json!({"request":{"roots":[{"node_id":"preview:fixture-style","enabled":true}]}}),
    )
}

#[gpui_kit::test]
fn mod_zip_recalculation_never_carries_approval_and_dll_cannot_obtain_it(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| ui.navigate(Page::LocalMods, w, c));
    desktop.requests.try_iter().for_each(drop);
    let planning = dropped_mod(&desktop, cx, "FixtureStyle.ZIP", true);
    reply(&desktop, cx, planning, Ok(plan("first", false)));
    let prepare = expect_request(&desktop, "prepare_mod_changes", json!({"plan_id":"first"}));
    let mut prepared = plan("first", true);
    prepared["overwrite_approval"] =
        json!({"token":"opaque-synthetic-proof","paths":[OVERWRITE_PATH]});
    reply(&desktop, cx, prepare, Ok(json!({"plan":prepared.clone()})));
    let old = action(&desktop, cx, OVERWRITE);
    click(&desktop, cx, APPLY);
    let execute = desktop.request("execute_mod_changes");
    assert!(execute.args["overwrite_approval"] == prepared["overwrite_approval"]["token"]);
    reply(
        &desktop,
        cx,
        execute,
        Ok(json!({"ok":false,"message":"modChanges.targetChanged","replan_available":true})),
    );
    let cancel = expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"first"}));
    no_action(&desktop, cx);
    run_old(&desktop, cx, &old);
    reply(&desktop, cx, cancel, Ok(Value::Null));
    let planning = expect_request(
        &desktop,
        "plan_mod_changes",
        json!({"request":{"roots":[{"node_id":"preview:fixture-style","enabled":true}]}}),
    );
    no_action(&desktop, cx);
    reply(&desktop, cx, planning, Ok(plan("fresh", false)));
    let prepare = expect_request(&desktop, "prepare_mod_changes", json!({"plan_id":"fresh"}));
    reply(
        &desktop,
        cx,
        prepare,
        Ok(json!({"plan":plan("fresh", true)})),
    );
    action(&desktop, cx, CONFIRM);
    run_old(&desktop, cx, &old);
    click(&desktop, cx, CLOSE);
    let cancel = desktop.request("cancel_mod_changes");
    let discard = desktop.request("cancel_mod_preview");
    quiet(&desktop);
    reply(&desktop, cx, cancel, Ok(Value::Null));
    reply(&desktop, cx, discard, Ok(Value::Null));
    let planning = dropped_mod(&desktop, cx, "FixtureStyle.dll", false);
    reply(&desktop, cx, planning, Ok(plan("dll", false)));
    let prepare = expect_request(&desktop, "prepare_mod_changes", json!({"plan_id":"dll"}));
    prepared["plan_id"] = json!("dll");
    reply(&desktop, cx, prepare, Ok(json!({"plan":prepared})));
    modal(&desktop, cx, Phase::Failed);
    action(&desktop, cx, "modChanges.retry");
    run_old(&desktop, cx, &old);
}

#[gpui_kit::test]
fn real_ownership_failure_keeps_reason_and_location_separate(cx: &mut TestAppContext) {
    let desktop = start(cx);
    let prepare = stage(&desktop, cx, "blocked");
    let path = "BepInEx/plugins/Styles/Config.xml";
    reply(
        &desktop,
        cx,
        prepare,
        Ok(json!({"error":format!("modChanges.installTargetUnrecognized?path={path}")})),
    );
    modal(&desktop, cx, Phase::Failed);
    action(&desktop, cx, "modChanges.retry");
    desktop.update(cx, |ui, _, _| {
        let body = &ui.dialog.as_ref().unwrap().body;
        assert!(body.contains("could not confirm") && !body.contains(path));
    });
    let selector = "change-resource-text: BepInEx/plugins/Styles/Config.xml";
    assert!(frame(&desktop, cx).debug_bounds(selector).is_none());
    click(&desktop, cx, RESOURCES);
    assert!(frame(&desktop, cx).debug_bounds(selector).is_some());
    quiet(&desktop);
}
