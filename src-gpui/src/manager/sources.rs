use super::*;
use controls::{Dialog, glyph};

mod developer;
mod editor;
#[cfg(all(test, feature = "visual-check", debug_assertions))]
mod interaction_tests;
use std::collections::HashSet;

/// Keep siblings in declaration order, even when a later document appends
/// children after the next root. Hosts may also return orphaned cached nodes.
pub(super) fn ordered(nodes: &[Value]) -> Vec<(usize, &Value)> {
    let mut children: HashMap<&str, Vec<&Value>> = HashMap::new();
    for node in nodes {
        children
            .entry(text(&node["parent_id"]))
            .or_default()
            .push(node);
    }
    let mut seen = HashSet::new();
    let mut rows = Vec::with_capacity(nodes.len());
    for root in nodes
        .iter()
        .filter(|node| text(&node["parent_id"]).is_empty())
        .chain(nodes)
    {
        let mut stack = vec![(0, root)];
        while let Some((depth, node)) = stack.pop() {
            let id = text(&node["id"]);
            if !seen.insert(id) {
                continue;
            }
            rows.push((depth, node));
            if let Some(entries) = children.get(id) {
                stack.extend(entries.iter().rev().map(|entry| (depth + 1, *entry)));
            }
        }
    }
    rows
}

