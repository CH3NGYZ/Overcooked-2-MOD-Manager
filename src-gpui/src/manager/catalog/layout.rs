use super::*;
use gpui_kit::component::tooltip::Tooltip;

impl Manager {
    pub(in crate::manager) fn tool(
        &self,
        image: &str,
        label: &str,
        cx: &Cx,
        action: impl Fn(&mut Manager, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let color = match image {
            "trash" => self.palette().danger,
            "download" | "link" => self.palette().accent,
            _ => self.palette().muted,
        };
        let label = self.tr(label);
        self.clickable(cx, action)
            .aria_label(label.clone())
            .p_2()
            .when(self.zoom() >= 1.6, |el| el.p(px(7.)))
            .text_color(rgb(self.palette().muted))
            .tooltip(move |w, c| Tooltip::new(label.clone()).build(w, c))
            .child(glyph(image, color))
    }

    fn switch(&self, key: &str, map: bool, enabled: bool, cx: &Cx) -> Stateful<Div> {
        let label = if enabled {
            "modChanges.action.disable"
        } else {
            "modChanges.action.enable"
        };
        let key = key.to_owned();
        self.toggle_control(enabled, false, label, cx, move |ui, _, _| {
            ui.toggle(map, Some(key.clone()), !enabled)
        })
    }

    pub(in crate::manager) fn toggle_control(
        &self,
        enabled: bool,
        partial: bool,
        label: &str,
        cx: &Cx,
        action: impl Fn(&mut Manager, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let label = self.tr(label);
        let track = if enabled {
            self.brand()
        } else if self.dark {
            0x505764
        } else {
            0x919cae
        };
        self.button_base(cx, action)
            .role(Role::Switch)
            .aria_toggled(if partial {
                Toggled::Mixed
            } else if enabled {
                Toggled::True
            } else {
                Toggled::False
            })
            .aria_label(label.clone())
            .tooltip(move |w, c| Tooltip::new(label.clone()).build(w, c))
            .rounded_full()
            .w_9()
            .h_5()
            .px(px(2.))
            .justify_start()
            .when(enabled, |el| el.justify_end())
            .when(partial, |el| el.justify_center())
            .bg(rgb(track))
            .hover(move |style| style.bg(rgb(track).blend(rgba(0xffffff20))))
            .child(div().rounded_full().size_4().bg(rgb(0xffffff)))
    }

    pub(super) fn item_title(&self, name: &str, version: &str, expanded: bool) -> Div {
        let p = self.palette();
        self.row()
            .flex_nowrap()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(glyph(
                if expanded {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                p.muted,
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.to_owned()),
            )
            .when(!version.is_empty(), |title| {
                title.child(self.sub(version).text_xs().truncate())
            })
    }

    pub(super) fn managed_row(&self, item: &Value, map: bool, expanded: bool, cx: &Cx) -> Div {
        let key = row_key(item);
        let enabled = yes(&item["enabled"]);
        let mut row = self
            .row()
            .flex_nowrap()
            .gap_2()
            .child(
                self.switch(key, map, enabled, cx)
                    .debug_selector(|| "managed-switch".into()),
            )
            .child(self.item_title(&self.title(item), text(&item["version"]), expanded));
        if let Some(label) = self.status_label(item, true, map) {
            row = row.child(label);
        }
        if let Some(repair) = self.repair_button(item, map, cx) {
            row = row.child(repair);
        } else if let Some(label) = self.relation_label(item, map) {
            row = row.child(self.sub(label).text_xs());
        }
        row = row.child(div().w_px().h_4().mx_1().bg(rgb(self.palette().line)));
        let bound = self.target_repository(item, map);
        if let Some(repo) = self.repository(bound, map) {
            let repo = repo.clone();
            let target = map.then(|| text(&item["path"]).to_owned());
            let update = self.has_update(item, true, map);
            row = row.child(
                self.tool(
                    if update { "download" } else { "archive" },
                    if update {
                        "common.action.update"
                    } else {
                        "modsOnline.versions"
                    },
                    cx,
                    move |ui, _, _| ui.releases(repo.clone(), map, target.clone()),
                )
                .when(update, |el| el.text_color(rgb(self.palette().accent))),
            );
        }
        if map {
            let args = json!({"dir_name":key,"enabled":enabled});
            let location = args.clone();
            let preview = args.clone();
            let body = format!("{}\n{}", self.title(item), text(&item["path"]));
            row = row
                .child(self.tool("map", "levelPreview.open", cx, move |ui, w, c| {
                    ui.levels(preview.clone(), w, c)
                }))
                .child(
                    self.tool("folder", "modsLocal.openFolder", cx, move |ui, _, _| {
                        ui.perform("open_level_set_directory", location.clone())
                    }),
                )
                .child(
                    self.tool("trash", "levelSet.deleteTitle", cx, move |ui, _, _| {
                        let args = args.clone();
                        ui.ask("levelSet.deleteTitle", &body, move |ui, _, _| {
                            ui.perform("delete_level_set", args.clone())
                        });
                    })
                    .debug_selector(|| "managed-delete".into()),
                );
        } else {
            let path = key.to_owned();
            let duplicate = yes(&item["duplicate_cleanup_available"]);
            let label = if duplicate {
                "modsLocal.uninstallOlderCopy"
            } else {
                "modsLocal.deleteMod"
            };
            let body = self.removal_message(&self.title(item), key, duplicate);
            if yes(&item["has_config"]) {
                let edit = path.clone();
                row = row.child(self.tool(
                    "settings",
                    "modsLocal.configFile",
                    cx,
                    move |ui, _, _| ui.edit_config(Some(edit.clone())),
                ));
            }
            if yes(&item["has_logs"]) {
                let log = path.clone();
                row = row.child(self.tool(
                    "file-text",
                    "modsLocal.viewLogs",
                    cx,
                    move |ui, _, _| ui.perform("open_mod_logs_directory", json!({"dll_file":log})),
                ));
            }
            let directory = path.clone();
            row = row
                .child(
                    self.tool("folder", "modsLocal.revealInFolder", cx, move |ui, _, _| {
                        ui.perform(
                            "open_mod_file_location",
                            json!({"dll_file":directory,"exact":true}),
                        );
                    }),
                )
                .child(
                    self.tool("trash", label, cx, move |ui, _, _| {
                        if !ui.changing() {
                            let path = path.clone();
                            ui.ask(label, &body, move |ui, _, _| {
                                ui.remove_mod(path.clone(), false, duplicate)
                            });
                        }
                    })
                    .debug_selector(|| "managed-delete".into()),
                );
        }
        row
    }

    pub(super) fn online_tile(&self, item: &Value, map: bool, cx: &Cx) -> Div {
        let colors = self.palette();
        let key = row_key(item);
        let group = self.group(key, map);
        let local = self.installed(item, map).or_else(|| {
            group?
                .members
                .iter()
                .find_map(|id| self.installed(self.repository(id, map)?, map))
        });
        let provider = text(&item["provider"]);
        let avatar = if let Some(image) = self.avatar(item) {
            img(image)
                .size_9()
                .flex_shrink_0()
                .rounded_lg()
                .into_any_element()
        } else {
            let symbol = if provider == "github" {
                "github"
            } else if map {
                "map"
            } else {
                "package"
            };
            div()
                .flex()
                .items_center()
                .justify_center()
                .size_9()
                .rounded_lg()
                .bg(colors.tint(colors.accent))
                .flex_shrink_0()
                .child(glyph(symbol, colors.accent).size_5())
                .into_any_element()
        };
        let mut header = self
            .row()
            .h_9()
            .flex_shrink_0()
            .flex_nowrap()
            .gap_3()
            .child(avatar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(self.title(item).replace(['\r', '\n'], " ")),
            );
        let status = self.status_label(item, false, map);
        if let Some(local) = local {
            let key = row_key(local).to_owned();
            let page = if map {
                Page::LocalMaps
            } else {
                Page::LocalMods
            };
            header = header.child(
                self.clickable(cx, move |ui, w, c| {
                    ui.navigate(page, w, c);
                    if ui.page == page {
                        ui.search.update(c, |s, c| s.set_value(key.clone(), w, c));
                        ui.show_local_item(&key);
                    }
                })
                .debug_selector(|| "online-installed".into())
                .aria_label(self.tr(page.label()))
                .child(
                    status.unwrap_or_else(|| self.badge("common.state.installed", self.positive())),
                ),
            );
        } else if let Some(status) = status {
            header = header.child(status);
        }
        let mut footer = self
            .row()
            .h(rems(3.5))
            .flex_shrink_0()
            .flex_nowrap()
            .whitespace_nowrap()
            .gap_2()
            .border_t_1()
            .border_color(rgb(colors.line))
            .pt_2();
        let releases = list(&item["cached_releases"]);
        let version = self
            .release_tag(key, map)
            .filter(|tag| !tag.is_empty())
            .unwrap_or_else(|| text(&item["latest_tag"]));
        let version_text = if item["download_mode"] == "repository_file" {
            self.tr("modsOnline.repositoryFile")
        } else if version.is_empty() {
            self.tr("modsOnline.notRefreshed")
        } else {
            version.into()
        };
        footer = footer.child(
            self.column()
                .gap_0()
                .overflow_hidden()
                .child(
                    self.sub("mapVersion.sourceLatestLabel")
                        .text_xs()
                        .truncate(),
                )
                .child(
                    div()
                        .text_sm()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(version_text),
                ),
        );
        if let Some(release) = releases.iter().find(|r| r["tag_name"] == version) {
            let counts = list(&release["assets"])
                .iter()
                .filter_map(|v| v["download_count"].as_u64())
                .collect::<Vec<_>>();
            if !counts.is_empty() {
                footer = footer.child(
                    self.column()
                        .gap_0()
                        .overflow_hidden()
                        .child(self.sub("dialogs.downloads").text_xs().truncate())
                        .child(
                            div().text_sm().truncate().child(
                                counts
                                    .into_iter()
                                    .fold(0u64, u64::saturating_add)
                                    .to_string(),
                            ),
                        ),
                );
            }
        }
        footer = footer.child(div().flex_1());
        if let Some(group) = group.filter(|group| group.members.len() > 1) {
            let anchor = group.anchor.clone();
            let members = group.members.clone();
            let (target, open) =
                menu::trigger(self, format!("source-{anchor}"), move |ui, w, c| {
                    ui.choose_source(&anchor, &members, map, w, c)
                });
            footer = footer.child(
                self.button(provider, cx, open)
                    .relative()
                    .child(target)
                    .px_2()
                    .gap_1()
                    .child(glyph("chevron-down", colors.muted)),
            );
        }
        let refresh = key.to_owned();
        let id = key.to_owned();
        let action = if self.has_update(item, false, map) {
            "common.action.update"
        } else if local.is_some() {
            "common.action.reinstall"
        } else {
            "common.action.install"
        };
        let install = move |ui: &mut Manager, _: &mut Window, _: &mut Cx| ui.open_detail(&id, true);
        let button = if action == "common.action.reinstall" {
            self.action_button("rotate-ccw", action, cx, install)
        } else {
            self.primary_button("download", action, cx, install)
        };
        footer = footer
            .child(
                self.tool(
                    "refresh-cw",
                    "common.action.refresh",
                    cx,
                    move |ui, _, _| ui.refresh_repo(map, &refresh),
                )
                .debug_selector(|| "online-refresh".into()),
            )
            .child(button.debug_selector(|| "online-install".into()));
        // Reserve two lines even for an empty note. Explicit line breaks in
        // Markdown can otherwise exceed GPUI's soft wrap limit.
        let note = div()
            .h_11()
            .flex_shrink_0()
            .text_sm()
            .line_height(rems(1.375))
            .text_color(rgb(colors.muted))
            .line_clamp(2)
            .text_ellipsis()
            .child(self.card_note(item, map));
        self.column()
            .gap_2()
            .w_full()
            .child(header)
            .child(note)
            .child(footer)
    }

    pub(super) fn metadata_grid(&self, item: &Value, local: bool, map: bool) -> Div {
        let mut fields = Vec::new();
        let mut push = |label: &str, value: &str| {
            if !value.is_empty() {
                fields.push((self.tr(label), self.tr(value)));
            }
        };
        for (key, label) in [
            ("name", "modsLocal.name"),
            ("title", "modsLocal.title"),
            ("name_zh", "levelPreview.nameChinese"),
            ("product_name", "modsLocal.productName"),
            ("original_filename", "modsLocal.originalFilename"),
            ("guid", "GUID"),
            ("plugin_guid", "GUID"),
            ("plugin_name", "modsLocal.pluginName"),
            ("author", "modsLocal.author"),
            ("company", "modsLocal.author"),
            ("copyright", "modsLocal.copyright"),
            ("version", "common.state.version"),
            ("version_source", "modsLocal.versionSource"),
            ("description", "tools.details"),
            ("dll_file", "modsLocal.file2"),
            ("path", "modsLocal.file2"),
            ("mapid", "mapPublish.mapidLabel"),
            ("repository_id", "modsLocal.boundRepository"),
            ("installed_repository_id", "modsLocal.boundRepository"),
            ("username", "modsLocal.author"),
            ("repository", "modsLocal.boundRepository"),
            ("install_target", "tools.identifier"),
            ("error", "modsLocal.loadWarning"),
            ("last_error", "modsLocal.loadWarning"),
            ("load_warning", "modsLocal.loadWarning"),
        ] {
            push(label, text(&item[key]));
        }
        if local {
            if text(&item["path"]).is_empty() {
                push("modsLocal.file2", text(&item["file_name"]));
            }
            if map && yes(&item["local_import"]) {
                push("levelSet.installOrigin", "levelSet.localImport");
            }
            push(
                "modsLocal.enabled",
                if yes(&item["enabled"]) {
                    "common.state.enabled"
                } else {
                    "common.state.disabled"
                },
            );
            if map && let Some(count) = item["level_count"].as_u64() {
                push("levelSet.levelCountLabel", &count.to_string());
            }
            if !map {
                push(
                    "modsLocal.configFile",
                    if yes(&item["has_config"]) {
                        "modsLocal.yes"
                    } else {
                        "modsLocal.no"
                    },
                );
                for (key, label) in [
                    ("same_version_paths", "modsLocal.multipleCopies"),
                    ("other_version_paths", "modsLocal.duplicate"),
                ] {
                    for path in list(&item[key]) {
                        push(label, text(path));
                    }
                }
            }
        }
        let mut grid = self
            .column()
            .gap_2()
            .py_2()
            .border_t_1()
            .border_color(rgb(self.palette().line));
        let columns = if local && self.zoom() <= 1.25 { 3 } else { 2 };
        for pair in fields.chunks(columns) {
            let mut row = div().flex().w_full().gap_4();
            for (label, value) in pair {
                row = row.child(
                    self.column()
                        .gap_1()
                        .flex_1()
                        .child(self.sub(label).text_xs())
                        .child(div().text_sm().child(value.clone())),
                );
            }
            for _ in pair.len()..columns {
                row = row.child(div().flex_1());
            }
            grid = grid.child(row);
        }
        grid
    }
}
