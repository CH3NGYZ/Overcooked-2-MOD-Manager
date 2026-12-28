use super::*;

const REQUIRED: &str = "modChanges.recoveryRequired";
const RETRY: &str = "modChanges.transactionRecovery.retry";
const PAUSE: &str = "modChanges.transactionRecovery.pause";
const CONFLICT: &str = "modChanges.transactionRecovery.confirmConflict";
const PATH: &str = "BepInEx/plugins/retained.dll";

fn record(
    id: &str,
    state: &str,
    revision: &str,
    archived: bool,
    scope_known: bool,
    can_decide: bool,
) -> Value {
    json!({"id":id,"state":state,"revision":revision,"can_decide":can_decide,
        "archived":archived,"scope_known":scope_known,"paths":[{"kind":"target","path":PATH}]})
}

fn decisive_action(
    desktop: &Desktop,
    cx: &mut TestAppContext,
    tag: &str,
    id: &str,
    index: usize,
) -> Handler {
    let mut handler = None;
    desktop.update(cx, |ui, _, _| {
        let dialog = ui.dialog.as_ref().unwrap();
        assert_eq!(ui.changes.phase, Phase::Recovery);
        assert!(
            dialog
                .body
                .contains(&ui.tr("modChanges.transactionRecovery.title"))
        );
        assert!(!dialog.body.contains(PATH));
        let (label, callback) = &dialog.actions[index];
        assert_eq!(label, &format!("{} · {id}", ui.tr(tag)));
        handler = Some(callback.clone());
    });
    handler.unwrap()
}

#[gpui_kit::test]
fn recovery_pause_and_retry_use_host_revisions_and_empty_retry_needs_fresh_install_review(
    cx: &mut TestAppContext,
) {
    for during_prepare in [false, true] {
        let desktop = start(cx);
        let first = stage(&desktop, cx, "previous");
        reply(
            &desktop,
            cx,
            first,
            Ok(json!({"plan":plan("previous", true)})),
        );
        let old_apply = action(&desktop, cx, CONFIRM);
        click(&desktop, cx, CLOSE);
        let cancel = expect_request(
            &desktop,
            "cancel_mod_changes",
            json!({"plan_id":"previous"}),
        );
        reply(&desktop, cx, cancel, Ok(Value::Null));
        desktop.update(cx, |ui, _, _| ui.plan(roots()));
        let failed = if during_prepare {
            stage(&desktop, cx, "blocked")
        } else {
            expect_request(&desktop, "plan_mod_changes", json!({"request":roots()}))
        };
        reply(&desktop, cx, failed, Err(REQUIRED));
        let shell = modal(&desktop, cx, Phase::Recovery);
        let scan = expect_request(&desktop, "get_mod_change_recoveries", Value::Null);
        no_action(&desktop, cx);
        let unknown = record("other", "automatic", "unknown", false, false, false);
        reply(
            &desktop,
            cx,
            scan,
            Ok(json!([
                record("selected", "automatic", "r1", false, true, true),
                unknown.clone()
            ])),
        );
        let old_retry = decisive_action(&desktop, cx, RETRY, "selected", 0);
        let old_pause = decisive_action(&desktop, cx, PAUSE, "selected", 1);
        run_old(&desktop, cx, &old_apply);
        click(&desktop, cx, "dialog-choice-1");
        let pause = expect_request(
            &desktop,
            "pause_mod_change_recovery",
            json!({"transaction_id":"selected","revision":"r1"}),
        );
        assert_eq!(modal(&desktop, cx, Phase::Recovering), shell);
        no_action(&desktop, cx);
        assert!(frame(&desktop, cx).debug_bounds(CLOSE).is_none());
        run_old(&desktop, cx, &old_pause);
        reply(
            &desktop,
            cx,
            pause,
            Ok(json!([
                record("selected", "paused", "r2", false, true, true),
                unknown.clone()
            ])),
        );
        let retry = action_with_other(&desktop, cx);
        desktop.update(cx, |ui, _, _| {
            assert!(
                ui.dialog
                    .as_ref()
                    .unwrap()
                    .body
                    .contains(&ui.tr("modChanges.transactionRecovery.state.paused"))
            );
        });
        run_old(&desktop, cx, &old_retry);
        run_old(&desktop, cx, &old_pause);
        quiet(&desktop); // Pause does not replan, prepare, or apply.
        click(&desktop, cx, APPLY);
        let requested = expect_request(
            &desktop,
            "retry_mod_change_recovery",
            json!({"transaction_id":"selected","revision":"r2"}),
        );
        no_action(&desktop, cx);
        reply(
            &desktop,
            cx,
            requested,
            Ok(json!([
                record("selected", "paused", "r3", false, true, true),
                unknown.clone()
            ])),
        );
        assert_eq!(modal(&desktop, cx, Phase::Recovery), shell);
        run_old(&desktop, cx, &retry);
        action_with_other(&desktop, cx);
        click(&desktop, cx, APPLY);
        let requested = expect_request(
            &desktop,
            "retry_mod_change_recovery",
            json!({"transaction_id":"selected","revision":"r3"}),
        );
        reply(
            &desktop,
            cx,
            requested,
            Ok(json!([record(
                "other",
                "abandoned",
                "unknown",
                true,
                false,
                false
            )])),
        );
        assert_eq!(modal(&desktop, cx, Phase::Recovery), shell);
        action(&desktop, cx, "common.action.refresh");
        quiet(&desktop);
        click(&desktop, cx, APPLY);
        let scan = expect_request(&desktop, "get_mod_change_recoveries", Value::Null);
        reply(
            &desktop,
            cx,
            scan,
            Ok(json!([record(
                "selected", "paused", "r4", false, true, true
            )])),
        );
        action(&desktop, cx, RETRY);
        click(&desktop, cx, APPLY);
        let requested = expect_request(
            &desktop,
            "retry_mod_change_recovery",
            json!({"transaction_id":"selected","revision":"r4"}),
        );
        reply(&desktop, cx, requested, Ok(json!({"not":"an array"})));
        assert_eq!(modal(&desktop, cx, Phase::Recovery), shell);
        action(&desktop, cx, "common.action.refresh");
        quiet(&desktop);
        click(&desktop, cx, APPLY);
        let scan = expect_request(&desktop, "get_mod_change_recoveries", Value::Null);
        reply(
            &desktop,
            cx,
            scan,
            Ok(json!([record(
                "selected", "paused", "r5", false, true, true
            )])),
        );
        let last_retry = action(&desktop, cx, RETRY);
        click(&desktop, cx, APPLY);
        let requested = expect_request(
            &desktop,
            "retry_mod_change_recovery",
            json!({"transaction_id":"selected","revision":"r5"}),
        );
        reply(&desktop, cx, requested, Ok(json!([])));
        if during_prepare {
            let cancel =
                expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"blocked"}));
            reply(&desktop, cx, cancel, Ok(Value::Null));
        }
        let preparing = stage(&desktop, cx, "fresh");
        no_action(&desktop, cx);
        reply(
            &desktop,
            cx,
            preparing,
            Ok(json!({"plan":plan("fresh", true)})),
        );
        assert_eq!(modal(&desktop, cx, Phase::Reviewing), shell);
        action(&desktop, cx, CONFIRM);
        run_old(&desktop, cx, &last_retry);
        run_old(&desktop, cx, &old_apply);
        apply(&desktop, cx, json!({"plan_id":"fresh"}));
    }
}

