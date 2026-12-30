use super::*;

#[gpui_kit::test]
fn manifest_review_requires_every_fingerprint_and_a_separate_confirmation(cx: &mut TestAppContext) {
    let desktop = start(cx);
    let preparing = stage(&desktop, cx, "original");
    let shell = modal(&desktop, cx, Phase::Preparing);
    let first = "BepInEx/plugins/first.dll";
    let second = "BepInEx/plugins/nested/second.dll";
    reply(
        &desktop,
        cx,
        preparing,
        Ok(json!({
            "error":"modChanges.manifestOverwrite.conflict",
            "manifestOverwrite":{"repositoryId":"x","fingerprint":"root","manifestPath":"x.toml",
                "conflicts":[
                    {"fingerprint":"a","manifestPath":"a.toml","recordedPaths":[first]},
                    {"fingerprint":"b","manifestPath":"b.toml","recordedPaths":[second]}
                ]
            }
        })),
    );
    assert_eq!(modal(&desktop, cx, Phase::Conflict), shell);
    for selector in ["dialog-choice-1", "dialog-choice-1", "dialog-choice-0"] {
        click(&desktop, cx, selector);
        assert!(
            frame(&desktop, cx)
                .debug_bounds("dialog-choice-2")
                .is_none()
        );
        quiet(&desktop);
    }
    click(&desktop, cx, "dialog-choice-1");
    desktop.update(cx, |ui, _, _| {
        let dialog = ui.dialog.as_ref().unwrap();
        assert_eq!(
            dialog.actions[2].0,
            ui.tr("modChanges.manifestOverwrite.action")
        );
        assert!(!dialog.body.contains(first) && !dialog.body.contains(second));
    });
    quiet(&desktop);
    click(&desktop, cx, "dialog-choice-2");
    let cancel = expect_request(
        &desktop,
        "cancel_mod_changes",
        json!({"plan_id":"original"}),
    );
    reply(&desktop, cx, cancel, Ok(Value::Null));
    let mut request = roots();
    request["manifestConflictSelections"] = json!(["a", "b"]);
    request["manifestOverwrite"] = json!({"repositoryId":"x","fingerprint":"root"});
    let planning = expect_request(&desktop, "plan_mod_changes", json!({"request":request}));
    no_action(&desktop, cx);
    reply(&desktop, cx, planning, Ok(plan("rechecked", false)));
    let preparing = expect_request(
        &desktop,
        "prepare_mod_changes",
        json!({"plan_id":"rechecked"}),
    );
    no_action(&desktop, cx);
    let mut prepared = plan("rechecked", true);
    prepared["untracked_overwrites"] = json!([
        {"node_id":"mod:x","path":first,"backup_path":"backups/first.dll"},
        {"node_id":"mod:x","path":second,"backup_path":"backups/second.dll"}
    ]);
    reply(&desktop, cx, preparing, Ok(json!({"plan":prepared})));
    assert_eq!(modal(&desktop, cx, Phase::Reviewing), shell);
    action(&desktop, cx, CONFIRM);
    desktop.update(cx, |ui, _, _| {
        let body = &ui.dialog.as_ref().unwrap().body;
        assert!(!body.contains(first) && !body.contains(second));
    });
    let mut visual = frame(&desktop, cx);
    assert!(visual.debug_bounds("change-resources").is_none());
    click(&desktop, cx, RESOURCES);
    draw(&mut visual);
    let panel = visual.debug_bounds("modal-panel").unwrap();
    let button = visual.debug_bounds(APPLY).unwrap();
    let selectors = [
        "change-resource-text: BepInEx/plugins/first.dll",
        "change-resource-text: BepInEx/plugins/nested/second.dll",
    ];
    let overflow = visual.debug_bounds(selectors[1]).unwrap().bottom() - button.top();
    if overflow >= px(0.) {
        wheel(&mut visual, panel.center(), -f32::from(overflow + px(36.)));
    }
    for selector in selectors {
        let entry = visual.debug_bounds(selector).unwrap();
        assert!(
            panel.contains(&entry.center()) && entry.bottom() <= button.top(),
            "{selector}: {entry:?}, panel {panel:?}, confirm {button:?}"
        );
    }
    assert_eq!(visual.debug_bounds(APPLY), Some(button));
    apply(&desktop, cx, json!({"plan_id":"rechecked"}));
}
