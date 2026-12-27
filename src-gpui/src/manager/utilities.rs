use super::*;
use std::sync::LazyLock;

pub(super) const FEEDBACK_CHANNELS: [(&str, &str); 4] = [
    (
        "tools.arcadeModFeedbackGroup1",
        "https://qm.qq.com/q/Uo7nhlbWiA",
    ),
    (
        "tools.arcadeModFeedbackGroup2",
        "https://qm.qq.com/q/7CpekB9FYc",
    ),
    (
        "tools.modManagerFeedbackGroup",
        "https://qm.qq.com/q/LN93oZTyUg",
    ),
    (
        "tools.modManagerFeedbackDiscord",
        "https://discord.gg/nPt3nbr3WG",
    ),
];

static TUTORIAL: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(
        env!("OUT_DIR"),
        "/messages.json.tutorial"
    )))
    .unwrap()
});

pub(super) fn all_steps() -> impl Iterator<Item = &'static str> {
    list(&TUTORIAL)
        .iter()
        .flat_map(|section| list(&section["steps"]).iter().map(|step| text(&step["id"])))
}

impl Manager {
    pub(super) fn clear_display_cache(&mut self, command: &str) {
        // An older thumbnail/owner request must not repopulate the cache
        // after the user clears it. Preserve open editors and their drafts.
        if matches!(
            command,
            "clear_repository_avatars" | "clear_cache" | "reset_ui"
        ) {
            self.latest.insert("get_repository_avatars", self.next + 1);
            self.avatars = Default::default();
        }
        if matches!(command, "clear_diychef_cache" | "clear_cache" | "reset_ui") {
            self.latest.insert("native_chef_thumbnail", self.next + 1);
            self.chef.clear_thumbnails();
        }
    }

    pub(super) fn clear_one_cache(&mut self, command: &'static str, result: &Value) -> bool {
        let tag = match command {
            "clear_repository_avatars" => "tools.clearedCachedAvatarS",
            "clear_level_set_cache" => "tools.clearedCachedLevelInfoS",
            "clear_diychef_cache" => "tools.clearedChefCache",
            _ => return false,
        };
        self.clear_display_cache(command);
        self.report(
            &format!("{tag}?count={}", result.as_u64().unwrap_or_default()),
            false,
        );
        true
    }

    pub(super) fn tutorial(
        &mut self,
        section: Option<usize>,
        index: usize,
        w: &mut Window,
        c: &mut Cx,
    ) {
        self.onboarding.playing = true;
        let steps = list(&TUTORIAL)
            .iter()
            .enumerate()
            .filter(|(i, _)| section.is_none_or(|s| s == *i))
            .flat_map(|(_, s)| list(&s["steps"]).iter())
            .filter(|step| {
                self.onboarding.unwatched.is_empty()
                    || self.onboarding.unwatched.iter().any(|id| step["id"] == *id)
            })
            .collect::<Vec<_>>();
        let Some(&step) = steps.get(index) else {
            self.finish_tutorial(w, c);
            return;
        };
        let page = match text(&step["route"]) {
            "overview" => Page::Overview,
            "mods-online" => Page::OnlineMods,
            "mods-local" => Page::LocalMods,
            "maps-online" => Page::OnlineMaps,
            "levels" => Page::LocalMaps,
            "rename" => Page::Rename,
            "diychef" => Page::Chefs,
            "tools" => Page::Tools,
            "settings" => Page::Settings,
            _ => self
                .onboarding
                .example
                .as_ref()
                .map_or(self.page, |ui| ui.read(c).page),
        };
        self.guide_step(step, index, steps.len(), w, c);
        self.show_example(page, text(&step["id"]), w, c);
        let last = index + 1 == steps.len();
        let mut actions: Vec<(String, Handler)> = vec![];
        if index > 0 {
            actions.push((
                self.tr("tutorial.prev"),
                Rc::new(move |ui, w, c| ui.tutorial(section, index - 1, w, c)),
            ));
        }
        let ids = steps.iter().map(|s| s["id"].clone()).collect::<Vec<_>>();
        actions.push((
            self.tr("tutorial.skip"),
            Rc::new(move |ui, w, c| {
                ui.record_tutorial_steps(json!(ids));
                ui.finish_tutorial(w, c);
            }),
        ));
        actions.push((
            self.tr(if last {
                "tutorial.done"
            } else {
                "tutorial.next"
            }),
            Rc::new(move |ui, w, c| {
                ui.record_tutorial_steps(json!([step["id"]]));
                if last {
                    ui.finish_tutorial(w, c);
                } else {
                    ui.tutorial(section, index + 1, w, c);
                }
            }),
        ));
        let title = self.tr(text(&step["titleKey"]));
        self.choices(&title, actions);
        self.dialog.as_mut().unwrap().body = self.tr(text(&step["bodyKey"]));
    }

