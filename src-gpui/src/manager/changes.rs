//! The inventory, plan and prepared files always belong to the host. Never
//! synthesize a DLL identity from a row number, search result or display name.
#[cfg(all(test, feature = "visual-check"))]
mod interaction_tests;
mod manifest;
mod review;

use super::*;

#[derive(Default)]
pub(super) struct Changes {
    request: Value,
    plan: Value,
    pub staged: Option<String>,
    pub preview: Option<String>,
    scope: Option<String>,
    replanned: bool,
}

// Only the exact, single-member switch the user requested may skip review.
// Validate both planning and preparation outcomes before applying it.
fn simple_toggle(request: &Value, plan: &Value) -> bool {
    let [root] = list(&request["roots"]) else {
        return false;
    };
    let [summary] = list(&plan["roots"]) else {
        return false;
    };
    let id = &root["node_id"];
    if !request["toggle_scope"].is_object()
        || !request["map_import"].is_null()
        || !root["candidate_id"].is_null()
        || !root["asset_name"].is_null()
        || text(id).is_empty()
        || summary["node_id"] != *id
        || !root["enabled"].is_boolean()
        || plan["status"] != "ready"
        || !plan["recovery_approval"].is_null()
        || [
            "install_notes",
            "notices",
            "blockers",
            "untracked_overwrites",
            "recovery_conflicts",
            "file_conflict_removals",
        ]
        .iter()
        .any(|key| !list(&plan[key]).is_empty())
        || plan["retired_mod_copies"]
            .as_object()
            .is_some_and(|rows| rows.values().any(|v| !list(v).is_empty()))
        || list(&plan["impacts"]).iter().any(|other| other != id)
    {
        return false;
    }
    let Some(node) = list(&plan["nodes"])
        .iter()
        .find(|node| node["node_id"] == *id)
    else {
        return false;
    };
    let single = node["kind"] == "mod" && list(&node["dll_files"]).len() == 1;
    if node["kind"] != "map" && (node["kind"] != "mod" || (!single && root["member_key"].is_null()))
    {
        return false;
    }
    let kind = if yes(&root["enabled"]) {
        "enable"
    } else {
        "disable"
    };
    let actions = list(&plan["actions"]);
    actions.len() <= 1
        && actions.iter().all(|action| {
            action["node_id"] == *id
                && action["kind"] == kind
                && action["from_candidate_id"] == action["to_candidate_id"]
                && (action["member_key"] == root["member_key"]
                    || (single
                        && action["member_key"].is_null()
                        && node["members"][0]["key"] == root["member_key"]))
        })
}

fn toggle_request(
    inventory: &Value,
    generation: u64,
    map: bool,
    target: Option<&str>,
    enabled: bool,
) -> Result<Value, &'static str> {
    let changed = "modChanges.targetChanged";
    let mut roots = Vec::new();
    for node in list(&inventory["nodes"]) {
        if !text(&node["subject_tag"]).is_empty() {
            continue;
        }
        let mut root = json!({"node_id":node["node_id"],"enabled":enabled});
        if map {
            let dir = text(&node["map_dir_name"]);
            if dir.is_empty() || text(&node["kind"]) != "map" || target.is_some_and(|s| s != dir) {
                continue;
            }
        } else {
            let files = list(&node["dll_files"]);
            if files.is_empty()
                || text(&node["kind"]) != "mod"
                || text(&node["node_id"]).starts_with("map-dll:")
            {
                continue;
            }
            if let Some(path) = target {
                if !files.iter().any(|v| text(v) == path) {
                    continue;
                }
                let member = list(&node["members"])
                    .iter()
                    .find(|m| text(&m["dll_file"]) == path);
                if let Some(member) = member {
                    root["member_key"] = member["key"].clone();
                } else if files.len() > 1 {
                    return Err(changed);
                }
            }
        }
        roots.push(root);
    }
    if target.is_some() {
        if roots.len() != 1 || generation == 0 || text(&inventory["revision"]).is_empty() {
            return Err(changed);
        }
        Ok(
            json!({"roots":roots,"toggle_scope":{"generation":generation,"revision":inventory["revision"]}}),
        )
    } else if roots.is_empty() {
        Err(changed)
    } else {
        Ok(json!({"roots":roots,"bulk_toggle":true}))
    }
}

