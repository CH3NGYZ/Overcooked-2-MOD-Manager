//! Exercise actual GPUI mouse dispatch, including padding and nested controls.
//! Invoking the callbacks directly would miss both hitbox and bubbling bugs.
use super::*;

impl Desktop {
    pub(in crate::manager) fn click_at(
        &self,
        cx: &mut TestAppContext,
        selector: &'static str,
        x: f32,
        y: f32,
    ) {
        let mut visual = gpui_kit::VisualTestContext::from_window(self.window.into(), cx);
        visual.update(|w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing hit target {selector}"));
        let target = bounds.origin + gpui_kit::point(bounds.size.width * x, bounds.size.height * y);
        visual.simulate_mouse_move(target, None, Default::default());
        visual.simulate_click(target, Default::default());
        visual.run_until_parked();
    }

    pub(in crate::manager) fn right_click(&self, cx: &mut TestAppContext, selector: &'static str) {
        use gpui_kit::MouseButton;
        let mut visual = gpui_kit::VisualTestContext::from_window(self.window.into(), cx);
        visual.update(|w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        let target = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_mouse_move(target, None, Default::default());
        visual.simulate_mouse_down(target, MouseButton::Right, Default::default());
        visual.simulate_mouse_up(target, MouseButton::Right, Default::default());
        visual.run_until_parked();
    }

    pub(in crate::manager) fn drag_between(
        &self,
        cx: &mut TestAppContext,
        from: &'static str,
        to: &'static str,
    ) {
        use gpui_kit::MouseButton;
        let mut visual = gpui_kit::VisualTestContext::from_window(self.window.into(), cx);
        visual.update(|w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        let start = visual.debug_bounds(from).unwrap().center();
        let end = visual.debug_bounds(to).unwrap().center();
        visual.simulate_mouse_move(start, None, Default::default());
        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(end, Some(MouseButton::Left), Default::default());
        visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
        visual.run_until_parked();
    }

    pub(in crate::manager) fn overview_fixture(&self, cx: &mut TestAppContext) {
        self.boot(cx);
        while self.requests.try_recv().is_ok() {}
        self.update(cx, |ui, _, c| {
            ui.data.insert(
                "game",
                json!({
                    "path":"Kitchen", "game_exists":true,
                    "winhttp_state":"modenabled","bepinex":{"installed":true,"version":"5.4"}
                }),
            );
            ui.data.insert(
                "get_diy_level_info",
                json!({"installed":true,"enabled":true}),
            );
            ui.data.insert(
                "get_local_mods",
                json!({"mods":[{"dll_file":"tool.dll","name":"Kitchen","enabled":true}]}),
            );
            ui.data.insert(
                "get_level_sets",
                json!([{"dir_name":"kitchen","enabled":true}]),
            );
            ui.data.insert(
                "config",
                json!({"repositories":[{"id":"tool","name":"Tool","enabled":true}]}),
            );
            ui.data.insert(
                "get_maps",
                json!([{"id":"map","map_identity":"test","name":"Kitchen"}]),
            );
            c.notify();
        });
    }
}

#[gpui_kit::test]
fn dashboard_rows_navigate_from_their_padding(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    for (selector, diy) in [
        ("framework.bepinex.title", false),
        ("framework.diyLevel.title", true),
    ] {
        desktop.click_at(cx, selector, 0.025, 0.15);
        desktop.update(cx, |ui, w, c| {
            assert_eq!(ui.page, Page::Overview);
            assert!(ui.showing_panel(super::super::Panel::Framework));
            assert_eq!(ui.diy_first, diy);
            ui.close_popup(w, c);
        });
    }
    for (selector, destination) in [
        ("nav.modInstall", Page::OnlineMods),
        ("nav.modManager", Page::LocalMods),
        ("levelSet.download", Page::OnlineMaps),
        ("levelSet.title", Page::LocalMaps),
    ] {
        desktop.click_at(cx, selector, 0.025, 0.15);
        desktop.update(cx, |ui, w, c| {
            assert_eq!(ui.page, destination, "{selector}");
            ui.navigate(Page::Overview, w, c);
        });
    }
}

#[gpui_kit::test]
fn framework_switch_does_not_also_open_management(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.click_at(cx, "framework.bepinex.title.switch", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| assert_eq!(ui.page, Page::Overview));
    assert_eq!(desktop.request("switch_winhttp").args["enabled"], false);
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn toolbar_dropdown_uses_whole_options_and_keyboard_without_leaking_clicks(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.click_at(cx, "nav.theme", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.menu.is_some());
        assert!(ui.dialog.is_none());
    });
    desktop.click_at(cx, "menu-1", 0.05, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.menu.is_none());
        assert_eq!(ui.prefs.mode, "light");
        assert!(!ui.dark);
        assert_eq!(ui.page, Page::Overview);
    });
    desktop.click_at(cx, "nav.theme", 0.5, 0.5);
    cx.simulate_keystrokes(desktop.window.into(), "down enter");
    desktop.update(cx, |ui, _, _| {
        assert!(ui.menu.is_none());
        assert_eq!(ui.prefs.mode, "dark");
        assert!(ui.dark);
    });
    desktop.click_at(cx, "nav.accent", 0.5, 0.5);
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    desktop.update(cx, |ui, _, _| assert!(ui.menu.is_none()));
}

