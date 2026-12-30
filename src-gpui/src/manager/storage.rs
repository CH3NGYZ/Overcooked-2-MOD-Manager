//! Storage summaries and recycle-bin rows. The host watches for external
//! changes. A confirmation can only act on the entries the user reviewed.
use super::*;
use controls::glyph;
use framework::size_text;

const BIN: &str = "get_mod_recycle_bin";

fn entry_ids(entries: &[Value]) -> std::collections::BTreeSet<String> {
    entries
        .iter()
        .map(|row| text(&row["id"]).to_owned())
        .collect()
}

pub(super) fn local_time(value: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|_| value.to_owned())
}

impl Manager {
    pub(super) fn cache(&self, cx: &Cx) -> Div {
        let info = self.data("get_cache_usage");
        let p = self.palette();
        let busy = self.busy("get_cache_usage") || self.busy("clear_cache") || self.applying();
        let over_limit = info["bytes"].as_u64().unwrap_or_default() > 1 << 30;
        let size = if info["bytes"].is_u64() {
            size_text(&info["bytes"])
        } else {
            "—".into()
        };
        let summary = self
            .row()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_12()
                    .rounded_xl()
                    .bg(p.tint(p.accent))
                    .child(glyph("database", p.accent).size_6()),
            )
            .child(
                self.column()
                    .gap_1()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child(size))
                    .child(self.sub("cache.title")),
            );
        let mut actions = self.row().child(self.action_button(
            "refresh-cw",
            "common.action.refresh",
            cx,
            |ui, _, _| {
                if !ui.busy("get_cache_usage") && !ui.busy("clear_cache") {
                    ui.load("get_cache_usage");
                }
            },
        ));
        if yes(&info["clearable"]) && !busy {
            actions = actions.child(
                self.danger_button("trash", "cache.clear", cx, |ui, _, _| {
                    ui.ask("cache.clear", "cache.keepsRecovery", |ui, _, _| {
                        if ui.applying() || ui.busy("get_cache_usage") {
                            ui.report("cache.busy", true);
                        } else {
                            ui.perform("clear_cache", Value::Null);
                        }
                    });
                    ui.dialog.as_mut().unwrap().kind = DialogKind::Destructive;
                })
                .debug_selector(|| "cache-clear".into()),
            );
        }
        let mut card = self.card().gap_4().child(
            self.row()
                .justify_between()
                .gap_4()
                .child(summary)
                .child(actions),
        );
        if busy || over_limit {
            card = card.child(
                self.sub(if busy {
                    "common.loading"
                } else {
                    "cache.overLimit"
                })
                .when(over_limit && !busy, |label| label.text_color(rgb(p.danger))),
            );
        }
        card.child(
            self.row()
                .flex_nowrap()
                .pt_4()
                .border_t_1()
                .border_color(rgb(p.line))
                .child(glyph("shield-check", self.positive()))
                .child(self.sub("cache.keepsRecovery").flex_1()),
        )
    }

    fn bin_busy(&self) -> bool {
        [
            BIN,
            "restore_recycled_mod",
            "delete_recycled_mod",
            "delete_all_recycled_mods",
        ]
        .iter()
        .any(|command| self.busy(command))
    }

    fn modify_bin(&mut self, command: &'static str, args: Value) {
        if self.bin_busy() {
            self.report("cache.busy", true);
            return;
        }
        if command == "restore_recycled_mod" && self.changing() {
            return;
        }
        self.call_result(command, args, move |ui, result, _, _| {
            // Even a failed deletion can remove some files.
            ui.load(BIN);
            match result {
                Err(error) => ui.report(&error, true),
                Ok(result) => {
                    ui.report(
                        result["message"].as_str().unwrap_or("common.action.done"),
                        result["ok"] == false,
                    );
                    if command == "restore_recycled_mod" {
                        ui.load("get_local_mods");
                    }
                }
            }
        });
    }

    fn empty_bin(&mut self) {
        let entries = list(self.data(BIN));
        if self.bin_busy() || entries.is_empty() {
            return;
        }
        let ids = entry_ids(entries);
        let prompt = format!(
            "recycle.allRecycledEntriesAndTheirFilesWillBePermanentlyDeletedThisCannotBeUndoneEmptyTheBin?count={}",
            entries.len()
        );
        self.ask("recycle.emptyRecycleBin", &prompt, move |ui, _, _| {
            if ids != entry_ids(list(ui.data(BIN))) {
                ui.report("modChanges.targetChanged", true);
                return;
            }
            ui.modify_bin("delete_all_recycled_mods", Value::Null);
        });
        self.dialog.as_mut().unwrap().kind = DialogKind::Destructive;
    }

    fn recycle_row(&self, entry: &Value, cx: &Cx) -> Div {
        let p = self.palette();
        let id = text(&entry["id"]).to_owned();
        let args = json!({"id":id});
        let name = self.title(entry);
        let files = list(&entry["files"]);
        let expanded = self.recycle_files.contains(&id);
        let restoring = args.clone();
        let mut actions = self.row();
        if !yes(&self.data("game")["kitchen_running"]) {
            actions = actions.child(
                self.action_button("undo-2", "common.action.restore", cx, move |ui, _, _| {
                    ui.modify_bin("restore_recycled_mod", restoring.clone());
                })
                .debug_selector(|| "recycle-restore".into()),
            );
        }
        let prompt = format!("{name}\n\n{}", self.tr("recycle.thisPermanentlyDeletesTheModFilesAndTheSavedInstallManifestItCannotBeUndone"));
        actions = actions.child(
            self.danger_button("trash", "recycle.deletePermanently", cx, move |ui, _, _| {
                if ui.bin_busy() {
                    return;
                }
                let args = args.clone();
                ui.ask("recycle.deleteModPermanently", &prompt, move |ui, _, _| {
                    ui.modify_bin("delete_recycled_mod", args.clone())
                });
                ui.dialog.as_mut().unwrap().kind = DialogKind::Destructive;
            })
            .debug_selector(|| "recycle-delete".into()),
        );
        let count = entry["file_count"].as_u64().unwrap_or(files.len() as u64);
        let detail = self
            .column()
            .gap_2()
            .flex_1()
            .min_w(rems(13.))
            .child(self.row().child(self.heading(&name)).when_some(
                entry["release_tag"].as_str().filter(|tag| !tag.is_empty()),
                |row, tag| row.child(self.badge(tag, p.muted)),
            ))
            .child(
                self.row()
                    .gap_3()
                    .child(
                        self.sub(&format!(
                            "{} · {}",
                            self.tr("recycle.deleted"),
                            local_time(text(&entry["deleted_at"]))
                        ))
                        .text_xs(),
                    )
                    .child(
                        self.sub(&format!("{} · {count}", self.tr("recycle.files")))
                            .text_xs(),
                    )
                    .child(self.sub(&size_text(&entry["size_bytes"])).text_xs()),
            )
            .child(
                self.row()
                    .flex_nowrap()
                    .child(glyph("folder", p.muted))
                    .child(self.sub(text(&entry["game_path"])).text_xs().flex_1()),
            );
        let row = self
            .row()
            .p_5()
            .gap_4()
            .w_full()
            .child(detail)
            .child(actions)
            .when(!files.is_empty(), |row| {
                row.child(glyph(
                    if expanded {
                        "chevron-up"
                    } else {
                        "chevron-down"
                    },
                    p.muted,
                ))
            });
        let mut card = self.card().gap_0().p_0().overflow_hidden();
        if files.is_empty() {
            return card.child(row);
        }
        card = card.child(
            self.interactive_row(row, "recycle.viewFiles", cx, move |ui, _, _| {
                if !ui.recycle_files.remove(&id) {
                    ui.recycle_files.insert(id.clone());
                }
            })
            .debug_selector(|| "recycle-entry".into())
            .aria_expanded(expanded),
        );
        if expanded {
            let mut paths = self
                .column()
                .p_4()
                .gap_2()
                .bg(p.tint(p.muted))
                .border_t_1()
                .border_color(rgb(p.line))
                .child(self.heading("recycle.viewFiles").text_sm());
            for file in files {
                paths = paths.child(
                    self.row()
                        .flex_nowrap()
                        .child(glyph("file", p.muted))
                        .child(self.sub(text(file)).flex_1()),
                );
            }
            card = card.child(paths);
        }
        card
    }

    pub(super) fn bin_summary(&self, compact: bool, cx: &Cx) -> Div {
        let entries = list(self.data(BIN));
        let p = self.palette();
        let bytes = entries.iter().fold(0_u64, |sum, row| {
            sum.saturating_add(row["size_bytes"].as_u64().unwrap_or_default())
        });
        let mut header = self
            .row()
            .child(self.badge(
                &format!("recycle.entryCount?count={}", entries.len()),
                p.muted,
            ))
            .child(self.sub(&size_text(&json!(bytes))))
            .child(div().flex_1())
            .when(compact, |row| {
                row.child(
                    self.action_button("folder-open", "recycle.openRecycleBin", cx, |ui, w, c| {
                        ui.open_tool(Panel::Recycle, w, c)
                    })
                    .debug_selector(|| "recycle-open".into()),
                )
            })
            .when(!compact, |row| {
                row.child(self.action_button(
                    "refresh-cw",
                    "common.action.refresh",
                    cx,
                    |ui, _, _| {
                        if !ui.bin_busy() {
                            ui.load(BIN);
                        }
                    },
                ))
            });
        if !entries.is_empty() {
            header = header.child(
                self.danger_button("trash", "recycle.emptyRecycleBin", cx, |ui, _, _| {
                    ui.empty_bin()
                })
                .debug_selector(|| "recycle-clear".into()),
            );
        }
        header
    }

    pub(super) fn recycle(&self, cx: &Cx) -> Div {
        let p = self.palette();
        let entries = list(self.data(BIN));
        let mut page = self.column().gap_4().child(self.bin_summary(false, cx));
        if entries.is_empty() {
            let loading = self.busy(BIN);
            return page.child(self.empty_state(
                "trash",
                if loading {
                    "recycle.loadingRecycleBin"
                } else {
                    "recycle.recycleBinIsEmpty"
                },
                if loading {
                    ""
                } else {
                    "recycle.noModsDeletedYetDeletedModsAreKeptHereUntilYouRemoveThemPermanently"
                },
            ));
        }
        if yes(&self.data("game")["kitchen_running"]) {
            page = page.child(
                self.sub("recycle.theGameIsRunningModsCannotBeRestoredRightNow")
                    .text_color(rgb(p.danger)),
            );
        }
        if self.bin_busy() {
            page = page.child(self.sub("common.loading"));
        }
        for entry in entries {
            page = page.child(self.recycle_row(entry, cx));
        }
        page
    }
}

