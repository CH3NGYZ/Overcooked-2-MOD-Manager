//! One intention, one host-owned plan, one final write authorization.
use super::*;
use crate::manager::imports::SourceStep;

mod lifetime;
mod recovery;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::manager) enum Phase {
    #[default]
    Idle,
    Source,
    Planning,
    Preparing,
    Reviewing,
    Conflict,
    Recovery,
    Recovering,
    Failed,
    Blocked,
    Executing,
}

#[derive(Clone, Default)]
struct Staging {
    map: Option<String>,
    preview: Option<String>,
}

#[derive(Default)]
pub(in crate::manager) struct Changes {
    run: u64,
    revision: u64,
    pub(in crate::manager) phase: Phase,
    pub(in crate::manager) job: Option<u64>,
    cancellable_transfer: bool,
    install: bool,
    pub(in crate::manager) dropped_zip: bool,
    pub(in crate::manager) resources_open: bool,
    pub(in crate::manager) source: Option<SourceStep>,
    pub(in crate::manager) request: Value,
    plan: Value,
    review: Option<Rc<ChangeReview>>,
    staging: Staging,
    scope: Option<String>,
    replanned: bool,
    revised: bool,
    recovery_stale: bool,
    pub(in crate::manager) manifest: Option<Rc<Value>>,
}

impl Changes {
    pub(in crate::manager) fn active(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub(in crate::manager) fn committing(&self) -> bool {
        matches!(self.phase, Phase::Executing | Phase::Recovering)
    }
}

fn package_intent(request: &Value) -> bool {
    request["map_import"].is_object()
        || list(&request["roots"]).iter().any(|root| {
            root["candidate_id"].is_string() || text(&root["node_id"]).starts_with("preview:")
        })
}

fn has_writes(plan: &Value) -> bool {
    [
        "actions",
        "file_changes",
        "file_conflict_removals",
        "untracked_overwrites",
        "recovery_conflicts",
    ]
    .iter()
    .any(|key| !list(&plan[key]).is_empty())
        || plan["recovery_approval"].is_string()
        || !plan["overwrite_approval"].is_null()
        || plan["retired_mod_copies"]
            .as_object()
            .is_some_and(|groups| groups.values().any(|copies| !list(copies).is_empty()))
}

fn recovery_review(plan: &Value) -> bool {
    !list(&plan["recovery_conflicts"]).is_empty() || plan["recovery_approval"].is_string()
}

fn overwrite_token(plan: &Value, dropped_zip: bool) -> Result<Option<&str>, ()> {
    let offer = &plan["overwrite_approval"];
    if offer.is_null() {
        return Ok(None);
    }
    let paths = list(&offer["paths"]);
    if !dropped_zip
        || paths.is_empty()
        || paths.iter().any(|path| !table::resource_path(text(path)))
    {
        return Err(());
    }
    offer["token"]
        .as_str()
        .filter(|token| !token.trim().is_empty())
        .map(Some)
        .ok_or(())
}

fn plan_id(plan: &Value) -> Option<&str> {
    plan["plan_id"].as_str().filter(|id| !id.is_empty())
}

fn error_tag(error: &str) -> &str {
    error.split(['?', ':', '：']).next().unwrap_or_default()
}

impl Manager {
    pub(in crate::manager) fn begin_changes(&mut self, install: bool) -> bool {
        if self.changing() || self.updates.locked || self.exiting() {
            return false;
        }
        if self.busy("cancel_mod_changes") {
            self.report("cache.busy", true);
            return false;
        }
        self.changes = Changes {
            run: self.next + 1,
            install,
            ..Default::default()
        };
        true
    }

    pub(in crate::manager) fn remember_mod_preview(&mut self, id: String) {
        self.changes.staging.preview = Some(id);
    }

    pub(in crate::manager) fn remember_map_stage(&mut self, path: String) {
        self.changes.staging.map = Some(path);
    }

    pub(in crate::manager) fn plan(&mut self, request: Value) {
        if self.begin_changes(package_intent(&request)) {
            self.plan_changes(request);
        }
    }

