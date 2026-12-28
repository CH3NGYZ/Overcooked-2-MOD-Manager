use super::*;
use crate::manager::{DialogKind, changes::Phase};

fn packet(desktop: &Desktop, cx: &mut TestAppContext, message: Message) {
    desktop.update(cx, |ui, w, c| {
        ui.receive(message, w, c);
        c.notify();
    });
    frame(desktop, cx);
}

fn scrim(desktop: &Desktop, cx: &mut TestAppContext) -> f32 {
    let modal = dim(desktop, cx, MODAL_DIM) * Hsla::from(rgba(MODAL_DIM)).a;
    let drawer = dim(desktop, cx, DRAWER_DIM) * Hsla::from(rgba(DRAWER_DIM)).a;
    assert!(
        modal == 0. || drawer == 0.,
        "the outgoing drawer must not add a second scrim"
    );
    modal + drawer
}

fn progress(downloaded: u64) -> Value {
    json!({"phase":"downloading","file_name":"Snow.zip","downloaded":downloaded,"total":100,"speed_bytes":1024})
}

#[gpui_kit::test]
fn source_tabs_keep_their_place_and_focus_the_url_without_waiting_for_the_body_fade(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| ui.navigate(Page::OnlineMods, w, c));
    motion(cx, base::ReduceMotionPreference::Allow);
    frame(&desktop, cx);
    desktop.click_at(cx, "catalog-install", 0.5, 0.5);
    frame(&desktop, cx);
    advance(cx, 200);
    frame(&desktop, cx);
    let local_tab = bounds(&desktop, cx, "tools.localFile");
    desktop.click_at(cx, "tools.directUrl", 0.5, 0.5);
    frame(&desktop, cx);
    assert_eq!(bounds(&desktop, cx, "tools.localFile"), local_tab);
    let alpha = |cx: &mut TestAppContext| {
        alpha_at(&desktop, cx, "install-download", |ui| {
            Hsla::from(rgb(ui.brand()))
        })
    };
    assert!((0.75..0.85).contains(&alpha(cx)));
    desktop.update(cx, |ui, w, c| {
        let input = &ui.dialog.as_ref().unwrap().fields[0].1;
        assert!(input.read(c).focus_handle(c).is_focused(w));
        input.update(c, |input, c| {
            input.set_value("https://example.invalid/Kitchen.zip", w, c)
        });
    });
    advance(cx, 70);
    frame(&desktop, cx);
    assert!((0.8..1.).contains(&alpha(cx)));
    advance(cx, 70);
    frame(&desktop, cx);
    assert_eq!(alpha(cx), 1.);
    desktop.click_at(cx, "tools.localFile", 0.5, 0.5);
    frame(&desktop, cx);
    assert!(bounds(&desktop, cx, "install-download").is_none());
    desktop.click_at(cx, "tools.directUrl", 0.5, 0.5);
    frame(&desktop, cx);
    assert!((0.75..0.85).contains(&alpha(cx)));
    motion(cx, base::ReduceMotionPreference::Reduce);
    frame(&desktop, cx);
    assert_eq!(alpha(cx), 1.);
    desktop.requests.try_iter().for_each(drop);
    desktop.click_at(cx, "install-download", 0.5, 0.5);
    assert_eq!(
        desktop.request("analyze_mod_source").args["source"],
        json!({"kind":"url","value":"https://example.invalid/Kitchen.zip"})
    );
}

