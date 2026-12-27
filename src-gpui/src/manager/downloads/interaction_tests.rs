use crate::manager::{DialogKind, Message, Page, Value, interaction_tests::Desktop, json};
use gpui_kit::{TestAppContext, VisualTestContext, px};

fn send(desktop: &Desktop, cx: &mut TestAppContext, packet: Message) {
    desktop.update(cx, |ui, w, c| {
        ui.receive(packet, w, c);
        c.notify();
    });
}

#[gpui_kit::test]
fn download_modal_tracks_the_file_blocks_background_actions_and_deduplicates_cancel(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.navigate(Page::OnlineMaps, w, c);
        ui.open_detail("map", true);
    });
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, _, _| {
        ui.call("stage_map_release", Value::Null, |_, _, _, _| {});
    });
    let id = desktop.request("stage_map_release").id;
    let mut progress = json!({"phase":"downloading","file_name":"Snow.zip","downloaded":31,"total":100,
        "speed_bytes":1024,"segments":[{"start":0,"end":35,"downloaded":20,"active":true,"speed_bytes":512},
        {"start":35,"end":100,"downloaded":11,"active":true,"speed_bytes":512}]});
    send(
        &desktop,
        cx,
        Message::Progress {
            id,
            value: progress.clone(),
        },
    );
    desktop.click_at(cx, "download-segments", 0.05, 0.35);
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    let panel = visual.debug_bounds("download-panel").unwrap();
    let track = visual.debug_bounds("download-track").unwrap();
    assert_eq!(panel.size.width, px(480.));
    assert!(panel.contains(&track.center()));
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    desktop.update(cx, |ui, w, _| {
        let state = ui.transfer.as_ref().unwrap();
        assert_eq!(state.file, "Snow.zip");
        assert!(state.focus.is_focused(w));
        assert!(state.segments);
        assert_eq!(ui.expanded.as_deref(), Some("map"));
    });
    progress["file_name"] = json!("North.zip");
    send(
        &desktop,
        cx,
        Message::Progress {
            id,
            value: progress.clone(),
        },
    );
    desktop.update(cx, |ui, _, _| {
        assert!(!ui.transfer.as_ref().unwrap().segments)
    });
    for _ in 0..2 {
        desktop.click_at(cx, "download-cancel", 0.5, 0.5);
    }
    desktop.answer(cx, "cancel_download", json!({"ok":true}));
    desktop.click_at(cx, "download-cancel", 0.5, 0.5);
    assert!(desktop.requests.try_recv().is_err());
    progress["finished"] = json!(true);
    send(
        &desktop,
        cx,
        Message::Progress {
            id,
            value: progress,
        },
    );
    desktop.update(cx, |ui, _, _| assert!(ui.transfer.is_none()));
    send(
        &desktop,
        cx,
        Message::Reply {
            id,
            result: Ok(Value::Null),
        },
    );
    send(
        &desktop,
        cx,
        Message::Progress {
            id,
            value: json!({"downloaded":12}),
        },
    );
    desktop.update(cx, |ui, _, _| {
        assert!(ui.transfer.is_none() && !ui.applying())
    });
}

#[gpui_kit::test]
fn route_controls_target_the_right_race_and_locked_volume_opens_on_failure(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, _| {
        ui.call("stage_map_source", Value::Null, |_, _, _, _| {});
    });
    let id = desktop.request("stage_map_source").id;
    let mut progress = json!({"phase":"downloading","downloaded":25,"total":100,
        "race":{"id":"kitchen","can_lock":true,"primary_id":2,
        "sources":[{"id":2,"route":"direct","speed_bytes":1024,"phase":"downloading","downloaded":25,"total":100}]}});
    send(
        &desktop,
        cx,
        Message::Progress {
            id,
            value: progress.clone(),
        },
    );
    desktop.click_at(cx, "download-lock-2", 0.5, 0.5);
    let control = desktop.request("control_download_race");
    assert_eq!(
        control.args,
        json!({"id":"kitchen","action":"lock","source":2})
    );
    let mut race = progress["race"].take();
    race["id"] = json!("kitchen-volume");
    race["locked_id"] = json!(2);
    race["sources"][0]["phase"] = json!("failed");
    progress["volumes"] = json!([{"name":"Snow.zip.001","state":"downloading","progress":{"phase":"locked_failed","downloaded":25,"race":race}}]);
    send(
        &desktop,
        cx,
        Message::Progress {
            id,
            value: progress,
        },
    );
    send(
        &desktop,
        cx,
        Message::Reply {
            id: control.id,
            result: Err("stale".into()),
        },
    );
    desktop.update(cx, |ui, _, _| {
        assert!(ui.transfer.as_ref().unwrap().error.is_empty())
    });
    desktop.click_at(cx, "download-retry-2", 0.5, 0.5);
    let retry = desktop.request("control_download_race");
    assert_eq!(
        retry.args,
        json!({"id":"kitchen-volume","action":"retry","source":null})
    );
    send(
        &desktop,
        cx,
        Message::Reply {
            id: retry.id,
            result: Ok(Value::Null),
        },
    );
    desktop.click_at(cx, "download-unlock-2", 0.5, 0.5);
    assert_eq!(
        desktop.request("control_download_race").args["action"],
        "unlock"
    );
}

#[gpui_kit::test]
fn failed_download_uses_the_original_arguments_and_intentional_cancellation_has_no_retry(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, _| {
        ui.import_source(true, "url", "https://example.invalid/Snow.zip".into())
    });
    let first = desktop.request("stage_map_source");
    let mut kind = None;
    desktop.update(cx, |ui, _, _| {
        kind = ui.dialog.as_ref().map(|dialog| dialog.kind);
        assert_eq!(
            ui.change_stage_caption(),
            Some(ui.tr("modChanges.preparation.downloading"))
        );
    });
    send(
        &desktop,
        cx,
        Message::Reply {
            id: first.id,
            result: Err("download.firstByteTimeout".into()),
        },
    );
    desktop.update(cx, |ui, _, _| {
        let dialog = ui.dialog.as_ref().unwrap();
        assert!(matches!(dialog.kind, DialogKind::ChangeTransaction(_)));
        assert!(Some(dialog.kind) == kind);
        assert!(dialog.body.contains("Snow.zip"));
        assert_eq!(dialog.actions[0].0, ui.tr("common.action.retry"));
    });
    desktop.click_at(cx, "dialog-action-0", 0.85, 0.55);
    let retry = desktop.request("stage_map_source");
    assert_eq!(retry.args, first.args);
    send(
        &desktop,
        cx,
        Message::Reply {
            id: retry.id,
            result: Err("download.cancelled".into()),
        },
    );
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_none()));
}
