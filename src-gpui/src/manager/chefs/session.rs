//! A chef draft belongs to one installation, scan and file revision. Keep
//! those three identities intact across validation, migration and navigation.
use super::*;

#[derive(Clone, Copy)]
enum AfterSave {
    Stay,
    Reload,
    Navigate(Page),
    Quit,
}

impl Editor {
    pub(super) fn read_only(&self) -> bool {
        self.snapshot["target"]["compatibility"] == "read_only"
    }

    fn clear(&mut self, pending_target: Option<String>) {
        *self = Self {
            generation: self.generation + 1,
            pending_target,
            ..Default::default()
        };
    }

    fn target(&self) -> Option<String> {
        self.snapshot["target"]["id"].as_str().map(str::to_owned)
    }

    pub(in crate::manager) fn clear_selected(&mut self) {
        self.selected.clear();
        self.selection.reset();
    }
}

impl Manager {
    pub(in crate::manager) fn chef_busy(&self) -> bool {
        [
            "validate_diychef_draft",
            "save_diychef_config",
            "initialize_diychef_config",
            "migrate_diychef_resources",
            "delete_diychef_resource",
            "open_diychef_editor",
        ]
        .iter()
        .any(|cmd| self.busy(cmd))
    }

    pub(super) fn chef_save_blocker(&self) -> Option<&'static str> {
        if self.chef.read_only() {
            Some("diychef.readOnly")
        } else if self.chef.stale
            || self.chef.snapshot["target"]["generation"]
                != self.data("get_local_mods")["generation"]
        {
            Some("diychef.staleTarget")
        } else if yes(&self.data("game")["kitchen_running"])
            && !yes(&self.chef.snapshot["target"]["supports_live_save"])
        {
            Some("diychef.gameRunning")
        } else if self.chef_busy() || self.busy("get_local_mods") {
            Some("common.loading")
        } else {
            None
        }
    }

    pub(in crate::manager) fn after_chef_scan(&mut self) {
        if !self.chef.empty()
            && self.chef.snapshot["target"]["generation"]
                != self.data("get_local_mods")["generation"]
        {
            if self.chef.dirty() {
                self.chef.stale = true;
            } else {
                self.chef.clear(None);
            }
        }
        if self.page == Page::Chefs && self.chef.empty() && !self.chef_busy() {
            let target = self.chef.pending_target.take();
            self.open_chefs(target);
        }
    }

    pub(in crate::manager) fn open_chefs(&mut self, target: Option<String>) {
        if self.chef_busy() || self.busy("get_local_mods") || self.chef.dirty() {
            return;
        }
        let generation = self.data("get_local_mods")["generation"]
            .as_u64()
            .unwrap_or_default();
        if generation == 0 {
            return;
        }
        self.call(
            "open_diychef_editor",
            json!({"generation":generation,"target_id":target}),
            move |ui, opened, w, c| {
                if ui.page != Page::Chefs || ui.chef.dirty() {
                    return;
                }
                if ui.data("get_local_mods")["generation"] != generation
                    || ui.busy("get_local_mods")
                {
                    ui.after_chef_scan();
                    return;
                }
                if opened["status"] == "ready" {
                    if !ui.chef_snapshot(opened["snapshot"].clone(), w, c) {
                        return;
                    }
                    ui.chef.migration_available = yes(&opened["migration_available"]);
                    ui.chef.legacy_paths = list(&opened["legacy_targets"])
                        .iter()
                        .map(|t| text(&t["display_path"]).to_owned())
                        .collect();
                    ui.chef.initializing_deferred =
                        ui.chef.snapshot["source"]["state"] == "missing";
                    ui.initialize_missing_chefs();
                    return;
                }
                ui.chef.clear(None);
                let mut options = vec![];
                for target in list(&opened["candidates"]) {
                    let id = text(&target["id"]).to_string();
                    options.push((
                        text(&target["display_path"]).into(),
                        Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                            ui.open_chefs(Some(id.clone()));
                        }) as Handler,
                    ));
                }
                if !options.is_empty() {
                    ui.choices("diychef.title", options);
                } else {
                    ui.report("common.state.notInstalled", false);
                }
            },
        );
    }

    pub(super) fn migrate_chefs(&mut self) {
        if !self.chef.migration_available
            || self.chef.dirty()
            || self.chef_save_blocker().is_some()
            || yes(&self.data("game")["kitchen_running"])
        {
            return;
        }
        // The destination is the selected modern installation. The legacy
        // targets (possibly recovered from the recycle bin) are sources only.
        let Some(id) = self.chef.target() else { return };
        let generation = self.chef.snapshot["target"]["generation"].clone();
        let body = format!(
            "{}\n{}\n→ {}",
            self.tr("diychef.migrationHint"),
            self.chef.legacy_paths.join("\n"),
            text(&self.chef.snapshot["target"]["display_path"])
        );
        self.ask("diychef.migrationImport", &body, move |ui, _, _| {
            if ui.chef.target().as_deref() != Some(&id)
                || ui.chef.dirty()
                || ui.chef_save_blocker().is_some()
                || yes(&ui.data("game")["kitchen_running"])
                || ui.chef.snapshot["target"]["generation"] != generation
            {
                ui.report("diychef.staleTarget", true);
                return;
            }
            let target = id.clone();
            ui.call_result(
                "migrate_diychef_resources",
                json!({"generation":generation,"target_id":id}),
                move |ui, result, _, _| {
                    // Either outcome can invalidate the backend inventory.
                    ui.chef.clear(Some(target));
                    ui.load("get_local_mods");
                    match result {
                        Ok(_) => ui.report("diychef.migrationDone", false),
                        Err(error) => ui.report(&error, true),
                    }
                },
            );
        });
    }

    pub(in crate::manager) fn chef_snapshot(
        &mut self,
        snapshot: Value,
        _: &mut Window,
        _: &mut Cx,
    ) -> bool {
        let Some(draft) = Draft::load(&snapshot) else {
            self.report("diychef.catalogUnavailable", true);
            return false;
        };
        let same_target =
            !self.chef.empty() && self.chef.snapshot["target"]["id"] == snapshot["target"]["id"];
        self.chef = Editor {
            snapshot,
            original: draft.clone(),
            draft,
            migration_available: same_target && self.chef.migration_available,
            legacy_paths: if same_target {
                std::mem::take(&mut self.chef.legacy_paths)
            } else {
                vec![]
            },
            generation: self.chef.generation + 1,
            ..Default::default()
        };
        true
    }

    pub(in crate::manager) fn chef_changed(&mut self, value: &Value) {
        let target = &self.chef.snapshot["target"];
        if self.chef.empty()
            || value["target_id"] != target["id"]
            || value["generation"] != target["generation"]
        {
            return;
        }
        if !self.chef.dirty() {
            if self.page == Page::Chefs {
                self.open_chefs(self.chef.target());
            } else {
                self.chef.clear(None);
            }
            return;
        }
        if yes(&value["resources_changed"]) || self.chef_busy() {
            self.chef.stale = true;
            return;
        }
        // A file watcher may report the editor's last successful write. An
        // unchanged host session proves that no new baseline was installed.
        let session = self.chef.snapshot["session_id"].clone();
        self.call_result(
            "open_diychef_editor",
            json!({"target_id":target["id"],"generation":target["generation"]}),
            move |ui, result, _, _| {
                if ui.chef.snapshot["session_id"] == session
                    && !result.is_ok_and(|view| view["snapshot"]["session_id"] == session)
                {
                    ui.chef.stale = true;
                    ui.report("diychef.staleScan", true);
                }
            },
        );
    }

    pub(super) fn chef_edit(&mut self, action: impl FnOnce(&mut Draft, &Value)) {
        if self.chef_busy() || self.chef.read_only() {
            return;
        }
        if let Err(tag) = self.chef.edit(action) {
            self.report(tag, true);
        }
    }

    pub(in crate::manager) fn initialize_missing_chefs(&mut self) {
        if self.page == Page::Chefs
            && self.chef.initializing_deferred
            && self.chef_save_blocker().is_none()
        {
            self.create_chefs_file(None);
        }
    }

    fn create_chefs_file(&mut self, next: Option<AfterSave>) {
        self.chef.initializing_deferred = false;
        let snap = &self.chef.snapshot;
        let session = snap["session_id"].clone();
        self.call_result(
            "initialize_diychef_config",
            json!({"session_id":session,"expected_revision":snap["source"]["revision"]}),
            move |ui, result, w, c| {
                if ui.chef.snapshot["session_id"] != session {
                    return;
                }
                let snapshot = match result {
                    Ok(view)
                        if view["source"]["state"] == "present"
                            && view["target"]["id"] == ui.chef.snapshot["target"]["id"] =>
                    {
                        view
                    }
                    Ok(_) => return ui.chef_error("diychef.targetChanged"),
                    Err(error) => return ui.chef_error(&error),
                };
                let mut changes = ui.chef.dirty().then(|| ui.chef.draft.clone());
                if !ui.chef_snapshot(snapshot, w, c) {
                    return;
                }
                if let Some(draft) = &mut changes {
                    draft.rebase(&ui.chef.original);
                    ui.chef.draft = draft.clone();
                }
                if let Some(next) = next {
                    if ui.chef.dirty() {
                        ui.validate_chefs(next);
                    } else {
                        ui.after_chef_save(next, w, c);
                    }
                }
            },
        );
    }

    fn chef_error(&mut self, error: &str) {
        if matches!(
            error.split('?').next().unwrap_or_default(),
            "diychef.conflict"
                | "diychef.writtenReadFailed"
                | "diychef.targetChanged"
                | "diychef.sessionExpired"
                | "diychef.staleScan"
        ) {
            self.chef.stale = true;
        }
        self.report(error, true);
    }

    pub(in crate::manager) fn save_chefs(&mut self) {
        self.validate_chefs(AfterSave::Stay);
    }

    fn validate_chefs(&mut self, next: AfterSave) {
        if self.chef.empty() || self.onboarding.playing {
            return;
        }
        if let Some(reason) = self.chef_save_blocker() {
            return self.report(reason, true);
        }
        if self.chef.snapshot["source"]["state"] == "missing" {
            return self.create_chefs_file(Some(next));
        }
        if !self.chef.dirty() {
            return;
        }
        let session = self.chef.snapshot["session_id"].clone();
        let draft = self.chef.draft.clone();
        self.call_result(
            "validate_diychef_draft",
            json!({"session_id":session,"draft":draft}),
            move |ui, result, w, c| {
                let result = match result {
                    Ok(v) => v,
                    Err(error) => return ui.chef_error(&error),
                };
                if ui.chef.snapshot["session_id"] != session || ui.chef.draft != draft {
                    return ui.report("diychef.staleScan", true);
                }
                if let Some(reason) = ui.chef_save_blocker() {
                    return ui.report(reason, true);
                }
                let mut lines = list(&result["diagnostics"])
                    .iter()
                    .map(|d| ui.tr(text(&d["code"])))
                    .collect::<Vec<_>>();
                if yes(&result["save_blocking"]) {
                    lines.insert(0, ui.tr("diychef.validationBlocked"));
                    return ui.info("diychef.changesTitle", &lines.join("\n"));
                }
                let changes = list(&result["changes"]);
                let acknowledgements = changes
                    .iter()
                    .map(|change| text(&change["id"]).into())
                    .collect::<Vec<String>>();
                let save = move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                    if ui.chef.snapshot["session_id"] != session || ui.chef.draft != draft {
                        return ui.report("diychef.staleScan", true);
                    }
                    if let Some(reason) = ui.chef_save_blocker() {
                        return ui.report(reason, true);
                    }
                    let mut pending = draft.clone();
                    pending
                        .acknowledged_change_ids
                        .clone_from(&acknowledgements);
                    ui.call_result(
                        "save_diychef_config",
                        json!({"session_id":session,"draft":pending}),
                        move |ui, result, w, c| {
                            let snapshot = match result {
                                Ok(s) => s,
                                Err(error) => return ui.chef_error(&error),
                            };
                            if !ui.chef_snapshot(snapshot, w, c) {
                                return;
                            }
                            let status = if yes(&ui.chef.snapshot["target"]["supports_live_save"]) {
                                "diychef.savedLive"
                            } else {
                                "diychef.saved"
                            };
                            ui.after_chef_save(next, w, c);
                            ui.report(status, false);
                        },
                    );
                };
                if changes.is_empty() {
                    save(ui, w, c);
                } else {
                    for change in changes {
                        lines.push(format!(
                            "{} → {}",
                            text(&change["before"]),
                            text(&change["after"])
                        ));
                    }
                    ui.ask("diychef.confirmSave", &lines.join("\n"), save);
                }
            },
        );
    }

    fn after_chef_save(&mut self, next: AfterSave, w: &mut Window, c: &mut Cx) {
        match next {
            AfterSave::Stay => {}
            AfterSave::Quit => self.confirm_exit(exit::Exit::Quit),
            AfterSave::Reload => {
                self.chef.clear(None);
                self.load("get_local_mods");
            }
            AfterSave::Navigate(page) => {
                self.chef.clear(None);
                self.navigate(page, w, c);
            }
        }
    }

    fn confirm_chef_leave(&mut self, next: AfterSave) {
        let mut choices: Vec<(String, Handler)> = vec![];
        if self.chef_save_blocker().is_none() {
            choices.push((
                self.tr("diychef.saveAndLeave"),
                Rc::new(move |ui, _, _| ui.validate_chefs(next)),
            ));
        }
        choices.push((
            self.tr("diychef.discard"),
            Rc::new(move |ui, w, c| ui.after_chef_save(next, w, c)),
        ));
        self.choices("diychef.leaveTitle", choices);
        self.dialog.as_mut().unwrap().body = self.tr("diychef.leaveHint");
    }

    pub(in crate::manager) fn leave_chefs(&mut self, page: Page) -> bool {
        if self.chef_busy() {
            self.report("cache.busy", true);
            return false;
        }
        if self.chef.dirty() {
            self.confirm_chef_leave(AfterSave::Navigate(page));
            return false;
        }
        self.chef.clear(None);
        true
    }

    pub(in crate::manager) fn quit_chefs(&mut self) {
        self.confirm_chef_leave(AfterSave::Quit);
    }

    pub(super) fn reload_chefs(&mut self, w: &mut Window, c: &mut Cx) {
        if self.chef_busy() {
            return;
        }
        if self.chef.dirty() {
            self.confirm_chef_leave(AfterSave::Reload);
        } else {
            self.after_chef_save(AfterSave::Reload, w, c);
        }
    }

    pub(in crate::manager) fn undo_chef(&mut self, _: &mut Window, _: &mut Cx) {
        if !self.chef_busy()
            && !self.chef.fitting()
            && !self.chef.read_only()
            && !self.chef.stale
            && let Some(previous) = self.chef.undo.pop()
        {
            self.chef.draft = previous;
        }
    }
}