#[gpui_kit::test]
fn online_map_download_to_failure_retry_and_cancel_keeps_one_scrim_and_the_real_request(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    motion(cx, base::ReduceMotionPreference::Allow);
    desktop.update(cx, |ui, w, c| {
        ui.data.get_mut("get_maps").unwrap()[0]["cached_releases"] = json!([
            {"tag_name":"v1","assets":[{"name":"Snow.zip","download_url":"fixture"}]}
        ]);
        ui.reindex(true);
        ui.navigate(Page::OnlineMaps, w, c);
        ui.open_detail("map", true);
        c.notify();
    });
    frame(&desktop, cx);
    advance(cx, 200);
    frame(&desktop, cx);
    desktop.requests.try_iter().for_each(drop);
    let drawer = scrim(&desktop, cx);
    assert_eq!(drawer, Hsla::from(rgba(DRAWER_DIM)).a);
    desktop.click_at(cx, "detail-submit", 0.5, 0.5);
    let first = desktop.request("stage_map_release");
    assert_eq!(first.args["tag"], "v1");
    let mut kind = None;
    desktop.update(cx, |ui, _, _| {
        kind = ui.dialog.as_ref().map(|dialog| dialog.kind);
        assert!(matches!(kind, Some(DialogKind::ChangeTransaction(_))));
        assert_eq!(
            ui.change_stage_caption(),
            Some(ui.tr("modChanges.preparation.downloading"))
        );
    });
    frame(&desktop, cx);
    assert!((scrim(&desktop, cx) - drawer).abs() < 0.001);
    assert!(bounds(&desktop, cx, "detail-submit").is_none());
    assert!(bounds(&desktop, cx, "modal-shield").is_some());
    assert!(bounds(&desktop, cx, "dialog-close").is_some());
    assert!(bounds(&desktop, cx, "busy-shield").is_none());
    advance(cx, 50);
    frame(&desktop, cx);
    let midway = scrim(&desktop, cx);
    assert!(drawer < midway && midway < Hsla::from(rgba(MODAL_DIM)).a);

    packet(
        &desktop,
        cx,
        Message::Progress {
            id: first.id,
            value: progress(20),
        },
    );
    let panel = bounds(&desktop, cx, "modal-panel").unwrap();
    assert!(panel.contains(&bounds(&desktop, cx, "download-track").unwrap().center()));
    assert!(panel.contains(&bounds(&desktop, cx, "download-cancel").unwrap().center()));
    let width = |cx: &mut TestAppContext| bounds(&desktop, cx, "download-fill").unwrap().size.width;
    let early = width(cx);
    packet(
        &desktop,
        cx,
        Message::Progress {
            id: first.id,
            value: progress(80),
        },
    );
    assert_eq!(width(cx), early);
    advance(cx, 50);
    frame(&desktop, cx);
    let halfway = width(cx);
    assert!(halfway > early);
    advance(cx, 100);
    frame(&desktop, cx);
    let full = width(cx);
    assert!(full > halfway && (full - early * 4.).abs() < px(2.));
    let steady = scrim(&desktop, cx);
    assert_eq!(dim(&desktop, cx, MODAL_DIM), 1.);

    packet(
        &desktop,
        cx,
        Message::Reply {
            id: first.id,
            result: Err("download.firstByteTimeout".into()),
        },
    );
    desktop.update(cx, |ui, _, _| {
        let dialog = ui.dialog.as_ref().unwrap();
        assert!(Some(dialog.kind) == kind);
        assert_eq!(ui.changes.phase, Phase::Failed);
        assert_eq!(dialog.actions[0].0, ui.tr("common.action.retry"));
        assert!(dialog.body.contains("Snow.zip"));
        assert!(ui.transfer.is_none());
    });
    assert_eq!(scrim(&desktop, cx), steady);
    assert!(bounds(&desktop, cx, "download-panel").is_none());
    desktop.click_at(cx, "dialog-action-0", 0.5, 0.5);
    let retry = desktop.request("stage_map_release");
    assert_eq!(retry.args, first.args);
    frame(&desktop, cx);
    assert!(bounds(&desktop, cx, "change-phase").is_some());
    assert_eq!(scrim(&desktop, cx), steady);
    packet(
        &desktop,
        cx,
        Message::Progress {
            id: retry.id,
            value: progress(10),
        },
    );
    motion(cx, base::ReduceMotionPreference::Reduce);
    let track = bounds(&desktop, cx, "download-track").unwrap().size.width;
    packet(
        &desktop,
        cx,
        Message::Progress {
            id: retry.id,
            value: progress(70),
        },
    );
    assert!((width(cx) - track * 0.7).abs() < px(1.));
    desktop.click_at(cx, "dialog-close", 0.5, 0.5);
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    desktop.answer(cx, "cancel_download", json!({"ok":true}));
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_none() && ui.applying()));
    assert!(desktop.requests.try_recv().is_err());
    packet(
        &desktop,
        cx,
        Message::Reply {
            id: retry.id,
            result: Err("download.cancelled".into()),
        },
    );
    packet(
        &desktop,
        cx,
        Message::Progress {
            id: retry.id,
            value: progress(99),
        },
    );
    desktop.update(cx, |ui, _, _| {
        assert!(ui.dialog.is_none() && ui.transfer.is_none() && !ui.applying())
    });
    assert_eq!(scrim(&desktop, cx), 0.);
    assert!(bounds(&desktop, cx, "busy-shield").is_none());
    desktop.click_at(cx, "catalog-install", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.dialog.as_ref().unwrap().kind == DialogKind::InstallSource(false))
    });
}