    pub(in crate::manager) fn plan_changes(&mut self, request: Value) {
        self.changes.request = request.clone();
        self.set_change_dialog(Phase::Planning, String::new(), vec![]);
        self.submit_change(
            "plan_mod_changes",
            json!({"request":request}),
            false,
            |ui, result, _, _| match result {
                Ok(plan) => ui.accept_change_plan(plan, false),
                Err(error) => ui.failed_plan(&error),
            },
        );
    }

    fn accept_change_plan(&mut self, plan: Value, prepared_reply: bool) {
        let scope = plan["replan_scope"].as_str();
        let previous = &self.changes.plan;
        self.changes.revised |= prepared_reply && plan_id(previous) != plan_id(&plan);
        if self
            .changes
            .scope
            .as_deref()
            .is_some_and(|first| Some(first) != scope)
        {
            self.changes.plan = plan;
            self.finish_changes();
            self.report("modChanges.targetChanged", true);
            return;
        }
        if self.changes.scope.is_none() {
            self.changes.scope = scope.map(str::to_owned);
        }
        let overwrite = overwrite_token(&plan, self.changes.dropped_zip);
        let reviewed_overwrite = yes(&plan["prepared"]) && matches!(overwrite, Ok(Some(_)));
        self.changes.review = Some(Rc::new(self.change_review(&plan, reviewed_overwrite, &[])));
        self.changes.plan = plan;
        let plan = &self.changes.plan;
        if plan["status"] != "ready" || !list(&plan["blockers"]).is_empty() {
            if list(&plan["blockers"]).iter().any(|b| {
                ["code", "message"]
                    .iter()
                    .any(|key| error_tag(text(&b[*key])) == recovery::REQUIRED)
            }) {
                self.load_change_recovery();
                return;
            }
            let reason = if plan["status"] == "incomplete" {
                "modChanges.incomplete"
            } else {
                "modChanges.unsatisfiable"
            };
            self.set_change_dialog(
                Phase::Blocked,
                self.tr(reason),
                self.retry_action("modChanges.retry"),
            );
            return;
        }
        if plan_id(plan).is_none() || prepared_reply && !yes(&plan["prepared"]) {
            self.failed_plan("modChanges.notPrepared");
            return;
        }
        if !yes(&plan["prepared"]) {
            self.prepare_changes();
            return;
        }
        let Ok(overwrite) = overwrite_token(plan, self.changes.dropped_zip) else {
            self.failed_plan("modChanges.overwriteApprovalRequired");
            return;
        };
        let recovery = recovery_review(plan);
        let conflicts = list(&plan["recovery_conflicts"]);
        if recovery
            && (text(&plan["recovery_approval"]).trim().is_empty()
                || self.changes.recovery_stale
                || conflicts.is_empty()
                || conflicts.iter().any(|c| {
                    text(&c["transaction_id"]).is_empty()
                        || !list(&c["paths"])
                            .iter()
                            .any(|path| !text(path).trim().is_empty())
                }))
        {
            self.failed_plan("modChanges.recoveryConflictChanged");
            return;
        }
        if !has_writes(plan) {
            // No-op is a result, not a runnable approval. Give up ownership
            // immediately but retain the selected target for the explanation.
            let id = plan_id(plan).map(str::to_owned);
            self.changes.plan["plan_id"] = Value::Null;
            self.set_change_dialog(Phase::Blocked, self.tr("modChanges.noChanges"), vec![]);
            self.cancel_plan(id.as_deref());
            let staging = std::mem::take(&mut self.changes.staging);
            self.discard_staging(staging);
            return;
        }
        let simple = !self.changes.install
            && !self.changes.replanned
            && !self.changes.revised
            && simple_toggle(&self.changes.request, plan);
        if simple {
            self.execute_changes(None, None);
            return;
        }
        let package = self.changes.install
            || list(&plan["actions"]).iter().any(|action| {
                matches!(
                    text(&action["kind"]),
                    "install" | "replace" | "upgrade" | "downgrade"
                )
            });
        let label = if overwrite.is_some() {
            "modChanges.review.confirmOverwriteInstall"
        } else if recovery {
            "modChanges.transactionRecovery.confirmConflict"
        } else if package {
            "native.confirmInstall"
        } else {
            "modChanges.confirm"
        };
        if yes(&self.data("game")["kitchen_running"]) {
            self.failed_plan("common.gameRunning");
            return;
        }
        let body = self
            .changes
            .manifest
            .as_ref()
            .map_or_else(String::new, |offer| self.manifest_summary(offer));
        let approval = recovery.then(|| text(&plan["recovery_approval"]).to_owned());
        let overwrite = overwrite.map(str::to_owned);
        if let Some(offer) = &self.changes.manifest {
            self.changes.review = Some(Rc::new(self.change_review(
                plan,
                overwrite.is_some(),
                &self.manifest_paths(offer),
            )));
        }
        self.set_change_dialog(
            Phase::Reviewing,
            body,
            vec![(
                self.tr(label),
                Rc::new(move |ui, _, _| {
                    ui.execute_changes(approval.as_deref(), overwrite.as_deref())
                }),
            )],
        );
    }

