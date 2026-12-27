//! A dismissed view gives up its write authority immediately. A busy host
//! request keeps the staging it may still be reading until that request ends.
use super::*;

impl Manager {
    pub(in crate::manager) fn submit_change(
        &mut self,
        command: &'static str,
        args: Value,
        cancellable_transfer: bool,
        reply: impl FnOnce(&mut Self, Result<Value, String>, &mut Window, &mut Cx) + 'static,
    ) {
        let id = self.next + 1;
        let staging = self.changes.staging.clone();
        let lease = plan_id(&self.changes.plan).map(str::to_owned);
        let sent = self.submit(
            command,
            args,
            Box::new(move |ui, result, w, c| {
                if ui.changes.job != Some(id) {
                    ui.discard_change_reply(command, lease, staging, result.ok());
                    return;
                }
                ui.changes.job = None;
                ui.changes.cancellable_transfer = false;
                reply(ui, result, w, c);
            }),
        );
        if sent.is_some() {
            self.changes.job = Some(id);
            self.changes.cancellable_transfer = cancellable_transfer;
        } else if command == "execute_mod_changes" {
            self.complete_changes(false, "common.action.retry");
        } else {
            self.change_transport_failed(command);
        }
    }

    fn discard_change_reply(
        &mut self,
        command: &str,
        lease: Option<String>,
        mut staging: Staging,
        reply: Option<Value>,
    ) {
        let value = reply.as_ref().unwrap_or(&Value::Null);
        match command {
            "plan_mod_changes" => self.release_plan(plan_id(value).or(lease.as_deref()), true),
            "prepare_mod_changes" => {
                // A new prepared ID replaces the old lease; an error keeps the
                // original one. Never cancel a new transaction's current ID.
                self.release_plan(plan_id(&value["plan"]).or(lease.as_deref()), true);
            }
            "analyze_mod_source" => staging.preview = owned_string(&value["preview_id"]),
            "stage_map_source" | "stage_map_release" if yes(&value["staged"]) => {
                staging.map = owned_string(&value["path"]);
            }
            "cancel_mod_changes" if reply.is_some() => {}
            _ => self.release_plan(lease.as_deref(), true),
        }
        self.discard_staging(staging);
    }

    pub(super) fn cancel_plan(&mut self, id: Option<&str>) {
        self.release_plan(id, false);
    }

    fn release_plan(&mut self, id: Option<&str>, fence: bool) {
        if let Some(id) = id.filter(|id| !id.is_empty() && plan_id(&self.changes.plan) != Some(*id))
        {
            let request = self.call_result(
                "cancel_mod_changes",
                json!({"plan_id":id}),
                |ui, result, _, _| {
                    if let Err(error) = result
                        && !ui.changes.active()
                        && error_tag(&error) != "modChanges.planExpired"
                    {
                        // A background cleanup cannot replace the active dialog or
                        // clear the newer transaction. The host retains ownership.
                        ui.report_in_app(&error, true);
                    }
                },
            );
            if fence && let Some(job) = self.pending.get_mut(&request) {
                job.retired = Some(Retirement::Exclusive);
            }
        }
    }

    pub(super) fn discard_staging(&mut self, staging: Staging) {
        if let Some(id) = staging.preview {
            self.call_result(
                "cancel_mod_preview",
                json!({"preview_id":id}),
                |_, _, _, _| {},
            );
        }
        if let Some(path) = staging.map {
            self.call_result("discard_map_source", json!({"path":path}), |_, _, _, _| {});
        }
    }

    pub(in crate::manager) fn finish_changes(&mut self) {
        self.dialog = None;
        let changes = std::mem::take(&mut self.changes);
        if let Some(id) = changes.job {
            if let Some(job) = self.pending.get_mut(&id) {
                job.retired = Some(
                    if changes.cancellable_transfer
                        || plan_id(&changes.plan).is_some()
                        || job.command == "plan_mod_changes"
                    {
                        Retirement::Exclusive
                    } else {
                        Retirement::Reply
                    },
                );
            }
            if changes.cancellable_transfer && !self.busy("cancel_download") {
                // This IPC is global, not keyed. Applying remains gated until
                // this ACK AND the old worker release, whichever comes last.
                self.call_result("cancel_download", Value::Null, |_, _, _, _| {});
            }
        } else {
            self.cancel_plan(plan_id(&changes.plan));
            self.discard_staging(changes.staging);
        }
    }

    pub(in crate::manager) fn cancel_dialog(&mut self, w: &mut Window, c: &mut Cx) {
        if self.changes.committing() {
            return;
        }
        let job = self.changes.job;
        self.finish_changes();
        if let Some(id) = job {
            self.track_download(id, w, c);
        }
        self.flush_inventory_refresh();
    }

    pub(in crate::manager) fn change_cancelling(&self) -> bool {
        self.pending
            .values()
            .any(|job| job.retired == Some(Retirement::Exclusive))
            || self.busy("cancel_download") && self.transfer.is_none()
    }

    pub(in crate::manager) fn change_protects_preview(&self) -> bool {
        self.changes.active()
            || self.change_cancelling()
            || self.pending.values().any(|job| {
                matches!(
                    job.command,
                    "cancel_mod_changes"
                        | "cancel_mod_preview"
                        | "discard_map_source"
                        | "retry_mod_change_recovery"
                        | "pause_mod_change_recovery"
                        | "abandon_mod_change_recovery"
                ) || job.retired.is_some()
                    && matches!(job.command, "analyze_mod_source" | "stage_map_source")
            })
    }

    pub(in crate::manager) fn change_progress(&self) -> Option<&Value> {
        self.changes
            .job
            .and_then(|id| self.pending.get(&id))
            .map(|job| &job.progress)
    }

    pub(in crate::manager) fn accepts_change_progress(
        &self,
        id: u64,
        command: &str,
        progress: &Value,
    ) -> bool {
        self.changes.job != Some(id)
            || !matches!(command, "prepare_mod_changes" | "execute_mod_changes")
            || progress["plan_id"] == self.changes.plan["plan_id"]
    }
}

fn owned_string(value: &Value) -> Option<String> {
    value.as_str().filter(|v| !v.is_empty()).map(str::to_owned)
}
