//! All close paths (including the Dock and the updater) observe the same
//! draft checks. The host owns cancellation, file recovery and final exit.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Exit {
    Quit,
    Install,
    Website,
}

impl Exit {
    fn command(self) -> &'static str {
        match self {
            Self::Quit => "exit_app",
            Self::Install => "apply_staged_app_update",
            Self::Website => "open_app_update_website_and_exit",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Recovery {
    Transaction,
    Map,
}

impl Recovery {
    fn for_error(message: &str) -> Option<Self> {
        match message.split('?').next()? {
            "modChanges.recoveryRequired" => Some(Self::Transaction),
            "assetBundle.recoveryPending" | "levelSet.recoveryRequired" => Some(Self::Map),
            _ => None,
        }
    }
}

impl Manager {
    pub(super) fn quit(&mut self, _: &mut Window, cx: &mut Cx) {
        self.request_exit(Exit::Quit, cx);
    }

    pub(super) fn exiting(&self) -> bool {
        [Exit::Quit, Exit::Website, Exit::Install]
            .iter()
            .any(|action| self.busy(action.command()))
    }

    pub(super) fn request_exit(&mut self, action: Exit, cx: &mut Cx) {
        if self.exiting() {
            return;
        }
        if self.applying() || self.changes.active() || self.chef_busy() || self.saving_config() {
            self.report("cache.busy", true);
            cx.notify();
            return;
        }
        if action == Exit::Quit
            && self.chef.dirty()
            && !self.config_dirty(cx)
            && !self.draft_dirty()
        {
            self.quit_chefs();
            cx.notify();
            return;
        }
        let mut messages = Vec::new();
        if self.config_dirty(cx) {
            messages.push(self.tr("mapPublish.discardDraftTitle"));
        }
        if self.draft_dirty() {
            messages.push(self.tr("mapPublish.discardDraftConfirm"));
        }
        if self.chef.dirty() {
            messages.push(self.tr("diychef.leaveHint"));
        }
        let title = match action {
            Exit::Quit if self.draft_dirty() => "mapPublish.discardDraftTitle",
            Exit::Quit => "diychef.discard",
            Exit::Install => {
                messages.push(self.tr("update.installPending"));
                "update.applyNow"
            }
            Exit::Website => {
                messages.push(self.tr("update.downloadAndExitHelp"));
                "update.goToWebsite"
            }
        };
        if messages.is_empty() {
            self.confirm_exit(action);
        } else {
            self.ask(title, &messages.join("\n\n"), move |ui, _, _| {
                ui.confirm_exit(action)
            });
            if self.config_editor.is_some() {
                self.dialog.as_mut().unwrap().kind = DialogKind::DiscardConfig;
            }
        }
        cx.notify();
    }

    pub(super) fn confirm_exit(&mut self, action: Exit) {
        if self.exiting()
            || self.applying()
            || self.chef_busy()
            || self.saving_config()
            || (action == Exit::Install && !self.updates.staged)
            || (action == Exit::Website && !self.may_exit_to_website())
        {
            return;
        }
        if self.saving_preferences() {
            self.exit_after_save = Some(action);
            return;
        }
        // Keep unsaved drafts intact if the OS refuses an administrator prompt
        // or the host discovers a recovery that must be resolved first.
        let args = if action == Exit::Install {
            json!({"locale":self.prefs.locale})
        } else {
            Value::Null
        };
        self.call_result(
            action.command(),
            args,
            move |ui, result, w, c| match result {
                Ok(_) => crate::finish(c),
                Err(error) => {
                    ui.report(&error, true);
                    if ui.config_editor.is_some() {
                        ui.config_dialog(&error);
                    }
                    if let Some(recovery) = Recovery::for_error(&error) {
                        if ui.updates.locked {
                            ui.updates.recovery = Some(recovery);
                            ui.load_recoveries();
                        } else {
                            ui.navigate(Page::Recovery, w, c);
                            ui.report(&error, true);
                        }
                    } else if action == Exit::Install
                        && !error.starts_with("update.adminInstallCancelled")
                    {
                        ui.updates.staged = false;
                        ui.updates.failure = error;
                    }
                }
            },
        );
    }

    pub(super) fn load_recoveries(&mut self) {
        self.load("get_mod_change_recoveries");
        self.load("get_level_compression_recoveries");
    }

    pub(super) fn accept_recoveries(&mut self, key: &'static str, value: Value) {
        let resolved = match (self.updates.recovery, key) {
            (Some(Recovery::Transaction), "get_mod_change_recoveries") => value
                .as_array()
                .is_some_and(|items| items.iter().all(|v| yes(&v["archived"]))),
            (Some(Recovery::Map), "get_level_compression_recoveries") => {
                value.as_array().is_some_and(Vec::is_empty)
            }
            _ => false,
        };
        if resolved {
            self.updates.recovery = None;
            self.status.clear();
        }
        self.data.insert(key, value);
    }
}
