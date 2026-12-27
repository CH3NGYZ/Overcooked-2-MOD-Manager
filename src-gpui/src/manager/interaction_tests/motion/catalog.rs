use super::*;
use gpui_kit::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};

fn wheel(
    desktop: &Desktop,
    cx: &mut TestAppContext,
    position: gpui_kit::Point<Pixels>,
    delta: f32,
) {
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    visual.simulate_mouse_move(position, None, Default::default());
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    frame(desktop, cx);
}

const DRAWER_LAYOUT: [&str; 4] = [
    "dependency-table",
    "release-log",
    "release-log-content",
    "detail-footer",
];

fn layout(desktop: &Desktop, cx: &mut TestAppContext) -> [Bounds<Pixels>; 4] {
    DRAWER_LAYOUT.map(|id| bounds(desktop, cx, id).unwrap_or_else(|| panic!("missing {id}")))
}

fn log_rules_painted(desktop: &Desktop, cx: &mut TestAppContext, clip: Bounds<Pixels>) -> usize {
    let mut count = 0;
    desktop.update(cx, |_, w, _| {
        let clip = clip.scale(w.scale_factor());
        count = w
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                // The inset Markdown rule is visible only inside the log viewport.
                let mask = quad.content_mask.bounds;
                quad.bounds.size.width.0 > clip.size.width.0 * 0.6
                    && quad.bounds.size.height.0 <= 3.
                    && mask.top().0 >= clip.top().0 - 1.
                    && mask.bottom().0 <= clip.bottom().0 + 1.
                    && quad.bounds.top().0 < mask.bottom().0
                    && quad.bounds.bottom().0 > mask.top().0
            })
            .count();
    });
    count
}

#[gpui_kit::test]
fn scrolled_release_keeps_rules_log_clip_and_footer_on_the_first_and_middle_exit_frames(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    motion(cx, base::ReduceMotionPreference::Allow);
    desktop.update(cx, |ui, w, c| {
        let maps = ui.data.get_mut("get_maps").unwrap().as_array_mut().unwrap();
        maps[0]["relations"] = (0..36).map(|i| json!({"kind":"requires","filename":format!("plugin{i}.dll"),"location":"BepInEx/plugins"})).collect();
        maps[0]["cached_releases"] = json!([{"tag_name":"v1","assets":[{"name":"Snow.zip","download_url":"fixture"}],
            "body":(0..70).map(|i| format!("Paragraph {i}\n\n---\n\n")).collect::<String>()}]);
        ui.reindex(true);
        ui.navigate(Page::OnlineMaps, w, c);
        ui.open_detail("map", true);
        c.notify();
    });
    frame(&desktop, cx);
    advance(cx, 200);
    frame(&desktop, cx);
    let original = layout(&desktop, cx);
    wheel(&desktop, cx, original[1].center(), -460.);
    wheel(
        &desktop,
        cx,
        point(original[1].center().x, original[1].top() - px(48.)),
        -120.,
    );
    let laid_out = layout(&desktop, cx);
    assert!(laid_out[0].top() < original[0].top());
    assert!(laid_out[2].top() < original[2].top());
    assert_eq!(laid_out[3], original[3]);
    let rules = log_rules_painted(&desktop, cx, laid_out[1]);
    assert!(rules > 0, "fixture must paint masked Markdown rules");

    desktop.click_at(cx, "detail-close", 0.5, 0.5);
    frame(&desktop, cx);
    assert_eq!(layout(&desktop, cx), laid_out);
    assert_eq!(log_rules_painted(&desktop, cx, laid_out[1]), rules);
    for target in [
        "detail-backdrop",
        "detail-close",
        "detail-version",
        "detail-file",
        "detail-submit",
    ] {
        assert!(
            bounds(&desktop, cx, target).is_none(),
            "retired {target} still mounted"
        );
    }
    advance(cx, 50);
    frame(&desktop, cx);
    let exiting = layout(&desktop, cx);
    let travel = exiting[1].left() - laid_out[1].left();
    assert!(px(0.) < travel && travel < px(14.));
    for (before, after) in laid_out.into_iter().zip(exiting) {
        assert_eq!(after.size, before.size);
        assert_eq!(after.top(), before.top());
        assert!((after.left() - before.left() - travel).abs() < px(0.01));
    }
    assert_eq!(log_rules_painted(&desktop, cx, exiting[1]), rules);
    let release_alpha = dim(&desktop, cx, DRAWER_DIM);
    desktop.click_at(cx, "online-install", 0.5, 0.5);
    frame(&desktop, cx);
    assert_eq!(layout(&desktop, cx), exiting);
    assert!((dim(&desktop, cx, DRAWER_DIM) - release_alpha).abs() < 0.01);

    advance(cx, 200);
    frame(&desktop, cx);
    desktop.click_at(cx, "detail-close", 0.5, 0.5);
    frame(&desktop, cx);
    advance(cx, 50);
    frame(&desktop, cx);
    desktop.update(cx, |ui, _, c| {
        ui.data
            .get_mut("get_maps")
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"another", "name":"Another kitchen", "note":"No release notes"}));
        ui.reindex(true);
        ui.open_detail("another", false);
        c.notify();
    });
    frame(&desktop, cx);
    assert!(bounds(&desktop, cx, "release-log").is_none());
    advance(cx, 200);
    frame(&desktop, cx);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.expanded.as_deref(), Some("another"))
    });
    assert!(bounds(&desktop, cx, "catalog-detail").is_some());
    desktop.click_at(cx, "detail-close", 0.5, 0.5);
    frame(&desktop, cx);
    advance(cx, 130);
    frame(&desktop, cx);
    assert_eq!(dim(&desktop, cx, DRAWER_DIM), 0.);

    motion(cx, base::ReduceMotionPreference::Reduce);
    desktop.update(cx, |ui, _, c| {
        ui.open_detail("map", true);
        c.notify();
    });
    frame(&desktop, cx);
    assert_eq!(dim(&desktop, cx, DRAWER_DIM), 1.);
    desktop.click_at(cx, "detail-close", 0.5, 0.5);
    frame(&desktop, cx);
    assert!(
        DRAWER_LAYOUT
            .into_iter()
            .all(|id| bounds(&desktop, cx, id).is_none())
    );
    assert_eq!(dim(&desktop, cx, DRAWER_DIM), 0.);
}