fn package_request(
    inventory: &Value,
    paths: &[String],
    enabled: bool,
) -> Result<Value, &'static str> {
    let changed = "modChanges.targetChanged";
    if paths.is_empty() {
        return Err(changed);
    }
    let mut roots = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        let mut matches = list(&inventory["nodes"]).iter().filter(|node| {
            node["kind"] == "mod"
                && text(&node["subject_tag"]).is_empty()
                && !text(&node["node_id"]).starts_with("map-dll:")
                && list(&node["dll_files"]).iter().any(|dll| dll == path)
        });
        let node = matches.next().ok_or(changed)?;
        let id = text(&node["node_id"]);
        if id.is_empty() || matches.next().is_some() {
            return Err(changed);
        }
        if seen.insert(id) {
            roots.push(json!({"node_id":id,"enabled":enabled}));
        }
    }
    Ok(json!({"roots":roots,"bulk_toggle":true}))
}

impl Manager {
    pub(super) fn toggle_package(&mut self, paths: Vec<String>, enabled: bool) {
        if self.changing() {
            return;
        }
        let generation = self.data("get_local_mods")["generation"].clone();
        self.call(
            "evaluate_mod_changes",
            Value::Null,
            move |ui, inventory, _, _| {
                if generation != ui.data("get_local_mods")["generation"]
                    || ui.busy("get_local_mods")
                {
                    ui.report("modChanges.targetChanged", true);
                    return;
                }
                match package_request(&inventory, &paths, enabled) {
                    Ok(request) => ui.plan(request),
                    Err(error) => ui.report(error, true),
                }
            },
        );
    }

    pub(super) fn toggle(&mut self, map: bool, target: Option<String>, enabled: bool) {
        if self.changing() {
            return;
        }
        let generation = self.data("get_local_mods")["generation"]
            .as_u64()
            .unwrap_or_default();
        self.call(
            "evaluate_mod_changes",
            Value::Null,
            move |ui, inventory, _, _| match toggle_request(
                &inventory,
                generation,
                map,
                target.as_deref(),
                enabled,
            ) {
                Ok(request) => ui.plan(request),
                Err(error) => ui.report(error, true),
            },
        );
    }

    pub(super) fn applying(&self) -> bool {
        [
            "classify_drop_source",
            "inspect_publish_zip",
            "save_publish_release",
            "upload_publish_asset",
            "delete_publish_asset",
            "delete_publish_release",
            "native_publish_rules",
            "sign_out_map_publish",
            "install_bepinex",
            "repair_native_bepinex_overlay",
            "backup_bepinex",
            "backup_diy_level",
            "restore_bepinex",
            "restore_diy_level",
            "uninstall_bepinex",
            "uninstall_diy_level",
            "repair_diy_levels",
            "uninstall_mod_dll",
            "uninstall_local_mod",
            "delete_level_set",
            "cancel_mod_changes",
            "plan_mod_changes",
            "evaluate_mod_changes",
            "prepare_mod_changes",
            "execute_mod_changes",
            "analyze_mod_source",
            "confirm_mod_install",
            "stage_map_source",
            "stage_map_release",
        ]
        .iter()
        .any(|cmd| {
            self.pending
                .iter()
                .any(|(id, job)| job.command == *cmd && self.relations.pending != Some(*id))
        })
    }

    pub(super) fn changing(&mut self) -> bool {
        if yes(&self.data("game")["kitchen_running"]) {
            self.report("common.gameRunning", true);
            return true;
        }
        let busy = self.applying();
        if busy {
            self.report("cache.busy", true);
        }
        busy
    }

