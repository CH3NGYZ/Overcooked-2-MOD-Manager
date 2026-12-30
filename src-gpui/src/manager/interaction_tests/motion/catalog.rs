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
fn catalog_detail_uses_the_page_inset_on_both_tabs(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, c| {
        ui.prefs.locale = "zh-CN".into();
        ui.prefs.sort_modes = ["name".into(), "name".into()];
        let releases = json!([{
            "tag_name":"v1", "body":"### Changes\n\n- Top-level item\n  - Nested item",
            "assets":[{"name":"Kitchen.zip","download_url":"fixture"}]
        }]);
        let repo = &mut ui.data.get_mut("config").unwrap()["repositories"][0];
        repo["note"] = json!("A MOD description for the drawer.");
        repo["download_mode"] = json!("release");
        repo["asset_rules"] = json!([{"type":"exact","value":"Kitchen.zip"}]);
        repo["cached_releases"] = releases.clone();
        let map = &mut ui.data.get_mut("get_maps").unwrap()[0];
        map["note"] = json!("A map description for the drawer.");
        map["level_names"] = json!([{"name":"Snowy Kitchen","name_zh":"雪地厨房"}]);
        map["cached_releases"] = releases;
        ui.reindex(false);
        ui.reindex(true);
        c.notify();
    });
    for page in [Page::OnlineMods, Page::OnlineMaps] {
        for (width, height, zoom) in [(1280., 720., 1.), (840., 600., 1.), (840., 600., 1.5)] {
            VisualTestContext::from_window(desktop.window.into(), cx)
                .simulate_resize(size(px(width), px(height)));
            desktop.update(cx, |ui, w, c| {
                ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(zoom);
                ui.navigate(page, w, c);
                c.notify();
            });
            frame(&desktop, cx);
            let get = |cx: &mut TestAppContext, selector| {
                bounds(&desktop, cx, selector)
                    .unwrap_or_else(|| panic!("missing {selector} for {page:?}"))
            };
            let mut viewport = None;
            desktop.update(cx, |ui, _, _| viewport = Some(ui.page_scroll.bounds()));
            let heading = get(cx, "directory-::__ungrouped__");
            let page_inset = heading.left() - viewport.unwrap().left();
            assert!(
                (page_inset - px(24. * zoom)).abs() <= px(1.),
                "{page_inset:?}"
            );

            desktop.click_at(cx, "online-card", 0.1, 0.2);
            frame(&desktop, cx);
            let panel = get(cx, "catalog-detail");
            let tabs = get(cx, "detail-tabs");
            let title = get(cx, "detail-title");
            // The one-pixel pane border is separate from the page inset.
            let check_left = |child: Bounds<Pixels>| {
                assert!(
                    (child.left() - panel.left() - px(1.) - page_inset).abs() <= px(1.),
                    "{page:?} {width} {zoom}: {child:?} vs {panel:?}"
                );
                assert!(child.right() <= panel.right() - page_inset + px(1.));
            };
            check_left(tabs);
            check_left(title);
            if page == Page::OnlineMaps {
                check_left(get(cx, "detail-level-names"));
            }
            desktop.click_at(cx, "modsOnline.downloadAndInstall", 0.5, 0.5);
            frame(&desktop, cx);
            assert_eq!(get(cx, "detail-tabs"), tabs);
            let version = get(cx, "detail-version");
            let log = get(cx, "release-log");
            let log_body = get(cx, "release-log-content");
            let picker = get(cx, "detail-file");
            let action = get(cx, "detail-submit");
            for child in [version, log, picker] {
                check_left(child);
            }
            assert!((panel.right() - log.right() - page_inset).abs() <= px(1.));
            assert!((panel.right() - action.right() - page_inset).abs() <= px(1.));
            assert!(log_body.left() > log.left() && log_body.right() < panel.right());
            assert!(picker.right() < action.left() && log.bottom() < picker.top());
            assert!(panel.contains(&action.bottom_right()) && panel.right() <= px(width));
            println!(
                "{page:?} {width}x{height} @ {zoom}: inset {page_inset:?}, panel {:?}, log {:?}",
                panel.size.width, log.size.width
            );
            desktop.click_at(cx, "detail-close", 0.5, 0.5);
        }
    }
}

#[gpui_kit::test]
fn catalog_detail_clicks_queue_only_safe_stage_frames_before_drawer_work(cx: &mut TestAppContext) {
    use crate::protocol::CATALOG_DETAIL_TRACE;

    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, _| {
        let release = json!([{"tag_name":"v1","body":"Cached release notes"}]);
        ui.data.get_mut("config").unwrap()["repositories"][0]["cached_releases"] = release.clone();
        ui.data.get_mut("get_maps").unwrap()[0]["cached_releases"] = release;
        ui.reindex(false);
        ui.reindex(true);
    });
    for (page, kind) in [(Page::OnlineMods, "mod"), (Page::OnlineMaps, "map")] {
        desktop.update(cx, |ui, w, c| {
            ui.detail_diagnostics = true;
            ui.navigate(page, w, c);
        });
        frame(&desktop, cx);
        desktop.requests.try_iter().for_each(drop);

        desktop.click_at(cx, "online-card", 0.1, 0.2);
        let expand = desktop.request(CATALOG_DETAIL_TRACE);
        assert_eq!(expand.id, 0);
        assert_eq!(expand.args, json!({"kind": kind, "stage": "expand"}));
        frame(&desktop, cx);
        assert!(bounds(&desktop, cx, "catalog-detail").is_some());
        assert!(
            desktop
                .requests
                .try_iter()
                .all(|request| request.command != CATALOG_DETAIL_TRACE)
        );

        desktop.click_at(cx, "modsOnline.downloadAndInstall", 0.5, 0.5);
        let install = desktop.request(CATALOG_DETAIL_TRACE);
        assert_eq!(
            install.args,
            json!({"kind": kind, "stage": "select_install"})
        );
        frame(&desktop, cx);
        desktop.click_at(cx, "modsOnline.downloadAndInstall", 0.5, 0.5);
        frame(&desktop, cx);
        assert!(
            desktop
                .requests
                .try_iter()
                .all(|request| request.command != CATALOG_DETAIL_TRACE)
        );
        desktop.click_at(cx, "detail-close", 0.5, 0.5);
    }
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
