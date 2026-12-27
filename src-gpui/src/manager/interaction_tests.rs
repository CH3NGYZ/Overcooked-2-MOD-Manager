//! Deterministic GPUI windows with a manually driven host. Deliberately return
//! some requests out of order, as happens with real scans and preparation.
use super::{Cx, Manager, Message, Page, Request, Value, json, list, utilities};
use gpui_kit::base::Root;
use gpui_kit::{AppContext, Entity, TestAppContext, Window, WindowHandle, px, size};
use std::sync::mpsc;

#[cfg(debug_assertions)]
mod directory;
#[cfg(debug_assertions)]
mod hit_targets;
#[cfg(debug_assertions)]
mod motion;
#[cfg(debug_assertions)]
mod panels;
#[cfg(debug_assertions)]
mod scroll;
#[cfg(debug_assertions)]
mod tutorial;

pub(super) struct Desktop {
    pub(super) window: WindowHandle<Root>,
    ui: Entity<Manager>,
    _connection: async_channel::Sender<Message>,
    pub(super) requests: mpsc::Receiver<Request>,
}

impl Desktop {
    pub(super) fn new(cx: &mut TestAppContext) -> Self {
        Self::with_notification_reply(cx, Some("unavailable"))
    }

    fn with_notification_reply(cx: &mut TestAppContext, reply: Option<&'static str>) -> Self {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::base::set_reduce_motion_preference(
                gpui_kit::base::ReduceMotionPreference::Reduce,
                cx,
            );
        });
        let (out, requests) = mpsc::channel();
        let (connection, messages) = async_channel::unbounded();
        let sender = connection.clone();
        let mut manager = None;
        let window = cx.open_window(size(px(1280.), px(720.)), |w, c| {
            let view = c.new(|c| {
                Manager::with_client(
                    w,
                    c,
                    Box::new(move |request| {
                        if request.command == "show_system_notification"
                            && let Some(result) = reply
                        {
                            return sender
                                .try_send(Message::Reply {
                                    id: request.id,
                                    result: Ok(json!(result)),
                                })
                                .is_ok();
                        }
                        out.send(request).is_ok()
                    }),
                    messages,
                    |a, b| Some(a.cmp(b)),
                )
            });
            manager = Some(view.clone());
            Root::new(view, w, c)
        });
        Self {
            window,
            ui: manager.unwrap(),
            requests,
            _connection: connection,
        }
    }

    pub(super) fn update(
        &self,
        cx: &mut TestAppContext,
        update: impl FnOnce(&mut Manager, &mut Window, &mut Cx),
    ) {
        self.window
            .update(cx, |_, w, c| self.ui.update(c, |ui, c| update(ui, w, c)))
            .unwrap();
    }

    pub(super) fn request(&self, name: &str) -> Request {
        let req = self
            .requests
            .try_recv()
            .unwrap_or_else(|_| panic!("Missing request {name}"));
        assert_eq!(req.command, name);
        req
    }

    pub(super) fn answer(&self, cx: &mut TestAppContext, name: &str, value: Value) {
        let id = self.request(name).id;
        self.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id,
                    result: Ok(value),
                },
                w,
                c,
            )
        });
    }

    pub(super) fn choose(&self, cx: &mut TestAppContext, tag: &str) {
        self.update(cx, |ui, w, c| {
            let dialog = ui.dialog.take().expect("expected a dialog");
            let label = ui.tr(tag);
            let (_, callback) = dialog
                .actions
                .iter()
                .find(|(name, _)| *name == label)
                .unwrap_or_else(|| panic!("missing action {tag}"));
            callback(ui, w, c);
        });
    }

    pub(super) fn boot(&self, cx: &mut TestAppContext) {
        self.answer(
            cx,
            "native_preferences",
            json!({"preferences":{"locale":"en"}}),
        );
        self.answer(cx, "get_app_distribution", json!("microsoft_store"));
        self.answer(cx, "get_dashboard", json!({"game":{"path":"demo"}}));
    }
}

#[gpui_kit::test]
fn first_install_note_uses_the_scan_and_cannot_reopen_a_dismissed_dialog(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    let repo = json!({"download_mode":"repository_file", "id":"raw", "name":"Raw", "note":"stale"});
    desktop.update(cx, |ui, w, c| {
        ui.releases(repo.clone(), false, None);
        ui.dismiss(w, c);
    });
    desktop.answer(cx, "preview_mod_install_note", json!({"note":"late"}));
    desktop.update(cx, |ui, _, _| {
        assert!(ui.dialog.is_none());
        ui.releases(repo, false, None);
    });
    desktop.answer(cx, "preview_mod_install_note", json!({"note":"fresh"}));
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.dialog.as_ref().unwrap().body, "fresh")
    });
}

