use super::*;

impl Manager {
    pub(super) fn developer_ids(&self) -> HashSet<String> {
        list(&self.data("config")["developer"]["sources"])
            .iter()
            .map(|source| text(&source["id"]).to_owned())
            .collect()
    }

    pub(super) fn developer_saved(
        &mut self,
        source: &Value,
        previous: &HashSet<String>,
        result: &Value,
    ) {
        let id = text(&source["id"]);
        let saved = list(&result["developer"]["sources"]).iter().find(|entry| {
            let key = text(&entry["id"]);
            if id.is_empty() {
                !previous.contains(key) && entry["kind"] == source["kind"]
            } else {
                id == key
            }
        });
        self.load("native_catalog");
        if let Some(saved) = saved.filter(|entry| yes(&entry["enabled"])) {
            self.refresh_developer(saved);
        } else {
            self.load("get_maps");
        }
    }

    fn refresh_developer(&mut self, source: &Value) {
        let id = text(&source["id"]).to_owned();
        if source["kind"] == "mod" {
            self.refresh_developer_mod(id);
        } else {
            self.call(
                "refresh_developer_source",
                json!({"id":id}),
                |ui, _, _, _| {
                    // This reply only contains the selected source's maps.
                    ui.load("get_maps");
                    ui.report("common.action.done", false);
                },
            );
        }
    }

    pub(in crate::manager) fn developer_sources(&self, map: Option<bool>, cx: &Cx) -> Div {
        let cfg = &self.data("config")["developer"];
        let p = self.palette();
        let mut buttons = self.row();
        for (kind, label, icon) in [
            ("mod", "source.modSources", "package-plus"),
            ("document", "source.mapDocument", "file-plus"),
            ("repository", "source.mapRepository", "git-branch"),
            ("local", "source.localMap", "folder-plus"),
        ] {
            if map.is_some_and(|map| map == (kind == "mod")) {
                continue;
            }
            buttons = buttons.child(
                self.action_button(icon, label, cx, move |ui, w, c| {
                    ui.edit_source(json!({"kind":kind,"enabled":true}), w, c);
                })
                .debug_selector(move || format!("add-{kind}")),
            );
        }
        let mut area = self.column().gap_3().child(buttons);
        let mut visible = false;
        for item in list(&cfg["sources"]) {
            let is_mod = item["kind"] == "mod";
            if map.is_some_and(|map| map == is_mod) {
                continue;
            }
            visible = true;
            let id = text(&item["id"]).to_owned();
            let name = item["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(text(&item["url"]));
            let enabled = yes(&item["enabled"]);
            let mut changed = item.clone();
            changed["enabled"] = json!(!enabled);
            let toggle = self
                .toggle_control(enabled, false, name, cx, move |ui, _, _| {
                    if ui.busy("change_developer_source") {
                        return;
                    }
                    let previous = ui.developer_ids();
                    let source = changed.clone();
                    ui.call(
                        "change_developer_source",
                        json!({"source":source}),
                        move |ui, result, _, _| {
                            ui.developer_saved(&source, &previous, &result);
                        },
                    );
                })
                .debug_selector(move || format!("source-switch-{id}"));
            let source = item.clone();
            let label = self
                .column()
                .flex_1()
                .gap_1()
                .child(self.heading(name).text_sm())
                .when(name != text(&item["url"]), |body| {
                    body.child(self.sub(text(&item["url"])).text_xs().truncate())
                });
            let mut row = self
                .row()
                .flex_nowrap()
                .w_full()
                .p_3()
                .rounded_lg()
                .gap_3()
                .border_1()
                .border_color(rgb(p.line))
                .child(toggle)
                .child(label);
            if enabled {
                row = row.child(
                    self.tool(
                        "refresh-cw",
                        "common.action.refresh",
                        cx,
                        move |ui, _, _| {
                            ui.refresh_developer(&source);
                        },
                    )
                    .debug_selector(move || {
                        if is_mod {
                            "refresh-dev-mod"
                        } else {
                            "refresh-dev-map"
                        }
                        .into()
                    }),
                );
            }
            let source = item.clone();
            let id = text(&item["id"]).to_owned();
            let row = row
                .child(
                    self.tool("trash", "common.action.delete", cx, move |ui, _, _| {
                        let args = json!({"remove_id":id});
                        ui.ask(
                            "common.action.delete",
                            "source.removeSource",
                            move |ui, _, _| {
                                ui.perform("change_developer_source", args.clone());
                            },
                        );
                        ui.dialog.as_mut().unwrap().kind = DialogKind::Destructive;
                    }),
                )
                .child(glyph("chevron-right", p.muted));
            let selector = format!("source-edit-{}", text(&item["id"]));
            area = area.child(
                self.interactive_row(row, name, cx, move |ui, w, c| {
                    ui.edit_source(source.clone(), w, c)
                })
                .debug_selector(move || selector),
            );
        }
        if !visible {
            area = area.child(self.sub("source.noCustomSources").py_3().text_center());
        }
        area
    }

    pub(in crate::manager) fn browse_developer_sources(&mut self, map: bool) {
        self.info(
            if map {
                "source.mapSources"
            } else {
                "source.modSources"
            },
            "",
        );
        self.dialog.as_mut().unwrap().kind = DialogKind::DeveloperSources(map);
    }

    pub(in crate::manager) fn back_to_sources(&mut self) {
        self.dialog = None;
        if yes(&self.data("config")["developer"]["enabled"])
            && matches!(self.page, Page::OnlineMods | Page::OnlineMaps)
        {
            self.browse_developer_sources(self.page == Page::OnlineMaps);
        }
    }
}