#[gpui_kit::test]
fn switching_drawer_tabs_fades_the_body_without_replaying_the_tabs_or_footer(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    motion(cx, base::ReduceMotionPreference::Allow);
    desktop.update(cx, |ui, w, c| {
        ui.data.get_mut("get_maps").unwrap()[0]["cached_releases"] = json!([
            {"tag_name":"v1", "body":"First paragraph", "assets":[{"name":"Snow.zip","download_url":"fixture"}]}
        ]);
        ui.reindex(true);
        ui.navigate(Page::OnlineMaps, w, c);
        ui.open_detail("map", false);
        c.notify();
    });
    frame(&desktop, cx);
    advance(cx, 200);
    frame(&desktop, cx);
    let header = bounds(&desktop, cx, "detail-tabs");
    desktop.click_at(cx, "modsOnline.downloadAndInstall", 0.5, 0.5);
    frame(&desktop, cx);
    let footer = bounds(&desktop, cx, "detail-submit");
    assert!(footer.is_some());
    let alpha = |cx: &mut TestAppContext| {
        alpha_at(&desktop, cx, "release-log", |ui| {
            Hsla::from(rgb(ui.palette().body))
        })
    };
    let start = alpha(cx);
    assert!((0.75..0.85).contains(&start), "{start}");
    advance(cx, 70);
    frame(&desktop, cx);
    assert!((start..1.).contains(&alpha(cx)));
    assert_eq!(bounds(&desktop, cx, "detail-tabs"), header);
    assert_eq!(bounds(&desktop, cx, "detail-submit"), footer);
    advance(cx, 70);
    frame(&desktop, cx);
    assert_eq!(alpha(cx), 1.);
    desktop.click_at(cx, "tools.details", 0.5, 0.5);
    assert_eq!(bounds(&desktop, cx, "detail-tabs"), header);
    motion(cx, base::ReduceMotionPreference::Reduce);
    desktop.click_at(cx, "modsOnline.downloadAndInstall", 0.5, 0.5);
    frame(&desktop, cx);
    assert_eq!(alpha(cx), 1.);
}
