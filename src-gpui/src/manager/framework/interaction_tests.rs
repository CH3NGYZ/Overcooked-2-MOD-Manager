use super::{DialogKind, Page, Panel, backup_time, display_path, json};
use crate::manager::interaction_tests::Desktop;
use gpui_kit::TestAppContext;

fn fixture(cx: &mut TestAppContext, platform: &str, runtime: &str) -> Desktop {
    let desktop = Desktop::new(cx);
    desktop.overview_fixture(cx);
    desktop.update(cx, |ui, w, c| {
        ui.data.insert(
            "config",
            json!({
                "game":{"runtime":runtime},
                "region":"cn",
                "platform":platform
            }),
        );
        ui.data.insert(
            "game",
            json!({
                "path":"/Steam/Overcooked! 2",
                "wine_prefix":"/Games/Steam",
                "game_exists":true,
                "bepinex":{"installed":false}
            }),
        );
        ui.open_tool(Panel::Framework, w, c);
    });
    desktop
}

#[gpui_kit::test]
fn mac_setup_offers_launch_options_even_after_a_failed_overlay_repair(cx: &mut TestAppContext) {
    let desktop = fixture(cx, "macos", "native");
    desktop.click_at(cx, "install-bepinex", 0.5, 0.5);
    desktop.answer(
        cx,
        "install_bepinex",
        json!({"ok":true,"message":"success"}),
    );
    desktop.answer(
        cx,
        "repair_native_bepinex_overlay",
        json!({"ok":false,"message":"overlay warning"}),
    );
    let command = "\"/Steam/Overcooked! 2/run_bepinex.sh\" %command%";
    desktop.update(cx, |ui, _, _| {
        let dialog = ui.dialog.as_ref().unwrap();
        assert_eq!(dialog.body, command);
        assert!(ui.error);
        assert_eq!(ui.status, "overlay warning");
    });
    while desktop.requests.try_recv().is_ok() {}
    desktop.click_at(cx, "setup-command", 0.02, 0.75);
    assert_eq!(desktop.request("copy_text").args["text"], command);
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_some()));
}

#[gpui_kit::test]
fn crossover_defers_download_until_bottle_confirmation_and_checks_the_target(
    cx: &mut TestAppContext,
) {
    let desktop = fixture(cx, "macos", "wine");
    desktop.click_at(cx, "install-bepinex", 0.5, 0.5);
    desktop.click_at(cx, "modal-shield", 0.02, 0.1);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(
            ui.dialog.as_ref().unwrap().body,
            "WINEPREFIX='/Games/Steam' winetricks corefonts"
        );
        ui.data.get_mut("game").unwrap()["wine_prefix"] = json!("/Games/New");
    });
    desktop.choose(cx, "overlays.iHaveCompletedTheseSteps");
    desktop.update(cx, |ui, _, _| assert!(ui.error));
    assert!(desktop.requests.try_recv().is_err());
    desktop.click_at(cx, "install-bepinex", 0.5, 0.5);
    assert!(desktop.requests.try_recv().is_err());
    desktop.click_at(cx, "dialog-action-0", 0.5, 0.5);
    let request = desktop.request("install_bepinex");
    assert_eq!(request.args, json!({"reinstall":false, "provider":"gitee"}));
}

#[gpui_kit::test]
fn windows_provider_menu_changes_the_download_without_a_platform_guide(cx: &mut TestAppContext) {
    let desktop = fixture(cx, "windows", "native");
    desktop.click_at(cx, "framework-channel", 0.2, 0.5);
    desktop.click_at(cx, "menu-0", 0.85, 0.5);
    desktop.click_at(cx, "install-bepinex", 0.5, 0.5);
    let request = desktop.request("install_bepinex");
    assert_eq!(
        request.args,
        json!({"reinstall":false, "provider":"github"})
    );
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_none()));
}

#[gpui_kit::test]
fn diy_installs_are_bound_to_the_active_guid_and_not_the_display_name(cx: &mut TestAppContext) {
    let desktop = fixture(cx, "windows", "native");
    desktop.update(cx, |ui, _, c| {
        ui.data.get_mut("config").unwrap()["repositories"] = json!([
            {"id":"other","name":"DIYLevel","enabled":true},
            {"id":"old","plugin_guid":"dev.gua.overcooked.diylevel","enabled":false},
            {"id":"new","name":"Map Tool","plugin_guid":"Dev.Gua.Overcooked.DIYLevel","enabled":true}
        ]);
        ui.reindex(false);
        c.notify();
    });
    desktop.click_at(cx, "install-diy", 0.5, 0.5);
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.page, Page::OnlineMods);
        assert_eq!(ui.expanded.as_deref(), Some("new"));
        assert!(ui.detail.install);
    });
}

#[gpui_kit::test]
fn backup_surfaces_keep_canonical_paths_and_isolate_delete_and_restore(cx: &mut TestAppContext) {
    let desktop = fixture(cx, "windows", "native");
    let path = r"\\?\D:\Backups\BepInEx.backup-20251213060155-test";
    assert!(backup_time(path).is_some());
    assert!(backup_time("/Backups/Diy.backup-20260231122222-test").is_none());
    assert_eq!(display_path(path), &path[4..]);
    assert_eq!(display_path(r"\\?\UNC\server\share"), r"\\server\share");
    desktop.update(cx, |ui, _, c| {
        ui.data.get_mut("game").unwrap()["bepinex"]["backups"] = json!([path]);
        c.notify();
    });
    desktop.click_at(cx, "backup-delete", 0.2, 0.5);
    desktop.update(cx, |ui, _, _| {
        let dialog = ui.dialog.as_ref().unwrap();
        assert!(dialog.kind == DialogKind::Destructive);
        assert!(dialog.body.contains("20251213060155-test"));
    });
    desktop.click_at(cx, "dialog-cancel", 0.5, 0.5);
    desktop.click_at(cx, "backup-restore", 0.5, 0.5);
    desktop.click_at(cx, "dialog-close", 0.5, 0.5);
    assert!(desktop.requests.try_recv().is_err());
    desktop.click_at(cx, "backup-row", 0.015, 0.1);
    assert_eq!(
        desktop.request("open_backup_directory").args["backup_path"],
        path
    );
    assert!(desktop.requests.try_recv().is_err());
}
