use super::*;
use gpui_kit::{Bounds, Focusable, Hsla, Pixels, VisualTestContext, base, rgb, rgba};
use std::time::Duration;

const MODAL_DIM: u32 = 0x070910a3;
const DRAWER_DIM: u32 = 0x05070c77;

mod catalog;
mod install;
mod menu;

fn motion(cx: &mut TestAppContext, preference: base::ReduceMotionPreference) {
    cx.update(|cx| base::set_reduce_motion_preference(preference, cx));
}

fn frame(desktop: &Desktop, cx: &mut TestAppContext) {
    VisualTestContext::from_window(desktop.window.into(), cx).update(|w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
}

fn bounds(
    desktop: &Desktop,
    cx: &mut TestAppContext,
    selector: &'static str,
) -> Option<Bounds<Pixels>> {
    VisualTestContext::from_window(desktop.window.into(), cx).debug_bounds(selector)
}

fn dim(desktop: &Desktop, cx: &mut TestAppContext, color: u32) -> f32 {
    let expected = Hsla::from(rgba(color));
    let mut dim = 0.;
    desktop.update(cx, |_, w, _| {
        let painted: Vec<_> = w
            .painted_quads()
            .into_iter()
            .filter_map(|quad| {
                let color = quad.background.as_solid()?;
                (color.alpha(1.) == expected.alpha(1.) && color.a > 0.).then_some(color.a)
            })
            .collect();
        assert!(painted.len() <= 1, "duplicate dim layers: {painted:?}");
        dim = painted.first().copied().unwrap_or(0.) / expected.a;
    });
    dim
}

fn alpha_at(
    desktop: &Desktop,
    cx: &mut TestAppContext,
    selector: &'static str,
    color: impl FnOnce(&Manager) -> Hsla,
) -> f32 {
    let Some(rect) = bounds(desktop, cx, selector) else {
        return 0.;
    };
    let mut alpha = 0.;
    desktop.update(cx, |ui, w, _| {
        let rect = rect.scale(w.scale_factor());
        let color = color(ui).alpha(1.);
        alpha = w
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                (quad.bounds.left().0 - rect.left().0).abs() < 1.
                    && (quad.bounds.top().0 - rect.top().0).abs() < 1.
                    && (quad.bounds.size.width.0 - rect.size.width.0).abs() < 1.
                    && (quad.bounds.size.height.0 - rect.size.height.0).abs() < 1.
            })
            .filter_map(|quad| quad.background.as_solid())
            .filter(|bg| bg.alpha(1.) == color)
            .map(|bg| bg.a)
            .fold(0., f32::max);
    });
    alpha
}

fn advance(cx: &mut TestAppContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
}