#[gpui_kit::test]
fn closing_preparation_waits_for_worker_and_cancel_ack_and_releases_late_plan(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, _| {
        ui.import_source(false, "local", "Kitchen.zip".into());
    });
    desktop.answer(cx, "analyze_mod_source", json!({"preview_id":"kitchen"}));
    desktop.answer(
        cx,
        "plan_mod_changes",
        json!({"plan_id":"p","status":"ready","prepared":false}),
    );
    let prepare = desktop.request("prepare_mod_changes");
    frame(&desktop, cx);
    desktop.click_at(cx, "dialog-close", 0.5, 0.5);
    let cancel = desktop.request("cancel_download");
    assert_eq!(cancel.args, Value::Null);
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_none() && ui.applying()));
    assert!(desktop.requests.try_recv().is_err());
    packet(
        &desktop,
        cx,
        Message::Reply {
            id: prepare.id,
            result: Ok(
                json!({"plan":{"plan_id":"late-prepared","status":"ready","prepared":true}}),
            ),
        },
    );
    let release = desktop.request("cancel_mod_changes");
    assert_eq!(release.args, json!({"plan_id":"late-prepared"}));
    assert_eq!(
        desktop.request("cancel_mod_preview").args,
        json!({"preview_id":"kitchen"})
    );
    assert!(desktop.requests.try_recv().is_err());
    packet(
        &desktop,
        cx,
        Message::Reply {
            id: release.id,
            result: Ok(Value::Null),
        },
    );
    // The worker and its plan are gone, but the unkeyed cancel still fences new work.
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_none() && ui.applying()));
    packet(
        &desktop,
        cx,
        Message::Reply {
            id: cancel.id,
            result: Ok(Value::Null),
        },
    );
    desktop.update(cx, |ui, _, _| {
        assert!(ui.dialog.is_none() && !ui.applying())
    });
    assert!(bounds(&desktop, cx, "busy-shield").is_none());
}

