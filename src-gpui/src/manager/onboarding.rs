use super::*;

#[derive(Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Language,
    Waiting,
    Tutorial,
    Region,
    Checking,
    Failed,
    Closing,
    Ready,
}

#[derive(Default)]
pub(super) struct Onboarding {
    stage: Stage,
    pub example: Option<Entity<Manager>>,
    pub guide: Option<tutorial::Guide>,
    pub target: Option<tutorial::Target>,
    pub unwatched: Vec<String>,
    pub playing: bool,
}

impl Manager {
    pub(super) fn begin_session(&mut self) {
        self.updates.locked = true;
        self.call_result("native_preferences", Value::Null, |ui, result, w, c| {
            let mut value = result.unwrap_or_default();
            ui.updates.development = yes(&value["development"]);
            ui.updates.version = text(&value["version"]).into();
            if let Some(prefs) = value.get_mut("preferences") {
                ui.prefs = serde_json::from_value(prefs.take()).unwrap_or_default();
            }
            ui.publish = publish::Publisher::for_provider(&ui.prefs.publish_provider);
            ui.apply_theme(w, c);
            if LABELS.contains_key(&ui.prefs.locale) {
                ui.onboarding.stage = Stage::Waiting;
                ui.startup();
            } else {
                ui.call_result("get_install_language", Value::Null, |ui, result, _, _| {
                    ui.prefs.locale = startup::language(text(&result.unwrap_or_default()));
                    ui.language_prompt();
                });
            }
        });
    }

    pub(super) fn language_prompt(&mut self) {
        let mut choices = LABELS
            .iter()
            .map(|(code, label)| {
                (
                    label.clone(),
                    Rc::new(move |ui: &mut Manager, _: &mut Window, _: &mut Cx| {
                        ui.prefs.locale = code.clone();
                        ui.language_prompt();
                    }) as Handler,
                )
            })
            .collect::<Vec<_>>();
        choices.push((
            self.tr("startup.language.continue"),
            Rc::new(|ui, _, _| {
                ui.onboarding.stage = Stage::Waiting;
                ui.save_prefs();
                ui.startup();
            }),
        ));
        self.choices("startup.language.title", choices);
        let hint = self.tr("startup.language.hint");
        let dialog = self.dialog.as_mut().unwrap();
        dialog.kind = DialogKind::Language;
        dialog.body = hint;
    }

    pub(super) fn start_welcome(&mut self, w: &mut Window, c: &mut Cx) {
        if self.updates.locked {
            return;
        }
        if self.onboarding.stage == Stage::Ready {
            self.start_sources();
            return;
        }
        if self.onboarding.stage != Stage::Waiting {
            return;
        }
        self.announcements(false);
        let watched = list(&self.data("config")["tutorial_watched_steps"]);
        self.onboarding.unwatched = utilities::all_steps()
            .filter(|id| !watched.iter().any(|v| v == id))
            .map(str::to_owned)
            .collect();
        if self.onboarding.unwatched.is_empty() {
            self.check_region();
        } else {
            self.onboarding.stage = Stage::Tutorial;
            self.tutorial(None, 0, w, c);
        }
    }

    pub(super) fn finish_tutorial(&mut self, w: &mut Window, c: &mut Cx) {
        if let Some(guide) = self.onboarding.guide.take() {
            guide.restore_focus(w, c);
        }
        self.onboarding.example = None;
        self.onboarding.playing = false;
        self.onboarding.unwatched.clear();
        self.dialog = None;
        if self.onboarding.stage == Stage::Tutorial {
            self.navigate(Page::Overview, w, c);
            self.check_region();
        }
    }

    pub(super) fn can_dismiss(&self) -> bool {
        !matches!(self.onboarding.stage, Stage::Language | Stage::Closing)
            && !self.saving_config()
            && !self.saving_source()
            && !self.changes.committing()
    }

    pub(super) fn dismiss(&mut self, w: &mut Window, c: &mut Cx) {
        if !self.can_dismiss() {
            return;
        }
        match self.dialog.as_ref().map(|d| d.kind) {
            Some(DialogKind::SourceEditor { .. }) => return self.back_to_sources(),
            Some(DialogKind::Config) => return self.dismiss_config(c),
            Some(DialogKind::DiscardConfig) => return self.config_dialog("tools.unsaved"),
            _ => {}
        }
        self.cancel_readme();
        self.latest
            .insert("preview_mod_install_note", self.next + 1);
        if self.onboarding.playing {
            self.finish_tutorial(w, c);
        } else if matches!(self.onboarding.stage, Stage::Checking | Stage::Failed) {
            self.continue_offline();
        } else {
            self.cancel_dialog(w, c);
        }
    }

    fn check_region(&mut self) {
        self.onboarding.stage = Stage::Region;
        self.call_result("refresh_user_region", Value::Null, |ui, result, _, _| {
            if ui.onboarding.stage != Stage::Region {
                return;
            }
            match result {
                Ok(region) if region == "cn" => ui.ready(),
                Ok(_) => ui.probe(),
                Err(_) => ui.probe_failed("region"),
            }
        });
    }

    fn probe(&mut self) {
        self.onboarding.stage = Stage::Checking;
        self.choices(
            "startup.checking",
            vec![(
                self.tr("startup.continue"),
                Rc::new(|ui, _, _| ui.continue_offline()),
            )],
        );
        self.call_result("probe_startup_source", Value::Null, |ui, result, _, _| {
            if ui.onboarding.stage == Stage::Closing {
                ui.ready();
                return;
            }
            if ui.onboarding.stage != Stage::Checking {
                return;
            }
            let result = result.unwrap_or_default();
            if yes(&result["reachable"]) {
                ui.ready();
            } else {
                ui.probe_failed(result["failure_kind"].as_str().unwrap_or("network"));
            }
        });
    }

    fn probe_failed(&mut self, reason: &str) {
        self.onboarding.stage = Stage::Failed;
        self.choices(
            "startup.failed",
            vec![
                (
                    self.tr("common.action.retry"),
                    Rc::new(|ui, _, _| ui.check_region()),
                ),
                (
                    self.tr("startup.continue"),
                    Rc::new(|ui, _, _| ui.continue_offline()),
                ),
            ],
        );
        self.dialog.as_mut().unwrap().body = format!(
            "{}\n\n{}\n\n{}",
            self.tr(&format!("startup.failure.{reason}")),
            self.tr("startup.mainland"),
            self.tr("startup.international")
        );
    }

    fn continue_offline(&mut self) {
        self.onboarding.stage = Stage::Closing;
        self.info("startup.checking", &self.tr("common.loading"));
        self.call_result("cancel_startup_probe", Value::Null, |ui, _, _, _| {
            ui.ready()
        });
    }

    fn ready(&mut self) {
        if self.onboarding.stage == Stage::Ready
            || self.busy("probe_startup_source")
            || self.busy("cancel_startup_probe")
        {
            return;
        }
        self.onboarding.stage = Stage::Ready;
        self.dialog = None;
        self.start_sources();
    }
}