#[gpui_kit::test]
fn modal_close_cancels_immediately_and_next_modal_reverses_without_stealing_focus(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    motion(cx, base::ReduceMotionPreference::Allow);
    desktop.update(cx, |ui, w, c| {
        ui.navigate(Page::OnlineMods, w, c);
        c.notify();
    });
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, _, _| {
        ui.plan(json!({"roots":[{"node_id":"mod:x","candidate_id":"release:x:2","enabled":true}]}));
    });
    desktop.answer(
        cx,
        "plan_mod_changes",
        json!({"plan_id":"p", "replan_scope":"scope", "status":"ready", "prepared":true,
        "actions":[{"node_id":"mod:x","kind":"upgrade","from_tag":"1","to_tag":"2"}],
        "nodes":[{"node_id":"mod:x","label":"Example"}]}),
    );
    frame(&desktop, cx);
    let start = bounds(&desktop, cx, "modal-panel").unwrap();
    advance(cx, 90);
    frame(&desktop, cx);
    let entering = dim(&desktop, cx, MODAL_DIM);
    assert!(entering > 0. && entering < 1.);
    assert!(bounds(&desktop, cx, "modal-panel").unwrap().top() < start.top());
    advance(cx, 110);
    frame(&desktop, cx);
    assert_eq!(dim(&desktop, cx, MODAL_DIM), 1.);

    let close = bounds(&desktop, cx, "dialog-close").unwrap().center();
    let confirm = bounds(&desktop, cx, "dialog-action-0").unwrap().center();
    assert!(bounds(&desktop, cx, "change-summary").is_some());
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    let cancel = desktop.request("cancel_mod_changes");
    assert_eq!(cancel.args, json!({"plan_id":"p"}));
    desktop.update(cx, |ui, _, _| {
        assert!(ui.dialog.is_none() && !ui.applying())
    });
    frame(&desktop, cx);
    assert!(bounds(&desktop, cx, "busy-shield").is_none());
    assert_eq!(dim(&desktop, cx, MODAL_DIM), 1.);
    advance(cx, 50);
    frame(&desktop, cx);
    let exiting = dim(&desktop, cx, MODAL_DIM);
    assert!(exiting > 0. && exiting < 1.);
    assert!(bounds(&desktop, cx, "modal-shield").is_none());
    assert!(bounds(&desktop, cx, "modal-panel").is_none());
    let badge_alpha = alpha_at(&desktop, cx, "change-project-action-0", |ui| {
        Hsla::from(ui.palette().tint(ui.palette().accent))
    });
    assert!(badge_alpha > 0. && badge_alpha < 1.);
    assert!(bounds(&desktop, cx, "dialog-close").is_none());
    assert!(bounds(&desktop, cx, "dialog-action-0").is_none());
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    visual.simulate_click(close, Default::default());
    visual.simulate_click(confirm, Default::default());
    assert!(desktop.requests.try_recv().is_err());

    // A real underlying click must work before cancel_plan is acknowledged.
    desktop.click_at(cx, "catalog-install", 0.5, 0.5);
    frame(&desktop, cx);
    assert!((dim(&desktop, cx, MODAL_DIM) - exiting).abs() < 0.01);
    desktop.click_at(cx, "tools.directUrl", 0.5, 0.5);
    desktop.update(cx, |ui, w, c| {
        let dialog = ui.dialog.as_ref().unwrap();
        assert!(dialog.kind == super::super::DialogKind::InstallSource(true));
        assert!(dialog.fields[0].1.read(c).focus_handle(c).is_focused(w));
        ui.receive(
            Message::Reply {
                id: cancel.id,
                result: Ok(Value::Null),
            },
            w,
            c,
        );
        assert!(ui.dialog.as_ref().unwrap().kind == super::super::DialogKind::InstallSource(true));
        assert!(
            ui.dialog.as_ref().unwrap().fields[0]
                .1
                .read(c)
                .focus_handle(c)
                .is_focused(w)
        );
    });
    advance(cx, 200);
    frame(&desktop, cx);
    assert_eq!(dim(&desktop, cx, MODAL_DIM), 1.);
    desktop.update(cx, |ui, w, c| {
        ui.info("Replacement", "The new dialog is live immediately.");
        c.notify();
        assert!(ui.dialog.as_ref().unwrap().title.contains("Replacement"));
        assert_eq!(w.viewport_size().width, px(1280.));
    });
    frame(&desktop, cx);
    assert_eq!(dim(&desktop, cx, MODAL_DIM), 1.);

    cx.simulate_keystrokes(desktop.window.into(), "escape");
    frame(&desktop, cx);
    advance(cx, 130);
    frame(&desktop, cx);
    assert_eq!(dim(&desktop, cx, MODAL_DIM), 0.);
}

