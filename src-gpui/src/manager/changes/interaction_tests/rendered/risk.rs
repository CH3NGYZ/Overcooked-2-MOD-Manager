use super::*;
use crate::manager::demo::change_preview;
use gpui_kit::size;

#[gpui_kit::test]
fn mixed_prepared_risks_stay_visible_at_the_minimum_while_evidence_scrolls(
    cx: &mut TestAppContext,
) {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    desktop.requests.try_iter().for_each(drop);
    let minimum = crate::window_sizes(size(px(1920.), px(1080.))).0;
    let mut visual = frame(&desktop, cx);
    visual.simulate_resize(minimum);
    visual.update(|w, _| assert_eq!(w.viewport_size(), minimum));
    desktop.update(cx, |ui, _, _| {
        ui.import_source(true, "local", "Long-Snow.zip".into())
    });
    for command in [
        "stage_map_source",
        "plan_mod_changes",
        "prepare_mod_changes",
    ] {
        let request = desktop.request(command);
        let fixture = change_preview::reply(command, &request.args)
            .expect("same fixture as the Windows captures");
        quiet(&desktop);
        reply(&desktop, cx, request, Ok(fixture));
    }
    modal(&desktop, cx, Phase::Reviewing);
    action(
        &desktop,
        cx,
        "modChanges.transactionRecovery.confirmConflict",
    );
    quiet(&desktop);

    let mut visual = frame(&desktop, cx);
    let mut scroll = None;
    desktop.update(cx, |ui, _, _| scroll = ui.preview_modal_scroll());
    let scroll = scroll.unwrap();
    assert_eq!(scroll.offset().y, px(0.));
    assert!(visual.debug_bounds("change-resources").is_none());
    click(&desktop, cx, RESOURCES);
    draw(&mut visual);
    let body = scroll.bounds();
    assert!(scroll.max_offset().y > px(64.));

    let panel = visual.debug_bounds("modal-panel").unwrap();
    let header = visual.debug_bounds("change-phase").unwrap();
    let summary = visual.debug_bounds("change-risk-summary").unwrap();
    let projects = visual.debug_bounds("change-summary").unwrap();
    let button = visual.debug_bounds(APPLY).unwrap();
    assert!(panel.top() <= header.top() && header.bottom() <= summary.top());
    assert!(
        summary.bottom() <= body.top()
            && body.top() <= projects.top()
            && projects.bottom() <= body.bottom()
    );
    assert!(body.bottom() <= button.top() && button.bottom() <= panel.bottom());
    assert!(panel.bottom() <= minimum.height);

    let facts = [
        "change-risk: Files to overwrite: 16",
        "change-risk: Without backup: 1. Local changes may be lost.",
        "change-risk: Previous transactions’ recovery paths are affected. Separate approval is required.",
    ];
    let fact_bounds = facts.map(|selector| {
        let line = visual.debug_bounds(selector).expect(selector);
        assert!(summary.top() <= line.top() && line.bottom() <= summary.bottom());
        assert!(summary.left() <= line.left() && line.right() <= summary.right());
        line
    });

    let paths = ["change-resource-path-42", "change-resource-path-43"];
    let path_bounds = paths.map(|selector| {
        let path = visual.debug_bounds(selector).expect(selector);
        assert!(
            path.top() > body.bottom(),
            "the fixture must conceal the long paths until scrolling"
        );
        assert!(body.left() <= path.left() && path.right() <= body.right());
        path
    });

    let distance = path_bounds[1].bottom() - body.bottom() + px(72.);
    wheel(&mut visual, body.center(), -f32::from(distance));
    assert!(scroll.offset().y < px(0.));
    assert_eq!(visual.debug_bounds("change-risk-summary"), Some(summary));
    assert_eq!(visual.debug_bounds(APPLY), Some(button));
    for (selector, bounds) in facts.into_iter().zip(fact_bounds) {
        assert_eq!(visual.debug_bounds(selector), Some(bounds));
    }
    for selector in paths {
        let visible = visual.debug_bounds(selector).unwrap();
        assert!(
            visible.top() >= body.top() && visible.bottom() <= body.bottom(),
            "{selector}: {visible:?}, scroll body: {body:?}"
        );
    }

    apply(
        &desktop,
        cx,
        json!({"plan_id":"long-plan","recovery_approval":"fixture-long-snow-current-proof"}),
    );
}
