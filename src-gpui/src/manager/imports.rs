use super::*;

mod picker;

#[cfg(all(test, feature = "visual-check"))]
mod interaction_tests;

#[derive(Clone)]
pub(super) struct SourceStep {
    command: &'static str,
    args: Value,
    replacement: Option<String>,
}

impl SourceStep {
    fn new(command: &'static str, args: Value, replacement: Option<String>) -> Self {
        Self {
            command,
            args,
            replacement,
        }
    }

    fn file(map: bool, kind: &str, value: &str) -> Self {
        let command = if map {
            "stage_map_source"
        } else {
            "analyze_mod_source"
        };
        Self::new(command, json!({"source":{"kind":kind,"value":value}}), None)
    }

    fn remote(&self) -> bool {
        self.command == "stage_map_release" || self.args["source"]["kind"] == "url"
    }

    pub(super) fn label(&self) -> Option<&str> {
        self.args["asset_name"].as_str().or_else(|| {
            self.args["source"]["value"].as_str().and_then(|source| {
                let file = source.split('?').next()?.rsplit(['/', '\\']).next()?;
                (!file.is_empty()).then_some(file)
            })
        })
    }

    pub(super) fn caption(&self) -> &'static str {
        if self.remote() {
            "modChanges.preparation.downloading"
        } else if self.command == "stage_map_source" {
            "mapPublish.inspectingZip"
        } else {
            "modsOnline.preInstallCheck"
        }
    }
}

impl Manager {
    pub(super) fn receive_drop(
        &mut self,
        paths: &[std::path::PathBuf],
        window: &mut Window,
        cx: &mut Cx,
    ) {
        let file_type = match paths.first() {
            None => "none",
            Some(path) => match path.extension() {
                Some(ext) if ext.eq_ignore_ascii_case("zip") => "zip",
                Some(ext) if ext.eq_ignore_ascii_case("dll") => "dll",
                _ => "other",
            },
        };
        let chooser = self.choosing_source();
        let zip_only = self.page == Page::Publish || (chooser && self.install_types() == ".zip");
        let result = if self.updates.locked {
            "update_gate"
        } else if !matches!(
            self.page,
            Page::OnlineMods | Page::LocalMods | Page::OnlineMaps | Page::LocalMaps | Page::Publish
        ) {
            "no_consumer"
        } else if paths.is_empty() {
            "no_path"
        } else if (self.dialog.is_some() && !chooser)
            || self.popup.is_some()
            || self.menu.is_some()
            || self.preview.is_some()
            || self.applying()
            || self.revalidating_inventory()
            || self.busy("cancel_mod_changes")
            || self.exiting()
        {
            "busy"
        } else if file_type == "other" || (zip_only && file_type != "zip") {
            "unsupported_type"
        } else {
            "dispatched"
        };
        // Match the audit contract without ever forwarding dropped paths to the log.
        self.call_result("record_file_drop",json!({"result":result,"file_type":file_type,"count":paths.len(),"update_stage":self.update_stage()}),|_,_,_,_|{});
        if result == "unsupported_type" {
            let types = if zip_only { ".zip" } else { ".dll / .zip" };
            self.install_error(&format!("tools.onlyFileTypesAreSupported?types={types}"));
        } else if result == "dispatched" {
            if chooser {
                self.dialog = None;
            }
            let path = paths[0].to_string_lossy().into_owned();
            if self.page == Page::Publish {
                self.inspect_zip(path);
            } else {
                self.dropped(path, window, cx);
            }
        }
    }

    pub(super) fn dropped(&mut self, path: String, _: &mut Window, _: &mut Cx) {
        if self.begin_changes(true) {
            self.run_change_source(SourceStep::new(
                "classify_drop_source",
                json!({"path":path}),
                None,
            ));
        }
    }

    pub(super) fn import_source(&mut self, map: bool, kind: &str, value: String) {
        if self.begin_changes(true) {
            self.run_change_source(SourceStep::file(map, kind, value.trim()));
        }
    }

    pub(super) fn run_change_source(&mut self, step: SourceStep) {
        use changes::Phase;
        self.changes.dropped_zip = step.args["drop_id"].is_string();
        // A source-level retry must classify again, not resend the previous
        // drop receipt. The plan recheck uses the staged source as before.
        self.changes.source = Some(if self.changes.dropped_zip {
            SourceStep::new(
                "classify_drop_source",
                json!({"path":step.args["source"]["value"]}),
                None,
            )
        } else {
            step.clone()
        });
        self.set_change_dialog(Phase::Source, String::new(), vec![]);
        self.submit_change(
            step.command,
            step.args.clone(),
            step.remote(),
            move |ui, result, _, _| match result {
                Err(error)
                    if error.split(['?', ':', '：']).next() == Some("download.cancelled") =>
                {
                    ui.finish_source_with(&error, false);
                }
                Err(error) => ui.failed_plan(&error),
                Ok(value) => match step.command {
                    "classify_drop_source" => match text(&value["kind"]) {
                        "map" | "mod" => {
                            let path = text(&step.args["path"]);
                            let mut source =
                                SourceStep::file(value["kind"] == "map", "local", path);
                            if std::path::Path::new(path)
                                .extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                                && let Some(id) =
                                    value["drop_id"].as_str().filter(|id| !id.is_empty())
                            {
                                source.args["drop_id"] = json!(id);
                            }
                            ui.run_change_source(source);
                        }
                        _ => ui.finish_source_with("tools.unknownPackageHint", true),
                    },
                    "analyze_mod_source" => ui.preview_mod(value),
                    _ => ui.staged_map(value, step.replacement),
                },
            },
        );
    }

    fn finish_source_with(&mut self, message: &str, error: bool) {
        self.finish_changes();
        self.report(message, error);
    }

