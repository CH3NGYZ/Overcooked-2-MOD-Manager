//! The inventory, plan and prepared files always belong to the host. Never
//! synthesize a DLL identity from a row number, search result or display name.
mod flow;
#[cfg(all(test, feature = "visual-check"))]
mod interaction_tests;
mod manifest;
mod table;

use super::*;
pub(super) use flow::{Changes, Phase};
pub(super) use table::ChangeReview;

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
        || !plan["overwrite_approval"].is_null()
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
        self.change_cancelling()
            || [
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
                "cancel_download",
                "plan_mod_changes",
                "evaluate_mod_changes",
                "prepare_mod_changes",
                "execute_mod_changes",
                "analyze_mod_source",
                "stage_map_source",
                "stage_map_release",
            ]
            .iter()
            .any(|cmd| {
                self.pending.iter().any(|(id, job)| {
                    job.command == *cmd
                        && job.retired.is_none()
                        && self.relations.pending != Some(*id)
                })
            })
    }

    pub(super) fn changing(&mut self) -> bool {
        if yes(&self.data("game")["kitchen_running"]) {
            self.report("common.gameRunning", true);
            return true;
        }
        let busy = self.applying() || self.changes.active() || self.revalidating_inventory();
        if busy {
            self.report("cache.busy", true);
        }
        busy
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
