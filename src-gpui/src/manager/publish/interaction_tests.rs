//! No credentials, filesystem, or repository access. Only the mock host sees
//! write requests, and only after an explicit confirmation from the test.
use super::{Message, Page, Value, editor::Mode, json};
use crate::manager::interaction_tests::Desktop;
use gpui_kit::TestAppContext;

fn inspection() -> Value {
    json!({"set_count":1,"level_set_name":"Snow","level_set_name_zh":"雪地","author":"Kitchen",
        "info_version":"2.1-fix","mapset_version":"1","file_size":128,"level_names":[]})
}

fn start_upload(cx: &mut TestAppContext) -> Desktop {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, w, c| {
        ui.page = Page::Publish;
        ui.publish.repo = json!({"owner":"fixture","name":"example","push":true});
        ui.publish.zip = "snow.zip".into();
        ui.publish.inspection = inspection();
        ui.edit_release(
            json!({"id":"11","tag":"Snow","metadata":{"level_set_name":"Snow",
            "level_set_name_zh":"雪地","author":"Kitchen"},"assets":[]}),
            Mode::Upload,
            w,
            c,
        );
        ui.submit_draft(true);
        assert!(ui.dialog.is_some());
    });
    assert!(desktop.requests.try_recv().is_err());
    desktop
}

#[gpui_kit::test]
fn confirmation_rechecks_the_zip_and_rejects_a_changed_source(cx: &mut TestAppContext) {
    let desktop = start_upload(cx);
    desktop.choose(cx, "common.action.ok");
    let mut zip = inspection();
    zip["file_size"] = json!(144);
    desktop.answer(cx, "inspect_publish_zip", zip);
    desktop.update(cx, |ui, _, _| {
        assert!(ui.error);
        assert!(ui.publish.draft.is_some());
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn switching_repositories_during_inspection_cannot_redirect_an_upload(cx: &mut TestAppContext) {
    let desktop = start_upload(cx);
    desktop.choose(cx, "common.action.ok");
    desktop.update(cx, |ui, _, _| ui.publish.repo["name"] = json!("other"));
    desktop.answer(cx, "inspect_publish_zip", inspection());
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn upload_saves_metadata_first_and_reloads_after_attachment_failure(cx: &mut TestAppContext) {
    let desktop = start_upload(cx);
    desktop.choose(cx, "common.action.ok");
    desktop.answer(cx, "inspect_publish_zip", inspection());
    let save = desktop.request("save_publish_release");
    let request = &save.args["request"];
    assert_eq!(
        request["metadata"]["asset_versions"][0]["mapset_version"],
        "2.1-fix"
    );
    assert_eq!(request["release_id"], "11");
    assert!(desktop.requests.try_recv().is_err());
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: save.id,
                result: Ok(json!({"id":"11","tag":"Snow"})),
            },
            w,
            c,
        )
    });
    let upload = desktop.request("upload_publish_asset");
    assert_eq!(upload.args["request"]["path"], "snow.zip");
    assert_eq!(upload.args["request"]["repository"], "example");
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: upload.id,
                result: Err("mapPublish.denied".into()),
            },
            w,
            c,
        );
        assert!(ui.error);
        assert_eq!(ui.publish.zip, "snow.zip");
        assert!(ui.publish.draft.is_none());
    });
    desktop.request("list_publish_releases");
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn leaving_a_dirty_editor_only_discards_on_confirmation(cx: &mut TestAppContext) {
    let desktop = start_upload(cx);
    desktop.update(cx, |ui, w, c| {
        ui.dismiss(w, c);
        ui.publish.draft.as_mut().unwrap().dirty = true;
        ui.navigate(Page::Overview, w, c);
        assert_eq!(ui.page, Page::Publish);
        ui.dismiss(w, c);
        assert!(ui.draft_dirty());
        ui.navigate(Page::Overview, w, c);
    });
    desktop.choose(cx, "common.action.ok");
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.page, Page::Overview);
        assert!(!ui.draft_dirty());
    });
    assert!(desktop.requests.try_recv().is_err());
}

fn publish_desktop(cx: &mut TestAppContext) -> Desktop {
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    desktop.requests.try_iter().for_each(drop);
    desktop.update(cx, |ui, _, _| ui.page = Page::Publish);
    desktop
}