impl Manager {
    fn import_toml(&mut self, w: &mut Window, c: &mut Cx) {
        let state = c.new(|c| TextareaState::new(w, c));
        self.dialog = Some(Dialog {
            kind: DialogKind::Plain,
            title: self.tr("native.importToml"),
            body: "TOML".into(),
            fields: vec![],
            pictures: vec![],
            editor: Some(state.clone()),
            actions: vec![(
                self.tr("common.action.details"),
                Rc::new(move |ui, _, cx| {
                    let content = state.read(cx).value().to_string();
                    ui.call(
                        "preview_mod_repository_import",
                        json!({"text":content}),
                        move |ui, result, _, _| {
                            let mut summary = vec![];
                            for (key, mark) in [
                                ("additions", "+"),
                                ("duplicates", "="),
                                ("conflicts", "⚠"),
                                ("errors", "×"),
                            ] {
                                for item in list(&result[key]) {
                                    summary.push(format!("{mark}  {}", ui.tr(text(item))));
                                }
                            }
                            let mut choices = vec![];
                            if yes(&result["valid"]) {
                                for (label, policy) in [
                                    ("native.skip", "skip"),
                                    ("native.keepBoth", "keep_both"),
                                    ("modChanges.overwrite.action", "overwrite"),
                                ] {
                                    let args = json!({"text":content,"conflict":policy});
                                    choices.push((
                                        ui.tr(label),
                                        Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                                            ui.perform("import_mod_repositories", args.clone());
                                        }) as Handler,
                                    ));
                                }
                            }
                            ui.choices("source.modSources", choices);
                            ui.dialog.as_mut().unwrap().body = summary.join("\n");
                        },
                    );
                }),
            )],
        });
    }

    fn export_toml(&mut self, w: &mut Window, c: &mut Cx) {
        let directory = std::env::current_dir().unwrap_or_default();
        let task = c.prompt_for_new_path(&directory, Some("repositories.toml"));
        c.spawn_in(w, async move |ui, c| {
            if let Ok(Ok(Some(path))) = task.await {
                let _ = ui.update_in(c, |ui, _, c| {
                    ui.perform("export_mod_repositories_to_file", json!({"path":path}));
                    c.notify();
                });
            }
        })
        .detach();
    }

    fn source_row(
        &self,
        node: &Value,
        depth: usize,
        map: bool,
        order: &[Value],
        cx: &Cx,
    ) -> Stateful<Div> {
        let p = self.palette();
        let id = text(&node["id"]).to_owned();
        let label = self.localized(node, if map { "label" } else { "nickname" });
        let name = if label.is_empty() {
            text(&node["id"])
        } else {
            &label
        };
        let url = text(&node["url"]);
        let note = self.localized(node, "note");
        let mut summary = self
            .column()
            .flex_1()
            .gap_1()
            .child(self.heading(name).text_sm())
            .when(!url.is_empty(), |summary| {
                summary.child(self.sub(url).text_xs().truncate())
            })
            .when(!note.is_empty(), |summary| {
                summary.child(self.sub(&note).text_xs())
            });
        let error = text(&node["error"]);
        if !error.is_empty() {
            summary = summary.child(
                self.sub(&crate::locale::backend_message(&self.prefs.locale, error))
                    .text_color(rgb(p.danger)),
            );
        }
        let mut row = self
            .row()
            .w_full()
            .flex_nowrap()
            .gap_3()
            .min_h_12()
            .pl(rems(1. + depth.min(5) as f32 * 1.25))
            .pr_3()
            .py_3()
            .border_t_1()
            .border_color(rgb(p.line))
            .child(
                glyph(
                    if depth > 0 {
                        "corner-down-right"
                    } else if map {
                        "map"
                    } else {
                        "package"
                    },
                    p.muted,
                )
                .size_5(),
            )
            .child(summary);
        if (map && !id.starts_with("dev-"))
            || (!map && list(&self.data("config")["available_sources"]).contains(&node["id"]))
        {
            let key = id.clone();
            row = row.child(self.tool(
                "refresh-cw",
                "common.action.refresh",
                cx,
                move |ui, _, _| {
                    ui.refresh_tree(map, Some(key.clone()), true);
                },
            ));
        }
        let index = order.iter().position(|v| *v == node["id"]);
        if let Some(index) = index {
            for (icon, label, other) in [
                ("arrow-up", "native.moveUp", index.checked_sub(1)),
                ("arrow-down", "native.moveDown", Some(index + 1)),
            ] {
                if let Some(i) = other.filter(|i| *i < order.len()) {
                    let mut ids = order.to_vec();
                    ids.swap(i, index);
                    row = row.child(self.tool(icon, label, cx, move |ui, _, _| {
                        ui.perform("reorder_repository_sources", json!({"ids":ids}));
                    }));
                }
            }
            let source = node.clone();
            row = row
                .child(
                    self.tool("pencil", "source.editSource", cx, move |ui, w, c| {
                        ui.edit_source(source.clone(), w, c)
                    }),
                )
                .child(
                    self.tool("trash", "common.action.delete", cx, move |ui, _, _| {
                        let args = json!({"id":id});
                        ui.ask(
                            "common.action.delete",
                            "source.removeSource",
                            move |ui, _, _| ui.perform("delete_repository_source", args.clone()),
                        );
                        ui.dialog.as_mut().unwrap().kind = DialogKind::Destructive;
                    }),
                );
        }
        let mut detail = [url, &note, error]
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if detail.is_empty() {
            detail = format!("{} · {}", self.tr("tools.identifier"), text(&node["id"]));
        }
        let title = name.to_owned();
        let source = node.clone();
        let selector = format!("source-row-{}", text(&node["id"]));
        self.interactive_row(
            row.child(glyph("chevron-right", p.muted)),
            name,
            cx,
            move |ui, w, c| {
                if index.is_some() {
                    ui.edit_source(source.clone(), w, c);
                } else {
                    ui.info(&title, &detail);
                }
            },
        )
        .debug_selector(move || selector)
    }

    fn source_tree(&self, map: bool, nodes: &[Value], cx: &Cx) -> Div {
        let order = nodes
            .iter()
            .filter(|s| {
                !map && !yes(&s["builtin"])
                    && s["parent_id"].is_null()
                    && !text(&s["id"]).starts_with("dev-")
                    && !text(&s["id"]).ends_with("-community")
            })
            .map(|s| s["id"].clone())
            .collect::<Vec<_>>();
        let mut panel = self.card().p_0().gap_0().overflow_hidden().child(
            self.row()
                .justify_between()
                .px_4()
                .py_3()
                .child(self.section_title(
                    if map { "map" } else { "package" },
                    if map {
                        "levelSet.download"
                    } else {
                        "nav.modInstall"
                    },
                ))
                .child(self.action_button(
                    "refresh-cw",
                    "common.action.refreshAll",
                    cx,
                    move |ui, _, _| ui.refresh_sources(map),
                )),
        );
        let mut count = 0;
        for (depth, node) in ordered(nodes) {
            if text(&node["id"]).starts_with("dev-") {
                continue;
            }
            count += 1;
            panel = panel.child(self.source_row(node, depth, map, &order, cx));
        }
        if count == 0 {
            panel = panel.child(self.sub("source.noCustomSources").px_4().pb_4());
        }
        panel
    }

    pub(super) fn sources(&self, cx: &Cx) -> Div {
        let config = self.data("config");
        let bar = self
            .row()
            .child(
                self.primary_button("plus", "source.addSource", cx, |ui, w, c| {
                    ui.edit_source(Value::Null, w, c)
                })
                .debug_selector(|| "source-new".into()),
            )
            .child(self.action_button("file-input", "native.importToml", cx, Self::import_toml))
            .child(
                self.action_button("copy", "common.action.copy", cx, |ui, _, _| {
                    ui.perform("copy_mod_repositories", Value::Null)
                }),
            )
            .child(self.action_button("file-output", "native.exportToml", cx, Self::export_toml));
        self.column()
            .gap_5()
            .child(bar)
            .when(yes(&config["developer"]["enabled"]), |page| {
                page.child(
                    self.section("code", "settings.developerMode")
                        .child(self.developer_sources(None, cx).p_4()),
                )
            })
            .child(self.source_tree(false, list(&config["repository_sources"]), cx))
            .child(self.source_tree(true, &self.refresh.map_tree.nodes, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{json, ordered};

    #[test]
    fn interleaved_documents_keep_sibling_order_and_cycles_terminate() {
        let sources = [
            json!({"id":"root"}),
            json!({"id":"peer"}),
            json!({"id":"child","parent_id":"root"}),
            json!({"id":"last","parent_id":"root"}),
            json!({"id":"grandchild","parent_id":"child"}),
            json!({"id":"cycle","parent_id":"cycle"}),
        ];
        let rows = ordered(&sources)
            .into_iter()
            .map(|(depth, node)| (depth, node["id"].as_str().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                (0, "root"),
                (1, "child"),
                (2, "grandchild"),
                (1, "last"),
                (0, "peer"),
                (0, "cycle")
            ]
        );
    }
}
