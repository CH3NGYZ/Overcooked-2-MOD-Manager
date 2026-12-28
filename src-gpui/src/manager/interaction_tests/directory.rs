use super::*;
use gpui_kit::VisualTestContext;

fn directory(cx: &mut TestAppContext) -> Desktop {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        let config = ui.data.get_mut("config").unwrap();
        config["repository_sources"] = json!([
            {"id":"official-repository-index","nickname":"Index"},
            {"id":"first","nickname":"Studio","note":"Team A","parent_id":"official-repository-index"},
            {"id":"second","nickname":"More","parent_id":"official-repository-index"},
            {"id":"last","nickname":"Kitchen","parent_id":"official-repository-index"}
        ]);
        config["available_sources"]=json!(["first","second","last"]);
        config["repositories"] = (0..67).map(|i|json!({
            "id":format!("repo-{i}"), "source_id":if i<65 {"first"} else if i==65 {"second"} else {"last"},
            "name":format!("Recipe {i}"),"enabled":true,"group":format!("Set {i}"),
            "last_error":if i==0 {"failed"} else {""}
        })).collect();
        ui.prefs.sort_modes[0]="name".into();
        ui.reindex(false);
        ui.navigate(Page::OnlineMods,w,c);
    });
    desktop
}

fn draw(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.update(|w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
}

mod managed;

#[gpui_kit::test]
fn install_catalog_groups_indent_every_card_without_moving_the_right_edge(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, _, c| {
        ui.prefs.locale = "zh-CN".into();
        ui.prefs.sort_modes = ["name".into(), "name".into()];
        let cards = (0..8)
            .map(|i| {
                json!({
                    "id": format!("tile-{i}"), "name": format!("Kitchen {i}"), "enabled": true,
                    "source_id": if i < 6 { "studio" } else { "kitchen-community" },
                    "group": if i < 4 { "snow" } else { "" }
                })
            })
            .collect::<Value>();
        let config = ui.data.get_mut("config").unwrap();
        config["repository_sources"] = json!([
            {"id":"official-repository-index","nickname":"Index"},
            {"id":"studio","nickname":"Studio","parent_id":"official-repository-index"},
            {"id":"kitchen-community","nickname":"Community"}
        ]);
        config["repositories"] = cards.clone();
        ui.refresh.map_tree.nodes = vec![
            json!({"id":"official-map-index","label":"Index"}),
            json!({"id":"studio","label":"Studio","parent_id":"official-map-index"}),
            json!({"id":"kitchen-community","label":"Community"}),
        ];
        ui.data.insert("get_maps", cards);
        ui.reindex(false);
        ui.reindex(true);
        c.notify();
    });
    let cards = [
        "catalog-card-tile-0",
        "catalog-card-tile-1",
        "catalog-card-tile-2",
        "catalog-card-tile-3",
        "catalog-card-tile-4",
        "catalog-card-tile-5",
        "catalog-card-tile-6",
        "catalog-card-tile-7",
    ];
    for (entry, page) in [
        ("nav.modInstall", Page::OnlineMods),
        ("levelSet.download", Page::OnlineMaps),
    ] {
        desktop.update(cx, |ui, w, c| ui.navigate(Page::Overview, w, c));
        desktop.click_at(cx, entry, 0.5, 0.5);
        desktop.update(cx, |ui, _, _| assert_eq!(ui.page, page));
        for (width, height, columns) in [(1280., 800., 2), (1280., 720., 2), (840., 600., 1)] {
            let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
            visual.simulate_resize(size(px(width), px(height)));
            draw(&mut visual);
            let source = visual.debug_bounds("directory-source:studio").unwrap();
            for (title, label, tiles) in [
                (
                    "directory-studio::group:snow",
                    "directory-label-studio::group:snow",
                    &cards[..4],
                ),
                (
                    "directory-studio::__ungrouped__",
                    "directory-label-studio::__ungrouped__",
                    &cards[4..6],
                ),
                (
                    "directory-source:kitchen-community",
                    "directory-label-source:kitchen-community",
                    &cards[6..],
                ),
            ] {
                let heading = visual.debug_bounds(title).unwrap();
                let label = visual.debug_bounds(label).unwrap();
                let mut first_left = None;
                let mut row_top = heading.bottom();
                let mut previous_right = heading.left();
                for (i, selector) in tiles.iter().enumerate() {
                    let card = visual.debug_bounds(selector).unwrap();
                    assert!(
                        card.left() > label.left(),
                        "{page:?} {width} {title}: {card:?} starts before {label:?}"
                    );
                    let column = i % columns;
                    if column == 0 {
                        let indent = card.left() - heading.left();
                        assert!(
                            (indent - px(40.)).abs() <= px(1.),
                            "{page:?} {width} {title}, indentation {indent:?}"
                        );
                        assert_eq!(card.left(), *first_left.get_or_insert(card.left()));
                        assert!(card.top() > row_top, "{card:?} not below {row_top:?}");
                        row_top = card.top();
                    } else {
                        assert_eq!(card.top(), row_top);
                        assert!(card.left() > previous_right);
                    }
                    assert!(card.right() <= source.right() + px(1.));
                    if column == columns - 1 {
                        assert!((source.right() - card.right()).abs() <= px(1.));
                    }
                    previous_right = card.right();
                }
            }
            let grouped_left = visual.debug_bounds("catalog-card-tile-0").unwrap().left();
            desktop.click_at(cx, "catalog-sort", 0.5, 0.5);
            let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
            draw(&mut visual);
            assert!(
                visual
                    .debug_bounds("directory-studio::group:snow")
                    .is_none()
            );
            let first = visual.debug_bounds("catalog-card-tile-0").unwrap();
            assert_eq!(first.left(), source.left());
            assert!(first.left() < grouped_left);
            let second = visual.debug_bounds("catalog-card-tile-1").unwrap();
            assert_eq!(first.top(), second.top(), "flat still has two columns");
            assert!((source.right() - second.right()).abs() <= px(1.));
            desktop.click_at(cx, "catalog-sort", 0.5, 0.5);
        }
        let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
        visual.simulate_resize(size(px(1280.), px(800.)));
        draw(&mut visual);
        let first = visual.debug_bounds("catalog-card-tile-0").unwrap();
        desktop.click_at(cx, "directory-studio::group:snow", 0.5, 0.5);
        let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
        draw(&mut visual);
        assert!(visual.debug_bounds("catalog-card-tile-0").is_none());
        assert!(visual.debug_bounds("catalog-card-tile-4").is_some());
        desktop.click_at(cx, "directory-studio::group:snow", 0.5, 0.5);
        let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
        draw(&mut visual);
        assert_eq!(visual.debug_bounds("catalog-card-tile-0"), Some(first));
    }
}