    fn prepare_changes(&mut self) {
        let id = self.changes.plan["plan_id"].clone();
        self.set_change_dialog(Phase::Preparing, String::new(), vec![]);
        self.submit_change(
            "prepare_mod_changes",
            json!({"plan_id":id}),
            true,
            |ui, result, _, _| {
                let outcome = match result {
                    Ok(value) => value,
                    Err(error) => json!({"error":error}),
                };
                if let Some(error) = outcome["error"].as_str() {
                    match error_tag(error) {
                        "download.cancelled" => {
                            ui.finish_changes();
                            ui.report(error, false);
                        }
                        _ if outcome["manifestOverwrite"].is_object() => {
                            ui.overwrite(
                                Rc::new(outcome["manifestOverwrite"].clone()),
                                Default::default(),
                            );
                        }
                        tag => {
                            let refresh = tag == "modChanges.inventoryChanged"
                                || tag == "modChanges.targetChanged"
                                    && !ui.changes.request["map_import"].is_object();
                            if !(refresh && ui.replan()) {
                                ui.failed_plan(error);
                            }
                        }
                    }
                } else {
                    let mut outcome = outcome;
                    ui.accept_change_plan(outcome["plan"].take(), true);
                }
            },
        );
    }

    fn execute_changes(&mut self, approval: Option<&str>, overwrite: Option<&str>) {
        let plan = &self.changes.plan;
        let direct_switch =
            self.changes.phase == Phase::Preparing || self.changes.phase == Phase::Planning;
        if !(self.changes.phase == Phase::Reviewing
            || direct_switch
                && !self.changes.install
                && !self.changes.replanned
                && !self.changes.revised
                && simple_toggle(&self.changes.request, plan))
            || self.changes.job.is_some()
            || !yes(&plan["prepared"])
            || plan["status"] != "ready"
            || !list(&plan["blockers"]).is_empty()
            || plan_id(plan).is_none()
            || recovery_review(plan) != approval.is_some()
            || overwrite_token(plan, self.changes.dropped_zip) != Ok(overwrite)
            || (overwrite.is_some() && self.changes.phase != Phase::Reviewing)
            || approval.is_some_and(|proof| {
                self.changes.recovery_stale || plan["recovery_approval"] != proof
            })
        {
            return;
        }
        if self.updates.locked || yes(&self.data("game")["kitchen_running"]) {
            self.failed_plan(if self.updates.locked {
                "update.inProgress"
            } else {
                "common.gameRunning"
            });
            return;
        }
        let mut args = json!({"plan_id":plan["plan_id"]});
        if let Some(approval) = approval {
            args["recovery_approval"] = json!(approval);
        }
        if let Some(overwrite) = overwrite {
            args["overwrite_approval"] = json!(overwrite);
        }
        // Change phase and revoke all actions before sending. Never retry an
        // apply because of a transport error; a journal may already exist.
        self.set_change_dialog(Phase::Executing, String::new(), vec![]);
        self.submit_change(
            "execute_mod_changes",
            args,
            false,
            |ui, result, _, _| match result {
                Ok(outcome) => {
                    let ok = yes(&outcome["ok"]);
                    if !ok && error_tag(text(&outcome["message"])) == recovery::REQUIRED {
                        ui.load_change_recovery();
                        return;
                    }
                    if !ok && yes(&outcome["replan_available"]) && ui.replan() {
                        return;
                    }
                    let message = text(&outcome["message"]);
                    if !ok && error_tag(message) == "modChanges.overwriteApprovalRequired" {
                        ui.failed_plan(message);
                    } else {
                        ui.complete_changes(ok, message);
                    }
                }
                Err(error) if error_tag(&error) == recovery::REQUIRED => ui.load_change_recovery(),
                Err(error) if error_tag(&error) == "modChanges.overwriteApprovalRequired" => {
                    ui.failed_plan(&error)
                }
                Err(error) => ui.complete_changes(false, &error),
            },
        );
    }

