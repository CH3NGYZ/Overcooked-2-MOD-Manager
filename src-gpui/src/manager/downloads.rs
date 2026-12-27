use super::*;
use framework::size_text;

#[cfg(all(test, feature = "visual-check", debug_assertions))]
mod interaction_tests;
mod progress;
mod race;
mod transfer;
mod view;
pub(super) use transfer::Transfer;

// Execution progress contains only the changed rows. Several DLLs can share
// a package node, and late provisional packets cannot undo a terminal result.
pub(super) fn merge_execution(progress: &mut Value, delta: Value) {
    let id = &delta["plan_id"];
    if !id.is_string() || (!progress["plan_id"].is_null() && progress["plan_id"] != *id) {
        return;
    }
    if !progress["items"].is_array() {
        progress["plan_id"] = id.clone();
        progress["items"] = json!([]);
    }
    let rows = progress["items"].as_array_mut().unwrap();
    for change in list(&delta["items"]) {
        if let Some(row) = rows.iter_mut().find(|row| {
            row["node_id"] == change["node_id"] && row["member_key"] == change["member_key"]
        }) {
            if matches!(text(&row["stage"]), "applying" | "processed") {
                *row = change.clone();
            }
        } else {
            rows.push(change.clone());
        }
    }
}

fn ratio(received: &Value, total: &Value) -> Option<f32> {
    let total = total.as_u64()?;
    (total > 0).then(|| (received.as_u64().unwrap_or_default() as f32 / total as f32).min(1.))
}

fn controls(race: &Value, source: &Value) -> Vec<&'static str> {
    let locked = &race["locked_id"];
    if source["id"].as_u64().is_none() || text(&race["id"]).is_empty() {
        return vec![];
    }
    let mut actions = vec![];
    if *locked == source["id"] {
        actions.push("unlock");
        if source["phase"] == "failed" {
            actions.push("retry");
        }
    } else {
        if locked.is_null()
            && yes(&race["can_lock"])
            && matches!(text(&source["phase"]), "connecting" | "downloading")
        {
            actions.push("lock");
        }
        if yes(&source["can_requeue"]) {
            actions.push("requeue");
        }
    }
    actions
}

fn job_label(job: &Pending) -> Option<&'static str> {
    match job.command {
        "native_refresh_sources" | "refresh_map_sources" => None,
        "plan_mod_changes" | "evaluate_mod_changes" => Some("modChanges.phase.planning"),
        "prepare_mod_changes" => Some("modChanges.phase.preparing"),
        "execute_mod_changes" => Some("modChanges.title"),
        "stage_map_source" | "stage_map_release" | "analyze_mod_source" | "stage_app_update"
        | "install_bepinex" | "repair_diy_levels" => Some("modChanges.preparation.downloading"),
        "backup_bepinex" => Some("overlays.backingUpTheBepinexFramework"),
        "backup_diy_level" => Some("framework.backingUpTheDiylevelFolder"),
        "restore_diy_level" => Some("framework.restoringDiylevelBackup"),
        "uninstall_diy_level" => Some("framework.backingUpAndUninstallingDiylevel"),
        "uninstall_bepinex" => Some("overlays.backingUpAndRemovingTheBepinexFramework"),
        "inspect_publish_zip" => Some("mapPublish.inspectingZip"),
        "upload_publish_asset" if job.progress["phase"] == "confirming" => {
            Some("mapPublish.uploadConfirming")
        }
        "upload_publish_asset" => Some("mapPublish.uploading"),
        _ if job.progress.is_null() => None,
        _ => Some("common.loading"),
    }
}

