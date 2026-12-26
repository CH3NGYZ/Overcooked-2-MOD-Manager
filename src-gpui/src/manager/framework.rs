use super::*;
use controls::{Dialog, glyph};
use install::Runtime;

mod guide;
mod install;
#[cfg(all(test, feature = "visual-check", debug_assertions))]
mod interaction_tests;

pub(super) fn size_text(value: &Value) -> String {
    let bytes = value.as_u64().unwrap_or_default();
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else if bytes < 1 << 30 {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    } else {
        format!("{:.1} GiB", bytes as f64 / 1073741824.)
    }
}

impl Manager {
    pub(super) fn framework_switch(&self, diy: bool, enabled: bool, cx: &Cx) -> Stateful<Div> {
        let label = if diy {
            "framework.diyLevel.title"
        } else {
            "framework.bepinex.title"
        };
        self.toggle_control(enabled, false, label, cx, move |ui, _, _| {
            if ui.changing() {
                return;
            }
            if !diy {
                ui.perform("switch_winhttp", json!({"enabled":!enabled}));
            } else if let Some(file) = ui.data("get_local_mods")["diy_level_target"].as_str() {
                ui.toggle(false, Some(file.into()), !enabled);
            } else {
                ui.report("modChanges.targetChanged", true);
            }
        })
        .debug_selector(|| format!("{label}.switch"))
    }

    pub(super) fn info(&mut self, title: &str, body: &str) {
        self.dialog = Some(Dialog {
            kind: DialogKind::Plain,
            title: self.tr(title),
            body: body.into(),
            actions: vec![],
            fields: vec![],
            editor: None,
            pictures: vec![],
        });
    }

    pub(super) fn framework_header(&self, diy: bool, info: &Value, cx: &Cx) -> Div {
        let p = self.palette();
        let installed = yes(&info["installed"]);
        let enabled = if diy {
            yes(&info["enabled"])
        } else {
            self.data("game")["winhttp_state"] == "modenabled"
        };
        let (icon, title) = if diy {
            ("map", "framework.diyLevel.title")
        } else {
            ("layers", "framework.bepinex.title")
        };
        let mut heading =
            self.row()
                .child(self.section_title(icon, title))
                .when(installed, |row| {
                    row.child(
                        self.badge(
                            info["version"]
                                .as_str()
                                .unwrap_or("common.state.versionUnknown"),
                            p.muted,
                        ),
                    )
                });
        if !diy {
            let runtime = Runtime::current(self.data("config"));
            if runtime != Runtime::Windows {
                heading = heading.child(self.sub(if runtime == Runtime::Mac {
                    "framework.native"
                } else {
                    "CrossOver"
                }));
            }
        }
        let status = if !installed {
            "common.state.notInstalled"
        } else if enabled {
            "common.state.enabled"
        } else {
            "common.state.disabled"
        };
        let state = self
            .row()
            .child(self.badge(
                status,
                if installed && enabled {
                    self.positive()
                } else {
                    p.muted
                },
            ))
            .when(installed, |row| {
                row.child(self.framework_switch(diy, enabled, cx))
            });
        self.row()
            .justify_between()
            .px_5()
            .py_4()
            .border_b_1()
            .border_color(rgb(p.line))
            .child(heading)
            .child(state)
    }

    fn framework_actions(&self, diy: bool, info: &Value, cx: &Cx) -> Div {
        let installed = yes(&info["installed"]);
        let mut body = self.column().p_5().gap_4();
        let label = if installed {
            "framework.action.reinstall"
        } else {
            "framework.action.install"
        };
        let source = if diy {
            let name = self
                .diy_repository()
                .map(|repo| self.title(repo))
                .unwrap_or_else(|| self.tr("framework.noRepositoryCanInstallItOnline"));
            self.row()
                .child(self.sub("framework.installSource"))
                .child(self.sub(&name))
        } else {
            self.row()
                .child(self.sub("framework.install.downloadChannel"))
                .child(self.provider_button(cx))
        };
        let mut actions = self.row();
        if !diy || self.diy_repository().is_some() {
            actions = actions.child(
                self.primary_button("download", label, cx, move |ui, w, c| {
                    ui.install_framework(diy, w, c);
                })
                .debug_selector(move || {
                    if diy {
                        "install-diy"
                    } else {
                        "install-bepinex"
                    }
                    .into()
                }),
            );
        }
        if installed {
            let open = if diy {
                "open_diy_level_directory"
            } else {
                "open_bepinex_directory"
            };
            let backup = if diy {
                "backup_diy_level"
            } else {
                "backup_bepinex"
            };
            actions = actions
                .child(self.action_button(
                    "folder-open",
                    "framework.action.openPath",
                    cx,
                    move |ui, _, _| ui.perform(open, Value::Null),
                ))
                .when(!diy, |row| {
                    row.child(self.action_button(
                        "settings-2",
                        "framework.action.configManage",
                        cx,
                        |ui, _, _| {
                            if !ui.changing() {
                                ui.edit_config(None);
                            }
                        },
                    ))
                })
                .child(self.action_button(
                    "archive",
                    "framework.action.createBackup",
                    cx,
                    move |ui, _, _| {
                        if !ui.changing() {
                            ui.perform(backup, Value::Null);
                        }
                    },
                ))
                .child(self.confirm_delete(
                    "framework.action.uninstall",
                    self.tr(if diy {
                        "framework.uninstall.diyLevelBody"
                    } else {
                        "framework.uninstall.bepinexBody"
                    }),
                    if diy {
                        "uninstall_diy_level"
                    } else {
                        "uninstall_bepinex"
                    },
                    Value::Null,
                    cx,
                ));
        }
        body = body.child(
            self.row()
                .justify_between()
                .gap_4()
                .child(source)
                .child(actions),
        );
        if !installed {
            let hint = if diy {
                "framework.customMapsLoadOnlyAfterInstallingThis"
            } else if yes(&info["has_residue"]) {
                "overlays.existingPluginsConfigFoundTheyAreKeptAsIsWhenInstallingTheFramework"
            } else {
                "overlays.afterInstallingTheEnableSwitchConfigManagerAndBackupsAppearHere"
            };
            body = body.child(self.sub(hint));
        } else if !diy && Runtime::current(self.data("config")) == Runtime::Mac {
            body = body.child(self.entry_row(
                "terminal",
                "overlays.launchOptions",
                "overlays.pasteTheCommandAboveIntoLaunchOptions",
                cx,
                |ui, _, _| {
                    ui.status.clear();
                    let path = text(&ui.data("game")["path"]).to_owned();
                    ui.show_setup(false, &path, Rc::new(|_, _, _| {}));
                },
            ));
        }
        body
    }