#[gpui_kit::test]
fn choosing_an_asset_preserves_the_reviewed_tag_and_exact_file_name(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx,|ui,_,_|{
        ui.releases(json!({"id":"chef","name":"Chef","asset_rules":[{"type":"glob","value":"*.zip"}],"cached_releases":[
            {"tag_name":"draft","draft":true},
            {"tag_name":"1.2","body":"## 简体中文\n详情\n## English\n**Release notes**",
             "assets":[{"name":"chef.zip","size":4096,"download_count":123,"download_url":"fixture"},{"name":"notes.txt","download_url":"other"}]}]}),false,None);
        assert_eq!(ui.dialog.as_ref().unwrap().actions.len(),1);
    });
    desktop.choose(cx, "1.2");
    desktop.update(cx, |ui, w, c| {
        let dialog = ui.dialog.take().unwrap();
        assert!(
            dialog.kind == super::DialogKind::Release && dialog.body.contains("**Release notes**")
        );
        assert!(!dialog.body.contains("详情"));
        assert_eq!(dialog.actions.len(), 2);
        let (label, choose) = &dialog.actions[1];
        assert!(label.contains("4.0 KiB") && label.contains("123"));
        choose(ui, w, c);
    });
    let plan = desktop.request("plan_mod_changes");
    assert_eq!(
        plan.args["request"]["roots"][0],
        json!({
            "node_id":"mod:chef", "candidate_id":"release:chef:1.2", "enabled":true, "asset_name":"chef.zip"
        })
    );
}

#[gpui_kit::test]
fn closing_a_version_picker_before_refresh_prevents_late_reopening(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, w, c| {
        ui.releases(json!({"id":"demo","cached_releases":[]}), false, None);
        assert!(matches!(
            ui.dialog.as_ref().unwrap().kind,
            super::DialogKind::ReleaseLoading(_)
        ));
        ui.dismiss(w, c);
        assert!(ui.dialog.is_none());
    });
    desktop.answer(
        cx,
        "refresh_mod_repository",
        json!({"cached_releases":[{"tag_name":"1.0"}]}),
    );
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_none()));
}

#[gpui_kit::test]
fn dependency_review_tracks_the_chosen_release_even_from_the_local_page(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx,|ui,_,_|{
        ui.updates.locked=false;
        ui.page=Page::LocalMods;
        ui.releases(json!({"id":"chef","name":"Chef","cached_releases":[
            {"tag_name":"new"},{"tag_name":"old","assets":[{"name":"notes.txt","download_url":"fixture"}]}
        ]}),false,None);
    });
    desktop.choose(cx, "old");
    let request = desktop.request("evaluate_mod_changes");
    assert_eq!(
        request.args["subjects"],
        json!([{"repository_id":"chef","tag":"old"}])
    );
    desktop.update(cx,|ui,w,c|{
        let dialog=ui.dialog.as_ref().unwrap();
        assert_eq!(dialog.actions.len(),1);
        assert_eq!(dialog.actions[0].0,ui.tr("modsOnline.versions"));
        ui.receive(Message::Reply{id:request.id,result:Ok(json!({
            "nodes":[{"node_id":"old","kind":"mod","repository_id":"chef","subject_tag":"old"}],
            "evaluations":[{"node_id":"old","enabled":false,"readiness":[{"relation":{"guid":"helper"},"state":"missing"}]}]
        }))},w,c);
        let frame = ui.reviewed_relation_frame().unwrap();
        assert!(ui.paint_relation_frame(&frame, &Value::Null, true, c).is_some());
    });
    desktop.choose(cx, "modsOnline.versions");
    desktop.choose(cx, "new");
    assert_eq!(
        desktop.request("evaluate_mod_changes").args["subjects"][0]["tag"],
        "new"
    );
}