#[gpui_kit::test]
fn managed_rows_include_padding_but_exclude_details_and_nested_controls(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    for (page, key) in [(Page::LocalMods, "tool.dll"), (Page::LocalMaps, "kitchen")] {
        desktop.update(cx, |ui, w, c| ui.navigate(page, w, c));
        desktop.click_at(cx, "managed-row", 0.008, 0.12);
        desktop.update(cx, |ui, _, _| assert_eq!(ui.expanded.as_deref(), Some(key)));
        desktop.click_at(cx, "managed-details", 0.47, 0.18);
        desktop.update(cx, |ui, _, _| assert_eq!(ui.expanded.as_deref(), Some(key)));
        desktop.click_at(cx, "managed-delete", 0.5, 0.5);
        desktop.update(cx, |ui, w, c| {
            assert!(ui.dialog.is_some());
            assert_eq!(ui.expanded.as_deref(), Some(key));
            ui.dismiss(w, c);
        });
        desktop.click_at(cx, "managed-row", 0.73, 0.8);
        desktop.update(cx, |ui, _, _| assert!(ui.expanded.is_none()));
        assert!(
            !desktop
                .requests
                .try_iter()
                .any(|r| r.command.starts_with("delete_") || r.command.starts_with("uninstall_"))
        );
        desktop.click_at(cx, "managed-switch", 0.5, 0.5);
        desktop.update(cx, |ui, _, _| {
            assert!(ui.expanded.is_none());
            assert!(ui.applying());
        });
        desktop.answer(cx, "evaluate_mod_changes", json!({"nodes":[]}));
        desktop.update(cx, |ui, _, _| assert!(!ui.applying()));
    }
}

#[gpui_kit::test]
fn online_cards_keep_their_height_and_actions_aligned_after_a_refresh(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    let measure = |cx: &mut TestAppContext| {
        let mut visual = gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx);
        visual.update(|w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        let card = visual.debug_bounds("online-card").unwrap();
        let install = visual.debug_bounds("online-install").unwrap();
        let refresh = visual.debug_bounds("online-refresh").unwrap();
        assert!(install.right() < card.right() && install.bottom() < card.bottom());
        assert!(refresh.right() <= install.left());
        (card.size.height, install.top() - card.top())
    };
    for (page, map) in [(Page::OnlineMods, false), (Page::OnlineMaps, true)] {
        for (zoom, locale, width) in [
            (1., "zh-CN", 1640.),
            (0.5, "zh-CN", 1280.),
            (0.75, "en", 1280.),
            (1.25, "de", 1280.),
            (1.5, "de", 1280.),
            (1.75, "fr", 1280.),
            (2., "de", 1280.),
        ] {
            gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx)
                .simulate_resize(size(px(width), px(900.)));
            let mut render = |repo: Value| {
                desktop.update(cx, |ui, w, c| {
                    ui.prefs.locale = locale.into();
                    let config = ui.data.get_mut("config").unwrap();
                    config["ui_zoom"] = json!(zoom);
                    if map {
                        ui.data.insert("get_maps", json!([repo]));
                    } else {
                        config["alternatives"] = if repo["provider"].is_string() {
                            json!({"tool":["mirror"]})
                        } else {
                            Value::Null
                        };
                        config["regional_repositories"] =
                            json!([{"id":"mirror","provider":"gitee"}]);
                        config["repositories"] = json!([repo]);
                    }
                    ui.reindex(map);
                    ui.navigate(page, w, c);
                    c.notify();
                });
                measure(cx)
            };
            let mut repo = json!({"id":"tool","name":"Kitchen","note":"Short","enabled":true});
            let short = render(repo.clone());
            repo["note"] =
                json!("### 记菜器\r\n\r\n- **注意事项**\n- 按 `F6` 打开设置。\n".repeat(15));
            assert_eq!(render(repo.clone()), short, "{page:?} {zoom}");
            let tag = "v1.2.3-beta.with-a-very-long-release-name".repeat(4);
            repo["provider"] = json!("gitcode");
            repo["latest_tag"] = json!(tag);
            repo["cached_releases"] =
                json!([{"tag_name":tag,"assets":[{"download_count":123456}]}]);
            assert_eq!(render(repo), short, "{page:?} {zoom}");
        }
    }
}

