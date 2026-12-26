//! An editor owns its inputs through validation and connection probes. Late
//! replies must not overwrite another draft opened after the original closed.
use super::*;

fn fields(dialog: &Dialog, cx: &Cx) -> Vec<String> {
    dialog
        .fields
        .iter()
        .map(|(_, input)| input.read(cx).value().trim().to_owned())
        .collect()
}

fn source_values(source: &Value, values: &[String], locale: &str) -> Value {
    if source["kind"].is_string() {
        return json!({
            "kind":source["kind"], "id":text(&source["id"]),
            "name":values[0], "url":values[1],
            "asset_base":values.get(2).cloned().unwrap_or_default(),
            "watch_directory":values.get(3).cloned().unwrap_or_default(),
            "enabled":source["enabled"] != false
        });
    }
    let mut names = source["nickname_i18n"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    names.insert(locale.into(), json!(values[0]));
    json!({"id":source["id"],"nickname":values[0],"url":values[1],"nickname_i18n":names})
}

impl Manager {
    pub(in crate::manager) fn edit_source(&mut self, source: Value, w: &mut Window, c: &mut Cx) {
        let kind = text(&source["kind"]);
        let developer = !kind.is_empty();
        let folder = kind == "local";
        let title = if !text(&source["id"]).is_empty() {
            "source.editSource"
        } else {
            "source.addSource"
        };
        let name = if developer {
            text(&source["name"]).to_owned()
        } else {
            self.localized(&source, "nickname")
        };
        let address = match kind {
            "local" => "source.metadataUrl",
            "repository" => "source.repositoryUrl",
            "document" => "source.mapTomlUrl",
            _ => "source.modTomlUrl",
        };
        let mut labels = vec![
            (
                if developer {
                    "source.displayName"
                } else {
                    "modsLocal.name"
                },
                name.as_str(),
            ),
            (address, text(&source["url"])),
        ];
        if folder {
            labels.push(("source.assetBaseUrl", text(&source["asset_base"])));
            labels.push(("source.watchDirectory", text(&source["watch_directory"])));
        }
        let inputs: Vec<_> = labels
            .into_iter()
            .map(|(label, value)| {
                let state = c.new(|c| InputState::new(w, c).default_value(value.to_owned()));
                c.subscribe(&state, |ui, input, event: &InputEvent, c| {
                    if matches!(event, InputEvent::Change)
                        && let Some(dialog) = &mut ui.dialog
                        && let DialogKind::SourceEditor { testing, .. } = &mut dialog.kind
                        && dialog.fields.iter().any(|(_, state)| *state == input)
                    {
                        *testing = false;
                        ui.latest.insert("probe_developer_source", ui.next + 1);
                        dialog.body.clear();
                        c.notify();
                    }
                })
                .detach();
                (self.tr(label), state)
            })
            .collect();
        let mut actions: Vec<(String, Handler)> = Vec::new();
        if developer {
            let original = source.clone();
            actions.push((
                self.tr("source.testConnection"),
                Rc::new(move |ui, _, c| {
                    ui.submit_source(&original, true, c);
                }),
            ));
        }
        actions.push((
            self.tr("common.action.save"),
            Rc::new(move |ui, _, c| {
                ui.submit_source(&source, false, c);
            }),
        ));
        self.dialog = Some(Dialog {
            kind: DialogKind::SourceEditor {
                folder,
                error: false,
                testing: false,
            },
            title: self.tr(title),
            body: String::new(),
            fields: inputs,
            editor: None,
            actions,
            pictures: vec![],
        });
    }

    pub(in crate::manager) fn saving_source(&self) -> bool {
        matches!(
            self.dialog.as_ref().map(|d| d.kind),
            Some(DialogKind::SourceEditor { .. })
        ) && (self.busy("save_repository_source") || self.busy("change_developer_source"))
    }

    fn submit_source(&mut self, original: &Value, probe: bool, cx: &mut Cx) {
        if self.saving_source() || self.updates.locked {
            return;
        }
        let Some(dialog) = self.dialog.as_ref() else {
            return;
        };
        let DialogKind::SourceEditor { folder, .. } = dialog.kind else {
            return;
        };
        if probe && matches!(dialog.kind, DialogKind::SourceEditor { testing: true, .. }) {
            return;
        }
        let editor = dialog.fields[0].1.clone();
        let values = fields(dialog, cx);
        let source = source_values(original, &values, &self.prefs.locale);
        let developer = original["kind"].is_string();
        let command = if probe {
            "probe_developer_source"
        } else if developer {
            "change_developer_source"
        } else {
            "save_repository_source"
        };
        let args = if developer {
            json!({"source":source})
        } else {
            source.clone()
        };
        let previous = self.developer_ids();
        self.latest.insert("probe_developer_source", self.next + 1);
        self.dialog.as_mut().unwrap().body = self.tr("common.loading");
        self.dialog.as_mut().unwrap().kind = DialogKind::SourceEditor {
            folder,
            error: false,
            testing: probe,
        };
        self.call_result(command, args, move |ui, result, _, c| {
            let same = ui.dialog.as_ref().is_some_and(|d| {
                matches!(d.kind, DialogKind::SourceEditor { .. })
                    && d.fields[0].1 == editor
                    && fields(d, c) == values
            });
            if probe && !same {
                return;
            }
            let (message, error) = match result {
                Err(error) => (
                    crate::locale::backend_message(&ui.prefs.locale, &error),
                    true,
                ),
                Ok(result) if probe => {
                    let count = result["count"].as_u64().unwrap_or_default();
                    let mut parts = vec![
                        text(&result["name"]).to_owned(),
                        ui.tr(&format!(
                            "{}?count={count}",
                            if folder {
                                "source.versionCount"
                            } else {
                                "source.entryCount"
                            }
                        )),
                    ];
                    let latest = text(&result["latest"]);
                    if !latest.is_empty() {
                        parts.push(format!("{}  {latest}", ui.tr("dialogs.latestVersion")));
                    }
                    parts.retain(|s| !s.is_empty());
                    (parts.join(" · "), false)
                }
                Ok(result) => {
                    if same {
                        ui.back_to_sources();
                    }
                    ui.report("common.saved", false);
                    if developer {
                        ui.developer_saved(&source, &previous, &result);
                    } else {
                        ui.reload();
                    }
                    return;
                }
            };
            if same {
                let dialog = ui.dialog.as_mut().unwrap();
                dialog.kind = DialogKind::SourceEditor {
                    folder,
                    error,
                    testing: false,
                };
                dialog.body = message;
            } else if error {
                ui.report(&message, true);
            }
        });
    }

    pub(in crate::manager) fn source_fields(
        &self,
        dialog: &Dialog,
        folder: bool,
        error: bool,
        cx: &Cx,
    ) -> Div {
        let p = self.palette();
        let mut content = self.column().gap_4();
        for (index, (name, state)) in dialog.fields.iter().enumerate() {
            let mut row = self.row().flex_nowrap().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(state).disabled(self.saving_source())),
            );
            if folder && index == 3 {
                let input = state.clone();
                row = row.child(self.action_button(
                    "folder-open",
                    "source.selectFolder",
                    cx,
                    move |ui, w, c| {
                        if ui.saving_source() {
                            return;
                        }
                        let input = input.clone();
                        ui.pick(true, w, c, move |_, value, w, c| {
                            input.update(c, |state, c| state.replace_all(value, w, c))
                        });
                    },
                ));
            }
            content = content.child(self.column().gap_2().child(self.sub(name)).child(row));
        }
        if folder {
            content = content.child(self.sub("source.localHint").text_xs());
        }
        if !dialog.body.is_empty() {
            let color = if error {
                p.danger
            } else if self.saving_source()
                || matches!(dialog.kind, DialogKind::SourceEditor { testing: true, .. })
            {
                p.muted
            } else {
                self.positive()
            };
            content = content.child(
                self.sub(&dialog.body)
                    .text_color(rgb(color))
                    .rounded_lg()
                    .p_3()
                    .bg(p.tint(color)),
            );
        }
        content
    }
}
