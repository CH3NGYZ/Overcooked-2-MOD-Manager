use super::*;
use gpui_kit::{
    MouseButton, ScrollDelta, ScrollEvent, ScrollHandle, ScrollSource, TouchPhase,
    VisualTestContext,
    component::{Theme, scroll::ScrollbarMode},
    point,
};

fn draw(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.update(|w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
}

#[gpui_kit::test]
fn zoom_scales_the_root_and_keeps_the_toolbar_on_screen(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| ui.navigate(Page::OnlineMaps, w, c));
    for zoom in [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2.] {
        desktop.update(cx, |ui, _, c| {
            ui.prefs.locale = "de".into();
            ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(zoom);
            c.notify();
        });
        let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
        draw(&mut visual);
        visual.update(|window, _| {
            assert_eq!(window.rem_size(), px(16. * zoom));
            assert_eq!(window.viewport_size(), size(px(1280.), px(720.)));
        });
        let control = visual.debug_bounds("nav.uiScale").unwrap();
        assert_eq!(control.size.height, px(36. * zoom));
        for target in [
            "nav.language",
            "nav.theme",
            "nav.accent",
            "catalog-install",
            "online-card",
        ] {
            let bounds = visual.debug_bounds(target).unwrap();
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(1280.),
                "{zoom} {target} {bounds:?}"
            );
        }
    }
}

#[gpui_kit::test]
fn a_single_scroll_reaches_the_last_mod_or_map(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    for page in [
        Page::OnlineMods,
        Page::OnlineMaps,
        Page::LocalMods,
        Page::LocalMaps,
    ] {
        let mut handle = ScrollHandle::new();
        desktop.update(cx, |ui, w, c| {
            // 85 leaves the last item in the first column for any grid width.
            let entries = (0..85)
                .map(|i| {
                    let key = format!("item-{i:02}");
                    let mut item = json!({"name":key,"enabled":true});
                    item[match page {
                        Page::LocalMaps => "dir_name",
                        Page::LocalMods => "dll_file",
                        _ => "id",
                    }] = json!(key);
                    item
                })
                .collect::<Value>();
            match page {
                Page::LocalMaps => {
                    ui.data.insert("get_level_sets", entries);
                }
                Page::LocalMods => ui.data.get_mut("get_local_mods").unwrap()["mods"] = entries,
                Page::OnlineMaps => {
                    ui.data.insert("get_maps", entries);
                }
                _ => ui.data.get_mut("config").unwrap()["repositories"] = entries,
            }
            ui.prefs.sort_modes = ["time".into(), "time".into()];
            ui.reindex(page == Page::OnlineMaps);
            ui.navigate(page, w, c);
            handle = ui.page_scroll.clone();
        });
        let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
        draw(&mut visual);
        assert_eq!(handle.offset().y, px(0.));
        let online = matches!(page, Page::OnlineMods | Page::OnlineMaps);
        let selector = if online { "online-card" } else { "managed-row" };
        let height = visual.debug_bounds(selector).unwrap().size.height;
        handle.set_offset(point(px(0.), -handle.max_offset().y));
        draw(&mut visual);
        let viewport = handle.bounds();
        let target = point(
            viewport.left() + px(32.),
            viewport.bottom() - px(24.) - height / 2.,
        );
        visual.simulate_mouse_move(target, None, Default::default());
        visual.simulate_click(target, Default::default());
        visual.run_until_parked();
        desktop.update(cx, |ui, _, _| {
            assert_eq!(ui.expanded.as_deref(), Some("item-84"), "{page:?}");
        });
    }
}

#[gpui_kit::test]
fn install_footer_stays_in_the_drawer_with_long_rules_and_release_notes(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui,w,c| {
        let repo = &mut ui.data.get_mut("get_maps").unwrap()[0];
        repo["relations"]=(0..54).map(|i| json!({"kind":"requires","filename":format!("plugin{i}.dll"),"location":"BepInEx/plugins"})).collect();
        repo["cached_releases"]=json!([{"tag_name":"1.2.3","body":"Paragraph\n\n".repeat(120),"assets":[{"name":"map.zip","download_url":"fixture"}]}]);
        ui.reindex(true);
        ui.navigate(Page::OnlineMaps,w,c);
        ui.open_detail("map",true);
    });
    for zoom in [0.5, 1., 1.5, 2.] {
        desktop.update(cx, |ui, _, c| {
            ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(zoom);
            ui.prefs.locale = if zoom == 2. { "de" } else { "zh-CN" }.into();
            c.notify();
        });
        let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
        draw(&mut visual);
        let panel = visual.debug_bounds("catalog-detail").unwrap();
        let version = visual.debug_bounds("detail-version").unwrap();
        let table = visual.debug_bounds("dependency-table").unwrap();
        let log = visual.debug_bounds("release-log").unwrap();
        let asset = visual.debug_bounds("detail-file").unwrap();
        let action = visual.debug_bounds("detail-submit").unwrap();
        assert!(
            table.top() > version.bottom() && log.top() > table.top(),
            "{zoom} {table:?} {log:?}"
        );
        assert!(
            log.size.height > px(40.) && asset.top() > log.bottom(),
            "{zoom} {log:?} {asset:?}"
        );
        assert!(asset.right() < action.left() && panel.contains(&action.bottom_right()));
    }
}