#[gpui_kit::test]
fn vertical_mouse_wheel_reaches_offscreen_source_filters_without_moving_the_catalog(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
    let desktop = directory(cx);
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    draw(&mut visual);
    let position = visual.debug_bounds("scope-source:first").unwrap().center();
    let initial = visual.debug_bounds("scope-source:last").unwrap();
    assert!(initial.left() > px(1280.));
    visual.simulate_mouse_move(position, None, Default::default());
    for _ in 0..30 {
        visual.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., -10.)),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        draw(&mut visual);
        if visual.debug_bounds("scope-source:last").unwrap().right() < px(1280.) {
            break;
        }
    }
    let last = visual.debug_bounds("scope-source:last").unwrap();
    assert!(last.right() <= px(1280.), "{last:?}");
    desktop.click_at(cx, "scope-source:last", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.catalog_scope, "source:last");
        assert_eq!(ui.page_scroll.offset().y, px(0.));
    });
}

#[gpui_kit::test]
fn inline_filters_combine_with_search_and_leave_saved_sections_alone(cx: &mut TestAppContext) {
    let desktop = directory(cx);
    desktop.click_at(cx, "directory-source:first", 0.5, 0.5);
    desktop.click_at(cx, "status-tools.refreshFailed", 0.5, 0.5);
    desktop.click_at(cx, "scope-source:first", 0.5, 0.5);
    desktop.update(cx, |ui, w, c| {
        assert!(ui.menu.is_none());
        assert_eq!(ui.filter, "tools.refreshFailed");
        assert_eq!(ui.catalog_scope, "source:first");
        assert!(ui.prefs.collapsed[ui.page.label()].contains("source:first"));
        ui.search.update(c, |s, c| s.set_value("Recipe 0", w, c));
    });
    desktop.click_at(cx, "online-card", 0.3, 0.45);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.expanded.as_deref(), Some("repo-0"));
        ui.expand_package(None);
    });
    desktop.click_at(cx, "status-tools.refreshFailed", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.filter.is_empty());
        assert_eq!(ui.catalog_scope, "source:first");
    });
    desktop.click_at(cx, "clear-filters", 0.5, 0.5);
    desktop.update(cx, |ui, _, c| {
        assert!(ui.catalog_scope.is_empty());
        assert!(ui.search.read(c).value().is_empty());
        assert!(ui.prefs.collapsed[ui.page.label()].contains("source:first"));
    });
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    draw(&mut visual);
    assert!(
        visual
            .debug_bounds("directory-first::group:set 0")
            .is_none()
    );
}

#[gpui_kit::test]
fn filtering_an_installed_list_hides_global_bulk_actions(cx: &mut TestAppContext) {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    for page in [Page::LocalMods, Page::LocalMaps] {
        desktop.update(cx, |ui, w, c| ui.navigate(page, w, c));
        desktop.click_at(cx, "status-common.state.enabled", 0.5, 0.5);
        let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
        draw(&mut visual);
        assert!(visual.debug_bounds("bulk-enable").is_none());
        assert!(visual.debug_bounds("bulk-disable").is_none());
        desktop.click_at(cx, "status-common.state.enabled", 0.5, 0.5);
        let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
        draw(&mut visual);
        assert!(visual.debug_bounds("bulk-enable").is_some());
        assert!(visual.debug_bounds("bulk-disable").is_some());
    }
}

#[gpui_kit::test]
fn name_sort_separates_sources_and_groups_and_compacts_folded_branches(cx: &mut TestAppContext) {
    let desktop = directory(cx);
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    draw(&mut visual);
    assert!(
        visual
            .debug_bounds("directory-source:official-repository-index")
            .is_none()
    );
    let first = visual.debug_bounds("directory-source:first").unwrap();
    let group = visual.debug_bounds("directory-first::group:set 0").unwrap();
    assert!(group.top() >= first.bottom() && group.left() > first.left());
    desktop.click_at(cx, "directory-source:first", 0.68, 0.5);
    desktop.click_at(cx, "directory-source:second", 0.68, 0.5);
    let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
    draw(&mut visual);
    assert!(
        visual
            .debug_bounds("directory-first::group:set 0")
            .is_none()
    );
    let first = visual.debug_bounds("directory-source:first").unwrap();
    let next = visual.debug_bounds("directory-source:second").unwrap();
    let last = visual.debug_bounds("directory-source:last").unwrap();
    assert!(next.top() >= first.bottom() && next.top() - first.bottom() < px(18.));
    assert_eq!(next.top() - first.bottom(), last.top() - next.bottom());
    desktop.click_at(cx, "refresh-source", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        let folded = &ui.prefs.collapsed[ui.page.label()];
        assert!(folded.contains("source:first") && folded.contains("source:second"));
        assert!(!folded.contains("source:last"));
    });
}
