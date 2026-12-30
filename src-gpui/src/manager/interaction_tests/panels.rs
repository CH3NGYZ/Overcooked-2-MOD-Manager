use super::*;
use crate::manager::Panel;
use gpui_kit::{VisualTestContext, point};
use std::time::Duration;

fn hover(desktop: &Desktop, cx: &mut TestAppContext, target: Option<&'static str>) {
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    visual.update(|w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
    let position = target
        .map(|s| visual.debug_bounds(s).unwrap().center())
        .unwrap_or(point(px(48.), px(412.)));
    visual.simulate_mouse_move(position, None, Default::default());
    visual.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(250));
}

#[gpui_kit::test]
fn toolbar_hover_can_cross_into_a_panel_and_a_click_pins_it(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    hover(&desktop, cx, Some("toolbar-Update"));
    desktop.update(cx, |ui, _, _| assert!(ui.showing_panel(Panel::Update)));
    hover(&desktop, cx, Some("tool-panel"));
    desktop.update(cx, |ui, _, _| assert!(ui.showing_panel(Panel::Update)));
    hover(&desktop, cx, None);
    desktop.update(cx, |ui, _, _| assert!(ui.popup.is_none()));
    desktop.click_at(cx, "toolbar-Update", 0.5, 0.5);
    hover(&desktop, cx, None);
    desktop.update(cx, |ui, _, _| assert!(ui.showing_panel(Panel::Update)));
    desktop.click_at(cx, "toolbar-Update", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| assert!(ui.popup.is_none()));
}

#[gpui_kit::test]
fn pinned_panel_follows_its_button_after_a_resize(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.click_at(cx, "toolbar-Recycle", 0.5, 0.5);
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    for width in [1280., 1640., 980.] {
        visual.simulate_resize(size(px(width), px(800.)));
        visual.run_until_parked();
        visual.update(|w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        let button = visual.debug_bounds("toolbar-Recycle").unwrap();
        let panel = visual.debug_bounds("tool-panel").unwrap();
        // Leave room at the edge of a narrow window.
        let expected = button
            .center()
            .x
            .min(px(width - 10.) - panel.size.width / 2.);
        assert!(
            (expected - panel.center().x).abs() < px(2.),
            "{button:?} {panel:?}"
        );
        assert!(panel.top() > button.bottom() && panel.top() - button.bottom() < px(12.));
    }
    desktop.click_at(cx, "toolbar-Recycle", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| assert!(ui.popup.is_none()));
}

#[gpui_kit::test]
fn toolbar_panels_do_not_replace_the_search_or_reset_scroll(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.data.get_mut("config").unwrap()["repositories"] = (0..32)
            .map(|i| {
                json!({
                    "id":format!("p-{i}"),"name":format!("Kitchen {i}")
                })
            })
            .collect();
        ui.data.insert(
            "get_preferred_ip_status",
            json!({"configured":true,"running":false}),
        );
        ui.prefs.sort_modes[0] = "time".into();
        ui.reindex(false);
        ui.navigate(Page::OnlineMods, w, c);
        ui.search.update(c, |s, c| s.set_value("Kitchen", w, c));
    });
    cx.run_until_parked();
    desktop.update(cx, |ui, _, c| {
        ui.page_scroll.set_offset(point(px(0.), px(-210.)));
        c.notify();
    });
    for (tool, button) in [
        (Panel::Framework, "toolbar-Framework"),
        (Panel::Cache, "toolbar-Cache"),
        (Panel::Compression, "toolbar-Compression"),
        (Panel::Recycle, "toolbar-Recycle"),
        (Panel::Announcements, "toolbar-Announcements"),
        (Panel::Update, "toolbar-Update"),
        (Panel::Benchmark, "toolbar-Benchmark"),
    ] {
        desktop.click_at(cx, button, 0.45, 0.5);
        desktop.update(cx, |ui, _, c| {
            assert!(ui.showing_panel(tool), "{button}");
            assert_eq!(ui.page, Page::OnlineMods);
            assert_eq!(ui.search.read(c).value().as_str(), "Kitchen");
            assert_eq!(ui.page_scroll.offset().y, px(-210.));
            assert!(ui.dialog.is_none());
        });
        cx.simulate_keystrokes(desktop.window.into(), "escape");
        desktop.update(cx, |ui, _, _| assert!(ui.popup.is_none(), "{button}"));
    }
}

#[gpui_kit::test]
fn recycle_summary_opens_a_window_and_escape_closes_only_the_inner_confirmation(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.click_at(cx, "toolbar-Recycle", 0.5, 0.5);
    desktop.answer(
        cx,
        "get_mod_recycle_bin",
        json!([{"id":"a","name":"Archive","size_bytes":32}]),
    );
    desktop.click_at(cx, "recycle-open", 0.4, 0.5);
    desktop.click_at(cx, "recycle-clear", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_some()));
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    desktop.update(cx, |ui, _, _| {
        assert!(ui.dialog.is_none() && ui.showing_panel(Panel::Recycle));
    });
    desktop.click_at(cx, "tool-shield", 0.01, 0.02);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.popup.is_none());
        assert_eq!(ui.page, Page::Overview);
    });
    assert!(desktop.requests.try_recv().is_err());
}
