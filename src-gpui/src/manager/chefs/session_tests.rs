use super::{Message, Page, Value, json};
use crate::manager::interaction_tests::Desktop;
use gpui_kit::TestAppContext;

fn snapshot(state: &str, revision: &str) -> Value {
    json!({
        "session_id":"session","catalog_revision":"kit",
        "source":{"state":state,"revision":revision},
        "target":{"id":"modern","display_path":"new/DIYChef.dll","generation":4},
        "chefs":[{"id":"a","source_kind":"native","resource_state":"valid"}],
        "selection":{"lobby_switch":true,"entries":[{"entry_id":"main","chef_ref":{"kind":"known","chef_id":"a"},"hat_ref":{"kind":"known","hat_id":"hat:"}}]}
    })
}

fn editor(cx: &mut TestAppContext, running: bool) -> Desktop {
    let desktop = Desktop::new(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, _, _| {
        ui.page = Page::Chefs;
        ui.updates.locked = false;
        ui.data.insert("game", json!({"kitchen_running":running}));
        ui.data.insert("get_local_mods", json!({"generation":4}));
        ui.open_chefs(None);
    });
    desktop
}

#[gpui_kit::test]
fn legacy_import_uses_the_modern_destination_and_rescans_on_failure(cx: &mut TestAppContext) {
    let desktop = editor(cx, false);
    desktop.answer(cx,"open_diychef_editor",json!({
        "status":"ready","snapshot":snapshot("present","old"),
        "migration_available":true,"legacy_targets":[{"id":"old","display_path":"old/DIYChef.dll"}]
    }));
    desktop.update(cx, |ui, _, _| {
        assert!(ui.chef.migration_available);
        ui.migrate_chefs();
        assert!(ui.dialog.as_ref().unwrap().body.contains("old/DIYChef.dll"));
    });
    desktop.choose(cx, "common.action.ok");
    let request = desktop.request("migrate_diychef_resources");
    assert_eq!(request.args, json!({"target_id":"modern","generation":4}));
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: request.id,
                result: Err("diychef.migrationFailed".into()),
            },
            w,
            c,
        );
        assert!(ui.chef.empty());
        assert!(ui.error);
    });
    desktop.request("get_local_mods");
}

#[gpui_kit::test]
fn leave_waits_for_validation_and_rechecks_game_before_saving(cx: &mut TestAppContext) {
    let desktop = editor(cx, false);
    desktop.answer(
        cx,
        "open_diychef_editor",
        json!({"status":"ready","snapshot":snapshot("present","old")}),
    );
    desktop.update(cx, |ui, w, c| {
        ui.chef_edit(|d, _| d.lobby_switch = false);
        ui.navigate(Page::Tools, w, c);
        assert_eq!(ui.page, Page::Chefs);
        assert!(ui.chef.dirty());
    });
    desktop.choose(cx, "diychef.saveAndLeave");
    desktop.answer(
        cx,
        "validate_diychef_draft",
        json!({"changes":[{"id":"move","before":"a","after":"b"}],"save_blocking":false}),
    );
    desktop.update(cx, |ui, _, _| {
        ui.data.insert("game", json!({"kitchen_running":true}));
    });
    desktop.choose(cx, "common.action.ok");
    assert!(desktop.requests.try_recv().is_err());
    desktop.update(cx, |ui, w, c| {
        assert!(ui.chef.dirty());
        assert_eq!(ui.page, Page::Chefs);
        ui.data.insert("game", json!({"kitchen_running":false}));
        ui.navigate(Page::Overview, w, c);
    });
    desktop.choose(cx, "diychef.saveAndLeave");
    desktop.answer(
        cx,
        "validate_diychef_draft",
        json!({"changes":[{"id":"move"}],"save_blocking":false}),
    );
    desktop.choose(cx, "common.action.ok");
    let request = desktop.request("save_diychef_config");
    assert_eq!(
        request.args["draft"]["acknowledged_change_ids"],
        json!(["move"])
    );
    assert_eq!(request.args["draft"]["lobby_switch"], false);
    desktop.update(cx, |ui, w, c| {
        assert_eq!(ui.page, Page::Chefs);
        let mut saved = snapshot("present", "new");
        saved["selection"]["lobby_switch"] = json!(false);
        ui.receive(
            Message::Reply {
                id: request.id,
                result: Ok(saved),
            },
            w,
            c,
        );
        assert_eq!(ui.page, Page::Overview);
        assert!(!ui.chef.dirty());
    });
}