#[cfg(all(test, feature = "visual-check", debug_assertions))]
mod tests {
    use super::{BIN, DialogKind, Message, Panel, interaction_tests::Desktop, json};
    use gpui_kit::TestAppContext;

    fn fixture(cx: &mut TestAppContext) -> Desktop {
        let desktop = Desktop::new(cx);
        desktop.overview_fixture(cx);
        desktop.update(cx, |ui, w, c| ui.open_tool(Panel::Recycle, w, c));
        desktop.answer(
            cx,
            BIN,
            json!([{
                "name":"Old", "id":"entry-1","files":["Old.dll","Old.cfg"],"file_count":2,
                "deleted_at":"2026-04-18T12:20:39Z","size_bytes":500000,"game_path":"Kitchen"
            }]),
        );
        desktop
    }

    #[gpui_kit::test]
    fn recycle_entry_expands_in_place_and_inner_actions_do_not_toggle_it(cx: &mut TestAppContext) {
        let desktop = fixture(cx);
        desktop.click_at(cx, "recycle-entry", 0.01, 0.15);
        desktop.click_at(cx, "recycle-delete", 0.93, 0.5);
        desktop.update(cx, |ui, _, _| {
            assert!(ui.recycle_files.contains("entry-1"));
            let dialog = ui.dialog.as_ref().unwrap();
            assert!(dialog.kind == DialogKind::Destructive);
            assert!(dialog.body.contains("Old"));
        });
        desktop.click_at(cx, "dialog-cancel", 0.5, 0.5);
        assert!(desktop.requests.try_recv().is_err());
        desktop.click_at(cx, "recycle-restore", 0.15, 0.5);
        assert_eq!(
            desktop.request("restore_recycled_mod").args,
            json!({"id":"entry-1"})
        );
        desktop.update(cx, |ui, _, _| assert!(ui.recycle_files.contains("entry-1")));
        desktop.click_at(cx, "recycle-restore", 0.15, 0.5);
        assert!(desktop.requests.try_recv().is_err());
    }