#[gpui_kit::test]
fn dialog_scrollbar_can_reach_the_last_choice_without_scrolling_the_page(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        Theme::set_scrollbar_mode(ScrollbarMode::Always, c);
        ui.navigate(Page::Settings, w, c);
        ui.choices(
            "Kitchen",
            (0..60)
                .map(|i| {
                    (
                        format!("v{i}"),
                        std::rc::Rc::new(|_: &mut Manager, _: &mut Window, _: &mut Cx| {})
                            as super::super::Handler,
                    )
                })
                .collect(),
        );
    });
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    draw(&mut visual);
    let panel = visual.debug_bounds("modal-panel").unwrap();
    let position = panel.center();
    visual.simulate_mouse_move(position, None, Default::default());
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), -panel.size.height)),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    draw(&mut visual);
    let bottom = panel.bottom_right() - point(px(9.), px(12.));
    visual.simulate_mouse_move(bottom, None, Default::default());
    visual.simulate_click(bottom, Default::default());
    draw(&mut visual);
    let last = visual.debug_bounds("dialog-choice-59").unwrap();
    assert!(panel.contains(&last.center()), "{last:?} outside {panel:?}");
    desktop.update(cx, |ui, _, _| {
        assert!(ui.dialog.is_some());
        assert_eq!(ui.page_scroll.offset().y, px(0.));
    });
}

fn exercise(visual: &mut VisualTestContext, handle: ScrollHandle) {
    for mode in [
        ScrollbarMode::Always,
        ScrollbarMode::Hover,
        ScrollbarMode::Scrolling,
    ] {
        visual.update(|_, c| Theme::set_scrollbar_mode(mode, c));
        exercise_track(visual, &handle);
    }
}

fn exercise_track(visual: &mut VisualTestContext, handle: &ScrollHandle) {
    draw(visual);
    let viewport = handle.bounds();
    let max = handle.max_offset().y;
    assert!(max > viewport.size.height);
    let position = viewport.center();
    visual.simulate_mouse_move(position, None, Default::default());
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), -viewport.size.height)),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    draw(visual);
    assert!(handle.offset().y < px(0.));
    let bottom = viewport.bottom_right() - point(px(8.), px(10.));
    visual.simulate_mouse_move(bottom, None, Default::default());
    visual.simulate_click(bottom, Default::default());
    draw(visual);
    assert!(
        (handle.offset().y + max).abs() <= px(1.),
        "clicking the bottom of the track after wheeling reached {:?} of {max:?}",
        handle.offset().y
    );
    let start = bottom - point(px(0.), px(12.));
    let end = viewport.top_right() + point(px(-26.), px(4.));
    visual.simulate_mouse_move(start, None, Default::default());
    visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
    draw(visual);
    visual.simulate_mouse_move(
        viewport.center(),
        Some(MouseButton::Left),
        Default::default(),
    );
    draw(visual);
    assert!(
        handle.offset().y > -max && handle.offset().y < px(0.),
        "drag stopped at {:?}",
        handle.offset().y
    );
    visual.simulate_mouse_move(end, Some(MouseButton::Left), Default::default());
    visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
    draw(visual);
    assert_eq!(handle.offset().y, px(0.));
}