#[gpui_kit::test]
fn initializing_after_game_exit_rebases_user_edits_onto_the_created_file(cx: &mut TestAppContext) {
    let desktop = editor(cx, true);
    desktop.answer(
        cx,
        "open_diychef_editor",
        json!({"status":"ready","snapshot":snapshot("missing","missing")}),
    );
    assert!(desktop.requests.try_recv().is_err());
    desktop.update(cx, |ui, w, c| {
        ui.chef_edit(|d, _| d.lobby_switch = false);
        ui.receive(
            Message::Event {
                name: "game-state-changed".into(),
                value: json!({"kitchen_running":false}),
            },
            w,
            c,
        );
    });
    desktop.answer(
        cx,
        "initialize_diychef_config",
        snapshot("present", "created"),
    );
    desktop.update(cx, |ui, _, _| {
        assert!(ui.chef.dirty());
        assert!(!ui.chef.draft.lobby_switch);
        ui.save_chefs();
    });
    let request = desktop.request("validate_diychef_draft");
    assert_eq!(request.args["draft"]["base_revision"], "created");
    assert_eq!(request.args["draft"]["lobby_switch"], false);
}

#[gpui_kit::test]
fn read_only_and_stale_sessions_cannot_write_or_replace_the_draft(cx: &mut TestAppContext) {
    let desktop = editor(cx, false);
    let mut read_only = snapshot("present", "base");
    read_only["target"]["compatibility"] = json!("read_only");
    desktop.answer(
        cx,
        "open_diychef_editor",
        json!({"status":"ready","snapshot":read_only}),
    );
    desktop.update(cx, |ui, _, _| {
        ui.chef_edit(|draft, _| draft.lobby_switch = false);
        assert!(!ui.chef.dirty());
        ui.chef.snapshot["target"]["compatibility"] = json!("supported");
        ui.chef_edit(|draft, _| draft.lobby_switch = false);
        ui.data.insert("get_local_mods", json!({"generation":5}));
        ui.after_chef_scan();
        ui.save_chefs();
        assert!(ui.chef.stale && ui.chef.dirty());
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[cfg(debug_assertions)]
fn fitting_fixture(cx: &mut TestAppContext) -> Desktop {
    let desktop = editor(cx, false);
    let mut current = snapshot("present", "baseline");
    current["target"]["supports_privacy"] = json!(true);
    current["chefs"][0]["display_name"] = json!("Azure");
    current["chefs"].as_array_mut().unwrap().push(json!({
        "id":"b","source_kind":"custom","resource_state":"valid","display_name":"Amber"
    }));
    current["hats"] = json!([
        {"id":"hat:","kind":"auto","resource_state":"valid"},
        {"id":"hat:Citrus","kind":"custom","resource_state":"valid","display_name":"Citrus","config_value":"Hat_Citrus"}
    ]);
    desktop.answer(
        cx,
        "open_diychef_editor",
        json!({"status":"ready","snapshot":current}),
    );
    desktop
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn clicking_an_outfit_only_previews_it_and_the_lock_is_a_separate_target(cx: &mut TestAppContext) {
    let desktop = fitting_fixture(cx);
    desktop.click_at(cx, "chef-a", 0.1, 0.45);
    desktop.click_at(cx, "hat-lock-hat:Citrus", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.chef.picker.as_ref().unwrap().selected, "hat:");
        assert!(!ui.chef.dirty());
    });
    desktop.click_at(cx, "hat-hat:Citrus", 0.32, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.chef.picker.as_ref().unwrap().selected, "hat:Citrus");
        assert!(!ui.chef.dirty());
    });
    let previews = desktop
        .requests
        .try_iter()
        .filter(|r| r.command == "get_diychef_preview")
        .map(|r| r.args["hat_id"].clone())
        .collect::<Vec<_>>();
    assert_eq!(previews, [json!("hat:"), json!("hat:Citrus")]);
    desktop.click_at(cx, "hat-cancel", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(!ui.chef.fitting());
        assert!(!ui.chef.dirty());
        assert!(ui.chef.undo.is_empty());
    });
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn bulk_fitting_stages_one_undo_step_and_privacy_only_does_not_assign(cx: &mut TestAppContext) {
    let desktop = fitting_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.try_hats(vec!["a".into(), "b".into()], w, c)
    });
    desktop.click_at(cx, "hat-hat:Citrus", 0.32, 0.5);
    desktop.click_at(cx, "hat-lock-hat:Citrus", 0.5, 0.5);
    desktop.click_at(cx, "hat-apply", 0.5, 0.5);
    desktop.update(cx, |ui, w, c| {
        assert!(ui.chef.dirty());
        assert_eq!(ui.chef.undo.len(), 1);
        assert_eq!(ui.chef.draft.hat("a"), "hat:Citrus");
        assert_eq!(ui.chef.draft.hat("b"), "hat:Citrus");
        assert!(ui.chef.draft.position("b").is_none());
        assert!(ui.chef.draft.private_hat_ids.contains("hat:Citrus"));
        ui.undo_chef(w, c);
        assert!(!ui.chef.dirty());
        ui.select_chef("a".into(), w, c);
    });
    desktop.click_at(cx, "hat-hat:Citrus", 0.32, 0.5);
    desktop.click_at(cx, "hat-lock-hat:Citrus", 0.5, 0.5);
    desktop.click_at(cx, "hat-privacy-only", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.chef.draft.hat("a"), "hat:");
        assert!(ui.chef.draft.private_hat_ids.contains("hat:Citrus"));
    });
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn chef_selection_more_and_enable_controls_do_not_open_preview(cx: &mut TestAppContext) {
    let desktop = fitting_fixture(cx);
    desktop.click_at(cx, "chef-select-b", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.chef.selected.contains("b"));
        assert!(!ui.chef.fitting());
    });
    desktop.click_at(cx, "chef-more-b", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.menu.is_some());
        assert!(!ui.chef.fitting());
    });
    desktop.click_at(cx, "menu-0", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.chef.draft.position("b").is_some());
        assert!(!ui.chef.fitting());
    });
    desktop.click_at(cx, "chef-toggle-b", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.chef.draft.position("b").is_none());
        assert!(!ui.chef.fitting());
    });
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn chef_context_delete_must_still_refer_to_the_same_editor_after_confirmation(
    cx: &mut TestAppContext,
) {
    let desktop = fitting_fixture(cx);
    desktop.right_click(cx, "chef-b");
    desktop.update(cx, |ui, _, _| {
        assert!(ui.menu.is_some());
        assert!(!ui.chef.fitting());
    });
    desktop.click_at(cx, "menu-2", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        let dialog = ui.dialog.as_ref().unwrap();
        assert!(dialog.body.contains("Amber"));
        ui.chef.snapshot["session_id"] = json!("replaced");
    });
    desktop.choose(cx, "common.action.ok");
    desktop.update(cx, |ui, _, _| assert!(ui.error));
    assert!(
        !desktop
            .requests
            .try_iter()
            .any(|req| req.command == "delete_diychef_resource")
    );
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn scrolling_a_long_grid_preserves_selection_and_prioritizes_visible_chefs(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{ScrollHandle, VisualTestContext, point, px};

    let desktop = editor(cx, false);
    let mut current = snapshot("present", "baseline");
    current["chefs"] = (0..92)
        .map(|i| {
            let id = format!("cook-{i:02}");
            json!({"id":id,"display_name":id,"source_kind":"native","resource_state":"valid"})
        })
        .collect();
    current["selection"]["entries"] = (0..91)
        .map(|i| {
            json!({
                "entry_id":format!("entry-{i}"),
                "chef_ref":{"kind":"known","chef_id":format!("cook-{i:02}")},
                "hat_ref":{"kind":"known","hat_id":"hat:"}
            })
        })
        .collect();
    desktop.answer(
        cx,
        "open_diychef_editor",
        json!({"status":"ready","snapshot":current}),
    );
    let mut handle = ScrollHandle::new();
    desktop.update(cx, |ui, _, _| handle = ui.page_scroll.clone());
    desktop.click_at(cx, "chef-select-cook-00", 0.5, 0.5);
    let first = desktop
        .requests
        .try_iter()
        .filter(|r| r.command == "native_chef_thumbnail")
        .collect::<Vec<_>>();
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].args["chef_id"], "cook-00");

    handle.set_offset(point(px(0.), -handle.max_offset().y));
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    visual.update(|w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
    let last = visual.debug_bounds("chef-cook-91").unwrap();
    assert!(handle.bounds().contains(&last.center()));
    desktop.update(cx, |ui, w, c| {
        for request in first {
            ui.receive(
                Message::Reply {
                    id: request.id,
                    result: Ok(Value::Null),
                },
                w,
                c,
            );
        }
        ui.chef.toggle_selection("cook-91", true);
        assert_eq!(ui.chef.selected.len(), 92);
        ui.chef.clear_selected();
        c.notify();
    });
    desktop.click_at(cx, "chef-toggle-cook-91", 0.5, 0.5);
    let next = desktop.request("native_chef_thumbnail");
    assert!(next.args["chef_id"].as_str().unwrap() >= "cook-40");
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.chef.draft.position("cook-91"), Some(91));
    });
    desktop.drag_between(cx, "chef-cook-90", "chef-cook-91");
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.chef.draft.position("cook-90"), Some(91));
        assert_eq!(ui.chef.draft.position("cook-91"), Some(90));
    });
}