    pub(super) fn plan(&mut self, request: Value) {
        if self.changing() {
            self.cancel_dialog();
            return;
        }
        self.changes.request = request.clone();
        self.call_result(
            "plan_mod_changes",
            json!({"request":request}),
            |ui, result, _, _| match result {
                Ok(plan) => ui.review(plan),
                Err(error) => ui.failed_plan(&error),
            },
        );
    }

    fn review(&mut self, plan: Value) {
        self.changes.plan = plan;
        let plan = &self.changes.plan;
        let scope = plan["replan_scope"].as_str();
        if self
            .changes
            .scope
            .as_deref()
            .is_some_and(|first| Some(first) != scope)
        {
            self.cancel_dialog();
            self.report("modChanges.targetChanged", true);
            return;
        }
        self.changes.scope = scope.map(str::to_owned);
        let body = self.describe_plan(plan);
        if text(&plan["status"]) != "ready" || text(&plan["plan_id"]).is_empty() {
            if list(&plan["blockers"]).iter().any(|b| {
                ["message", "code"]
                    .iter()
                    .any(|key| text(&b[*key]).starts_with("modChanges.recoveryRequired"))
            }) {
                self.failed_plan(&body);
            } else {
                self.info("modChanges.title", &body);
            }
            return;
        }
        let prepared = yes(&plan["prepared"]);
        let recovery =
            !list(&plan["recovery_conflicts"]).is_empty() || plan["recovery_approval"].is_string();
        if prepared && recovery && text(&plan["recovery_approval"]).trim().is_empty() {
            self.failed_plan("modChanges.recoveryConflictChanged");
            return;
        }
        if !self.changes.replanned && simple_toggle(&self.changes.request, plan) {
            if prepared {
                self.execute();
            } else {
                self.prepare();
            }
            return;
        }
        let title = if prepared {
            "modChanges.applyTitle"
        } else {
            "modChanges.title"
        };
        self.ask(title, &body, move |ui, _, _| {
            if prepared {
                if ui.changes.plan["recovery_approval"].is_string()
                    || !list(&ui.changes.plan["untracked_overwrites"]).is_empty()
                {
                    ui.ask(
                        if recovery {
                            "modChanges.transactionRecovery.conflictTitle"
                        } else {
                            "modChanges.overwrite.title"
                        },
                        &ui.describe_plan(&ui.changes.plan),
                        |ui, _, _| ui.execute(),
                    );
                    if recovery {
                        let label = ui.tr("modChanges.transactionRecovery.confirmConflict");
                        let dialog = ui.dialog.as_mut().unwrap();
                        dialog.kind = DialogKind::RecoveryApproval;
                        dialog.actions[0].0 = label;
                    }
                } else {
                    ui.execute();
                }
            } else {
                ui.prepare();
            }
        });
        if let Some(dialog) = self.dialog.as_mut() {
            if prepared && recovery {
                dialog.kind = DialogKind::RecoveryApproval;
            }
            dialog.actions[0].0 = translate(
                &self.prefs.locale,
                if prepared {
                    "modChanges.confirm"
                } else {
                    "modChanges.confirmPreparation"
                },
            );
        }
    }

    fn request_again(&mut self, request: Value) {
        self.changes.replanned = true;
        if let Some(id) = self.changes.plan["plan_id"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            self.call_result(
                "cancel_mod_changes",
                json!({"plan_id":id}),
                move |ui, _, _, _| {
                    ui.changes.plan = Value::Null;
                    ui.plan(request);
                },
            );
        } else {
            self.plan(request);
        }
    }

    fn failed_plan(&mut self, message: &str) {
        let detail = crate::locale::backend_message(&self.prefs.locale, message);
        self.choices(
            "modChanges.title",
            vec![(
                self.tr("modChanges.retry"),
                Rc::new(|ui, _, _| {
                    let mut request = ui.changes.request.clone();
                    if let Some(fields) = request.as_object_mut() {
                        fields.remove("manifestConflictSelections");
                        fields.remove("manifestOverwrite");
                    }
                    ui.request_again(request);
                }),
            )],
        );
        self.dialog.as_mut().unwrap().body = detail;
    }

