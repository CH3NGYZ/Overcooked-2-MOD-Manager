use super::*;

const KINDS: [(&str, &str); 3] = [
    ("requires", "mapPublish.requires"),
    ("compatible", "mapPublish.compatible"),
    ("conflicts", "mapPublish.conflicts"),
];

// Inspected ZIPs and older releases can have GUID maps. Normalize these before
// editing. Legacy exact-path conflicts stay in the separate file rule table.
pub(super) fn canonicalize(meta: &mut Value) {
    let mut rows = list(&meta["relations"]).to_vec();
    for (kind, _) in KINDS {
        let Some(legacy) = meta[kind].as_object_mut() else {
            continue;
        };
        legacy.retain(|guid, spec| {
            if kind == "conflicts" && spec["filepath"].is_string() {
                return true;
            }
            let mut row = if spec.is_object() {
                spec.clone()
            } else {
                json!({"version":spec})
            };
            row["kind"] = json!(kind);
            row["guid"] = json!(guid);
            if !rows.contains(&row) {
                rows.push(row);
            }
            false
        });
    }
    meta["relations"] = json!(rows);
}

pub(super) fn exact(entry: &Value, version: &str) -> bool {
    let spec = text(&entry["version"]).trim();
    spec.strip_prefix("==")
        .or_else(|| spec.strip_prefix('='))
        .is_some_and(|v| v.trim() == version.trim())
}

fn commit_rules(meta: &mut Value, version: &str, entry: Option<Value>) {
    let mut entries = list(&meta["release_relations"]).to_vec();
    entries.retain(|row| !exact(row, version));
    if let Some(entry) = entry {
        entries.insert(0, entry);
    }
    meta["release_relations"] = json!(entries);
}

fn target(row: &Value) -> &'static str {
    ["guid", "mapid", "filename"]
        .into_iter()
        .find(|key| row[*key].is_string())
        .unwrap_or("guid")
}

fn editable(draft: &mut editor::Draft, specific: bool) -> Option<&mut Value> {
    draft.dirty = true;
    if specific {
        draft.override_edit.as_mut()
    } else {
        Some(&mut draft.request["metadata"])
    }
}

fn replace_row(table: &mut Value, index: Option<usize>, row: Option<Value>) {
    let mut rows = list(table).to_vec();
    if let Some(index) = index
        && index < rows.len()
    {
        if let Some(row) = row {
            rows[index] = row;
        } else {
            rows.remove(index);
        }
    } else if let Some(row) = row {
        rows.push(row);
    }
    *table = json!(rows);
}

fn files(table: &Value, specific: bool) -> Vec<Value> {
    if specific {
        return list(&table["file_conflicts"]).to_vec();
    }
    table["conflicts"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, v)| v["filepath"].is_string())
        .map(|(name, v)| {
            let mut file = v.clone();
            file["filename"] = json!(name);
            file
        })
        .collect()
}

impl Manager {
    pub(super) fn edit_asset_rules(&mut self, version: String) {
        let Some(draft) = &self.publish.draft else {
            return;
        };
        if draft.override_edit.is_some() || self.busy("native_publish_rules") {
            return;
        }
        let metadata = &draft.request["metadata"];
        let release = draft.request["release_id"].clone();
        self.call(
            "native_publish_rules",
            json!({"metadata":metadata,"version":version}),
            move |ui, entry, _, _| {
                if let Some(draft) = &mut ui.publish.draft
                    && draft.request["release_id"] == release
                {
                    draft.override_edit = Some(entry);
                }
            },
        );
    }

    fn apply_asset_rules(&mut self, version: &str, inherit: bool) {
        let Some(draft) = &mut self.publish.draft else {
            return;
        };
        let Some(entry) = draft.override_edit.as_ref().filter(|v| exact(v, version)) else {
            return;
        };
        if !inherit
            && list(&entry["relations"]).is_empty()
            && list(&entry["file_conflicts"]).is_empty()
        {
            self.report("mapPublish.invalidRelations", true);
            return;
        }
        let edited = draft.override_edit.take().filter(|_| !inherit);
        commit_rules(&mut draft.request["metadata"], version, edited);
        draft.dirty = true;
    }

