//! An unfinished journal is explicitly authorized by recovery id + revision,
//! never by the installation button.
use super::*;

pub(super) const REQUIRED: &str = "modChanges.recoveryRequired";
const TITLE: &str = "modChanges.transactionRecovery.title";

fn known_archive(record: &Value) -> bool {
    record["archived"] == true && record["scope_known"] == true && !text(&record["id"]).is_empty()
}

impl Manager {
    pub(super) fn load_change_recovery(&mut self) {
        self.changes.review = None;
        self.set_change_dialog(Phase::Recovery, self.recovery_message(), vec![]);
        self.submit_change(
            "get_mod_change_recoveries",
            Value::Null,
            false,
            |ui, result, _, _| match result {
                Ok(records) if records.is_array() => ui.offer_change_recovery(&records, None),
                Ok(_) => ui.offer_change_recovery(&Value::Null, Some(REQUIRED)),
                Err(error) => ui.offer_change_recovery(&Value::Null, Some(&error)),
            },
        );
    }

    fn recovery_message(&self) -> String {
        format!("{}\n\n{}", self.tr(REQUIRED), self.tr(TITLE))
    }

    pub(super) fn offer_change_recovery(&mut self, records: &Value, detail: Option<&str>) {
        let mut body = self.recovery_message();
        let mut error_paths = vec![];
        let mut diagnostic = |body: &mut String, error: &str| {
            let (summary, paths) = crate::locale::change_diagnostic(&self.prefs.locale, error);
            body.push('\n');
            body.push_str(&summary);
            error_paths.extend(paths);
        };
        if let Some(detail) = detail {
            diagnostic(&mut body, detail);
        }
        let active: Vec<_> = list(records).iter().filter(|r| !known_archive(r)).collect();
        let mut actions: Vec<(String, Handler)> = vec![];
        let mut paths = vec![];
        for record in &active {
            let id = text(&record["id"]);
            let state = text(&record["state"]);
            let status = self.recovery_record_status(record);
            let heading = format!("{id} · {status}");
            body.push_str(&format!("\n\n{heading}"));
            paths.extend(
                list(&record["paths"])
                    .iter()
                    .map(|path| (heading.clone(), text(&path["path"]))),
            );
            for key in ["application_error", "recovery_error", "legacy_error"] {
                if let Some(error) = record[key].as_str() {
                    diagnostic(&mut body, error);
                }
            }
            if !yes(&record["can_decide"])
                || id.is_empty()
                || text(&record["revision"]).is_empty()
                || !matches!(state, "automatic" | "paused" | "abandoned")
            {
                continue;
            }
            for (retry, key) in [(true, "retry"), (false, "pause")] {
                if !retry && state == "paused" {
                    continue;
                }
                let mut label = self.tr(&format!("modChanges.transactionRecovery.{key}"));
                if active.len() != 1 {
                    label.push_str(&format!(" · {id}"));
                }
                let args = json!({"transaction_id":id,"revision":record["revision"]});
                actions.push((
                    label,
                    Rc::new(move |ui, _, _| ui.decide_change_recovery(retry, args.clone())),
                ));
            }
        }
        if active.is_empty() && records.is_array() {
            actions.push((
                self.tr("modChanges.retry"),
                Rc::new(|ui, _, _| ui.plan_after_recovery()),
            ));
        } else if actions.is_empty() {
            actions.push((
                self.tr("common.action.refresh"),
                Rc::new(|ui, _, _| ui.load_change_recovery()),
            ));
        }
        paths.extend(
            error_paths
                .iter()
                .map(|path| (self.tr("modChanges.category.file"), path.as_str())),
        );
        self.show_change_details(&paths, false);
        self.set_change_dialog(Phase::Recovery, body, actions);
    }

    fn decide_change_recovery(&mut self, retry: bool, args: Value) {
        if self.changes.job.is_some()
            || self.updates.locked
            || self.changes.phase != Phase::Recovery
        {
            return;
        }
        let command = if retry {
            "retry_mod_change_recovery"
        } else {
            "pause_mod_change_recovery"
        };
        let body = self
            .dialog
            .as_ref()
            .map(|d| d.body.clone())
            .unwrap_or_else(|| self.recovery_message());
        let attempted = text(&args["transaction_id"]).to_owned();
        self.set_change_dialog(Phase::Recovering, body, vec![]);
        self.submit_change(command, args, false, move |ui, result, _, _| {
            match result {
                Ok(records) if records.is_array() => {
                    ui.data.insert("get_mod_change_recoveries", records.clone());
                    if retry
                        && list(&records).iter().all(|r| {
                            // An unrelated known pause permits planning; the host
                            // will still detect any overlap in the fresh plan.
                            known_archive(r)
                                || (r["scope_known"] == true
                                    && r["state"] == "paused"
                                    && !text(&r["id"]).is_empty()
                                    && r["id"] != attempted)
                        })
                    {
                        // Hosts may deliver the inventory invalidation before
                        // or after the Retry reply. Both feed the same drain.
                        ui.defer_inventory_refresh(inventory_refresh::Scope::Mods);
                        ui.plan_after_recovery();
                    } else {
                        ui.offer_change_recovery(&records, None);
                    }
                }
                Ok(_) => ui.offer_change_recovery(&Value::Null, Some(REQUIRED)),
                Err(error) => ui.offer_change_recovery(&Value::Null, Some(&error)),
            }
        });
    }

    fn plan_after_recovery(&mut self) {
        self.changes.replanned = true;
        self.changes.revised = true;
        let mut request = self.changes.request.clone();
        if request.is_null() {
            if let Some(source) = self.changes.source.clone() {
                self.run_change_source(source);
            }
            return;
        }
        self.changes.manifest = None;
        if let Some(fields) = request.as_object_mut() {
            fields.remove("manifestConflictSelections");
            fields.remove("manifestOverwrite");
        }
        self.request_again(request);
    }
}