#[gpui_kit::test]
fn online_cards_open_info_on_padding_but_actions_do_not_trigger_the_card(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    for (page, key) in [(Page::OnlineMods, "tool"), (Page::OnlineMaps, "map")] {
        desktop.update(cx, |ui, w, c| ui.navigate(page, w, c));
        desktop.click_at(cx, "online-card", 0.02, 0.06);
        desktop.update(cx, |ui, _, _| {
            assert_eq!(ui.expanded.as_deref(), Some(key));
            assert!(!ui.detail.install);
        });
        desktop.click_at(cx, "catalog-detail", 0.15, 0.82);
        desktop.update(cx, |ui, _, _| assert_eq!(ui.expanded.as_deref(), Some(key)));
        desktop.click_at(cx, "modsOnline.downloadAndInstall", 0.10, 0.5);
        desktop.update(cx, |ui, _, _| assert!(ui.detail.install));
        desktop.click_at(cx, "detail-backdrop", 0.15, 0.8);
        desktop.update(cx, |ui, _, _| assert!(ui.expanded.is_none()));
        desktop.click_at(cx, "online-install", 0.5, 0.5);
        desktop.update(cx, |ui, _, _| {
            assert_eq!(ui.expanded.as_deref(), Some(key));
            assert!(ui.detail.install);
        });
        desktop.click_at(cx, "detail-close", 0.5, 0.5);
        desktop.click_at(cx, "online-refresh", 0.5, 0.5);
        desktop.update(cx, |ui, _, _| assert!(ui.expanded.is_none()));
        assert_eq!(
            desktop
                .requests
                .try_iter()
                .filter(|r| matches!(
                    r.command.as_str(),
                    "refresh_mod_repository" | "refresh_map_releases"
                ))
                .count(),
            1
        );
    }
}

#[gpui_kit::test]
fn online_status_jumps_to_its_local_item_instead_of_opening_the_drawer(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.data.get_mut("get_local_mods").unwrap()["mods"][0]["repository_id"] = json!("tool");
        ui.navigate(Page::OnlineMods, w, c);
    });
    desktop.click_at(cx, "online-installed", 0.5, 0.5);
    desktop.update(cx, |ui, _, c| {
        assert_eq!(ui.page, Page::LocalMods);
        assert_eq!(ui.expanded.as_deref(), Some("tool.dll"));
        assert_eq!(ui.search.read(c).value().as_str(), "tool.dll");
    });
    desktop.click_at(cx, "bound-repository", 0.12, 0.6);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.page, Page::OnlineMods);
        assert_eq!(ui.expanded.as_deref(), Some("tool"));
        assert!(!ui.detail.install);
    });
}

