use crate::manager::{interaction_tests::Desktop, json};
use gpui_kit::TestAppContext;

fn fixture(cx: &mut TestAppContext) -> Desktop {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.levels(json!({"dir_name":"winter","enabled":true}), w, c)
    });
    desktop.answer(
        cx,
        "get_level_set_preview",
        json!([
            {"name":"Soup Kitchen","scene_name":"Broth","recipe_count":1,"active_recipe_count":1,
             "dependencies":["a","b","c","d","e"]},
            {"name":"Market","scene_name":"Square"}
        ]),
    );
    desktop.answer(cx, "get_level_preview_detail", json!({}));
    desktop.answer(
        cx,
        "get_level_preview_detail",
        json!({"recipes":[{
            "name":"Soup","resolved":true,"active":true,"score":30,
            "tiles":[{"pictures":[{"name":"Soup"}],"children":[0,1,999]},
                     {"pictures":[{"name":"Tomato"}],"modifiers":[{"name":"Chop"}],"children":[0]}]
        }]}),
    );
    desktop
}

#[gpui_kit::test]
fn recipe_padding_opens_a_nested_dialog_and_closing_keeps_the_current_level(
    cx: &mut TestAppContext,
) {
    let desktop = fixture(cx);
    desktop.click_at(cx, "recipe-0", 0.03, 0.08);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.preview.as_ref().unwrap().recipe, Some(0))
    });
    desktop.click_at(cx, "preview-detail", 0.3, 0.45);
    desktop.click_at(cx, "preview-detail-close", 0.35, 0.35);
    desktop.update(cx, |ui, _, _| {
        let preview = ui.preview.as_ref().unwrap();
        assert_eq!(preview.selected, 0);
        assert_eq!(preview.recipe, None);
    });
    desktop.click_at(cx, "recipe-0", 0.93, 0.9);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.preview.as_ref().unwrap().recipe, Some(0));
        ui.close_preview();
        assert!(ui.preview.is_some());
    });
    desktop.click_at(cx, "level-close", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| assert!(ui.preview.is_none()));
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn the_whole_bundle_row_toggles_and_switching_levels_resets_the_expansion(cx: &mut TestAppContext) {
    let desktop = fixture(cx);
    desktop.click_at(cx, "preview-bundles", 0.03, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.preview.as_ref().unwrap().bundles_expanded)
    });
    desktop.click_at(cx, "level-choice-1", 0.94, 0.75);
    desktop.update(cx, |ui, _, _| {
        let preview = ui.preview.as_ref().unwrap();
        assert_eq!(preview.selected, 1);
        assert!(!preview.bundles_expanded);
    });
    assert_eq!(desktop.request("get_level_preview_detail").args["index"], 1);
}
