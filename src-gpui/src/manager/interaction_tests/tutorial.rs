use super::*;
use gpui_kit::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, VisualTestContext, point};

fn show(desktop: &Desktop, cx: &mut TestAppContext, step: usize) {
    desktop.update(cx, |ui, w, c| {
        ui.tutorial(None, step, w, c);
        c.notify();
    });
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    visual.run_until_parked();
    visual.update(|w, c| {
        for _ in 0..3 {
            w.refresh();
            w.draw(c).clear(c);
            w.simulate_next_frame(c);
        }
    });
}

#[gpui_kit::test]
fn tutorial_follows_every_example_target_including_scrolled_controls(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    for (zoom, locale) in [(1.0, "zh-CN"), (2., "en")] {
        desktop.update(cx, |ui, w, c| {
            ui.finish_tutorial(w, c);
            ui.prefs.locale = locale.into();
            ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(zoom);
            ui.page = Page::Tools;
        });
        let mut missing = vec![];
        for (step, id) in utilities::all_steps().enumerate() {
            show(&desktop, cx, step);
            let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
            let card = visual
                .debug_bounds("tutorial-card")
                .unwrap_or_else(|| panic!("missing card {id}"));
            let next = visual.debug_bounds("tutorial-next").unwrap();
            assert!(
                card.left() >= px(10.)
                    && card.right() <= px(1270.)
                    && card.top() >= px(10.)
                    && card.bottom() <= px(710.),
                "{id}: {card:?}"
            );
            assert!(card.contains(&next.center()), "{id} {card:?} {next:?}");
            desktop.update(cx, |ui, w, c| {
                let guide = ui.onboarding.guide.as_ref().unwrap();
                assert!(guide.focus.is_focused(w), "{id}");
                let bounds = guide.target.bounds.get();
                if id == "intro" {
                    assert!(bounds.is_none());
                } else if let Some(r) = bounds {
                    assert!(
                        r.size.width > px(8.) && r.size.height > px(8.),
                        "{id} {r:?}"
                    );
                    if id == "diychef-more" {
                        let anchor = guide.target.menu_anchor.get().expect("ellipsis button");
                        assert!(
                            (anchor.left() - r.left()).abs() < px(4.) || r.right() > px(1268.),
                            "{anchor:?} {r:?}"
                        );
                        assert!(
                            r.top() >= anchor.bottom() || r.bottom() <= anchor.top(),
                            "{anchor:?} {r:?}"
                        );
                    }
                    if id == "settings-data-sources" && zoom == 1.0 {
                        assert!(
                            r.bottom() < px(715.) && r.size.height > px(200.),
                            "clipped settings {r:?}"
                        );
                    }
                    if id == "sidebar" {
                        assert!(
                            card.left() > r.right()
                                && (card.center().y - r.center().y).abs() < px(2.)
                        );
                        assert_eq!(
                            ui.onboarding.example.as_ref().unwrap().read(c).page,
                            Page::Tools
                        );
                    }
                    assert_eq!(ui.page, Page::Tools);
                } else {
                    missing.push(id);
                }
            });
        }
        assert!(
            missing.is_empty(),
            "Missing visible highlights at zoom {zoom}: {missing:?}"
        );
    }
}

#[gpui_kit::test]
fn tutorial_shield_handles_backdrop_keyboard_wheel_and_exit(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    show(&desktop, cx, 0);
    let expect = |cx: &mut TestAppContext, id: &str| {
        desktop.update(cx, |ui, _, _| {
            assert_eq!(ui.onboarding.guide.as_ref().unwrap().target.id, id);
        });
    };
    desktop.click_at(cx, "tutorial-next", 0.65, 0.65);
    expect(cx, "sidebar");
    desktop.click_at(cx, "tutorial-card", 0.1, 0.42);
    expect(cx, "sidebar");
    desktop.click_at(cx, "tutorial-prev", 0.42, 0.5);
    expect(cx, "intro");
    cx.simulate_keystrokes(desktop.window.into(), "right");
    expect(cx, "sidebar");
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    let position = point(px(28.), px(182.));
    visual.simulate_mouse_move(position, None, Default::default());
    visual.simulate_click(position, Default::default());
    visual.run_until_parked();
    expect(cx, "titlebar-game");
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    let position = point(px(790.), px(430.));
    visual.simulate_mouse_move(position, None, Default::default());
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-56.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    visual.run_until_parked();
    expect(cx, "titlebar-zoom");
    cx.simulate_keystrokes(desktop.window.into(), "left");
    expect(cx, "titlebar-game");
    cx.simulate_keystrokes(desktop.window.into(), "escape");
    desktop.update(cx, |ui, _, _| {
        assert!(
            ui.onboarding.guide.is_none() && ui.onboarding.example.is_none() && ui.dialog.is_none()
        );
        assert_eq!(ui.page, Page::Overview);
    });
    assert!(
        desktop
            .requests
            .try_iter()
            .all(|req| req.command == "save_settings")
    );
}