#[gpui_kit::test]
fn drawer_keeps_version_and_asset_after_a_background_refresh(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui,w,c| {
        let repo = &mut ui.data.get_mut("config").unwrap()["repositories"][0];
        repo["asset_rules"] = json!([{"type":"glob","value":"*.zip"}]);
        repo["cached_releases"] = json!([
            {"tag_name":"2.0","assets":[{"name":"main.zip","download_url":"fixture"}]},
            {"tag_name":"1.0","assets":[{"name":"old.zip","download_url":"fixture"},{"name":"selected.zip","download_url":"fixture"}]},
            {"tag_name":"draft","draft":true}
        ]);
        ui.reindex(false);
        ui.navigate(Page::OnlineMods, w, c);
    });
    desktop.click_at(cx, "online-install", 0.5, 0.5);
    desktop.click_at(cx, "detail-version", 0.5, 0.5);
    desktop.click_at(cx, "menu-1", 0.5, 0.5);
    desktop.click_at(cx, "detail-file", 0.5, 0.5);
    let mut visual = gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx);
    visual.update(|w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
    let picker = visual.debug_bounds("detail-file").unwrap();
    let menu = visual.debug_bounds("menu-panel").unwrap();
    assert!(menu.bottom() < picker.top(), "{picker:?} {menu:?}");
    desktop.click_at(cx, "menu-1", 0.5, 0.5);
    desktop.update(cx, |ui, _, c| {
        let list = ui.data.get_mut("config").unwrap()["repositories"][0]["cached_releases"]
            .as_array_mut()
            .unwrap();
        list[1]["assets"].as_array_mut().unwrap().reverse();
        list.reverse();
        ui.reindex(false);
        assert_eq!(ui.detail_tag("tool", false), Some("1.0"));
        c.notify();
    });
    desktop.click_at(cx, "detail-submit", 0.5, 0.5);
    let req = desktop
        .requests
        .try_iter()
        .find(|r| r.command == "plan_mod_changes")
        .expect("plan only the selected file");
    let root = &req.args["request"]["roots"][0];
    assert_eq!(root["candidate_id"], "release:tool:1.0");
    assert_eq!(root["asset_name"], "selected.zip");
}

#[gpui_kit::test]
fn map_api_assets_are_staged_by_release_and_file_name(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        let repo = &mut ui.data.get_mut("get_maps").unwrap()[0];
        repo["provider"] = json!("github");
        repo["pending_catalog_commit"] = json!(true);
        repo["cached_releases"] = json!([{
            "tag_name": "v1.5.0",
            "assets": [{
                "name": "Kitchen.zip",
                "download_url": "https://api.github.com/repos/example/maps/releases/assets/42"
            }]
        }]);
        ui.reindex(true);
        ui.navigate(Page::OnlineMaps, w, c);
    });
    desktop.click_at(cx, "online-install", 0.5, 0.5);
    while desktop.requests.try_recv().is_ok() {}
    desktop.click_at(cx, "detail-submit", 0.5, 0.5);
    // Only the host can resolve the configured routes for a private source.
    let stage = desktop.request("stage_map_release");
    assert_eq!(
        stage.args,
        json!({
            "map_id": "map", "tag": "v1.5.0", "asset_name": "Kitchen.zip",
            "locale": "en", "catalog_preview": true
        })
    );
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn multi_file_package_header_and_children_expand_separately(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.data.insert(
            "get_local_mods",
            json!({"mods":[
                {"dll_file":"main.dll","name":"Main","package_id":"pack","enabled":true},
                {"dll_file":"dep.dll","name":"Dependency","package_id":"pack","enabled":false}
            ]}),
        );
        ui.navigate(Page::LocalMods, w, c);
    });
    desktop.click_at(cx, "package-row", 0.85, 0.1);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.expanded.as_deref(), Some("pkg:pack"));
        assert!(ui.cards.members.is_empty());
    });
    desktop.click_at(cx, "managed-row", 0.57, 0.4);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.expanded.as_deref(), Some("pkg:pack"));
        assert_eq!(ui.cards.members.len(), 1);
    });
    desktop.click_at(cx, "package-row", 0.4, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.expanded.is_none());
        assert!(ui.cards.members.is_empty());
    });
}

#[gpui_kit::test]
fn tools_rows_open_from_the_left_edge_and_cancelling_cache_cleanup_has_no_side_effects(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(0.5);
        ui.navigate(Page::Tools, w, c);
    });
    while desktop.requests.try_recv().is_ok() {}
    desktop.click_at(cx, "tools.openRustLog", 0.02, 0.15);
    assert_eq!(desktop.request("list_log_files").args["kind"], "rust");
    for key in [
        "tools.clearAvatarCache",
        "tools.clearLevelCache",
        "tools.clearChefCache",
        "tools.clearAllConfig",
    ] {
        desktop.click_at(cx, key, 0.03, 0.5);
        desktop.update(cx, |ui, w, c| {
            let dialog = ui
                .dialog
                .as_ref()
                .unwrap_or_else(|| panic!("confirmation for {key}"));
            assert_eq!(dialog.actions.len(), 1);
            ui.dismiss(w, c);
        });
        assert!(
            desktop.requests.try_recv().is_err(),
            "{key} must not run on cancel"
        );
    }
    desktop.click_at(cx, "mapPublish.publishEntry", 0.02, 0.10);
    desktop.update(cx, |ui, _, _| assert_eq!(ui.page, Page::Publish));
}