    pub(super) fn recovery_changed(&mut self) {
        if self
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.kind == DialogKind::RecoveryApproval)
        {
            self.failed_plan("modChanges.recoveryConflictChanged");
        }
        self.load("get_mod_change_recoveries");
    }

    fn replan(&mut self) -> bool {
        if self.changes.replanned
            || self.changes.scope.is_none()
            || self.changes.request["manifestOverwrite"].is_object()
            || !list(&self.changes.request["manifestConflictSelections"]).is_empty()
        {
            return false;
        }
        self.request_again(self.changes.request.clone());
        true
    }

    fn prepare(&mut self) {
        if self.changing() {
            self.cancel_dialog();
            return;
        }
        self.call_result(
            "prepare_mod_changes",
            json!({"plan_id":self.changes.plan["plan_id"]}),
            |ui, result, _, _| {
                let value = match result {
                    Ok(value) => value,
                    Err(error) => json!({"error":error}),
                };
                if let Some(error) = value["error"].as_str() {
                    let reason = error.split(['?', ':', '：']).next().unwrap_or_default();
                    let retry = reason == "modChanges.inventoryChanged"
                        || (reason == "modChanges.targetChanged"
                            && !ui.changes.request["map_import"].is_object());
                    if value["manifestOverwrite"].is_object() {
                        ui.overwrite(
                            Rc::new(value["manifestOverwrite"].clone()),
                            Default::default(),
                        );
                    } else if reason == "download.cancelled" {
                        ui.cancel_dialog();
                        ui.report(error, true);
                    } else if !(retry && ui.replan()) {
                        ui.failed_plan(error);
                    }
                } else if !yes(&value["plan"]["prepared"]) && value["plan"]["status"] == "ready" {
                    ui.cancel_dialog();
                    ui.report("modChanges.notPrepared", true);
                } else {
                    if ui.changes.plan["plan_id"] != value["plan"]["plan_id"] {
                        ui.changes.replanned = true;
                    }
                    ui.review(value["plan"].clone());
                }
            },
        );
    }

    fn execute(&mut self) {
        if self.changing() {
            self.cancel_dialog();
            return;
        }
        let plan = &self.changes.plan;
        self.call(
            "execute_mod_changes",
            json!({"plan_id":plan["plan_id"],"recovery_approval":plan["recovery_approval"]}),
            |ui, outcome, _, _| {
                if !yes(&outcome["ok"]) && yes(&outcome["replan_available"]) && ui.replan() {
                    return;
                }
                ui.changes.plan = Value::Null;
                ui.cancel_dialog();
                let message = text(&outcome["message"]);
                if message == "modChanges.transactionApplyFailed" {
                    ui.report_in_app(message, true);
                } else {
                    ui.report(message, !yes(&outcome["ok"]));
                }
                ui.reload();
            },
        );
    }

    pub(super) fn change_error(&mut self, command: &str) {
        if matches!(
            command,
            "plan_mod_changes"
                | "prepare_mod_changes"
                | "execute_mod_changes"
                | "confirm_mod_install"
        ) {
            self.cancel_dialog();
        }
    }

    pub(super) fn cancel_dialog(&mut self) {
        self.dialog = None;
        let changes = std::mem::take(&mut self.changes);
        if let Some(id) = changes.plan["plan_id"].as_str() {
            self.call("cancel_mod_changes", json!({"plan_id":id}), |_, _, _, _| {});
        }
        if let Some(id) = changes.preview {
            self.call(
                "cancel_mod_preview",
                json!({"preview_id":id}),
                |_, _, _, _| {},
            );
        }
        if let Some(path) = changes.staged {
            self.call("discard_map_source", json!({"path":path}), |_, _, _, _| {});
        }
    }

    pub(super) fn localized(&self, item: &Value, key: &str) -> String {
        let table = &item[format!("{key}_i18n")];
        let locale = if self.prefs.locale.is_empty() {
            "zh-CN"
        } else {
            &self.prefs.locale
        };
        [&table[locale], &item[key], &table["en"], &table["zh-CN"]]
            .into_iter()
            .map(text)
            .find(|s| !s.is_empty())
            .unwrap_or_default()
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::{json, list, toggle_request};

    #[test]
    fn package_toggle_rechecks_every_member_and_targets_each_owner_once() {
        let inventory = json!({"nodes":[
            {"kind":"mod","node_id":"kit","dll_files":["first","second"]},
            {"kind":"mod","node_id":"helper","dll_files":["companion"]},
            {"kind":"mod","node_id":"preview","subject_tag":"v1","dll_files":["first"]},
            {"kind":"mod","node_id":"map-dll:ignored","dll_files":["first","map"]}
        ]});
        let paths = ["first", "second", "companion"].map(String::from);
        let request = super::package_request(&inventory, &paths, false).unwrap();
        assert_eq!(
            request,
            json!({"roots":[{"node_id":"kit","enabled":false},{"node_id":"helper","enabled":false}],"bulk_toggle":true})
        );
        for path in ["map", "absent"] {
            assert!(
                super::package_request(&inventory, &["first".into(), path.into()], true).is_err()
            );
        }
        let ambiguous = json!({"nodes":[{"kind":"mod","node_id":"one","dll_files":["a"]},{"kind":"mod","node_id":"two","dll_files":["a"]}]});
        assert!(super::package_request(&ambiguous, &["a".into()], true).is_err());
    }

    #[test]
    fn single_switch_never_silently_accepts_additional_changes() {
        let request = json!({"toggle_scope":{"generation":9,"revision":"a"},"roots":[{"node_id":"m","enabled":true}]});
        let plan = json!({"status":"ready","roots":[{"node_id":"m"}],"nodes":[{"node_id":"m","kind":"map"}],
            "actions":[{"node_id":"m","kind":"enable","from_candidate_id":"a","to_candidate_id":"a"}]});
        assert!(super::simple_toggle(&request, &plan));
        for key in [
            "install_notes",
            "blockers",
            "file_conflict_removals",
            "notices",
            "impacts",
            "untracked_overwrites",
            "recovery_conflicts",
        ] {
            let mut plan = plan.clone();
            plan[key] = json!(["additional"]);
            assert!(!super::simple_toggle(&request, &plan), "{key}");
        }
        let mut replacement = plan;
        replacement["actions"][0]["to_candidate_id"] = json!("different");
        assert!(!super::simple_toggle(&request, &replacement));
    }

    #[test]
    fn toggle_uses_the_exact_member_and_scan_revision() {
        let inventory = json!({"revision":"r","nodes":[{"kind":"mod","node_id":"n","dll_files":["a","b"],
            "members":[{"dll_file":"a","key":"one"}]}]});
        let request = toggle_request(&inventory, 42, false, Some("a"), false).unwrap();
        assert_eq!(request["roots"][0]["member_key"], "one");
        assert_eq!(
            request["toggle_scope"],
            json!({"generation":42,"revision":"r"})
        );
        assert!(toggle_request(&inventory, 42, false, Some("b"), true).is_err());
        assert!(toggle_request(&inventory, 0, false, Some("a"), true).is_err());
    }

    #[test]
    fn bulk_excludes_preview_and_map_plugins_and_ambiguous_rows_fail_closed() {
        let node = json!({"kind":"mod","node_id":"mod:x","dll_files":["a"]});
        let inventory = json!({"revision":"r","nodes":[node,node,
            {"kind":"mod","node_id":"map-dll:a","dll_files":["a"]},
            {"kind":"mod","node_id":"mod:y","subject_tag":"v1","dll_files":["a"]}]});
        assert!(toggle_request(&inventory, 2, false, Some("a"), false).is_err());
        let bulk = toggle_request(&inventory, 2, false, None, false).unwrap();
        assert_eq!(list(&bulk["roots"]).len(), 2);
    }
}
