use super::*;
use race::Ranking;
use std::time::Instant;

pub(in crate::manager) struct Transfer {
    pub(super) id: u64,
    pub(super) file: String,
    pub(super) focus: FocusHandle,
    previous: Option<FocusHandle>,
    pub(super) cancelled: bool,
    pub(super) segments: bool,
    pub(super) volumes: bool,
    pub(super) routes: HashMap<String, Ranking>,
    pub(super) error: String,
}

// Preparation snapshots include queued, already verified and replaced
// packages. Only the active, unfinished download owns the shared dialog.
pub(super) fn current<'a>(command: &str, progress: &'a Value) -> Option<&'a Value> {
    let p = match command {
        "stage_map_source" | "stage_map_release" | "analyze_mod_source" | "install_bepinex"
        | "repair_diy_levels" => progress,
        "prepare_mod_changes" if progress["stage"] == "downloading" => {
            let active = progress["active_node_id"].as_str()?;
            let item = list(&progress["items"])
                .iter()
                .find(|item| item["node_id"] == active && item["stage"] == "downloading")?;
            &item["download"]
        }
        _ => return None,
    };
    (p["downloaded"].is_u64() && !yes(&p["finished"]) && p["phase"] != "finished").then_some(p)
}

impl Manager {
    pub(in crate::manager) fn track_download(&mut self, id: u64, w: &mut Window, c: &mut Cx) {
        let progress = self
            .pending
            .get(&id)
            .filter(|job| job.retired.is_none())
            .and_then(|job| current(job.command, &job.progress));
        let Some(progress) = progress else {
            if let Some(state) = self.transfer.take_if(|s| s.id == id)
                && state.focus.contains_focused(w, c)
            {
                if let Some(previous) = state.previous {
                    w.focus(&previous, c)
                } else {
                    w.blur(c)
                }
            }
            return;
        };
        let file = progress["file_name"]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                crate::locale::backend_message(&self.prefs.locale, text(&progress["label"]))
            });
        let state = self.transfer.get_or_insert_with(|| {
            let previous = w.focused(c);
            let focus = c.focus_handle();
            w.focus(&focus, c);
            Transfer {
                id,
                file: file.clone(),
                focus,
                previous,
                cancelled: false,
                segments: false,
                volumes: false,
                routes: HashMap::new(),
                error: String::new(),
            }
        });
        if state.id != id || state.file != file {
            state.id = id;
            state.file = file;
            state.segments = false;
            state.volumes = false;
            state.cancelled = false;
            state.error.clear();
            state.routes.clear();
        }
        let mut rankings = std::mem::take(&mut state.routes);
        let mut schedule = false;
        let now = Instant::now();
        for race in std::iter::once(&progress["race"]).chain(
            list(&progress["volumes"])
                .iter()
                .map(|v| &v["progress"]["race"]),
        ) {
            let Some(key) = race["id"].as_str() else {
                continue;
            };
            let mut order = rankings.remove(key).unwrap_or_default();
            schedule |= order.update(race, now);
            state.routes.insert(key.into(), order);
        }
        if schedule {
            c.spawn(async move |view, c| {
                c.background_executor().timer(race::GRACE).await;
                let _ = view.update(c, |ui, c| {
                    if ui.transfer.as_ref().is_some_and(|s| s.id == id) {
                        c.notify()
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn cancel_download(&mut self, id: u64, w: &mut Window, c: &mut Cx) {
        let Some(state) = self.transfer.as_ref().filter(|s| s.id == id) else {
            return;
        };
        if self.changes.job == Some(id) {
            // Revoke the transaction before sending the global cancel. A
            // prepare reply can otherwise publish a review before its ACK.
            self.cancel_dialog(w, c);
            return;
        }
        if self.busy("cancel_download") || state.cancelled {
            return;
        }
        self.call_result("cancel_download", Value::Null, move |ui, result, _, _| {
            let Some(state) = ui.transfer.as_mut().filter(|s| s.id == id) else {
                return;
            };
            match result {
                Ok(_) => state.cancelled = true,
                Err(error) => {
                    state.error = crate::locale::backend_message(&ui.prefs.locale, &error)
                }
            }
        });
    }

    pub(super) fn control_route(&mut self, id: u64, race: &str, args: Value) {
        if self.busy("control_download_race")
            || self.busy("cancel_download")
            || !self
                .transfer
                .as_ref()
                .is_some_and(|s| s.id == id && !s.cancelled && s.routes.contains_key(race))
        {
            return;
        }
        let key = race.to_owned();
        self.call_result("control_download_race", args, move |ui, result, _, _| {
            if let Some(state) = ui
                .transfer
                .as_mut()
                .filter(|s| s.id == id && s.routes.contains_key(&key))
            {
                state.error = result
                    .err()
                    .map(|error| crate::locale::backend_message(&ui.prefs.locale, &error))
                    .unwrap_or_default();
            }
        });
    }

    pub(in crate::manager) fn download_failed(
        &mut self,
        label: String,
        error: &str,
        retry: Handler,
    ) {
        if error.starts_with("download.cancelled") {
            self.report(error, false);
            return;
        }
        self.choices(
            "tools.downloadFailed",
            vec![(self.tr("common.action.retry"), retry)],
        );
        let dialog = self.dialog.as_mut().unwrap();
        dialog.kind = DialogKind::DownloadFailure;
        let reason = crate::locale::backend_message(&self.prefs.locale, error);
        dialog.body = if label.is_empty() {
            reason
        } else {
            format!("{label}\n\n{reason}")
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{Value, current, json};
    #[test]
    fn only_the_active_preparation_item_can_show_a_download() {
        let mut progress = json!({"stage":"downloading","active_node_id":"a","items":[
            {"node_id":"b","stage":"downloading","download":{"downloaded":22}},
            {"node_id":"a","stage":"downloading","download":{"downloaded":44}}
        ]});
        let get = |p: &Value| current("prepare_mod_changes", p).map(|d| d["downloaded"].clone());
        assert_eq!(get(&progress), Some(json!(44)));
        progress["items"][1]["download"]["finished"] = json!(true);
        assert_eq!(get(&progress), None);
        progress["active_node_id"] = json!("b");
        assert_eq!(get(&progress), Some(json!(22)));
        progress["stage"] = json!("verifying");
        assert_eq!(get(&progress), None);
        assert!(current("stage_app_update", &json!({"downloaded":10})).is_none());
    }
}