#[gpui_kit::test]
fn settings_rows_open_real_controls_and_keep_destructive_changes_behind_confirmation(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        let config = ui.data.get_mut("config").unwrap();
        config["ui_zoom"] = json!(0.5);
        config["recycle_deleted_mods"] = json!(true);
        ui.navigate(Page::Settings, w, c);
    });
    while desktop.requests.try_recv().is_ok() {}
    desktop.click_at(cx, "recycle_deleted_mods", 0.20, 0.35);
    desktop.update(cx, |ui, w, c| {
        assert_eq!(
            ui.dialog.as_ref().unwrap().title,
            ui.tr("recycle.turnOffRecycleBinProtection")
        );
        ui.dismiss(w, c);
    });
    assert!(desktop.requests.try_recv().is_err());
    desktop.click_at(cx, "tools.accessTokens", 0.04, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.dialog.as_ref().unwrap().fields.len(), 3)
    });
    desktop.choose(cx, "tools.clearAll");
    desktop.update(cx, |ui, w, c| {
        assert_eq!(ui.dialog.as_ref().unwrap().title, ui.tr("tools.clearAll"));
        ui.dismiss(w, c);
    });
    assert!(desktop.requests.try_recv().is_err());
    desktop.click_at(cx, "settings.downloadApiTimeout", 0.10, 0.60);
    desktop.update(cx, |ui, _, _| assert!(ui.menu.is_some()));
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    desktop.update(cx, |ui, _, _| assert!(ui.menu.is_none()));
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn language_cards_switch_in_place_until_continue(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.answer(cx, "native_preferences", json!({"preferences":null}));
    desktop.answer(cx, "get_install_language", json!("ja"));
    desktop.click_at(cx, "modal-shield", 0.01, 0.25);
    desktop.click_at(cx, "language-en", 0.93, 0.15);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.prefs.locale, "en");
        assert!(ui.dialog.is_some());
    });
    assert!(desktop.requests.try_recv().is_err());
    desktop.click_at(cx, "dialog-action-0", 0.5, 0.5);
    assert_eq!(
        desktop.request("native_preferences").args["save"]["locale"],
        "en"
    );
}

#[gpui_kit::test]
fn dialog_padding_blocks_the_backdrop_and_choice_rows_fire_once(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, c| {
        ui.ask("common.action.restore", "Kitchen", |_, _, _| {
            panic!("unexpected restore")
        });
        c.notify();
    });
    desktop.click_at(cx, "modal-panel", 0.96, 0.55);
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_some()));
    desktop.click_at(cx, "dialog-cancel", 0.07, 0.75);
    desktop.update(cx, |ui, _, c| {
        assert!(ui.dialog.is_none());
        ui.info("Kitchen", "1.0");
        c.notify();
    });
    desktop.click_at(cx, "modal-shield", 0.02, 0.34);
    desktop.update(cx, |ui, _, c| {
        assert!(ui.dialog.is_none());
        assert_eq!(ui.page, Page::Overview);
        ui.choices(
            "Studio",
            vec![
                (
                    "tag-a".into(),
                    std::rc::Rc::new(|_, _, _| panic!("wrong selection")),
                ),
                (
                    "tag-b".into(),
                    std::rc::Rc::new(|ui, _, _| ui.report("tag-b", false)),
                ),
            ],
        );
        c.notify();
    });
    desktop.click_at(cx, "dialog-choice-1", 0.95, 0.82);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.status, "tag-b");
        assert!(ui.dialog.is_none());
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn system_notification_receipts_control_the_in_app_fallback(cx: &mut TestAppContext) {
    let desktop = Desktop::with_notification_reply(cx, None);
    desktop.update(cx, |_, w, _| w.activate_window());
    cx.run_until_parked();
    desktop.overview_fixture(cx);
    let visible = |cx: &mut TestAppContext| {
        let mut visual = gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx);
        visual.update(|w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        visual.debug_bounds("notification").is_some()
    };
    for (foreground, reply, fallback) in [
        (true, Ok(json!("unavailable")), true),
        (true, Ok(json!("accepted")), false),
        (false, Ok(json!("failed")), true),
        (false, Ok(json!("indeterminate")), false),
        (false, Err("common.commandInterrupted".into()), false),
    ] {
        if !foreground {
            gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx).deactivate_window();
        }
        desktop.update(cx, |ui, w, c| {
            assert_eq!(w.is_window_active(), foreground);
            ui.report("tools.cacheCleared", false);
            c.notify();
        });
        let request = desktop.request("show_system_notification");
        desktop.update(cx, |ui, _, _| {
            assert_eq!(request.args["foreground"], foreground);
            assert_eq!(request.args["body"], ui.tr("tools.cacheCleared"));
            assert_ne!(request.args["body"], "tools.cacheCleared");
        });
        assert!(!visible(cx));
        desktop.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id: request.id,
                    result: reply,
                },
                w,
                c,
            );
            c.notify();
        });
        assert_eq!(visible(cx), fallback);
        assert!(desktop.requests.try_recv().is_err());
    }
}