#[gpui_kit::test]
fn recovered_inventory_is_refreshed_after_cancel_before_another_switch_or_install(
    cx: &mut TestAppContext,
) {
    const FILE: &str = "BepInEx/plugins/Fixture.dll";
    const ARCHIVE: &str = "DownloadedFixture.dll";
    const PREVIEW: &str = "preview:downloaded";
    let installed = |generation| json!({"generation":generation,"mods":[{"dll_file":FILE,"name":"Fixture","enabled":true}]});
    let desktop = Desktop::new(cx);
    desktop.boot(cx);
    let initial = desktop
        .requests
        .try_iter()
        .find(|r| r.command == "get_local_mods")
        .unwrap();
    desktop.requests.try_iter().for_each(drop);
    reply(&desktop, cx, initial, Ok(installed(41)));
    for request in desktop.requests.try_iter().collect::<Vec<_>>() {
        if matches!(
            request.command.as_str(),
            "get_diy_level_info" | "get_level_sets"
        ) {
            reply(&desktop, cx, request, Ok(json!([])));
        }
    }
    desktop.update(cx, |ui, w, c| {
        ui.data
            .insert("game", json!({"path":"Fixture","game_exists":true}));
        ui.navigate(Page::LocalMods, w, c);
    });
    desktop.requests.try_iter().for_each(drop);

    desktop.update(cx, |ui, _, _| {
        ui.import_source(false, "local", ARCHIVE.into())
    });
    let analysis = expect_request(
        &desktop,
        "analyze_mod_source",
        json!({"source":{"kind":"local","value":ARCHIVE}}),
    );
    reply(
        &desktop,
        cx,
        analysis,
        Ok(json!({"preview_id":"downloaded"})),
    );
    let request = json!({"request":{"roots":[{"node_id":PREVIEW,"enabled":true}]}});
    let planning = expect_request(&desktop, "plan_mod_changes", request.clone());
    reply(&desktop, cx, planning, Err(REQUIRED));
    let scan = expect_request(&desktop, "get_mod_change_recoveries", Value::Null);
    reply(
        &desktop,
        cx,
        scan,
        Ok(json!([record(
            "selected", "paused", "r1", false, true, true
        )])),
    );
    action(&desktop, cx, RETRY);
    click(&desktop, cx, APPLY);
    let recovery = expect_request(
        &desktop,
        "retry_mod_change_recovery",
        json!({"transaction_id":"selected","revision":"r1"}),
    );
    reply(&desktop, cx, recovery, Ok(json!([])));
    let planning = expect_request(&desktop, "plan_mod_changes", request);
    reply(&desktop, cx, planning, Ok(plan("fresh", false)));
    let preparing = expect_request(&desktop, "prepare_mod_changes", json!({"plan_id":"fresh"}));
    desktop.update(cx, |ui, w, c| {
        for name in [
            "local-mods-changed",
            "level-sets-changed",
            "local-mods-changed",
        ] {
            ui.receive(
                Message::Event {
                    name: name.into(),
                    value: Value::Null,
                },
                w,
                c,
            );
        }
    });
    quiet(&desktop);
    reply(
        &desktop,
        cx,
        preparing,
        Ok(json!({"plan":plan("fresh", true)})),
    );
    action(&desktop, cx, CONFIRM);
    click(&desktop, cx, CLOSE);
    let cancel = desktop.request("cancel_mod_changes");
    assert_eq!(cancel.args, json!({"plan_id":"fresh"}));
    let cleanup = expect_request(
        &desktop,
        "cancel_mod_preview",
        json!({"preview_id":"downloaded"}),
    );
    reply(&desktop, cx, cancel, Ok(Value::Null));
    quiet(&desktop);
    reply(&desktop, cx, cleanup, Ok(Value::Null));
    let scan = expect_request(&desktop, "get_local_mods", Value::Null);

    click(&desktop, cx, "managed-switch");
    desktop.update(cx, |ui, _, _| ui.plan(roots()));
    quiet(&desktop);
    reply(&desktop, cx, scan, Ok(installed(57)));
    assert_eq!(desktop.request("get_diy_level_info").args, Value::Null);
    let maps = desktop.request("get_level_sets");
    assert_eq!(maps.args, Value::Null);
    expect_request(
        &desktop,
        "get_mod_updates",
        json!({"installed":installed(57)["mods"]}),
    );
    click(&desktop, cx, "managed-switch");
    quiet(&desktop);
    reply(&desktop, cx, maps, Ok(json!([])));
    quiet(&desktop);

    click(&desktop, cx, "managed-switch");
    let evaluate = expect_request(&desktop, "evaluate_mod_changes", Value::Null);
    reply(
        &desktop,
        cx,
        evaluate,
        Ok(json!({"revision":"r57","nodes":[
            {"node_id":"mod:fresh","kind":"mod","dll_files":[FILE],"members":[{"dll_file":FILE,"key":"current-member"}]}
        ]})),
    );
    expect_request(
        &desktop,
        "plan_mod_changes",
        json!({"request":{
            "roots":[{"node_id":"mod:fresh","enabled":false,"member_key":"current-member"}],
            "toggle_scope":{"generation":57,"revision":"r57"}
        }}),
    );
}