    fn complete_changes(&mut self, ok: bool, message: &str) {
        if ok {
            self.changes.plan = Value::Null; // Host consumed the plan.
        }
        self.finish_changes();
        if error_tag(message) == "modChanges.transactionApplyFailed" {
            self.report_in_app(message, true);
        } else {
            self.report(message, !ok);
        }
        if ok {
            self.reload();
        } else {
            self.load("get_mod_change_recoveries");
        }
    }

    fn replan(&mut self) -> bool {
        if self.changes.replanned
            || self.changes.scope.is_none()
            || self.changes.manifest.is_some()
            || self.updates.locked
        {
            return false;
        }
        self.request_again(self.changes.request.clone());
        true
    }

    pub(in crate::manager) fn request_again(&mut self, request: Value) {
        self.changes.replanned = true;
        self.changes.revised = true;
        self.changes.recovery_stale = false;
        self.set_change_dialog(Phase::Planning, String::new(), vec![]);
        // Keep the old plan visible while the host releases its global session
        // lease, but never reuse the old Dialog's approval callback.
        if let Some(id) = plan_id(&self.changes.plan).map(str::to_owned) {
            self.submit_change(
                "cancel_mod_changes",
                json!({"plan_id":id}),
                false,
                move |ui, result, _, _| {
                    if let Err(error) = result
                        && error_tag(&error) != "modChanges.planExpired"
                    {
                        ui.failed_plan(&error);
                        return;
                    }
                    ui.changes.plan = Value::Null;
                    ui.plan_changes(request);
                },
            );
        } else {
            self.plan_changes(request);
        }
    }

    fn retry_action(&self, label: &str) -> Vec<(String, Handler)> {
        vec![(
            self.tr(label),
            Rc::new(|ui, _, _| {
                if ui.updates.locked || yes(&ui.data("game")["kitchen_running"]) {
                    ui.failed_plan(if ui.updates.locked {
                        "update.inProgress"
                    } else {
                        "common.gameRunning"
                    });
                    return;
                }
                if ui.changes.request.is_null() {
                    if let Some(source) = ui.changes.source.clone() {
                        ui.run_change_source(source);
                    }
                } else {
                    let mut request = ui.changes.request.clone();
                    if let Some(fields) = request.as_object_mut() {
                        fields.remove("manifestConflictSelections");
                        fields.remove("manifestOverwrite");
                    }
                    ui.changes.manifest = None;
                    ui.request_again(request);
                }
            }),
        )]
    }

    fn change_transport_failed(&mut self, command: &str) {
        if matches!(
            command,
            "get_mod_change_recoveries" | "retry_mod_change_recovery" | "pause_mod_change_recovery"
        ) {
            self.offer_change_recovery(&Value::Null, Some("common.action.retry"));
        } else {
            self.failed_plan("common.action.retry");
        }
    }

    pub(in crate::manager) fn failed_plan(&mut self, message: &str) {
        if error_tag(message) == recovery::REQUIRED {
            self.load_change_recovery();
            return;
        }
        let source_failure = self.changes.request.is_null() && self.changes.source.is_some();
        let (error, paths) = crate::locale::change_diagnostic(&self.prefs.locale, message);
        let resource = self.tr("modChanges.category.file");
        let paths = paths
            .iter()
            .map(|path| (resource.clone(), path.as_str()))
            .collect::<Vec<_>>();
        self.show_change_details(&paths, true);
        let body = if source_failure {
            self.changes
                .source
                .as_ref()
                .and_then(SourceStep::label)
                .map_or_else(|| error.clone(), |label| format!("{label}\n\n{error}"))
        } else {
            error
        };
        self.set_change_dialog(
            Phase::Failed,
            body,
            self.retry_action(if source_failure {
                "common.action.retry"
            } else {
                "modChanges.retry"
            }),
        );
    }