#[gpui_kit::test]
fn stale_or_unsent_notifications_cannot_hide_a_later_error(cx: &mut TestAppContext) {
    let desktop = Desktop::with_notification_reply(cx, None);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, _| {
        ui.report("Kitchen", false);
        ui.report("Kitchen", true);
    });
    let old = desktop.request("show_system_notification");
    desktop.answer(cx, "show_system_notification", json!("failed"));
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: old.id,
                result: Ok(json!("accepted")),
            },
            w,
            c,
        );
        assert!(ui.error && !ui.busy("show_system_notification"));
        assert_eq!(ui.status, "Kitchen");
        ui.updates.locked = true;
        ui.report("Update", true);
        assert!(!ui.busy("show_system_notification"));
        assert_eq!(ui.status, "Update");
        ui.updates.locked = false;
        ui.out = Box::new(|_| false);
        ui.report("Offline", true);
        assert!(!ui.busy("show_system_notification"));
        assert_eq!(ui.status, "Offline");
        ui.load("get_maps");
        assert_eq!(ui.status, ui.tr("common.action.retry"));
        assert!(!ui.busy("show_system_notification"));
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn hovering_keeps_a_local_notification_open_until_the_pointer_leaves(cx: &mut TestAppContext) {
    use std::time::Duration;
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, c| {
        ui.report_in_app("Saved", false);
        c.notify();
    });
    let mut visual = gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx);
    visual.update(|w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
    let message = visual.debug_bounds("notification").unwrap();
    visual.simulate_mouse_move(message.center(), None, Default::default());
    visual.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(5));
    desktop.update(cx, |ui, _, _| assert_eq!(ui.status, "Saved"));
    let mut visual = gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx);
    visual.simulate_mouse_move(Default::default(), None, Default::default());
    visual.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(4));
    desktop.update(cx, |ui, _, _| assert!(ui.status.is_empty()));
}

#[gpui_kit::test]
fn notifications_do_not_shift_targets_or_expire_a_newer_message(cx: &mut TestAppContext) {
    use std::time::Duration;
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    let check = |cx: &mut TestAppContext| {
        let mut visual = gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx);
        visual.update(|w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        visual.run_until_parked();
        visual.debug_bounds("nav.modInstall").unwrap()
    };
    let initial = check(cx);
    let report = |cx: &mut TestAppContext, error| {
        desktop.update(cx, |ui, _, c| {
            ui.report("Kitchen", error);
            c.notify();
        });
        assert_eq!(check(cx), initial);
    };
    report(cx, false);
    cx.executor().advance_clock(Duration::from_secs(3));
    report(cx, false);
    cx.executor().advance_clock(Duration::from_secs(2));
    desktop.update(cx, |ui, _, _| assert!(!ui.status.is_empty()));
    cx.executor().advance_clock(Duration::from_secs(3));
    desktop.update(cx, |ui, _, _| assert!(ui.status.is_empty()));
    report(cx, false);
    report(cx, true);
    cx.executor().advance_clock(Duration::from_secs(8));
    desktop.update(cx, |ui, _, _| assert!(!ui.status.is_empty()));
    desktop.click_at(cx, "notification-close", 0.3, 0.3);
    desktop.update(cx, |ui, _, _| assert!(ui.status.is_empty()));
}