#[gpui_kit::test]
fn mod_and_map_drawers_reverse_and_release_hit_targets_while_fading(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    motion(cx, base::ReduceMotionPreference::Allow);
    for page in [Page::OnlineMods, Page::OnlineMaps] {
        desktop.update(cx, |ui, w, c| {
            ui.navigate(page, w, c);
            c.notify();
        });
        desktop.click_at(cx, "online-card", 0.02, 0.06);
        frame(&desktop, cx);
        let start = bounds(&desktop, cx, "catalog-detail").unwrap();
        advance(cx, 100);
        frame(&desktop, cx);
        assert!(bounds(&desktop, cx, "catalog-detail").unwrap().left() < start.left());
        assert!((0. ..1.).contains(&dim(&desktop, cx, DRAWER_DIM)));
        advance(cx, 100);
        frame(&desktop, cx);
        assert_eq!(dim(&desktop, cx, DRAWER_DIM), 1.);
        desktop.click_at(cx, "detail-close", 0.5, 0.5);
        frame(&desktop, cx);
        advance(cx, 50);
        frame(&desktop, cx);
        let exiting = dim(&desktop, cx, DRAWER_DIM);
        assert!(exiting > 0. && exiting < 1.);
        assert!(bounds(&desktop, cx, "detail-backdrop").is_none());
        assert!(bounds(&desktop, cx, "detail-close").is_none());
        desktop.click_at(cx, "online-install", 0.5, 0.5);
        frame(&desktop, cx);
        assert!((dim(&desktop, cx, DRAWER_DIM) - exiting).abs() < 0.01);
        desktop.update(cx, |ui, _, _| assert!(ui.detail.install));
        advance(cx, 200);
        desktop.click_at(cx, "detail-close", 0.5, 0.5);
        frame(&desktop, cx);
        advance(cx, 130);
        frame(&desktop, cx);
        assert_eq!(dim(&desktop, cx, DRAWER_DIM), 0.);
    }
}

fn page_card_alpha(desktop: &Desktop, cx: &mut TestAppContext) -> f32 {
    let mut alpha = 0.;
    desktop.update(cx, |ui, w, _| {
        let color = Hsla::from(rgb(ui.palette().card));
        alpha = w
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.bounds.left().0 > 245. && quad.bounds.top().0 > 85.)
            .filter_map(|quad| quad.background.as_solid())
            .filter(|bg| bg.alpha(1.) == color)
            .map(|bg| bg.a)
            .fold(0., f32::max);
    });
    alpha
}

#[gpui_kit::test]
fn page_fade_is_once_per_navigation_and_can_be_disabled_live(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    motion(cx, base::ReduceMotionPreference::Allow);
    desktop.update(cx, |ui, w, c| {
        ui.navigate(Page::Settings, w, c);
        c.notify();
    });
    frame(&desktop, cx);
    assert_eq!(page_card_alpha(&desktop, cx), 0.);
    advance(cx, 70);
    frame(&desktop, cx);
    let half = page_card_alpha(&desktop, cx);
    assert!(half > 0. && half < 1.);
    desktop.update(cx, |ui, w, c| {
        ui.navigate(Page::Settings, w, c);
        c.notify();
    });
    frame(&desktop, cx);
    assert_eq!(page_card_alpha(&desktop, cx), half);
    advance(cx, 70);
    frame(&desktop, cx);
    assert_eq!(page_card_alpha(&desktop, cx), 1.);
    desktop.update(cx, |ui, _, c| {
        ui.reload();
        c.notify();
    });
    frame(&desktop, cx);
    assert_eq!(page_card_alpha(&desktop, cx), 1.);

    desktop.update(cx, |ui, _, c| {
        ui.info("Reduced motion", "Open now");
        c.notify();
    });
    frame(&desktop, cx);
    advance(cx, 50);
    frame(&desktop, cx);
    assert!(dim(&desktop, cx, MODAL_DIM) < 1.);
    motion(cx, base::ReduceMotionPreference::Reduce);
    frame(&desktop, cx);
    assert_eq!(dim(&desktop, cx, MODAL_DIM), 1.);
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    frame(&desktop, cx);
    assert_eq!(dim(&desktop, cx, MODAL_DIM), 0.);
}