fn action_with_other(desktop: &Desktop, cx: &mut TestAppContext) -> Handler {
    desktop.update(cx, |ui, _, _| {
        assert_eq!(ui.dialog.as_ref().unwrap().actions.len(), 1)
    });
    decisive_action(desktop, cx, RETRY, "selected", 0)
}

#[gpui_kit::test]
fn late_read_and_local_analysis_cannot_replace_the_new_review(cx: &mut TestAppContext) {
    let desktop = start(cx);
    let planning = expect_request(&desktop, "plan_mod_changes", json!({"request":roots()}));
    reply(&desktop, cx, planning, Err(REQUIRED));
    let scan = expect_request(&desktop, "get_mod_change_recoveries", Value::Null);
    click(&desktop, cx, CLOSE);
    desktop.update(cx, |ui, _, _| {
        ui.import_source(false, "local", "Fixture.dll".into())
    });
    let analysis = expect_request(
        &desktop,
        "analyze_mod_source",
        json!({"source":{"kind":"local","value":"Fixture.dll"}}),
    );
    click(&desktop, cx, CLOSE);
    desktop.update(cx, |ui, _, _| ui.plan(roots()));
    let next = stage(&desktop, cx, "fresh");
    let shell = modal(&desktop, cx, Phase::Preparing);
    let watcher_events = |cx: &mut TestAppContext| {
        desktop.update(cx, |ui, w, c| {
            for name in ["local-mods-changed", "level-sets-changed"] {
                ui.receive(
                    Message::Event {
                        name: name.into(),
                        value: Value::Null,
                    },
                    w,
                    c,
                );
            }
        });
        quiet(&desktop);
    };
    watcher_events(cx);
    reply(
        &desktop,
        cx,
        scan,
        Ok(json!([record(
            "late",
            "automatic",
            "r1",
            false,
            true,
            true
        )])),
    );
    no_action(&desktop, cx);
    reply(&desktop, cx, next, Ok(json!({"plan":plan("fresh", true)})));
    reply(
        &desktop,
        cx,
        analysis,
        Ok(json!({"preview_id":"late-preview"})),
    );
    let discard = expect_request(
        &desktop,
        "cancel_mod_preview",
        json!({"preview_id":"late-preview"}),
    );
    reply(&desktop, cx, discard, Ok(Value::Null));
    watcher_events(cx);
    assert_eq!(modal(&desktop, cx, Phase::Reviewing), shell);
    action(&desktop, cx, CONFIRM);
    apply(&desktop, cx, json!({"plan_id":"fresh"}));
}

