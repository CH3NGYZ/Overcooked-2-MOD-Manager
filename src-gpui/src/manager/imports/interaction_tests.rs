use crate::manager::{DialogKind, Message, Page, changes::Phase, interaction_tests::Desktop, json};
use gpui_kit::TestAppContext;

#[gpui_kit::test]
fn a_drop_during_the_update_gate_logs_only_a_file_type_and_count(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.request("native_preferences");
    desktop.update(cx, |ui, w, c| {
        ui.receive_drop(&["private/name.ZIP".into(), "second.dll".into()], w, c)
    });
    let audit = desktop.request("record_file_drop");
    assert_eq!(
        audit.args,
        json!({"result":"update_gate","update_stage":"idle","file_type":"zip","count":2})
    );
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn mixed_packages_continue_to_analysis_without_a_handoff(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, w, c| {
        ui.page = Page::LocalMaps;
        ui.receive_drop(&["路径/Mixed.ZIP".into()], w, c);
    });
    assert_eq!(
        desktop.request("record_file_drop").args["result"],
        "dispatched"
    );
    desktop.answer(
        cx,
        "classify_drop_source",
        json!({"kind":"mod","map_sets":1,"plugins":2}),
    );
    let request = desktop.request("analyze_mod_source");
    assert_eq!(
        request.args["source"],
        json!({"kind":"local","value":"路径/Mixed.ZIP"})
    );
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.page, Page::LocalMaps);
        assert_eq!(ui.changes.phase, Phase::Source);
        let dialog = ui.dialog.as_ref().unwrap();
        assert!(matches!(dialog.kind, DialogKind::ChangeTransaction(_)));
        assert!(dialog.actions.is_empty());
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn retry_only_stages_the_requested_archive_and_cancellation_never_imports_it(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, _, _| {
        ui.import_source(true, "url", "https://example.invalid/map.zip".into())
    });
    let first = desktop.request("stage_map_source");
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: first.id,
                result: Err("download.failed".into()),
            },
            w,
            c,
        )
    });
    desktop.choose(cx, "common.action.retry");
    let second = desktop.request("stage_map_source");
    assert_eq!(second.args, first.args);
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: second.id,
                result: Ok(
                    json!({"sets":[{"dir_name":"Snow"}],"staged":true,"path":"tmp/demo.zip"}),
                ),
            },
            w,
            c,
        );
    });
    let plan = desktop.request("plan_mod_changes");
    assert_eq!(
        plan.args["request"]["map_import"]["selected"],
        json!(["Snow"])
    );
    desktop.update(cx, |ui, w, c| ui.dismiss(w, c));
    assert!(desktop.requests.try_recv().is_err());
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: plan.id,
                result: Ok(json!({"plan_id":"late-map","status":"ready","prepared":false})),
            },
            w,
            c,
        );
        assert!(ui.dialog.is_none());
    });
    assert_eq!(
        desktop.request("cancel_mod_changes").args,
        json!({"plan_id":"late-map"})
    );
    assert_eq!(
        desktop.request("discard_map_source").args["path"],
        "tmp/demo.zip"
    );
    assert!(desktop.requests.try_recv().is_err());
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn install_tabs_keep_the_url_until_submitted_and_an_invalid_url_sends_nothing(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| ui.navigate(Page::OnlineMods, w, c));
    while desktop.requests.try_recv().is_ok() {}
    desktop.click_at(cx, "catalog-install", 0.4, 0.5);
    desktop.click_at(cx, "tools.directUrl", 0.22, 0.5);
    desktop.update(cx, |ui, w, c| {
        ui.dialog.as_ref().unwrap().fields[0]
            .1
            .update(c, |input, c| input.set_value("broken", w, c));
    });
    desktop.click_at(cx, "install-download", 0.5, 0.5);
    desktop.update(cx, |ui, w, c| {
        assert!(!ui.dialog.as_ref().unwrap().body.is_empty());
        ui.dialog.as_ref().unwrap().fields[0]
            .1
            .update(c, |input, c| {
                input.set_value("https://example.invalid/test.zip", w, c)
            });
    });
    assert!(desktop.requests.try_recv().is_err());
    desktop.click_at(cx, "tools.localFile", 0.19, 0.5);
    desktop.click_at(cx, "tools.directUrl", 0.18, 0.5);
    desktop.click_at(cx, "install-download", 0.5, 0.5);
    let request = desktop.request("analyze_mod_source");
    assert_eq!(
        request.args,
        json!({"source":{"kind":"url","value":"https://example.invalid/test.zip"}})
    );
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.changes.phase, Phase::Source);
        assert!(matches!(
            ui.dialog.as_ref().unwrap().kind,
            DialogKind::ChangeTransaction(_)
        ));
    });
}

#[gpui_kit::test]
fn install_modal_accepts_only_the_requested_drop_type_and_preserves_audit(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, w, c| {
        ui.page = Page::OnlineMaps;
        ui.open_install(w, c);
        ui.receive_drop(&["invalid.dll".into()], w, c);
        assert!(ui.choosing_source());
        assert!(!ui.dialog.as_ref().unwrap().body.is_empty());
        ui.receive_drop(&["map.ZiP".into()], w, c);
        assert!(!ui.choosing_source());
        assert!(matches!(
            ui.dialog.as_ref().unwrap().kind,
            DialogKind::ChangeTransaction(_)
        ));
    });
    assert_eq!(
        desktop.request("record_file_drop").args["result"],
        "unsupported_type"
    );
    assert_eq!(
        desktop.request("record_file_drop").args["result"],
        "dispatched"
    );
    assert_eq!(
        desktop.request("classify_drop_source").args["path"],
        "map.ZiP"
    );
    assert!(desktop.requests.try_recv().is_err());
}