    fn record_tutorial_steps(&mut self, ids: Value) {
        self.call_result(
            "save_settings",
            json!({"patch":{"tutorial_watched_steps":ids}}),
            |ui, result, _, _| {
                if let Ok(config) = result
                    && let Some(current) = ui.data.get_mut("config")
                {
                    current["tutorial_watched_steps"] = config["tutorial_watched_steps"].clone();
                }
            },
        );
    }

    fn tutorial_sections(&mut self) {
        let choices = list(&TUTORIAL)
            .iter()
            .enumerate()
            .map(|(index, s)| {
                (
                    self.tr(text(&s["titleKey"])),
                    Rc::new(move |ui: &mut Self, w: &mut Window, c: &mut Cx| {
                        ui.tutorial(Some(index), 0, w, c);
                    }) as Handler,
                )
            })
            .collect();
        self.choices("tutorial.manager.title", choices);
    }

    fn logs(&mut self, kind: &'static str) {
        self.call(
            "list_log_files",
            json!({"kind":kind}),
            move |ui, files, _, _| {
                if list(&files).is_empty() {
                    ui.info("tools.logs", &ui.tr("tools.empty"));
                    return;
                }
                let actions = list(&files)
                    .iter()
                    .map(|file| {
                        let args = json!({"kind":kind,"id":file["id"]});
                        (
                            text(&file["name"]).into(),
                            Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                                ui.log_detail(args.clone());
                            }) as Handler,
                        )
                    })
                    .collect();
                ui.choices("tools.logs", actions);
            },
        );
    }

    fn log_detail(&mut self, args: Value) {
        self.call("read_log", args.clone(), move |ui, result, w, c| {
            let path = text(&result["path"]).to_owned();
            let copy = args.clone();
            ui.choices(
                "tools.logs",
                vec![
                    (
                        ui.tr("tools.copyLogFile"),
                        Rc::new(move |ui, _, _| {
                            ui.call("copy_log_file", copy.clone(), |ui, _, _, _| {
                                ui.report("tools.logFileCopied", false)
                            });
                        }),
                    ),
                    (
                        ui.tr("tools.clearLog"),
                        Rc::new(move |ui, _, _| {
                            let args = args.clone();
                            ui.ask("tools.clearLog", &path, move |ui, _, _| {
                                ui.perform("clear_log", args.clone())
                            });
                        }),
                    ),
                ],
            );
            let dialog = ui.dialog.as_mut().unwrap();
            dialog.body = text(&result["path"]).into();
            dialog.editor = Some(c.new(|c| {
                TextareaState::new(w, c).default_value(text(&result["content"]).to_owned())
            }));
        });
    }

    fn maintenance(&mut self, repair: bool) {
        self.call("inspect_diy_maintenance",json!({"repair":repair}),move |ui,preview,_,_|{
            let diy=&preview["diy_level"];
            let mut lines=vec![text(&preview["game_directory"]).to_string(),text(&preview["plugins_directory"]).to_string(),
                text(&diy["dll_path"]).to_string()];
            for (field,warning) in [("savefiles_path","tools.diySkipSaves"),("levels_path","tools.diySkipLevels")]{
                if let Some(path)=diy[field].as_str(){lines.push(path.into());}
                else if repair{lines.push(ui.tr(warning));}
            }
            for package in list(&preview["repair_packages"]){
                lines.push(format!("{}   {}",text(&package["label"]),text(&package["tag"])));
            }
            if yes(&preview["game_running"]){ui.report("common.gameRunning",true);return;}
            let (cmd,args)=if repair{
                ("repair_diy_levels",json!({"request":{"revision":preview["revision"],"skip_missing_savefiles":diy["savefiles_path"].is_null(),
                    "skip_missing_levels":diy["levels_path"].is_null()}}))
            }else{("backup_diy_savefiles",json!({"revision":preview["revision"]}))};
            ui.ask(if repair{"tools.diyConfirmRepair"}else{"tools.diyCreateBackup"},&lines.join("\n"),move |ui,_,_|{
                ui.call(cmd,args.clone(),|ui,result,_,_|{
                    let message=ui.tr(result["message"].as_str().unwrap_or("tools.diySaveBackupDone"));
                    let path=text(&result["backup_path"]);
                    ui.info("tools.diyMaintenance",&format!("{message}\n{path}"));
                    ui.reload();
                });
            });
        });
    }

    pub(super) fn cleanup(&mut self) {
        self.call(
            "inspect_level_common_cleanup",
            Value::Null,
            |ui, result, _, _| {
                if yes(&result["game_running"]) {
                    ui.report("common.gameRunning", true);
                    return;
                }
                let files = list(&result["pairs"])
                    .iter()
                    .map(|v| format!("{}  →  {}", text(&v["misplaced"]), text(&v["canonical"])))
                    .collect::<Vec<_>>();
                if files.is_empty() {
                    ui.report("levelPreview.commonClear", false);
                    return;
                }
                ui.ask(
                    "levelPreview.commonConfirm",
                    &files.join("\n"),
                    move |ui, _, _| {
                        ui.call(
                            "apply_level_common_cleanup",
                            json!({"revision":result["revision"]}),
                            |ui, result, _, _| {
                                ui.info("tools.diyBackupPath", text(&result["backup_path"]));
                                ui.reload();
                            },
                        );
                    },
                );
            },
        );
    }

    pub(super) fn recovery_record_status(&self, record: &Value) -> String {
        let state = text(&record["state"]);
        if matches!(state, "automatic" | "paused" | "abandoned") {
            self.tr(&format!("modChanges.transactionRecovery.state.{state}"))
        } else {
            self.tr("modChanges.relation.unknown")
        }
    }

    pub(super) fn recovery_record_paths(&self, record: &Value) -> String {
        list(&record["paths"])
            .iter()
            .map(|v| text(&v["path"]))
            .filter(|path| !path.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn recovery(&self, cx: &Cx) -> Div {
        let mut page = self.column();
        let records = list(self.data("get_mod_change_recoveries"));
        let compression = list(self.data("get_level_compression_recoveries"));
        if records.is_empty() && compression.is_empty() {
            let loading = self.busy("get_mod_change_recoveries")
                || self.busy("get_level_compression_recoveries");
            return self.empty_state(
                "shield-check",
                if loading {
                    "common.loading"
                } else {
                    "modChanges.transactionRecovery.empty"
                },
                "",
            );
        }
        for record in records {
            let args = json!({"transaction_id":record["id"],"revision":record["revision"]});
            let paths = self.recovery_record_paths(record);
            let mut card = self
                .card()
                .child(self.section_title("clock-arrow-left", &self.recovery_record_status(record)))
                .child(self.sub(text(&record["id"])))
                .child(self.sub(&paths));
            for key in ["application_error", "recovery_error", "legacy_error"] {
                if let Some(error) = record[key].as_str() {
                    card = card.child(self.sub(error).text_color(rgb(self.palette().danger)));
                }
            }
            if yes(&record["can_decide"]) {
                let mut abandon = args.clone();
                let risk = !yes(&record["scope_known"]);
                abandon["high_risk"] = json!(risk);
                card = card.child(
                    self.row()
                        .child(self.confirm_button(
                            "modChanges.transactionRecovery.retry",
                            paths.clone(),
                            "retry_mod_change_recovery",
                            args.clone(),
                            cx,
                        ))
                        .child(self.confirm_button(
                            "modChanges.transactionRecovery.pause",
                            paths.clone(),
                            "pause_mod_change_recovery",
                            args,
                            cx,
                        ))
                        .child(self.danger_button(
                            "trash",
                            "modChanges.transactionRecovery.abandon",
                            cx,
                            move |ui, _, _| {
                                let abandon = abandon.clone();
                                let title = if risk {
                                    "modChanges.transactionRecovery.highRiskConfirm"
                                } else {
                                    "modChanges.transactionRecovery.abandon"
                                };
                                ui.ask(title, &paths, move |ui, _, _| {
                                    ui.perform("abandon_mod_change_recovery", abandon.clone())
                                });
                            },
                        )),
                );
            }
            page = page.child(card);
        }
        if !compression.is_empty() {
            page = page.child(
                self.section_title("archive-restore", "modChanges.compressionRecovery.title"),
            );
        }
        for record in compression {
            let args = json!({"recovery_id":record["id"]});
            let body = format!(
                "{}\n{}\n{}",
                text(&record["source_path"]),
                text(&record["backup_path"]),
                text(&record["restore_error"])
            );
            page = page.child(
                self.card().child(self.sub(&body)).child(
                    self.row()
                        .child(self.confirm_button(
                            "modChanges.compressionRecovery.retry",
                            body.clone(),
                            "retry_level_compression_recovery",
                            args.clone(),
                            cx,
                        ))
                        .child(self.confirm_button(
                            "modChanges.compressionRecovery.ignore",
                            body,
                            "ignore_level_compression_recovery",
                            args,
                            cx,
                        )),
                ),
            );
        }
        page
    }

    fn tool_logs(&self, cx: &Cx) -> Div {
        let mut panel = self.section("file-text", "tools.logs");
        for (icon, title, description, kind) in [
            (
                "server",
                "tools.openRustLog",
                "tools.detailedRecordOfInstallsDownloadsAndFileOperations",
                "rust",
            ),
            (
                "monitor",
                "tools.openFrontendLog",
                "tools.uiRenderingAndIpcCalls",
                "frontend",
            ),
            (
                "triangle-alert",
                "tools.openCrashLog",
                "tools.diagnosticsFromAbnormalExits",
                "crash",
            ),
        ] {
            panel = panel
                .child(self.entry_row(icon, title, description, cx, move |ui, _, _| ui.logs(kind)));
        }
        panel
    }

    fn tool_caches(&self, cx: &Cx) -> Div {
        let mut panel = self
            .section("database", "tools.cache")
            .child(
                self.entry_row(
                    "hard-drive",
                    "cache.title",
                    "cache.keepsRecovery",
                    cx,
                    |ui, w, c| ui.open_tool(Panel::Cache, w, c),
                )
                .tutorial_target(self, "tools-cache"),
            )
            .child(
                self.entry_row(
                    "archive-restore",
                    "recycle.openRecycleBin",
                    "recycle.reviewDeletedModsRestoreThemOrDeletePermanently",
                    cx,
                    |ui, w, c| ui.open_tool(Panel::Recycle, w, c),
                )
                .tutorial_target(self, "tools-recycle"),
            );
        for (icon, title, hint, command) in [
            (
                "image",
                "tools.clearAvatarCache",
                "tools.deletesDownloadedRepositoryAvatarsTheyWillBeFetchedAgainTheNextTimeYouOpenTheModInstallPage",
                "clear_repository_avatars",
            ),
            (
                "map",
                "tools.clearLevelCache",
                "tools.deletesParsedMapInfoItWillBeReparsedTheNextTimeYouOpenTheMapPage",
                "clear_level_set_cache",
            ),
            (
                "chef-hat",
                "tools.clearChefCache",
                "tools.clearChefCacheDescription",
                "clear_diychef_cache",
            ),
        ] {
            panel = panel.child(self.entry_row(icon, title, hint, cx, move |ui, _, _| {
                ui.ask(title, hint, move |ui, _, _| {
                    ui.perform(command, Value::Null)
                });
            }));
        }
        panel
    }

    fn tool_maintenance(&self, cx: &Cx) -> Div {
        let progress = self.data("get_level_compression_progress");
        let conversion = format!(
            "{}  {}%   {}",
            self.tr("levelPreview.conversionTitle"),
            progress["percent"].as_u64().unwrap_or_default(),
            text(&progress["current"])
        );
        self.section("wrench", "tools.diyMaintenance")
            .child(self.entry_row(
                "cloud-upload",
                "mapPublish.publishEntry",
                "mapPublish.subtitle",
                cx,
                |ui, w, c| ui.navigate(Page::Publish, w, c),
            ))
            .child(
                self.entry_row("wrench", "tools.diyRepair", "", cx, |ui, _, _| {
                    ui.maintenance(true)
                }),
            )
            .child(
                self.entry_row("save", "tools.diySaveBackup", "", cx, |ui, _, _| {
                    ui.maintenance(false)
                }),
            )
            .child(self.entry_row(
                "database-backup",
                "modChanges.transactionRecovery.title",
                "",
                cx,
                |ui, w, c| ui.navigate(Page::Recovery, w, c),
            ))
            .child(self.entry_row(
                "folder-search",
                "levelPreview.commonCheck",
                conversion.trim(),
                cx,
                |ui, _, _| ui.cleanup(),
            ))
    }

    fn tool_configuration(&self, cx: &Cx) -> Div {
        let root = text(self.data("get_manager_data_directory")).to_owned();
        self.section("sliders-horizontal", "tools.configuration")
            .child(self.entry_row(
                "folder-open",
                "tools.openManagerDataDirectory",
                &root,
                cx,
                |ui, _, _| ui.perform("open_manager_data_directory", Value::Null),
            ))
            .child(
                self.entry_row("folder-input", "tools.migrateData", "", cx, |ui, w, c| {
                    if ui.chef.dirty() {
                        ui.report("diychef.leaveHint", true);
                        return;
                    }
                    ui.pick(true, w, c, |ui, path, _, _| {
                        let current = text(ui.data("get_manager_data_directory"))
                            .trim_end_matches(['/', '\\']);
                        let folder = current.rsplit(['/', '\\']).next().unwrap_or_default();
                        let target = std::path::Path::new(&path).join(folder);
                        let body = format!(
                            "{}\n{}\n{}\n{}",
                            ui.tr("tools.migrateDataConfirm")
                                .replace("{folder}", folder),
                            current,
                            target.display(),
                            ui.tr("tools.migrateDataExit")
                        );
                        ui.ask("tools.migrateDataAndExit", &body, move |ui, _, _| {
                            ui.perform(
                                "migrate_manager_data",
                                json!({"parent_directory":path,"locale":ui.prefs.locale}),
                            );
                        });
                    });
                })
                .tutorial_target(self, "tools-data-migration"),
            )
            .child(
                self.entry_row(
                    "trash",
                    "tools.clearAllConfig",
                    "tools.clearAllConfigDescription",
                    cx,
                    move |ui, _, _| {
                        if ui.chef.dirty() {
                            ui.report("diychef.leaveHint", true);
                            return;
                        }
                        let body = format!(
                            "{}\n{}\n{}",
                            ui.tr("tools.clearAllConfigConfirm"),
                            root,
                            ui.tr("tools.clearAllConfigExit")
                        );
                        ui.ask("tools.clearAllConfigAndExit", &body, |ui, _, _| {
                            ui.perform("clear_all_config", json!({"locale":ui.prefs.locale}))
                        });
                    },
                )
                .tutorial_target(self, "tools-data-reset"),
            )
    }

    fn tool_advanced(&self, cx: &Cx) -> Div {
        self.section("settings", "tools.advanced")
            .child(self.entry_row(
                "rotate-ccw",
                "tutorial.replay",
                "tutorial.replayDescription",
                cx,
                |ui, w, c| ui.tutorial(None, 0, w, c),
            ))
            .child(self.entry_row(
                "book-open",
                "tutorial.manager.title",
                "tutorial.manager.description",
                cx,
                |ui, _, _| ui.tutorial_sections(),
            ))
            .child(
                self.entry_row("bell", "announcements.title", "", cx, |ui, _, _| {
                    ui.show_announcements()
                }),
            )
            .child(
                self.entry_row("terminal", "tools.openDeveloperTools", "", cx, |_, w, c| {
                    w.toggle_inspector(c)
                }),
            )
            .child(self.entry_row(
                "panels-top-left",
                "tools.resetWindowState",
                "tools.restoreTheDefaultLayoutWhenTheWindowIsMisplaced",
                cx,
                |ui, _, _| {
                    ui.ask("tools.resetWindowState", "common.reset", |ui, _, _| {
                        ui.call("reset_ui", Value::Null, |ui, result, w, c| {
                            ui.clear_display_cache("reset_ui");
                            ui.reset_window(w, c);
                            ui.report(text(&result["message"]), false);
                            ui.reload();
                        });
                    })
                },
            ))
    }

    fn tool_feedback(&self, cx: &Cx) -> Div {
        let mut panel = self.section("headphones", "tools.feedbackChannels");
        for (key, url) in FEEDBACK_CHANNELS {
            panel = panel.child(
                self.entry_row("external-link", key, "", cx, move |ui, _, _| {
                    ui.open_release_link(url)
                }),
            );
        }
        panel.child(
            self.entry_row("coffee", "tools.supportDevelopment", "", cx, |ui, _, _| {
                ui.info(
                    "tools.supportDevelopment",
                    &ui.tr(
                        "tools.allFeaturesStayFreeSponsorshipsFundServersAndDevelopmentThankYou",
                    ),
                );
                let image = Image::from_bytes(
                    ImageFormat::Jpeg,
                    include_bytes!("../../../src/assets/collectionCode.jpg").to_vec(),
                );
                let label = ui.tr("tools.buyTheAuthorACoffee");
                ui.dialog
                    .as_mut()
                    .unwrap()
                    .pictures
                    .push((label, Arc::new(image)));
            })
            .tutorial_target(self, "tools-sponsor"),
        )
    }

    pub(super) fn utilities(&self, width: f32, cx: &Cx) -> Div {
        let stacked = width / self.zoom() < 820.;
        div()
            .flex()
            .gap_4()
            .when(stacked, |el| el.flex_col())
            .child(
                self.column()
                    .gap_4()
                    .when(!stacked, |el| el.flex_1())
                    .child(self.tool_maintenance(cx))
                    .child(self.tool_caches(cx))
                    .child(self.tool_configuration(cx)),
            )
            .child(
                self.column()
                    .gap_4()
                    .when(!stacked, |el| el.flex_1())
                    .child(self.tool_logs(cx).tutorial_target(self, "tools-logs"))
                    .child(
                        self.tool_advanced(cx)
                            .tutorial_target(self, "tools-advanced"),
                    )
                    .child(
                        self.tool_feedback(cx)
                            .tutorial_target(self, "tools-feedback"),
                    ),
            )
    }
}