#[gpui_kit::test]
fn closing_pending_recovery_never_sends_a_decision(cx: &mut TestAppContext) {
    let desktop = start(cx);
    let planning = expect_request(&desktop, "plan_mod_changes", json!({"request":roots()}));
    reply(&desktop, cx, planning, Err(REQUIRED));
    let scan = expect_request(&desktop, "get_mod_change_recoveries", Value::Null);
    reply(
        &desktop,
        cx,
        scan,
        Ok(json!([
            record("selected", "automatic", "r1", false, true, true),
            record("other", "automatic", "unknown", false, false, false)
        ])),
    );
    let pause = decisive_action(&desktop, cx, PAUSE, "selected", 1);
    click(&desktop, cx, CLOSE);
    no_action(&desktop, cx);
    desktop.update(cx, |ui, _, _| assert!(ui.dialog.is_none()));
    run_old(&desktop, cx, &pause);
}

#[gpui_kit::test]
fn approval_is_specific_to_the_reviewed_paths_and_never_survives_a_recovery_event(
    cx: &mut TestAppContext,
) {
    let desktop = start(cx);
    let preparing = stage(&desktop, cx, "p");
    let mut prepared = plan("p", true);
    prepared["recovery_conflicts"] =
        json!([{"transaction_id":"paused-tx","state":"paused","paths":[PATH]}]);
    prepared["recovery_approval"] = json!("old-proof");
    prepared["untracked_overwrites"] = json!([{"node_id":"mod:x","path":"BepInEx/plugins/new.dll","backup_path":"backups/new.dll"}]);
    reply(
        &desktop,
        cx,
        preparing,
        Ok(json!({"plan":prepared.clone()})),
    );
    let old = action(&desktop, cx, CONFLICT);
    let mut visual = frame(&desktop, cx);
    assert!(visual.debug_bounds("change-resources").is_none());
    click(&desktop, cx, RESOURCES);
    draw(&mut visual);
    assert!(
        visual
            .debug_bounds("change-resource-text: BepInEx/plugins/retained.dll")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("change-resource-text: BepInEx/plugins/new.dll")
            .is_some()
    );
    quiet(&desktop);
    desktop.update(cx, |ui, w, c| {
        ui.receive(
            Message::Event {
                name: "mod-change-recovery-changed".into(),
                value: Value::Null,
            },
            w,
            c,
        )
    });
    let scan = expect_request(&desktop, "get_mod_change_recoveries", Value::Null);
    reply(
        &desktop,
        cx,
        scan,
        Ok(json!([record(
            "paused-tx",
            "paused",
            "new",
            false,
            true,
            true
        )])),
    );
    action(&desktop, cx, "modChanges.retry");
    run_old(&desktop, cx, &old);
    click(&desktop, cx, APPLY);
    let cancel = expect_request(&desktop, "cancel_mod_changes", json!({"plan_id":"p"}));
    reply(&desktop, cx, cancel, Ok(Value::Null));
    let next = stage(&desktop, cx, "rechecked");
    prepared["plan_id"] = json!("rechecked");
    prepared["recovery_approval"] = json!("new-proof");
    reply(&desktop, cx, next, Ok(json!({"plan":prepared})));
    action(&desktop, cx, CONFLICT);
    run_old(&desktop, cx, &old);
    apply(
        &desktop,
        cx,
        json!({"plan_id":"rechecked","recovery_approval":"new-proof"}),
    );
}