#[gpui_kit::test]
fn drawer_scrollbars_move_the_summary_and_the_log_independently(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx,|ui,w,c|{
        Theme::set_scrollbar_mode(ScrollbarMode::Always,c);
        let repo=&mut ui.data.get_mut("get_maps").unwrap()[0];
        repo["relations"]=(0..40).map(|i|json!({"guid":format!("dependency-{i}")})).collect();
        repo["cached_releases"]=json!([{"tag_name":"v1","body":"Long notes\n\n".repeat(60),"assets":[{"name":"kitchen.zip","download_url":"fixture"}]}]);
        ui.reindex(true);
        ui.navigate(Page::OnlineMaps,w,c);
        ui.open_detail("map",true);
    });
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    draw(&mut visual);
    let log = visual.debug_bounds("release-log").unwrap();
    let original_log = visual.debug_bounds("release-log-content").unwrap();
    let original_table = visual.debug_bounds("dependency-table").unwrap();
    let button = visual.debug_bounds("detail-submit").unwrap();
    let position = log.center();
    visual.simulate_mouse_move(position, None, Default::default());
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), -log.size.height)),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    draw(&mut visual);
    assert!(visual.debug_bounds("release-log-content").unwrap().top() < original_log.top());
    let end = log.bottom_right() - point(px(8.), px(10.));
    visual.simulate_mouse_move(end, None, Default::default());
    visual.simulate_click(end, Default::default());
    draw(&mut visual);
    let bottom_log = visual.debug_bounds("release-log-content").unwrap();
    assert!(
        bottom_log.bottom() <= log.bottom() + px(1.),
        "{bottom_log:?} vs {log:?}"
    );
    assert_eq!(
        original_table,
        visual.debug_bounds("dependency-table").unwrap()
    );
    let end = point(log.right() - px(8.), log.top() - px(48.));
    visual.simulate_mouse_move(end, None, Default::default());
    visual.simulate_click(end, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("dependency-table").unwrap().top() < original_table.top());
    assert_eq!(
        bottom_log,
        visual.debug_bounds("release-log-content").unwrap()
    );
    assert_eq!(button, visual.debug_bounds("detail-submit").unwrap());
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.page_scroll.offset().y, px(0.));
        assert!(ui.detail.install);
    });
}

#[gpui_kit::test]
fn page_scrollbar_remains_draggable_after_wheeling(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    let mut handle = ScrollHandle::new();
    desktop.update(cx, |ui, w, c| {
        Theme::set_scrollbar_mode(ScrollbarMode::Always, c);
        ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(1.5);
        ui.navigate(Page::Settings, w, c);
        handle = ui.page_scroll.clone();
    });
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    exercise(&mut visual, handle);
}

#[gpui_kit::test]
fn version_menu_follows_the_drawer_after_a_resize(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        let repo = &mut ui.data.get_mut("config").unwrap()["repositories"][0];
        repo["cached_releases"] = json!([{"tag_name":"2.0"}, {"tag_name":"1.0"}]);
        ui.reindex(false);
        ui.navigate(Page::OnlineMods, w, c);
        ui.open_detail("tool", true);
    });
    desktop.click_at(cx, "detail-version", 0.5, 0.5);
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    for width in [1280., 1640., 1050.] {
        visual.simulate_resize(size(px(width), px(800.)));
        draw(&mut visual);
        let button = visual.debug_bounds("detail-version").unwrap();
        let panel = visual.debug_bounds("menu-panel").unwrap();
        assert!(
            (button.left() - panel.left()).abs() < px(2.),
            "{button:?} {panel:?}"
        );
        assert!(panel.top() > button.bottom() && panel.top() - button.bottom() < px(10.));
    }
}

#[gpui_kit::test]
fn long_version_menu_scrollbar_owns_the_press_over_rows(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        Theme::set_scrollbar_mode(ScrollbarMode::Always, c);
        let repo = &mut ui.data.get_mut("config").unwrap()["repositories"][0];
        repo["cached_releases"] = (0..60)
            .map(|i| json!({"tag_name":format!("1.{i}")}))
            .collect();
        ui.reindex(false);
        ui.navigate(Page::OnlineMods, w, c);
        ui.open_detail("tool", true);
    });
    desktop.click_at(cx, "detail-version", 0.5, 0.5);
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    draw(&mut visual);
    let control = visual.debug_bounds("detail-version").unwrap();
    let panel = visual.debug_bounds("menu-panel").unwrap();
    assert!(
        (control.left() - panel.left()).abs() < px(2.),
        "{control:?}, {panel:?}"
    );
    assert!(panel.top() > control.bottom());
    assert!(panel.size.height <= px(305.));
    let mut handle = ScrollHandle::new();
    desktop.update(cx, |ui, _, _| {
        handle = ui.menu.as_ref().unwrap().scroll.clone()
    });
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    exercise(&mut visual, handle);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.menu.is_some());
        assert_eq!(ui.page_scroll.offset().y, px(0.));
    });
}