    fn backups(&self, diy: bool, backups: &[Value], cx: &Cx) -> Div {
        let p = self.palette();
        let mut area = self
            .column()
            .gap_0()
            .border_t_1()
            .border_color(rgb(p.line))
            .child(
                self.row()
                    .justify_between()
                    .px_5()
                    .py_3()
                    .child(
                        self.row()
                            .child(glyph("clock-arrow-left", p.muted))
                            .child(self.heading("framework.backup.section").text_sm())
                            .child(self.badge(&backups.len().to_string(), p.muted)),
                    )
                    .child(self.tool(
                        "folder-open",
                        "overlays.openBackupFolder",
                        cx,
                        |ui, _, _| {
                            ui.perform("open_backup_directory", json!({"backup_path":null}));
                        },
                    )),
            );
        if backups.is_empty() {
            return area.child(self.sub("framework.backup.empty").px_5().pb_4());
        }
        for value in backups.iter().rev() {
            let path = text(value);
            let args = json!({"backup_path":path});
            let restore = if diy {
                "restore_diy_level"
            } else {
                "restore_bepinex"
            };
            let delete = if diy {
                "delete_diy_level_backup"
            } else {
                "delete_bepinex_backup"
            };
            let details = self
                .column()
                .gap_1()
                .flex_1()
                .min_w(rems(10.))
                .when_some(backup_time(path), |column, time| {
                    column.child(self.heading(&time).text_sm())
                })
                .child(self.sub(&display_path(path)).text_xs());
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            let row = self
                .row()
                .px_5()
                .py_3()
                .gap_3()
                .w_full()
                .border_t_1()
                .border_color(rgb(p.line))
                .child(glyph("folder", p.accent).size_5())
                .child(details)
                .child(
                    self.confirm_button(
                        "framework.backup.restoreTitle",
                        format!("{name}\n\n{}", self.tr("framework.backup.restoreConfirm")),
                        restore,
                        args.clone(),
                        cx,
                    )
                    .debug_selector(|| "backup-restore".into()),
                )
                .child(
                    self.confirm_delete(
                        "framework.backup.deleteTitle",
                        format!("{name}\n\n{}", self.tr("framework.backup.deleteConfirm")),
                        delete,
                        args.clone(),
                        cx,
                    )
                    .debug_selector(|| "backup-delete".into()),
                );
            area = area.child(
                self.interactive_row(
                    row,
                    "framework.action.openBackupDir",
                    cx,
                    move |ui, _, _| {
                        ui.perform("open_backup_directory", args.clone());
                    },
                )
                .debug_selector(|| "backup-row".into()),
            );
        }
        area
    }

    pub(super) fn framework(&self, cx: &Cx) -> Div {
        let mut body = self.column().gap_5();
        for diy in [self.diy_first, !self.diy_first] {
            let info = if diy {
                self.data("get_diy_level_info")
            } else {
                &self.data("game")["bepinex"]
            };
            let backups = list(&info["backups"]);
            let panel = self
                .card()
                .gap_0()
                .p_0()
                .overflow_hidden()
                .child(self.framework_header(diy, info, cx))
                .child(self.framework_actions(diy, info, cx))
                .when(yes(&info["installed"]) || !backups.is_empty(), |panel| {
                    panel.child(self.backups(diy, backups, cx))
                });
            body = body.child(panel);
        }
        body
    }
}

fn backup_time(path: &str) -> Option<String> {
    let name = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()?;
    let stamp = name.split_once("backup-")?.1.get(..14)?;
    let utc = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d%H%M%S").ok()?;
    Some(
        utc.and_utc()
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
    )
}