#[gpui_kit::test]
fn first_run_requires_language_and_rejects_unconfirmed_updates(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.answer(cx, "native_preferences", json!({"preferences":null}));
    desktop.answer(cx, "get_install_language", json!("ja"));
    desktop.update(cx, |ui, w, c| {
        assert_eq!(ui.prefs.locale, "ja");
        ui.dismiss(w, c);
        assert!(ui.dialog.is_some());
    });
    assert!(desktop.requests.try_recv().is_err());
    desktop.choose(cx, "startup.language.continue");
    assert_eq!(
        desktop.request("native_preferences").args["save"]["locale"],
        "ja"
    );
    desktop.answer(cx, "get_app_distribution", json!("standalone"));
    desktop.answer(
        cx,
        "check_app_update",
        json!({"distribution":"standalone","update":null,"all_failed":true}),
    );
    desktop.update(cx, |ui, w, c| {
        ui.navigate(Page::LocalMods, w, c);
        assert!(ui.updates.locked);
        assert_eq!(ui.page, Page::Overview);
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn a_late_current_response_from_an_old_region_does_not_bypass_the_update(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.answer(
        cx,
        "native_preferences",
        json!({"preferences":{"locale":"en"}}),
    );
    desktop.answer(cx, "get_app_distribution", json!("standalone"));
    let old = desktop.request("check_app_update");
    desktop.update(cx, |ui, _, _| ui.check_update(true, Some("cn")));
    let new = desktop.request("check_app_update");
    let offer = json!({"version":"2","source_channel":"mirror","installer_url":"https://example.invalid",
        "installer_signature":"test","install_mode":"deferred"});
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: new.id,
                result: Ok(json!({"distribution":"standalone",
            "all_failed":false,"update":offer})),
            },
            w,
            c,
        );
        ui.receive(
            Message::Reply {
                id: old.id,
                result: Ok(json!({"distribution":"standalone",
            "all_failed":false,"update":null})),
            },
            w,
            c,
        );
        assert!(ui.updates.locked);
    });
    let mut changed = offer;
    changed["version"] = json!("3");
    desktop.answer(cx, "stage_app_update", changed);
    desktop.update(cx, |ui, _, _| {
        assert!(!ui.updates.staged && ui.may_exit_to_website());
        assert_eq!(ui.updates.failure, "update.stagedUnavailable");
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn update_recovery_allows_only_recovery_requests_until_the_user_tries_again(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.answer(
        cx,
        "native_preferences",
        json!({"preferences":{"locale":"en"}}),
    );
    desktop.answer(cx, "get_app_distribution", json!("standalone"));
    let offer = json!({"version":"2","source_channel":"mirror","installer_url":"https://example.invalid",
        "installer_signature":"test","install_mode":"deferred"});
    desktop.answer(
        cx,
        "check_app_update",
        json!({"distribution":"standalone","all_failed":false,"update":offer}),
    );
    desktop.answer(cx, "stage_app_update", offer);
    desktop.update(cx, |ui, _, c| {
        ui.request_exit(super::exit::Exit::Install, c)
    });
    desktop.choose(cx, "common.action.ok");
    let install = desktop.request("apply_staged_app_update");
    assert_eq!(install.args["locale"], "en");
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: install.id,
                result: Err("modChanges.recoveryRequired".into()),
            },
            w,
            c,
        );
        assert!(ui.updates.locked && ui.updates.staged && ui.may_exit_to_website());
    });
    desktop.answer(
        cx,
        "get_mod_change_recoveries",
        json!([{"id":"pending","revision":"r1"}]),
    );
    desktop.answer(cx, "get_level_compression_recoveries", json!([]));
    desktop.update(cx, |ui, _, _| {
        ui.perform(
            "retry_mod_change_recovery",
            json!({"transaction_id":"pending","revision":"r1"}),
        )
    });
    desktop.answer(cx, "retry_mod_change_recovery", Value::Null);
    desktop.answer(cx, "get_mod_change_recoveries", json!([]));
    desktop.answer(cx, "get_level_compression_recoveries", json!([]));
    desktop.update(cx, |ui, _, _| {
        assert!(ui.updates.locked && ui.updates.staged && ui.updates.recovery.is_none());
        assert!(!ui.may_exit_to_website());
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn tutorial_then_preflight_then_single_source_refresh(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    desktop.answer(
        cx,
        "native_catalog",
        json!({"repositories":[],"tutorial_watched_steps":[]}),
    );
    let initial = desktop
        .requests
        .try_iter()
        .map(|r| r.command)
        .collect::<Vec<_>>();
    assert!(initial.iter().all(|command| !command.contains("refresh")));
    desktop.choose(cx, "tutorial.skip");
    let saved = desktop.request("save_settings");
    assert_eq!(
        list(&saved.args["patch"]["tutorial_watched_steps"]).len(),
        utilities::all_steps().count()
    );
    desktop.answer(cx, "refresh_user_region", json!("global"));
    let probe = desktop.request("probe_startup_source");
    desktop.update(cx, |ui, w, c| ui.dismiss(w, c));
    desktop.answer(cx, "cancel_startup_probe", Value::Null);
    desktop.update(cx, |ui, _, _| assert!(!ui.busy("refresh_map_sources")));
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: probe.id,
                result: Ok(json!({"reachable":false})),
            },
            w,
            c,
        );
        assert!(ui.dialog.is_none());
    });
    desktop.request("native_refresh_sources");
    desktop.request("refresh_map_sources");
    desktop.request("get_preferred_ip_status");
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn replay_uses_an_isolated_example_and_leaves_the_live_page_untouched(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, w, c| {
        ui.page = Page::Tools;
        ui.data
            .insert("get_local_mods", json!({"generation":23,"mods":[]}));
        ui.filter = "disabled".into();
        for id in [
            "mods-local-card",
            "mods-detail-install",
            "rename-editor",
            "maps-online-page",
        ] {
            let step = utilities::all_steps().position(|step| step == id).unwrap();
            ui.tutorial(None, step, w, c);
            let example = ui.onboarding.example.as_ref().unwrap().read(c);
            assert_eq!(example.data("get_local_mods")["generation"], 1);
            assert_eq!(example.prefs.locale, "en");
            if id == "mods-local-card" {
                assert_eq!(example.page, Page::LocalMods);
                assert_eq!(example.expanded.as_deref(), Some("Kitchen/Assistant.dll"));
            }
            if id == "mods-detail-install" {
                assert_eq!(example.expanded.as_deref(), Some("a"));
                assert!(example.detail.install);
                assert!(example.detail_tag("a", false).is_some());
                assert!(example.dialog.is_none());
            }
        }
        assert!(ui.onboarding.example.is_some());
        // Real events must keep updating the live session, never the example.
        ui.receive(
            Message::Event {
                name: "game-state-changed".into(),
                value: json!({"path":"moved"}),
            },
            w,
            c,
        );
        ui.dismiss(w, c);
        assert!(ui.onboarding.example.is_none());
        assert_eq!(ui.page, Page::Tools);
        assert_eq!(ui.filter, "disabled");
        assert_eq!(ui.data("game")["path"], "moved");
        assert_eq!(ui.data("get_local_mods")["generation"], 23);
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn stale_scans_do_not_replace_a_newer_local_inventory(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    let original = desktop
        .requests
        .try_iter()
        .find(|r| r.command == "get_local_mods")
        .unwrap();
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, w, c| {
        for name in [
            "local-mods-changed",
            "level-sets-changed",
            "local-mods-changed",
        ] {
            ui.receive(
                Message::Event {
                    name: name.into(),
                    value: Value::Null,
                },
                w,
                c,
            );
        }
        assert!(desktop.requests.try_recv().is_err());
        ui.receive(
            Message::Reply {
                id: original.id,
                result: Ok(json!({"generation":1,"mods":[{}]})),
            },
            w,
            c,
        );
        assert!(ui.data("get_local_mods").is_null());
    });
    desktop.answer(cx, "get_local_mods", json!({"generation":2,"mods":[]}));
    desktop.request("get_diy_level_info");
    desktop.request("get_level_sets");
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.data("get_local_mods")["generation"], 2)
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn launching_rechecks_game_state_without_rescanning_mods_or_replaying_the_action(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, _, _| {
        ui.toggle_game("launch_normal");
        ui.toggle_game("launch_normal");
    });
    desktop.answer(
        cx,
        "launch_normal",
        json!({"ok":true,"message":"common.action.done"}),
    );
    let refresh = desktop.request("refresh_game_state");
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Event {
                name: "game-state-changed".into(),
                value: json!({"path":"active","kitchen_running":true}),
            },
            w,
            c,
        );
        ui.receive(
            Message::Reply {
                id: refresh.id,
                result: Ok(json!({"path":"old","kitchen_running":false})),
            },
            w,
            c,
        );
        assert_eq!(ui.data("game")["path"], "active");
        assert!(!ui.game_pending);
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn zoom_shortcuts_coalesce_queued_edits_and_finish_saving_before_exit(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, w, c| {
        ui.data.insert("config", json!({"ui_zoom":0.875}));
        assert_eq!(ui.zoom(), 0.75);
        ui.zoom_step(0.25);
        ui.zoom_step(0.25);
        ui.zoom_step(0.25);
        assert_eq!(ui.zoom(), 1.5);
        ui.quit(w, c);
    });
    let first = desktop.request("save_settings");
    assert_eq!(first.args["patch"]["ui_zoom"], 1.0);
    assert!(desktop.requests.try_recv().is_err());
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: first.id,
                result: Ok(json!({"ui_zoom":1.0})),
            },
            w,
            c,
        )
    });
    desktop.request("native_catalog");
    let second = desktop.request("save_settings");
    assert_eq!(second.args["patch"]["ui_zoom"], 1.5);
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: second.id,
                result: Ok(json!({"ui_zoom":1.5})),
            },
            w,
            c,
        );
        assert_eq!(ui.zoom(), 1.5);
    });
    desktop.request("native_catalog");
    desktop.request("exit_app");
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn preferences_save_the_last_selection_after_a_burst(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, _, _| {
        for accent in ["rose", "blue", "orange"] {
            ui.prefs.accent = accent.into();
            ui.save_prefs();
        }
    });
    let first = desktop.request("native_preferences");
    assert_eq!(first.args["save"]["accent"], "rose");
    assert!(desktop.requests.try_recv().is_err());
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: first.id,
                result: Ok(Value::Null),
            },
            w,
            c,
        );
    });
    assert_eq!(
        desktop.request("native_preferences").args["save"]["accent"],
        "orange"
    );
}

