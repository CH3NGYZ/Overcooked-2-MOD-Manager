use super::*;
use gpui_kit::point;

#[gpui_kit::test]
fn tool_window_fades_in_but_the_titlebar_panel_stays_direct_across_the_gap(
    cx: &mut TestAppContext,
) {
    use crate::manager::Panel;
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    motion(cx, base::ReduceMotionPreference::Allow);
    frame(&desktop, cx);
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    let button = visual.debug_bounds("toolbar-Framework").unwrap();
    visual.simulate_mouse_move(button.center(), None, Default::default());
    frame(&desktop, cx);
    let alpha = |cx: &mut TestAppContext| {
        alpha_at(&desktop, cx, "tool-panel", |ui| {
            Hsla::from(rgb(ui.palette().card))
        })
    };
    assert_eq!(alpha(cx), 1.);
    let panel = bounds(&desktop, cx, "tool-panel").unwrap();
    let gap = point(button.center().x, (button.bottom() + panel.top()) / 2.);
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    visual.simulate_mouse_move(gap, None, Default::default());
    cx.run_until_parked();
    advance(cx, 149);
    frame(&desktop, cx);
    assert_eq!(alpha(cx), 1.);
    advance(cx, 1);
    cx.run_until_parked();
    frame(&desktop, cx);
    assert!(bounds(&desktop, cx, "tool-panel").is_none());
    desktop.update(cx, |ui, w, c| ui.open_tool(Panel::Framework, w, c));
    frame(&desktop, cx);
    assert!((0.75..0.85).contains(&alpha(cx)));
    advance(cx, 70);
    frame(&desktop, cx);
    assert!((0.8..1.).contains(&alpha(cx)));
    advance(cx, 70);
    frame(&desktop, cx);
    assert_eq!(alpha(cx), 1.);
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    frame(&desktop, cx);
    assert!(bounds(&desktop, cx, "tool-panel").is_none());
    motion(cx, base::ReduceMotionPreference::Reduce);
    desktop.update(cx, |ui, w, c| ui.open_tool(Panel::Framework, w, c));
    frame(&desktop, cx);
    assert_eq!(alpha(cx), 1.);
}

#[gpui_kit::test]
fn settings_menu_reverses_at_its_anchor_and_releases_focus_and_hits_during_exit(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.navigate(Page::OnlineMaps, w, c);
        w.focus(&ui.search.read(c).focus_handle(c), c);
    });
    motion(cx, base::ReduceMotionPreference::Allow);
    frame(&desktop, cx);
    desktop.click_at(cx, "nav.uiScale", 0.5, 0.5);
    frame(&desktop, cx);
    let anchor = bounds(&desktop, cx, "nav.uiScale").unwrap();
    let start = bounds(&desktop, cx, "menu-surface").unwrap();
    let alpha = |cx: &mut TestAppContext| {
        alpha_at(&desktop, cx, "menu-surface", |ui| {
            Hsla::from(rgb(ui.palette().card))
        })
    };
    assert!(start.top() >= anchor.bottom());
    assert_eq!(alpha(cx), 0.);
    advance(cx, 50);
    frame(&desktop, cx);
    assert!((0. ..1.).contains(&alpha(cx)) && alpha(cx) > 0.);
    advance(cx, 50);
    frame(&desktop, cx);
    let open = bounds(&desktop, cx, "menu-surface").unwrap();
    assert!(open.top() > start.top() && open.top() - anchor.bottom() <= px(5.1));
    assert_eq!(alpha(cx), 1.);

    cx.simulate_keystrokes(desktop.window.into(), "escape");
    frame(&desktop, cx);
    assert_eq!(bounds(&desktop, cx, "menu-surface"), Some(open));
    assert!(bounds(&desktop, cx, "menu-panel").is_none());
    assert!(bounds(&desktop, cx, "menu-0").is_none());
    desktop.update(cx, |ui, w, c| {
        assert!(ui.search.read(c).focus_handle(c).is_focused(w))
    });
    advance(cx, 45);
    frame(&desktop, cx);
    let exiting = alpha(cx);
    assert!(0. < exiting && exiting < 1.);
    assert!(bounds(&desktop, cx, "menu-surface").unwrap().top() < open.top());

    // The very next click is another selector, not an outside-click recapture
    // by the outgoing menu. Reuse opacity, but never the outgoing anchor.
    desktop.click_at(cx, "nav.language", 0.5, 0.5);
    frame(&desktop, cx);
    let language = bounds(&desktop, cx, "nav.language").unwrap();
    let replaced = bounds(&desktop, cx, "menu-surface").unwrap();
    assert!(replaced.top() > language.bottom());
    assert_ne!(replaced.size.width, open.size.width);
    assert!((alpha(cx) - exiting).abs() < 0.01);
    advance(cx, 100);
    frame(&desktop, cx);
    assert_eq!(alpha(cx), 1.);
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    frame(&desktop, cx);
    advance(cx, 90);
    frame(&desktop, cx);
    assert!(bounds(&desktop, cx, "menu-surface").is_none());

    desktop.click_at(cx, "nav.theme", 0.5, 0.5);
    frame(&desktop, cx);
    advance(cx, 100);
    frame(&desktop, cx);
    desktop.click_at(cx, "menu-2", 0.5, 0.5);
    frame(&desktop, cx);
    assert!(
        bounds(&desktop, cx, "menu-surface").is_none(),
        "theme changes should not paint a retired menu"
    );
    motion(cx, base::ReduceMotionPreference::Reduce);
    desktop.click_at(cx, "nav.uiScale", 0.5, 0.5);
    frame(&desktop, cx);
    assert_eq!(alpha(cx), 1.);
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    frame(&desktop, cx);
    assert!(bounds(&desktop, cx, "menu-surface").is_none());
}
