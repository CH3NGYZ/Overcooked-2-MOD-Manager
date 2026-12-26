use super::{DialogKind, Message, Page, json};
use crate::manager::interaction_tests::Desktop;
use gpui_kit::TestAppContext;

fn fixture(cx: &mut TestAppContext, page: Page) -> Desktop {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui,w,c| {
        ui.data.insert("config",json!({
            "repository_sources":[{"id":"custom","nickname":"Test","nickname_i18n":{"zh-CN":"测试","en":"Test"},"url":"https://example.invalid/test.toml"}],
            "developer":{"enabled":true, "sources":[
                {"id":"dev-mod","kind":"mod","url":"https://example.invalid/mod.toml","enabled":true,"name":"Test Mod"},
                {"id":"dev-map","kind":"local","name":"Map","url":"http://127.0.0.1:8080/map.toml","asset_base":"http://127.0.0.1:8080/","enabled":true}
            ]}
        }));
        ui.navigate(page,w,c);
    });
    while desktop.requests.try_recv().is_ok() {}
    desktop
}

#[gpui_kit::test]
fn source_editor_preserves_translations_and_rejected_edits(cx: &mut TestAppContext) {
    let desktop = fixture(cx, Page::Sources);
    desktop.click_at(cx, "source-row-custom", 0.02, 0.8);
    desktop.update(cx, |ui, w, c| {
        let input = &ui.dialog.as_ref().unwrap().fields[0].1;
        input.update(c, |state, c| state.replace_all("New", w, c));
    });
    desktop.click_at(cx, "dialog-action-0", 0.2, 0.65);
    let request = desktop.request("save_repository_source");
    assert_eq!(
        request.args["nickname_i18n"],
        json!({"en":"New","zh-CN":"测试"})
    );
    desktop.update(cx, |ui, w, c| {
        assert!(!ui.can_dismiss());
        ui.receive(
            Message::Reply {
                id: request.id,
                result: Err("source.addressExists".into()),
            },
            w,
            c,
        );
        let editor = ui.dialog.as_ref().unwrap();
        assert_eq!(editor.fields[0].1.read(c).value().as_str(), "New");
        assert_eq!(editor.body, ui.tr("source.addressExists"));
        assert!(ui.can_dismiss());
    });
}

#[gpui_kit::test]
fn developer_sources_refresh_through_their_respective_hosts(cx: &mut TestAppContext) {
    let desktop = fixture(cx, Page::Sources);
    desktop.click_at(cx, "refresh-dev-mod", 0.5, 0.5);
    let mods = desktop.request("native_refresh_sources");
    assert_eq!(mods.args["source_id"], "dev-mod");
    desktop.click_at(cx, "refresh-dev-map", 0.5, 0.5);
    assert_eq!(
        desktop.request("refresh_developer_source").args["id"],
        "dev-map"
    );
    desktop.click_at(cx, "source-switch-dev-map", 0.5, 0.5);
    let toggle = desktop.request("change_developer_source");
    assert_eq!(toggle.args["source"]["enabled"], false);
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_none()));
}

#[gpui_kit::test]
fn connection_test_is_optional_and_never_replaces_a_different_source_draft(
    cx: &mut TestAppContext,
) {
    let desktop = fixture(cx, Page::OnlineMaps);
    desktop.click_at(cx, "developer-sources", 0.5, 0.5);
    desktop.click_at(cx, "source-edit-dev-map", 0.42, 0.35);
    desktop.click_at(cx, "dialog-action-0", 0.5, 0.5);
    let first = desktop.request("probe_developer_source");
    desktop.update(cx, |ui, w, c| {
        let input = &ui.dialog.as_ref().unwrap().fields[1].1;
        input.update(c, |state, c| {
            state.replace_all("http://127.0.0.1:8080/new.toml", w, c)
        });
    });
    desktop.click_at(cx, "dialog-action-0", 0.5, 0.5);
    desktop.answer(
        cx,
        "probe_developer_source",
        json!({"count":2,"name":"Latest","latest":"2.0"}),
    );
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: first.id,
                result: Ok(json!({"count":3,"name":"Old"})),
            },
            w,
            c,
        );
        assert!(ui.dialog.as_ref().unwrap().body.contains("Latest"));
    });
    desktop.click_at(cx, "dialog-cancel", 0.4, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.dialog.as_ref().unwrap().kind == DialogKind::DeveloperSources(true))
    });
    desktop.click_at(cx, "source-edit-dev-map", 0.05, 0.1);
    desktop.click_at(cx, "dialog-action-1", 0.5, 0.5);
    let save = desktop.request("change_developer_source");
    assert_eq!(save.args["source"]["id"], "dev-map");
    assert_eq!(save.args["source"]["url"], "http://127.0.0.1:8080/map.toml");
}

#[gpui_kit::test]
fn a_saved_mod_source_refreshes_even_when_the_startup_pass_is_busy(cx: &mut TestAppContext) {
    let desktop = fixture(cx, Page::Sources);
    desktop.update(cx, |ui, _, _| {
        ui.refresh_sources(false);
        ui.refresh_developer_mod("dev-mod".into());
    });
    let first = desktop.request("native_refresh_sources");
    assert!(desktop.requests.try_recv().is_err());
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: first.id,
                result: Err("offline".into()),
            },
            w,
            c,
        );
    });
    desktop.request("native_catalog");
    assert_eq!(
        desktop.request("native_refresh_sources").args["source_id"],
        "dev-mod"
    );
}