#[gpui_kit::test]
fn cancelling_archive_review_releases_the_host_staging_path(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, _, _| {
        ui.import_source(true, "local", "demo.zip".into())
    });
    desktop.answer(
        cx,
        "stage_map_source",
        json!({"path":"fixture","staged":true,"sets":[{"dir_name":"maps"}]}),
    );
    let plan = desktop.request("plan_mod_changes");
    assert_eq!(plan.args["request"]["map_import"]["zip_path"], "fixture");
    desktop.update(cx, |ui, w, c| {
        ui.dismiss(w, c);
        assert!(ui.dialog.is_none());
    });
    assert!(desktop.requests.try_recv().is_err());
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: plan.id,
                result: Ok(json!({"plan_id":"map-plan","status":"ready","prepared":false})),
            },
            w,
            c,
        );
        assert!(ui.dialog.is_none());
    });
    assert_eq!(
        desktop.request("cancel_mod_changes").args,
        json!({"plan_id":"map-plan"})
    );
    assert_eq!(
        desktop.request("discard_map_source").args["path"],
        "fixture"
    );
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn preview_rejects_late_detail_replies_and_can_show_horde_without_an_image(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, w, c| {
        ui.levels(json!({"dir_name":"demo","enabled":true}), w, c)
    });
    desktop.answer(
        cx,
        "get_level_set_preview",
        json!([
            {"name":"First"},
            {"name":"Second","horde_players":[1,2]},
        ]),
    );
    let old_picture = desktop.request("get_level_preview_detail");
    let old_recipes = desktop.request("get_level_preview_detail");
    assert_eq!(old_recipes.args["part"], "recipes");
    desktop.update(cx, |ui, _, _| ui.select_level(1));
    let picture = desktop.request("get_level_preview_detail");
    assert_eq!(picture.args["index"], 1);
    desktop.answer(cx,"get_level_preview_detail",json!({"horde":[{"players":1,"waves":[
        {"enemies":[{"name":"Enemy","count":3,"spawn_times":[{"time_seconds":7,"count":3}]}],"recipes":[{"name":"Soup"}]}
    ]}]}));
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: picture.id,
                result: Err("levelPreview.error".into()),
            },
            w,
            c,
        );
        ui.receive(
            Message::Reply {
                id: old_recipes.id,
                result: Ok(json!({"recipes":[{"name":"Other"}]})),
            },
            w,
            c,
        );
        let preview = ui.preview.as_ref().unwrap();
        assert_eq!(preview.sheet.title, "Second");
        assert_eq!(preview.sheet.recipes[0].name, "Soup");
        assert!(
            preview
                .sheet
                .facts
                .iter()
                .any(|(label, value)| label.contains("Enemy") && value.contains('7'))
        );
        assert_eq!(preview.errors.len(), 1);
        assert_eq!(preview.loading, 0);
        ui.close_preview();
        ui.receive(
            Message::Reply {
                id: old_picture.id,
                result: Ok(Value::Null),
            },
            w,
            c,
        );
        assert!(ui.preview.is_none());
        assert!(ui.dialog.is_none());
    });
}