    #[gpui_kit::test]
    fn clearing_requires_the_same_entries_and_failed_deletions_are_read_back(
        cx: &mut TestAppContext,
    ) {
        let desktop = fixture(cx);
        desktop.click_at(cx, "recycle-clear", 0.5, 0.5);
        desktop.update(cx, |ui, _, _| {
            ui.data.get_mut(BIN).unwrap()[0]["id"] = json!("entry-2");
        });
        desktop.click_at(cx, "dialog-action-0", 0.5, 0.5);
        assert!(desktop.requests.try_recv().is_err());
        desktop.update(cx, |ui, _, _| assert!(ui.error));
        desktop.click_at(cx, "recycle-delete", 0.5, 0.5);
        desktop.click_at(cx, "dialog-action-0", 0.5, 0.5);
        let delete = desktop.request("delete_recycled_mod");
        assert_eq!(delete.args["id"], "entry-2");
        desktop.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id: delete.id,
                    result: Err("file in use".into()),
                },
                w,
                c,
            );
            assert!(ui.error);
        });
        desktop.request(BIN);
    }

    #[gpui_kit::test]
    fn cache_cleanup_refreshes_after_a_partial_error(cx: &mut TestAppContext) {
        let desktop = Desktop::new(cx);
        desktop.overview_fixture(cx);
        desktop.update(cx, |ui, w, c| ui.open_tool(Panel::Cache, w, c));
        desktop.answer(
            cx,
            "get_cache_usage",
            json!({"bytes":1500000000, "clearable":true}),
        );
        desktop.click_at(cx, "cache-clear", 0.5, 0.5);
        desktop.click_at(cx, "dialog-action-0", 0.5, 0.5);
        let request = desktop.request("clear_cache");
        desktop.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id: request.id,
                    result: Err("partial".into()),
                },
                w,
                c,
            );
            assert_eq!(ui.status, "partial");
        });
        desktop.answer(cx, "get_cache_usage", json!({"bytes":42, "clearable":true}));
        desktop.update(cx, |ui, _, _| {
            assert_eq!(ui.data("get_cache_usage")["bytes"], 42)
        });
    }
}