    pub(super) fn relation_editor(&self, table: &Value, version: Option<String>, cx: &Cx) -> Div {
        let specific = version.is_some();
        let mut view = self
            .card()
            .child(self.heading("mapPublish.relationsSection"));
        if specific {
            view = view.child(self.sub("mapPublish.assetRelationsHint"));
        }
        for (kind, label) in KINDS {
            view = view.child(self.row().justify_between().child(self.sub(label)).child(
                self.button("mapPublish.relationAddRow", cx, move |ui, _, _| {
                    ui.choose_relation(kind, specific)
                }),
            ));
            for (index, row) in list(&table["relations"])
                .iter()
                .enumerate()
                .filter(|(_, r)| r["kind"] == kind)
            {
                let mut title = format!(
                    "{}   {}   {}",
                    target(row),
                    text(&row[target(row)]),
                    text(&row["version"])
                );
                if !text(&row["group"]).is_empty() {
                    title.push_str(&format!("    •   {}", text(&row["group"])));
                }
                let mut line = self.row().child(self.sub(&title));
                let edit = row.clone();
                line = line.child(self.button("source.editSource", cx, move |ui, w, c| {
                    ui.relation_fields(specific, Some(index), edit.clone(), w, c)
                }));
                if target(row) != "filename" {
                    let phase = match row["prerelease"].as_bool() {
                        None => "native.unrestricted",
                        Some(true) => "modChanges.cause.prereleaseOnly",
                        Some(false) => "modChanges.cause.stableOnly",
                    };
                    line = line.child(self.button(phase, cx, move |ui, _, _| {
                        ui.toggle_rule(specific, index, "prerelease");
                    }));
                }
                if kind == "requires" {
                    for (key, label) in [
                        ("optional", "native.optional"),
                        ("install_by_default", "tools.installByDefault"),
                    ] {
                        if key == "install_by_default" && text(&row["group"]).is_empty() {
                            continue;
                        }
                        let label = format!(
                            "{} {}",
                            if yes(&row[key]) { "☑" } else { "☐" },
                            self.tr(label)
                        );
                        line = line.child(self.button(&label, cx, move |ui, _, _| {
                            ui.toggle_rule(specific, index, key)
                        }));
                    }
                }
                view = view.child(line.child(self.button(
                    "common.action.delete",
                    cx,
                    move |ui, _, _| {
                        if let Some(table) = ui
                            .publish
                            .draft
                            .as_mut()
                            .and_then(|d| editable(d, specific))
                        {
                            replace_row(&mut table["relations"], Some(index), None);
                        }
                    },
                )));
            }
        }
        view = view.child(
            self.row()
                .justify_between()
                .child(self.sub("mapPublish.fileConflicts"))
                .child(
                    self.button("mapPublish.relationAddRow", cx, move |ui, w, c| {
                        ui.file_rule(specific, None, json!({}), w, c)
                    }),
                ),
        );
        for (index, file) in files(table, specific).into_iter().enumerate() {
            let label = format!("{}    {}", text(&file["filename"]), text(&file["filepath"]));
            let name = text(&file["filename"]).to_owned();
            view = view.child(
                self.row()
                    .child(self.sub(&label))
                    .child(self.button("source.editSource", cx, move |ui, w, c| {
                        ui.file_rule(specific, Some(index), file.clone(), w, c)
                    }))
                    .child(self.button("common.action.delete", cx, move |ui, _, _| {
                        if let Some(table) = ui
                            .publish
                            .draft
                            .as_mut()
                            .and_then(|d| editable(d, specific))
                        {
                            if specific {
                                replace_row(&mut table["file_conflicts"], Some(index), None);
                            } else if let Some(items) = table["conflicts"].as_object_mut() {
                                items.remove(&name);
                            }
                        }
                    })),
            );
        }
        if let Some(version) = version {
            let restore = version.clone();
            view = view.child(
                self.row()
                    .child(self.button("native.applyRules", cx, move |ui, _, _| {
                        ui.apply_asset_rules(&version, false)
                    }))
                    .child(
                        self.button("mapPublish.inheritRelations", cx, move |ui, _, _| {
                            ui.apply_asset_rules(&restore, true)
                        }),
                    )
                    .child(self.button("common.action.cancel", cx, |ui, _, _| {
                        if let Some(draft) = &mut ui.publish.draft {
                            draft.override_edit = None;
                        }
                    })),
            );
        }
        view
    }

    fn toggle_rule(&mut self, specific: bool, index: usize, key: &str) {
        let Some(table) = self
            .publish
            .draft
            .as_mut()
            .and_then(|d| editable(d, specific))
        else {
            return;
        };
        let Some(row) = table["relations"].get_mut(index) else {
            return;
        };
        if key == "prerelease" {
            match row[key].as_bool() {
                None => row[key] = json!(true),
                Some(true) => row[key] = json!(false),
                Some(false) => {
                    if let Some(fields) = row.as_object_mut() {
                        fields.remove(key);
                    }
                }
            }
        } else {
            row[key] = json!(!yes(&row[key]));
        }
    }

    fn choose_relation(&mut self, kind: &'static str, specific: bool) {
        let mut choices = vec![];
        for (key, label) in [
            ("guid", "GUID"),
            ("mapid", "mapPublish.mapidLabel"),
            ("filename", "mapPublish.conflictFilename"),
        ] {
            if key == "filename" && kind == "compatible" {
                continue;
            }
            choices.push((
                self.tr(label),
                Rc::new(move |ui: &mut Self, w: &mut Window, c: &mut Cx| {
                    let mut row = json!({"kind":kind});
                    row[key] = json!("");
                    ui.relation_fields(specific, None, row, w, c);
                }) as Handler,
            ));
        }
        self.choices("mapPublish.relationTargetType", choices);
    }