#[gpui_kit::test]
fn readme_cancellation_releases_the_host_and_ignores_late_content(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, _, _| ui.read_repository("demo"));
    let read = desktop.request("get_repository_readme");
    desktop.update(cx, |ui, w, c| {
        ui.dismiss(w, c);
        ui.receive(
            Message::Reply {
                id: read.id,
                result: Ok(json!({"content":"stale"})),
            },
            w,
            c,
        );
        assert!(ui.dialog.is_none());
    });
    assert_eq!(
        desktop.request("cancel_repository_readme").args["request_id"],
        read.args["request_id"]
    );
}

#[gpui_kit::test]
fn announcement_refresh_marks_only_the_visible_language_as_read(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, w, c| {
        ui.show_announcements();
        ui.dismiss(w, c);
        ui.prefs.locale = "ja".into();
        ui.announcements(false);
    });
    let previous = desktop.request("get_announcements");
    assert_eq!(previous.args["language"], "en");
    desktop.answer(
        cx,
        "get_announcements",
        json!({"announcements":[{"id":"new","title":"日本語","body":"記事"}]}),
    );
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: previous.id,
                result: Ok(json!({"announcements":[{"id":"old"}]})),
            },
            w,
            c,
        );
        assert!(ui.dialog.is_none());
        assert!(ui.prefs.read_announcements.is_empty());
        ui.show_announcements();
        assert!(ui.dialog.as_ref().unwrap().body.contains("記事"));
        assert_eq!(ui.prefs.read_announcements, ["new"]);
    });
    desktop.request("native_preferences");
    desktop.choose(cx, "common.action.refresh");
    let refresh = desktop.request("get_announcements");
    assert_eq!(refresh.args, json!({"language":"ja","fresh":true}));
    desktop.update(cx, |ui, w, c| {
        ui.dismiss(w, c);
        ui.receive(
            Message::Reply {
                id: refresh.id,
                result: Ok(json!({"announcements":[{"id":"later"}]})),
            },
            w,
            c,
        );
        assert!(ui.dialog.is_none());
        assert_eq!(ui.prefs.read_announcements, ["new"]);
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn clearing_level_metadata_does_not_rescan_and_immediately_fill_the_cache(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, _, _| {
        ui.data
            .insert("get_level_sets", json!([{"dir_name":"current"}]));
        ui.perform("clear_level_set_cache", Value::Null);
    });
    desktop.answer(cx, "clear_level_set_cache", json!(17));
    desktop.update(cx, |ui, _, _| {
        assert!(ui.status.contains("17"));
        assert_eq!(ui.data("get_level_sets")[0]["dir_name"], "current");
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn benchmark_ignores_stale_generations_and_updates_its_open_dialog(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx,|ui,w,c|{
        ui.accept_benchmark(json!({"configured":true,"generation":4,"running":true,"completed":2,"total":7}));
        ui.benchmark();
        assert!(ui.dialog.as_ref().unwrap().actions.is_empty());
        ui.receive(Message::Event{name:"preferred-ip-status".into(),value:json!({
            "configured":true,"generation":5,"completed":7,"total":7,"speeds":[1024],"canRestart":true
        })},w,c);
        ui.accept_benchmark(json!({"configured":false,"generation":3}));
        let body=&ui.dialog.as_ref().unwrap().body;
        assert!(body.contains("7/7") && body.contains("1.0 KiB/s"));
    });
    desktop.choose(cx, "proxy.benchmark.restart");
    desktop.request("restart_preferred_ip_benchmark");
}

#[gpui_kit::test]
fn changing_provider_discards_both_source_passes_and_their_late_replies(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, _, _| ui.start_sources());
    let mods = desktop.request("native_refresh_sources");
    let maps = desktop.request("refresh_map_sources");
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Event {
                name: "data-provider-changed".into(),
                value: Value::Null,
            },
            w,
            c,
        );
        assert!(!ui.updates.catalog_loaded);
        ui.accept_catalog(json!({"repositories":[{"id":"a","name":"fresh"}]}));
        ui.receive(
            Message::Reply {
                id: mods.id,
                result: Ok(json!({
                    "catalog":{"repositories":[{"id":"a","name":"old"}]},"targets":["a"]
                })),
            },
            w,
            c,
        );
        ui.receive(
            Message::Reply {
                id: maps.id,
                result: Ok(json!({"maps":[{"id":"obsolete"}]})),
            },
            w,
            c,
        );
        assert_eq!(ui.data("config")["repositories"][0]["name"], "fresh");
        assert!(ui.data("get_maps").is_null());
        ui.start_sources();
    });
    let commands = desktop
        .requests
        .try_iter()
        .map(|r| r.command)
        .collect::<Vec<_>>();
    for command in ["native_refresh_sources", "refresh_map_sources"] {
        assert_eq!(commands.iter().filter(|name| **name == command).count(), 1);
    }
    assert!(commands.iter().all(|command| !matches!(
        command.as_str(),
        "refresh_mod_repository" | "refresh_map_releases"
    )));
}