    fn preview_mod(&mut self, preview: Value) {
        let id = text(&preview["preview_id"]).trim();
        if id.is_empty() {
            self.failed_plan("modChanges.notPrepared");
            return;
        }
        self.remember_mod_preview(id.to_owned());
        self.plan_changes(json!({"roots":[{"node_id":format!("preview:{id}"),"enabled":true}]}));
    }

    fn staged_map(&mut self, staged: Value, replacement: Option<String>) {
        let path = text(&staged["path"]);
        if yes(&staged["staged"]) && !path.is_empty() {
            self.remember_map_stage(path.to_owned());
        }
        let selected: Vec<_> = list(&staged["sets"])
            .iter()
            .filter_map(|v| v["dir_name"].as_str().filter(|s| !s.is_empty()))
            .collect();
        if selected.is_empty() || path.is_empty() {
            self.finish_source_with("levelSet.zipWithoutInfo", true);
            return;
        }
        self.plan_changes(json!({"roots":[],"map_import":{"zip_path":path,"selected":selected,
            "origin":staged["origin"],"download_id":staged["download_id"]},"map_replacement_path":replacement}));
    }

    pub(super) fn install_release(
        &mut self,
        repo: &Value,
        map: bool,
        release: &Value,
        asset: Option<String>,
        replacement: Option<String>,
    ) {
        let id = text(&repo["id"]);
        let tag = text(&release["tag_name"]);
        if map {
            if self.begin_changes(true) {
                self.run_change_source(SourceStep::new(
                    "stage_map_release",
                    json!({"map_id":id,"tag":tag,"asset_name":asset,
                        "locale":self.prefs.locale,"catalog_preview":repo["pending_catalog_commit"]}),
                    replacement,
                ));
            }
        } else {
            let candidate = if text(&repo["download_mode"]) == "repository_file" {
                format!("raw:{id}")
            } else {
                format!("release:{id}:{tag}")
            };
            self.plan(json!({"roots":[{"node_id":format!("mod:{id}"),"candidate_id":candidate,"enabled":true,"asset_name":asset}]}));
        }
    }

    pub(super) fn removal_message(&self, title: &str, path: &str, duplicate: bool) -> String {
        let tag = if self.data("config")["recycle_deleted_mods"] == false {
            "modsLocal.willBeDeletedPermanentlyThisCannotBeUndoneContinue"
        } else {
            "modsLocal.willBeMovedToTheRecycleBinAndCanBeRestoredContinue"
        };
        let warning = self.tr(tag).replace("{name}", title);
        let hint = if duplicate {
            self.tr("modsLocal.keepNewerCopy")
        } else {
            String::new()
        };
        format!("{warning}\n{path}\n{hint}")
    }

    pub(super) fn remove_mod(&mut self, path: String, allow: bool, duplicate: bool) {
        if self.changing() {
            return;
        }
        self.call(
            "uninstall_local_mod",
            json!({"dll_file":path,"allow_unmanaged":allow,"duplicate_only":duplicate}),
            move |ui, result, _, _| {
                let package = yes(&result["requires_package_confirmation"]);
                if !allow
                    && (package || yes(&result["requires_confirmation"]))
                    && !(duplicate && package)
                {
                    let members = list(&result["package_mod_names"]);
                    let names = members.iter().map(text).collect::<Vec<_>>().join("\n");
                    let action = if package {
                        "modsLocal.deletePackage"
                    } else {
                        "modsLocal.deleteMod"
                    };
                    let warning = if package {
                        ui.tr(&format!(
                            "modsLocal.itSharesAPackageWithModsDeleteThemTogether?count={}",
                            members.len()
                        ))
                    } else {
                        ui.tr(text(&result["message"]))
                    };
                    let mut choices: Vec<(String, Handler)> = vec![];
                    if package
                        && let Some(id) = result["package_id"].as_str().filter(|s| !s.is_empty())
                    {
                        let args = json!({"dll_file":path,"package_id":id});
                        choices.push((
                            ui.tr("native.onlyDll"),
                            Rc::new(move |ui, _, _| {
                                if !ui.changing() {
                                    ui.perform("uninstall_mod_dll", args.clone());
                                }
                            }),
                        ));
                    }
                    let body = format!("{warning}\n{path}\n{names}");
                    choices.push((
                        ui.tr(action),
                        Rc::new(move |ui, _, _| ui.remove_mod(path.clone(), true, duplicate)),
                    ));
                    ui.choices(action, choices);
                    ui.dialog.as_mut().unwrap().body = body;
                } else {
                    ui.report(text(&result["message"]), !yes(&result["ok"]));
                    ui.reload();
                }
            },
        );
    }

    pub(super) fn organize(&mut self) {
        self.call(
            "flatten_level_sets",
            json!({"dry_run":true}),
            |ui, preview, _, _| {
                let lines = list(&preview["candidates"])
                    .iter()
                    .map(|v| format!("{}  × {}", text(&v["dir_name"]), v["nested_infos"]))
                    .collect::<Vec<_>>();
                if lines.is_empty() {
                    ui.report("common.action.done", false);
                    return;
                }
                ui.ask("levelSet.organize", &lines.join("\n"), |ui, _, _| {
                    ui.call(
                        "flatten_level_sets",
                        json!({"dry_run":false}),
                        |ui, result, _, _| {
                            let failed =
                                list(&result["failed"]).iter().map(text).collect::<Vec<_>>();
                            ui.info(
                                "levelSet.organize",
                                &format!(
                                    "{}  {}\n{}",
                                    ui.tr("common.action.done"),
                                    result["flattened"],
                                    failed.join("\n")
                                ),
                            );
                            ui.reload();
                        },
                    );
                });
            },
        );
    }
}