    fn relation_fields(
        &mut self,
        specific: bool,
        index: Option<usize>,
        row: Value,
        w: &mut Window,
        c: &mut Cx,
    ) {
        let key = target(&row);
        let kind = text(&row["kind"]);
        let mut specs = vec![(
            key,
            match key {
                "mapid" => "mapPublish.mapidLabel",
                "filename" => "mapPublish.conflictFilename",
                _ => "GUID",
            },
        )];
        if key == "filename" {
            specs.push(("hash", "mapPublish.conflictHash"));
        } else {
            specs.push(("version", "mapPublish.versionRangeColumn"));
        }
        if key == "guid" && kind == "requires" {
            specs.push(("group", "mapPublish.dependencyGroup"));
        }
        if kind == "conflicts" || key == "filename" {
            specs.push(("location", "mapPublish.conflictLocation"));
        }
        let fields = specs
            .iter()
            .map(|&(field, label)| {
                let value = if field == "location" {
                    list(&row[field])
                        .iter()
                        .map(text)
                        .collect::<Vec<_>>()
                        .join(" | ")
                } else {
                    text(&row[field]).trim().to_string()
                };
                (label, value, false)
            })
            .collect::<Vec<_>>();
        self.form(
            "mapPublish.relationsSection",
            &fields,
            w,
            c,
            move |ui, values, _, _| {
                if values[0].trim().is_empty() {
                    ui.report("mapPublish.invalidRelations", true);
                    return;
                }
                let Some(table) = ui
                    .publish
                    .draft
                    .as_mut()
                    .and_then(|d| editable(d, specific))
                else {
                    return;
                };
                let mut row = row.clone();
                for (&(field, _), input) in specs.iter().zip(values) {
                    let input = input.trim();
                    if input.is_empty() {
                        let fields = row.as_object_mut().unwrap();
                        fields.remove(field);
                        if field == "group" {
                            fields.remove("install_by_default");
                        }
                    } else if field == "location" {
                        row[field] = json!(
                            input
                                .split('|')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                        );
                    } else {
                        row[field] = json!(input);
                    }
                }
                replace_row(&mut table["relations"], index, Some(row));
            },
        );
    }

    fn file_rule(
        &mut self,
        specific: bool,
        index: Option<usize>,
        file: Value,
        w: &mut Window,
        c: &mut Cx,
    ) {
        let name = text(&file["filename"]).to_string();
        self.form(
            "mapPublish.fileConflicts",
            &[
                ("mapPublish.conflictFilename", name.clone(), false),
                (
                    "mapPublish.conflictFilepath",
                    text(&file["filepath"]).into(),
                    false,
                ),
                ("mapPublish.conflictHash", text(&file["hash"]).into(), false),
            ],
            w,
            c,
            move |ui, values, _, _| {
                let (filename, filepath, hash) =
                    (values[0].trim(), values[1].trim(), values[2].trim());
                if filename.is_empty() || filepath.is_empty() {
                    ui.report("mapPublish.invalidRelations", true);
                    return;
                }
                let Some(table) = ui
                    .publish
                    .draft
                    .as_mut()
                    .and_then(|d| editable(d, specific))
                else {
                    return;
                };
                let mut file = json!({"filepath":filepath});
                if !hash.is_empty() {
                    file["hash"] = json!(hash);
                }
                if specific {
                    file["filename"] = json!(filename);
                    replace_row(&mut table["file_conflicts"], index, Some(file));
                } else {
                    if name != filename && !table["conflicts"][filename].is_null() {
                        ui.report("mapPublish.invalidRelations", true);
                        return;
                    }
                    if let Some(saved) = table["conflicts"].as_object_mut() {
                        saved.remove(&name);
                    }
                    table["conflicts"][filename] = file;
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{canonicalize, commit_rules, json, list};

    #[test]
    fn overrides_are_local_to_one_release_and_do_not_erase_broad_ranges() {
        let mut meta = json!({"requires":{"A":"*"},"conflicts":{"file":{"filepath":"path"}},
            "release_relations":[{"version":">=1.0"},{"version":"=2"},{"version":"==3"}]});
        canonicalize(&mut meta);
        canonicalize(&mut meta);
        assert_eq!(list(&meta["relations"]).len(), 1);
        assert_eq!(meta["conflicts"]["file"]["filepath"], "path");
        commit_rules(
            &mut meta,
            "2",
            Some(json!({"version":"==2","relations":[]})),
        );
        assert_eq!(meta["release_relations"][0]["version"], "==2");
        commit_rules(&mut meta, "2", None);
        assert_eq!(
            meta["release_relations"],
            json!([{"version":">=1.0"},{"version":"==3"}])
        );
    }
}