impl Manager {
    pub(super) fn meter(&self, value: f32) -> Div {
        let p = self.palette();
        div()
            .h(px(4.))
            .w_full()
            .bg(rgb(p.line))
            .rounded_full()
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .w(relative(value))
                    .bg(rgb(p.accent)),
            )
    }

    fn download(&self, progress: &Value) -> Div {
        let mut area = self.column().gap_1();
        let name = progress["file_name"]
            .as_str()
            .unwrap_or_else(|| text(&progress["label"]));
        if !name.is_empty() {
            area = area.child(self.sub(name).truncate());
        }
        area = area.child(self.progress_stats(progress));
        if let Some(value) = progress::fraction(progress) {
            area = area.child(self.meter(value));
        }
        area
    }

    pub(super) fn activity(&self, cx: &Cx) -> Option<Div> {
        let mut area = self.column().gap_2();
        let mut visible = false;
        let mut pending = self.pending.iter().collect::<Vec<_>>();
        pending.sort_by_key(|(id, _)| *id);
        for (id, job) in pending {
            if job.retired.is_some()
                || self.relations.pending == Some(*id)
                || self.changes.job == Some(*id)
            {
                continue;
            }
            let Some(label) = job_label(job) else {
                continue;
            };
            visible = true;
            let progress = &job.progress;
            let mut row = self.row().justify_between().child(self.sub(label));
            // App updates own their blocking screen. Install downloads use
            // the progress dialog only until verification or extraction.
            if job.command == "stage_app_update" && !yes(&progress["finished"]) {
                row = row.child(self.button("common.cancelDownload", cx, |ui, _, _| {
                    if !ui.busy("cancel_download") {
                        ui.call("cancel_download", Value::Null, |_, _, _, _| {});
                    }
                }));
            }
            area = area.child(row);
            if let Some(done) = progress["zip"]["done"].as_u64() {
                let zip = &progress["zip"];
                let total = zip["total"].as_u64().unwrap_or_default();
                let tag = match text(&zip["phase"]) {
                    "info" if total == 0 => "mapPublish.inspectingZip",
                    "install" => "levelSet.zipInstalling",
                    _ => "levelSet.zipReading",
                };
                let name = percent_encoding::utf8_percent_encode(
                    text(&zip["current"]),
                    percent_encoding::NON_ALPHANUMERIC,
                );
                let position = done.saturating_add(1).min(total);
                area = area
                    .child(self.sub(&format!("{tag}?name={name}&done={position}&total={total}")));
                if let Some(value) = ratio(&zip["done"], &zip["total"]) {
                    area = area.child(self.meter(value));
                }
            }
            if let Some(sent) = progress["sent"].as_u64() {
                area = area.child(self.sub(&format!(
                    "{} / {}",
                    size_text(&json!(sent)),
                    size_text(&progress["total"])
                )));
                if let Some(value) = ratio(&progress["sent"], &progress["total"]) {
                    area = area.child(self.meter(value));
                }
            }
            if let Some(done) = progress["done"].as_u64() {
                area = area.child(self.sub(&format!(
                    "{done} / {}   {}",
                    progress["total"],
                    text(&progress["current"])
                )));
                if let Some(value) = ratio(&progress["done"], &progress["total"]) {
                    area = area.child(self.meter(value));
                }
            }
            for item in list(&progress["items"]) {
                let stage = text(&item["stage"]);
                let key = if job.command == "execute_mod_changes" {
                    format!(
                        "modChanges.apply.{}",
                        match stage {
                            "rolled_back" => "rolledBack",
                            "not_applied" => "notApplied",
                            _ => stage,
                        }
                    )
                } else {
                    format!(
                        "modChanges.item.{}",
                        if stage == "ready" { "prepared" } else { stage }
                    )
                };
                let name = item["label"]
                    .as_str()
                    .unwrap_or_else(|| text(&item["node_id"]));
                area = area.child(self.sub(&format!("{name} · {}", self.tr(&key))));
                if item["download"].is_object() {
                    area = area.child(self.download(&item["download"]));
                }
            }
            if progress["downloaded"].is_number() {
                area = area.child(self.download(progress));
            }
        }
        visible.then_some(area)
    }
}

#[cfg(test)]
mod tests {
    use super::{controls, json, merge_execution, ratio};

    #[test]
    fn transaction_progress_keeps_other_members_and_ignores_late_provisional_updates() {
        let mut current = json!({"zip":{"done":3}});
        for (plan, member, stage) in [
            ("p", "a", "applying"),
            ("p", "b", "processed"),
            ("p", "a", "rolled_back"),
            ("p", "a", "processed"),
            ("other", "b", "applied"),
        ] {
            merge_execution(
                &mut current,
                json!({"plan_id":plan,"items":[{"node_id":"m","member_key":member,"stage":stage}]}),
            );
        }
        assert_eq!(current["items"][0]["stage"], "rolled_back");
        assert_eq!(current["items"][1]["stage"], "processed");
        assert_eq!(current["zip"]["done"], 3);
    }

    #[test]
    fn locked_failures_offer_retry_and_unlock_on_the_same_route() {
        let mut race = json!({"id":"a","locked_id":0,"can_lock":true});
        assert_eq!(
            controls(&race, &json!({"id":0,"phase":"failed"})),
            ["unlock", "retry"]
        );
        let next = json!({"id":1,"phase":"downloading"});
        assert!(controls(&race, &next).is_empty());
        race["locked_id"] = json!(null);
        assert_eq!(controls(&race, &next), ["lock"]);
        assert_eq!(
            controls(&race, &json!({"id":2,"phase":"slow","can_requeue":true})),
            ["requeue"]
        );
    }

    #[test]
    fn unreported_sizes_show_bytes_without_an_invalid_progress_bar() {
        assert_eq!(ratio(&json!(0), &json!(0)), None);
        assert_eq!(ratio(&json!(50), &json!(null)), None);
        assert_eq!(ratio(&json!(128), &json!(64)), Some(1.0));
    }
}
