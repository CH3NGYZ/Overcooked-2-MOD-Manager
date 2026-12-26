use super::*;

mod picker;

#[cfg(all(test, feature = "visual-check"))]
mod interaction_tests;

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
        if self.changing() {
            return;
        }
        let expected_map = matches!(self.page, Page::LocalMaps | Page::OnlineMaps);
        self.call(
            "classify_drop_source",
            json!({"path":path}),
            move |ui, source, _, _| {
                let map = match text(&source["kind"]) {
                    "map" => true,
                    "mod" => false,
                    _ => {
                        ui.report("tools.unknownPackageHint", true);
                        return;
                    }
                };
                if expected_map == map {
                    ui.import_source(map, "local", path);
                    return;
                }
                let (title, hint) = if map {
                    ("tools.mapPackageDetected", "tools.mapPackageDetectedHint")
                } else if source["map_sets"].as_u64().unwrap_or_default() > 0 {
                    ("tools.modPackageDetected", "levelSet.zipContainsModAndMaps")
                } else {
                    ("tools.modPackageDetected", "tools.modPackageDetectedHint")
                };
                ui.choices(
                    title,
                    vec![(
                        ui.tr("tools.goToInstall"),
                        Rc::new(move |ui, w, c| {
                            ui.navigate(
                                if map {
                                    Page::OnlineMaps
                                } else {
                                    Page::OnlineMods
                                },
                                w,
                                c,
                            );
                            ui.import_source(map, "local", path.clone());
                        }),
                    )],
                );
                let body = ui.tr(hint);
                ui.dialog.as_mut().unwrap().body = body;
            },
        );
    }

    pub(super) fn import_source(&mut self, map: bool, kind: &str, value: String) {
        let args = json!({"source":{"kind":kind,"value":value.trim()}});
        self.prepare_import(
            if map {
                "stage_map_source"
            } else {
                "analyze_mod_source"
            },
            args,
            None,
        );
    }

    fn prepare_import(&mut self, command: &'static str, args: Value, replacement: Option<String>) {
        if self.changing() {
            return;
        }
        self.call_result(
            command,
            args.clone(),
            move |ui, result, _, _| match result {
                Ok(value) if command == "analyze_mod_source" => ui.preview_mod(value),
                Ok(value) => ui.staged_map(value, replacement),
                Err(error) if command == "stage_map_release" || args["source"]["kind"] == "url" => {
                    // Display only the asset name. A pasted URL may include
                    // private query parameters.
                    let label = text(&args["asset_name"]).to_owned();
                    ui.download_failed(
                        label,
                        &error,
                        Rc::new(move |ui, _, _| {
                            ui.prepare_import(command, args.clone(), replacement.clone());
                        }),
                    );
                }
                Err(error) => ui.report(&error, true),
            },
        );
    }

    fn preview_mod(&mut self, preview: Value) {
        let id = text(&preview["preview_id"]).to_owned();
        self.changes.preview = Some(id.clone());
        let mut lines = vec![text(&preview["file_name"]).to_owned()];
        for dll in list(&preview["entries"]) {
            lines.push(format!(
                "{}    {}    {}    {}",
                text(&dll["path"]),
                text(&dll["name"]),
                text(&dll["version"]),
                text(&dll["role"])
            ));
        }
        for conflict in list(&preview["conflicts"]) {
            lines.push(format!(
                "{}   {}  {}",
                self.tr("modChanges.action.retire"),
                text(&conflict["name"]),
                text(&conflict["handle"])
            ));
        }
        self.ask(
            "modsOnline.preInstallCheck",
            &lines.join("\n"),
            move |ui, _, _| {
                ui.plan(json!({"roots":[{"node_id":format!("preview:{id}"),"enabled":true}]}));
            },
        );
    }

    pub(super) fn staged_map(&mut self, staged: Value, replacement: Option<String>) {
        if yes(&staged["staged"]) {
            self.changes.staged = Some(text(&staged["path"]).into());
        }
        let selected: Vec<_> = list(&staged["sets"])
            .iter()
            .map(|v| v["dir_name"].clone())
            .collect();
        if selected.is_empty() {
            self.cancel_dialog();
            self.report("levelSet.zipWithoutInfo", true);
            return;
        }
        let lines = list(&staged["sets"])
            .iter()
            .map(|v| {
                let mut label = format!(
                    "{}  {}  {}  {}",
                    text(&v["name"]),
                    text(&v["version"]),
                    text(&v["author"]),
                    text(&v["dir_name"])
                );
                for plugin in list(&v["plugins"]) {
                    label.push_str(&format!("\n    + {}", text(&plugin["file_name"])));
                }
                label
            })
            .collect::<Vec<_>>();
        let request = json!({"roots":[],"map_import":{"zip_path":staged["path"],"selected":selected,
            "origin":staged["origin"],"download_id":staged["download_id"]},"map_replacement_path":replacement});
        self.ask("levelSet.installMap", &lines.join("\n"), move |ui, _, _| {
            ui.plan(request.clone())
        });
    }

    pub(super) fn install_release(
        &mut self,
        repo: &Value,
        map: bool,
        release: &Value,
        asset: Option<String>,
        replacement: Option<String>,
    ) {
        if self.changing() {
            return;
        }
        let id = text(&repo["id"]);
        let tag = text(&release["tag_name"]);
        if map {
            self.prepare_import(
                "stage_map_release",
                json!({"map_id":id,"tag":tag,"asset_name":asset,
                "locale":self.prefs.locale,"catalog_preview":repo["pending_catalog_commit"]}),
                replacement,
            );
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