#[gpui_kit::test]
fn wheel_scroll_survives_a_dialog_and_resets_on_navigation(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| ui.navigate(Page::Settings, w, c));
    let mut visual = gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx);
    visual.update(|w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
    let position = point(px(960.), px(500.));
    visual.simulate_mouse_move(position, None, Default::default());
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-280.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    visual.run_until_parked();
    desktop.update(cx, |ui, _, c| {
        assert!(ui.page_scroll.offset().y < px(0.));
        ui.info("Kitchen", "1.0");
        c.notify();
    });
    desktop.click_at(cx, "dialog-close", 0.5, 0.5);
    desktop.update(cx, |ui, w, c| {
        assert!(ui.page_scroll.offset().y < px(0.));
        ui.navigate(Page::Overview, w, c);
        assert_eq!(ui.page_scroll.offset().y, px(0.));
    });
}

#[gpui_kit::test]
fn bundled_plugins_use_their_path_and_clear_with_their_parent(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.data.insert(
            "get_level_sets",
            json!([{
                "dir_name":"Snow","name":"Winter","path":"Maps/Snow","enabled":true,
                "plugins":[
                    {"file_name":"Tool.dll","path":"A/Tool.dll","role":"plugin","enabled":true},
                    {"file_name":"Tool.dll","path":"B/Tool.dll","role":"dependency","enabled":false}
                ]
            }]),
        );
        ui.navigate(Page::LocalMaps, w, c);
    });
    desktop.click_at(cx, "managed-row", 0.4, 0.5);
    desktop.click_at(cx, "bundled-A/Tool.dll", 0.02, 0.15);
    desktop.click_at(cx, "bundled-B/Tool.dll", 0.93, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.expanded.as_deref(), Some("Snow"));
        assert_eq!(ui.cards.members.len(), 2);
    });
    desktop.click_at(cx, "bundled-A/Tool.dll", 0.6, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.cards.members.len(), 1);
        assert!(ui.cards.members.contains("B/Tool.dll"));
    });
    desktop.click_at(cx, "managed-row", 0.52, 0.5);
    desktop.update(cx, |ui, w, c| {
        assert!(ui.expanded.is_none());
        assert!(ui.cards.members.is_empty());
        ui.navigate(Page::LocalMods, w, c);
        ui.search
            .update(c, |input, c| input.set_value("winter tool", w, c));
    });
    desktop.click_at(cx, "bundled-B/Tool.dll", 0.9, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.expanded.as_deref(), Some("bundle:Maps/Snow\0B/Tool.dll"));
        assert!(ui.cards.members.is_empty());
    });
    assert!(
        desktop
            .requests
            .try_iter()
            .all(|req| !req.command.contains("mod_changes"))
    );
}

#[gpui_kit::test]
fn a_repository_link_opens_its_package_and_highlights_only_the_linked_member(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui,w,c| {
        ui.data.insert("get_local_mods", json!({"mods":[
            {"dll_file":"tool.dll","name":"Kitchen","repository_id":"tool","package_id":"two","enabled":true},
            {"dll_file":"extra.dll","name":"Shared","package_id":"two","enabled":true}
        ]}));
        ui.navigate(Page::OnlineMods, w, c);
    });
    desktop.click_at(cx, "online-installed", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.expanded.as_deref(), Some("pkg:two"));
        assert!(ui.cards.package);
        assert!(ui.cards.members.contains("tool.dll"));
        assert!(!ui.cards.members.contains("extra.dll"));
        ui.click_outside_card();
        assert_eq!(ui.expanded.as_deref(), Some("pkg:two"));
        assert!(ui.cards.members.is_empty());
    });
}

