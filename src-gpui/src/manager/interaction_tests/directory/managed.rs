use super::*;
use crate::manager::demo::managed_catalog;
use gpui_kit::{Bounds, Pixels};

fn layout(
    desktop: &Desktop,
    cx: &mut TestAppContext,
    selectors: &[&'static str],
) -> Vec<Bounds<Pixels>> {
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    draw(&mut visual);
    selectors
        .iter()
        .map(|id| {
            visual
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"))
        })
        .collect()
}

#[gpui_kit::test]
fn management_groups_share_install_indent_and_keep_ungrouped_cards_flush(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, c| {
        ui.prefs.locale = "zh-CN".into();
        ui.prefs.sort_modes = ["name".into(), "name".into()];
        managed_catalog::populate(ui);
        let fixture =
            json!([{"id":"reference","group":"reference","name":"Reference","enabled":true}]);
        ui.data.get_mut("config").unwrap()["repositories"] = fixture.clone();
        ui.data.insert("get_maps", fixture);
        ui.reindex(false);
        ui.reindex(true);
        c.notify();
    });
    for (width, height, zoom) in [(1280., 800., 1.), (840., 600., 1.), (840., 600., 1.5)] {
        VisualTestContext::from_window(desktop.window.into(), cx)
            .simulate_resize(size(px(width), px(height)));
        desktop.update(cx, |ui, _, c| {
            ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(zoom);
            c.notify();
        });
        for (local, online, nav, groups, cards, fallback, parent, child) in [
            (
                Page::LocalMods,
                Page::OnlineMods,
                "rail-nav.modManager",
                ["directory-group:厨房工具", "directory-group:玩法调整"],
                ["managed-card-tools.dll", "managed-card-layout.dll"],
                ["directory-__ungrouped__", "managed-card-other.dll"],
                "package-row",
                "managed-member-tools.dll",
            ),
            (
                Page::LocalMaps,
                Page::OnlineMaps,
                "rail-levelSet.title",
                ["directory-::group:雪地地图", "directory-::group:夜景地图"],
                ["managed-card-winter", "managed-card-night"],
                ["directory-::__ungrouped__", "managed-card-solo"],
                "managed-card-winter",
                "managed-plugin-demo/winter/Snow.dll",
            ),
        ] {
            desktop.update(cx, |ui, w, c| ui.navigate(online, w, c));
            let reference = layout(
                &desktop,
                cx,
                &["directory-::group:reference", "catalog-card-reference"],
            );
            let indent = reference[1].left() - reference[0].left();
            assert!((indent - px(40. * zoom)).abs() <= px(1.));
            desktop.click_at(cx, nav, 0.5, 0.5);
            desktop.update(cx, |ui, _, _| assert_eq!(ui.page, local));
            let section = layout(
                &desktop,
                cx,
                &[
                    groups[0],
                    cards[0],
                    groups[1],
                    cards[1],
                    fallback[0],
                    fallback[1],
                ],
            );
            for pair in section.chunks_exact(2) {
                assert!(pair[1].top() >= pair[0].bottom());
                assert!((pair[1].right() - pair[0].right()).abs() <= px(1.));
                assert!(pair[1].right() <= px(width));
            }
            for pair in section[..4].chunks_exact(2) {
                assert!((pair[1].left() - pair[0].left() - indent).abs() <= px(1.));
            }
            assert_eq!(section[4].left(), section[5].left());

            for collapsed in [true, false] {
                desktop.click_at(cx, groups[0], 0.55, 0.5);
                let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
                draw(&mut visual);
                assert_eq!(visual.debug_bounds(cards[0]).is_none(), collapsed);
                assert!(visual.debug_bounds(cards[1]).is_some());
            }
            desktop.click_at(cx, parent, 0.45, 0.5);
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(300));
            let expanded = layout(&desktop, cx, &[cards[0], child]);
            let child_indent = expanded[1].left() - expanded[0].left();
            // The nested padding starts inside the parent's one-pixel border.
            assert!(
                (child_indent - px(1.) - indent).abs() <= px(0.5),
                "{expanded:?}"
            );
            assert!(expanded[1].right() < expanded[0].right());
            assert!(expanded[1].size.width > px(0.));
            println!(
                "{local:?} {width}x{height} @ {zoom}: heading/card widths {:?}/{:?}, same-level indent {indent:?}, catch-all 0px, child indent {child_indent:?}",
                section[0].size.width, section[1].size.width
            );
        }
    }
}

#[gpui_kit::test]
fn settings_render_native_controls_with_or_without_development_mode(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    for width in [1280., 840.] {
        VisualTestContext::from_window(desktop.window.into(), cx)
            .simulate_resize(size(px(width), px(600.)));
        desktop.click_at(cx, "rail-nav.settings", 0.5, 0.5);
        let get_native_settings = |cx: &mut TestAppContext, development| {
            desktop.update(cx, |ui, _, c| {
                ui.updates.development = development;
                c.notify();
            });
            layout(
                &desktop,
                cx,
                &[
                    "recycle_deleted_mods",
                    "hide_unidentified_mods",
                    "settings.downloadApiTimeout",
                ],
            )
        };
        assert_eq!(
            get_native_settings(cx, false),
            get_native_settings(cx, true)
        );
    }
}