#[gpui_kit::test]
fn switching_provider_persists_only_the_selection_and_drops_late_session_results(
    cx: &mut TestAppContext,
) {
    let desktop = publish_desktop(cx);
    desktop.update(cx, |ui, _, _| ui.load_publisher());
    let github = desktop.request("check_publish_session");
    assert_eq!(github.args["provider"], "github");
    desktop.update(cx, |ui, _, _| ui.switch_publish_provider("gitcode"));
    let saved = desktop.request("native_preferences");
    assert_eq!(saved.args["save"]["publish_provider"], "gitcode");
    assert!(saved.args["save"].get("authorization").is_none());
    desktop.answer(
        cx,
        "check_publish_session",
        json!({"auth":{"authenticated":false,"login":""}}),
    );
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: github.id,
                result: Ok(json!({"auth":{"authenticated":true,"login":"other"}})),
            },
            w,
            c,
        );
        assert_eq!(ui.publish.provider(), "gitcode");
        assert_eq!(ui.publish.auth["authenticated"], false);
        assert!(ui.publish.repos.is_empty());
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn direct_login_replaces_the_install_listener_and_reopen_uses_only_the_current_link(
    cx: &mut TestAppContext,
) {
    let desktop = publish_desktop(cx);
    desktop.update(cx, |ui, _, _| ui.login(false));
    desktop.answer(cx, "cancel_publish_authorization", Value::Null);
    let auth = desktop.request("start_publish_authorization");
    assert_eq!(auth.args["force_authorize"], false);
    let url = "https://example.invalid/authorize";
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: auth.id,
                result: Ok(json!({"mode":"install","authorize_url":url})),
            },
            w,
            c,
        );
        ui.reopen_authorization();
        ui.login(true);
        ui.reopen_authorization();
    });
    assert_eq!(desktop.request("open_release_page").args["url"], url);
    desktop.answer(cx, "cancel_publish_authorization", Value::Null);
    let fallback = desktop.request("start_publish_authorization");
    assert_eq!(fallback.args["force_authorize"], true);
    desktop.update(cx, |ui, w, c| {
        ui.navigate(Page::Overview, w, c);
        ui.receive(
            Message::Reply {
                id: fallback.id,
                result: Ok(json!({"mode":"authorize","authorize_url":url})),
            },
            w,
            c,
        );
        assert!(ui.publish.authorization.is_null());
        ui.reopen_authorization();
    });
    desktop.request("cancel_publish_authorization");
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn publish_selection_tracks_live_push_access_and_searches_repository_names(
    cx: &mut TestAppContext,
) {
    let desktop = publish_desktop(cx);
    let first = json!({"owner":"demo","name":"snow","full_name":"demo/snow","push":true});
    let second = json!({"owner":"demo","name":"arch","full_name":"demo/arch","push":true});
    let denied = json!({"owner":"view","name":"only","full_name":"view/only","push":false});
    let chinese = json!({"owner":"demo","name":"雪地","full_name":"demo/雪地","push":true});
    let list = json!({"installations":1,"repositories":[denied,first,second,chinese]});
    desktop.update(cx, |ui, _, _| {
        ui.adopt_publish_repositories(&list);
        assert_eq!(ui.publish.repo, first);
        assert_eq!(
            ui.publish
                .filtered_repositories("  DEMO/AR ")
                .collect::<Vec<_>>(),
            [&second]
        );
        assert_eq!(ui.publish.filtered_repositories("view").count(), 0);
        assert_eq!(
            ui.publish.filtered_repositories("DEMO/雪").next(),
            Some(&chinese)
        );
        ui.select_publish_repository(&second);
        ui.adopt_publish_repositories(&list);
        assert_eq!(ui.publish.repo, second);
        ui.adopt_publish_repositories(&json!({"installations":1,"repositories":[first]}));
        ui.select_publish_repository(&second);
        assert_eq!(ui.publish.repo, first);
    });
    for name in ["snow", "arch", "arch", "snow"] {
        assert_eq!(
            desktop.request("list_publish_releases").args["repository"],
            name
        );
    }
    desktop.update(cx, |ui, _, _| {
        ui.adopt_publish_repositories(&json!({"installations":0,"repositories":[]}));
        assert!(ui.publish.needs_install);
        assert!(ui.publish.repo.is_null());
    });
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn reauthorization_keeps_the_original_draft_even_if_only_another_repo_is_writable(
    cx: &mut TestAppContext,
) {
    let desktop = start_upload(cx);
    desktop.choose(cx, "common.action.ok");
    desktop.answer(cx, "inspect_publish_zip", inspection());
    let save = desktop.request("save_publish_release");
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Reply {
                id: save.id,
                result: Err("mapPublish.missingPermission?permission=contents%3Dwrite".into()),
            },
            w,
            c,
        );
        assert!(ui.publish.issue.is_some());
        ui.adopt_publish_repositories(&json!({
            "installations":1,"repositories":[
                {"owner":"other","name":"maps","full_name":"other/maps","push":true}
            ]
        }));
        assert!(ui.publish.repo.is_null());
        let request = &ui.publish.draft.as_ref().unwrap().request;
        assert_eq!(request["owner"], "fixture");
        assert_eq!(request["repository"], "example");
        ui.submit_draft(true);
    });
    desktop.choose(cx, "common.action.ok");
    assert!(desktop.requests.try_recv().is_err());
}

#[gpui_kit::test]
fn asset_deletion_needs_the_same_repository_release_and_attachment(cx: &mut TestAppContext) {
    let desktop = publish_desktop(cx);
    let args = json!({"provider":"github","owner":"studio","repository":"winter","tag":"snow","asset_id":"42"});
    desktop.update(cx, |ui, _, _| {
        ui.publish.repo = json!({"owner":"studio","name":"winter","push":true});
        ui.publish.releases = vec![json!({"id":"11","tag":"snow","assets":[{"id":"42"}]})];
        for (key, value) in [
            ("repository", "summer"),
            ("asset_id", "43"),
            ("tag", "rain"),
            ("provider", "gitcode"),
        ] {
            let mut stale = args.clone();
            stale[key] = json!(value);
            ui.publish_write("delete_publish_asset", stale, |_, _| panic!("stale write"));
            assert!(ui.error);
        }
        ui.publish_write("delete_publish_asset", args.clone(), |_, _| {});
    });
    assert_eq!(desktop.request("delete_publish_asset").args, args);
    assert!(desktop.requests.try_recv().is_err());
}