    pub(in crate::manager) fn recovery_changed(&mut self) {
        if self.changes.phase == Phase::Preparing {
            self.changes.recovery_stale = true;
        } else if self.changes.phase == Phase::Reviewing && recovery_review(&self.changes.plan) {
            self.changes.recovery_stale = true;
            self.failed_plan("modChanges.recoveryConflictChanged");
        }
        if !matches!(self.changes.phase, Phase::Recovery | Phase::Recovering) {
            self.load("get_mod_change_recoveries");
        }
    }

    pub(in crate::manager) fn change_game_changed(&mut self) {
        if self.changes.phase == Phase::Reviewing && yes(&self.data("game")["kitchen_running"]) {
            self.failed_plan("common.gameRunning");
        }
    }

    pub(in crate::manager) fn set_change_dialog(
        &mut self,
        phase: Phase,
        body: String,
        actions: Vec<(String, Handler)>,
    ) {
        self.changes.phase = phase;
        self.changes.resources_open = false;
        self.changes.revision += 1;
        let run = self.changes.run;
        let revision = self.changes.revision;
        let actions = actions
            .into_iter()
            .map(|(label, handler)| {
                let guard: Handler = Rc::new(move |ui, w, c| {
                    if ui.changes.run == run
                        && ui.changes.revision == revision
                        && ui.changes.phase == phase
                    {
                        handler(ui, w, c);
                    }
                });
                (label, guard)
            })
            .collect();
        self.choices("modChanges.title", actions);
        let dialog = self.dialog.as_mut().unwrap();
        dialog.kind = DialogKind::ChangeTransaction(run);
        dialog.body = body;
    }

    pub(in crate::manager) fn change_stage_caption(&self) -> Option<String> {
        let progress = self.change_progress();
        let label = match self.changes.phase {
            Phase::Source => self
                .changes
                .source
                .as_ref()
                .map_or("common.loading", SourceStep::caption),
            Phase::Planning => "modChanges.phase.planning",
            Phase::Preparing => match progress.map(|p| text(&p["stage"])) {
                Some("resolving") => "modChanges.preparation.resolving",
                Some("downloading") => "modChanges.preparation.downloading",
                Some("verifying") => "modChanges.preparation.verifying",
                Some("finalizing" | "ready") => "modChanges.preparation.finalizing",
                _ => "modChanges.phase.preparing",
            },
            Phase::Reviewing => "modChanges.phase.applyReview",
            Phase::Executing => "modChanges.phase.executing",
            Phase::Recovery if self.changes.job.is_some() => "common.loading",
            Phase::Recovery => "modChanges.transactionRecovery.title",
            Phase::Recovering => "modChanges.phase.executing",
            Phase::Idle | Phase::Conflict | Phase::Blocked | Phase::Failed => return None,
        };
        Some(self.tr(label))
    }

    pub(in crate::manager) fn change_review_frame(&self) -> Option<Rc<ChangeReview>> {
        self.changes.review.clone()
    }

    pub(in crate::manager) fn change_resource_toggle(&self) -> impl Fn(&mut Self) + use<> {
        let run = self.changes.run;
        let revision = self.changes.revision;
        move |ui| {
            if ui.changes.run == run
                && ui.changes.revision == revision
                && ui
                    .changes
                    .review
                    .as_ref()
                    .is_some_and(|review| review.has_resources())
            {
                ui.changes.resources_open = !ui.changes.resources_open;
            }
        }
    }

    pub(super) fn show_change_details(&mut self, extra: &[(String, &str)], include_plan: bool) {
        let plan = if include_plan {
            &self.changes.plan
        } else {
            &Value::Null
        };
        self.changes.review = Some(Rc::new(self.change_review(plan, false, extra)));
    }
}