#[gpui_kit::test]
fn expanded_local_card_scrolls_into_view_once(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui,w,c| {
        let rows = (0..24).map(|index| json!({
            "dll_file":format!("file-{index:02}.dll"),"name":format!("Mod {index:02}"),"enabled":true
        })).collect::<Vec<_>>();
        ui.data.insert("get_local_mods", json!({"mods":rows}));
        ui.navigate(Page::LocalMods, w,c);
        ui.show_local_item("file-20.dll");
        c.notify();
    });
    let draw = |cx: &mut TestAppContext| {
        let mut visual = gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx);
        visual.update(|w, c| {
            w.refresh();
            w.draw(c).clear(c);
            w.simulate_next_frame(c);
            w.draw(c).clear(c);
        });
        visual.run_until_parked();
        visual.debug_bounds("managed-details").unwrap()
    };
    let details = draw(cx);
    desktop.update(cx, |ui, _, c| {
        assert!(ui.page_scroll.offset().y < px(0.));
        assert!(details.bottom() <= ui.page_scroll.bounds().bottom());
        ui.page_scroll.set_offset(Default::default());
        c.notify();
    });
    draw(cx);
    desktop.update(cx, |ui, _, _| assert_eq!(ui.page_scroll.offset().y, px(0.)));
}

#[gpui_kit::test]
fn dependency_action_requires_an_issue_on_the_same_installed_owner(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    // Start with a completed scan. A pending startup scan deliberately
    // suppresses background relation requests until its reply arrives.
    desktop.request("native_preferences");
    desktop.update(cx, |ui, w, c| {
        ui.updates.locked = false;
        ui.data.insert(
            "get_local_mods",
            json!({"mods":[
                {"dll_file":"tool.dll","name":"Kitchen","enabled":true}
            ]}),
        );
        ui.navigate(Page::LocalMods, w, c);
        ui.refresh_relations();
    });
    desktop.request("set_repository_api_focus");
    let snapshot = |node: &str, state: &str| {
        json!({
            "nodes":[{"node_id":node,"kind":"mod","dll_files":["tool.dll"]}],
            "evaluations":[{"node_id":node, "enabled":true, "runtime":[{"state":state, "relation":{"guid":"dev.kitchen"}}]}]
        })
    };
    desktop.answer(cx, "evaluate_mod_changes", snapshot("tool", "satisfied"));
    desktop.update(cx, |ui, _, _| {
        let item = &ui.data("get_local_mods")["mods"][0];
        assert!(ui.repair_target(item, false).is_none());
        ui.refresh_relations();
    });
    desktop.answer(cx, "evaluate_mod_changes", snapshot("tool", "missing"));
    desktop.click_at(cx, "repair-dependencies", 0.1, 0.5);
    desktop.answer(
        cx,
        "evaluate_mod_changes",
        snapshot("replacement", "missing"),
    );
    desktop.update(cx, |ui, _, _| {
        assert!(ui.error);
        assert!(ui.expanded.is_none());
    });
    assert!(desktop.requests.try_recv().is_err());
    desktop.click_at(cx, "repair-dependencies", 0.9, 0.5);
    desktop.answer(cx, "evaluate_mod_changes", snapshot("tool", "missing"));
    assert_eq!(
        desktop.request("plan_mod_changes").args["request"]["repair_dependencies_of"],
        "tool"
    );
}

#[gpui_kit::test]
fn failed_update_only_exposes_recovery_controls_and_retries_with_the_selected_region(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.answer(
        cx,
        "native_preferences",
        json!({"preferences":{"locale":"en"}}),
    );
    desktop.answer(cx, "get_app_distribution", json!("standalone"));
    let offline = json!({"distribution":"standalone","all_failed":true,"update":null});
    desktop.answer(cx, "check_app_update", offline.clone());
    {
        let mut visual = gpui_kit::VisualTestContext::from_window(desktop.window.into(), cx);
        visual.update(|w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        assert!(visual.debug_bounds("nav.modInstall").is_none());
        assert!(visual.debug_bounds("update-retry").is_some());
    }
    desktop.click_at(cx, "update-region-cn", 0.06, 0.3);
    let check = desktop.request("check_app_update");
    assert_eq!(check.args["region"], "cn");
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: check.id,
                result: Ok(offline),
            },
            w,
            c,
        );
        c.notify();
    });
    desktop.click_at(cx, "update-retry", 0.9, 0.7);
    assert_eq!(desktop.request("check_app_update").args["force"], true);
    desktop.update(cx, |ui, _, _| assert!(ui.updates.locked));
    assert!(desktop.requests.try_recv().is_err());
}