#[gpui_kit::test]
fn merged_release_metadata_rebuilds_the_preferred_source_index(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, _, _| ui.refresh_sources(false));
    let mut catalog = json!({
        "repositories":[{"id":"a","cached_releases":[{"tag_name":"1"}]},
                        {"id":"b","cached_releases":[{"tag_name":"2"}]}],
        "alternatives":{"a":["b"],"b":["a"]}
    });
    desktop.answer(
        cx,
        "native_refresh_sources",
        json!({"catalog":catalog,"targets":["a"]}),
    );
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.group("a", false).unwrap().preferred, "b")
    });
    catalog["repositories"][0]["cached_releases"][0]["tag_name"] = json!("3");
    desktop.answer(
        cx,
        "refresh_mod_repository",
        json!({"cached_releases":[{"tag_name":"3"}]}),
    );
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.data("config"), &catalog);
        ui.accept_catalog(catalog);
        assert_eq!(ui.group("a", false).unwrap().preferred, "a");
    });
}

#[gpui_kit::test]
fn watcher_cannot_start_catalog_requests_before_the_update_gate(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.request("native_preferences");
    desktop.update(cx, |ui, w, c| {
        for name in [
            "local-mods-changed",
            "data-provider-changed",
            "level-sets-changed",
            "recycle-bin-changed",
        ] {
            ui.receive(
                Message::Event {
                    name: name.into(),
                    value: Value::Null,
                },
                w,
                c,
            );
        }
        assert!(ui.updates.locked);
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn toolbar_links_never_request_exit_and_recheck_the_gate(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.answer(
        cx,
        "native_preferences",
        json!({"preferences":{"locale":"en"},"development":true}),
    );
    desktop.answer(cx, "get_app_distribution", json!("standalone"));
    desktop.request("get_dashboard");
    while desktop.requests.try_recv().is_ok() {}
    desktop.update(cx, |ui, _, _| ui.dialog = ui.update_menu());
    desktop.choose(cx, "update.openWebsite");
    desktop.answer(cx, "open_app_update_website", Value::Null);
    desktop.update(cx, |ui, _, _| ui.dialog = ui.update_menu());
    desktop.choose(cx, "dialogs.openReleasePage");
    desktop.answer(cx, "open_update_repository", json!({"ok":true}));
    desktop.update(cx, |ui, _, _| {
        ui.dialog = ui.update_menu();
        ui.updates.locked = true;
    });
    desktop.choose(cx, "update.openWebsite");
    desktop.update(cx, |ui, _, _| {
        ui.dialog = ui.update_menu();
        assert!(ui.dialog.is_none());
        assert!(!ui.exiting());
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn toolbar_store_check_is_single_flight_and_hides_standalone_releases(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    while desktop.requests.try_recv().is_ok() {}
    for _ in 0..2 {
        desktop.update(cx, |ui, _, _| {
            ui.dialog = ui.update_menu();
            let dialog = ui.dialog.as_ref().unwrap();
            assert_eq!(dialog.body, ui.tr("update.microsoftStoreOnly"));
            assert!(
                !dialog
                    .actions
                    .iter()
                    .any(|(label, _)| label == &ui.tr("dialogs.openReleasePage"))
            );
        });
        desktop.choose(cx, "overview.check");
    }
    desktop.answer(cx, "open_update_repository", json!({"ok":true}));
    assert!(desktop.requests.try_recv().is_err());
}