#[gpui_kit::test]
fn local_mod_review_preparation_confirmation_and_success_use_the_same_scrim(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    motion(cx, base::ReduceMotionPreference::Allow);
    desktop.update(cx, |ui, w, c| {
        ui.navigate(Page::LocalMods, w, c);
        c.notify();
    });
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, w, c| {
        ui.receive_drop(&["Kitchen.zip".into()], w, c)
    });
    assert_eq!(
        desktop.request("record_file_drop").args["result"],
        "dispatched"
    );
    desktop.answer(cx, "classify_drop_source", json!({"kind":"mod"}));
    let analyze = desktop.request("analyze_mod_source");
    assert_eq!(
        analyze.args["source"],
        json!({"kind":"local","value":"Kitchen.zip"})
    );
    frame(&desktop, cx);
    advance(cx, 200);
    frame(&desktop, cx);
    let steady = scrim(&desktop, cx);
    packet(
        &desktop,
        cx,
        Message::Reply {
            id: analyze.id,
            result: Ok(
                json!({"preview_id":"kitchen","file_name":"Kitchen.zip","entries":[{"name":"Kitchen","path":"plugins/tool.dll"}]}),
            ),
        },
    );
    assert_eq!(scrim(&desktop, cx), steady);
    assert!(bounds(&desktop, cx, "busy-shield").is_none());
    assert!(bounds(&desktop, cx, "modal-shield").is_some());
    assert!(bounds(&desktop, cx, "dialog-action-0").is_none());
    let plan = desktop.request("plan_mod_changes");
    assert_eq!(
        plan.args["request"]["roots"][0]["node_id"],
        "preview:kitchen"
    );
    let mut reviewed = json!({"plan_id":"p","replan_scope":"scope","status":"ready","prepared":false,
        "actions":[{"node_id":"mod:x","kind":"install","to_tag":"2"}], "nodes":[{"node_id":"mod:x","label":"Kitchen"}]});
    packet(
        &desktop,
        cx,
        Message::Reply {
            id: plan.id,
            result: Ok(reviewed.clone()),
        },
    );
    assert_eq!(scrim(&desktop, cx), steady);
    assert!(bounds(&desktop, cx, "dialog-action-0").is_none());
    let prepare = desktop.request("prepare_mod_changes");
    assert_eq!(prepare.args["plan_id"], "p");
    packet(
        &desktop,
        cx,
        Message::Progress {
            id: prepare.id,
            value: json!({"plan_id":"p","stage":"downloading","active_node_id":"mod:x",
        "items":[{"node_id":"mod:x","stage":"downloading","download":progress(38)}]}),
        },
    );
    assert!(bounds(&desktop, cx, "download-panel").is_some());
    assert_eq!(scrim(&desktop, cx), steady);
    packet(
        &desktop,
        cx,
        Message::Progress {
            id: prepare.id,
            value: json!({"plan_id":"p","stage":"verifying","items":[{"node_id":"mod:x","stage":"verifying"}]}),
        },
    );
    assert!(bounds(&desktop, cx, "download-panel").is_none());
    assert!(bounds(&desktop, cx, "busy-shield").is_none());
    assert!(bounds(&desktop, cx, "modal-shield").is_some());
    assert!(bounds(&desktop, cx, "change-summary").is_some());
    assert!(bounds(&desktop, cx, "dialog-action-0").is_none());
    assert_eq!(scrim(&desktop, cx), steady);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(
            ui.change_stage_caption(),
            Some(ui.tr("modChanges.preparation.verifying"))
        );
    });
    reviewed["prepared"] = json!(true);
    packet(
        &desktop,
        cx,
        Message::Reply {
            id: prepare.id,
            result: Ok(json!({"plan":reviewed})),
        },
    );
    assert_eq!(scrim(&desktop, cx), steady);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(
            ui.dialog.as_ref().unwrap().actions[0].0,
            ui.tr("native.confirmInstall")
        )
    });
    desktop.click_at(cx, "dialog-action-0", 0.5, 0.5);
    let execute = desktop.request("execute_mod_changes");
    assert_eq!(execute.args, json!({"plan_id":"p"}));
    packet(
        &desktop,
        cx,
        Message::Reply {
            id: execute.id,
            result: Ok(json!({"ok":true,"message":"common.action.done"})),
        },
    );
    desktop.answer(cx, "cancel_mod_preview", Value::Null);
    frame(&desktop, cx);
    assert!(bounds(&desktop, cx, "busy-shield").is_none());
    advance(cx, 50);
    frame(&desktop, cx);
    assert!((0. ..1.).contains(&dim(&desktop, cx, MODAL_DIM)) && dim(&desktop, cx, MODAL_DIM) > 0.);
    advance(cx, 80);
    frame(&desktop, cx);
    assert_eq!(scrim(&desktop, cx), 0.);
    assert!(bounds(&desktop, cx, "notification").is_some());
}
