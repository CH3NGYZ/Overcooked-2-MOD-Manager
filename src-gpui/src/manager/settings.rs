use super::*;
use controls::glyph;

mod proxy;

#[derive(Default)]
pub(super) struct Edits {
    active: bool,
    proxy: Option<proxy::Address>,
    queued: std::collections::VecDeque<Value>,
    pub zoom: Option<f32>,
}

const PERFORMANCE: [(&str, &str); 4] = [
    (
        "mod_metadata_concurrency",
        "settings.modMetadataConcurrency",
    ),
    ("map_info_concurrency", "settings.mapInfoConcurrency"),
    (
        "map_compression_concurrency",
        "settings.mapCompressionConcurrency",
    ),
    (
        "diychef_preview_concurrency",
        "settings.diyChefPreviewConcurrency",
    ),
];
const NETWORK: [(&str, &str); 2] = [
    ("api_timeout_seconds", "settings.downloadApiTimeout"),
    (
        "first_byte_timeout_seconds",
        "settings.downloadFirstByteTimeout",
    ),
];

static DEFAULTS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../src/downloadDefaults.json")).unwrap()
});

fn number_range(network: bool) -> std::ops::RangeInclusive<u64> {
    if network {
        DEFAULTS["timeout_min_seconds"].as_u64().unwrap()
            ..=DEFAULTS["timeout_max_seconds"].as_u64().unwrap()
    } else {
        0..=std::thread::available_parallelism()
            .map(|n| n.get() as u64)
            .unwrap_or(1)
    }
}

impl Manager {
    pub(super) fn saving_preferences(&self) -> bool {
        self.busy("native_preferences")
            || self.busy("save_settings")
            || self.prefs_dirty
            || self.settings_edits.active
    }

    pub(super) fn patch(&mut self, patch: Value) {
        // The host serializes writes under a lock, but independent tasks
        // may acquire it in either order. Send user edits in click order.
        if let Some(scale) = patch["ui_zoom"].as_f64() {
            self.settings_edits.zoom = Some(scale as f32);
            if self
                .settings_edits
                .queued
                .back()
                .is_some_and(|last| last["ui_zoom"].is_number())
            {
                self.settings_edits.queued.pop_back();
            }
        }
        self.settings_edits.queued.push_back(patch);
        self.save_next_edit();
    }

    fn save_next_edit(&mut self) {
        if self.settings_edits.active {
            return;
        }
        let Some(patch) = self.settings_edits.queued.pop_front() else {
            return;
        };
        let reload = [
            "game_runtime",
            "game_path",
            "developer_mode",
            "data_provider",
            "region",
        ]
        .iter()
        .any(|key| patch.get(key).is_some());
        let zoom = patch["ui_zoom"].as_f64();
        let network = patch.get("proxy_enabled").is_some() || patch.get("proxy_url").is_some();
        self.settings_edits.active = true;
        self.call_result(
            "save_settings",
            json!({"patch":patch}),
            move |ui, result, window, cx| {
                ui.settings_edits.active = false;
                if zoom.is_some()
                    && !ui
                        .settings_edits
                        .queued
                        .iter()
                        .any(|p| p["ui_zoom"].is_number())
                {
                    ui.settings_edits.zoom = None;
                }
                match result {
                    Ok(config) => {
                        if network {
                            ui.accept_proxy(&patch, &config["network"], window, cx);
                        }
                        if let Some(value) = zoom
                            && let Some(current) = ui.data.get_mut("config")
                        {
                            current["ui_zoom"] = json!(config["ui_zoom"].as_f64().unwrap_or(value));
                        }
                        if reload {
                            ui.reload();
                        } else if !ui.updates.locked {
                            ui.load("native_catalog");
                        }
                        if zoom.is_none() {
                            ui.report("common.saved", false);
                        }
                    }
                    Err(error) => {
                        ui.exit_after_save = None;
                        ui.report(&error, true);
                    }
                }
                ui.save_next_edit();
            },
        );
    }

    fn setting(
        &self,
        key: &'static str,
        label: &'static str,
        value: bool,
        cx: &Cx,
    ) -> Stateful<Div> {
        let change = move |ui: &mut Manager, _: &mut Window, cx: &mut Cx| {
            if key == "proxy_enabled" {
                ui.save_proxy(Some(!value), cx);
            } else if key == "recycle_deleted_mods" && value {
                ui.ask(
                    "recycle.turnOffRecycleBinProtection",
                    "recycle.thisCannotBeUndoneDeletedModsAreUnrecoverableAndOverwritingAnInstallAlsoDiscardsThePreviousVersionConfirmThatYouReallyWantToBypassTheRecycleBin",
                    |ui, _, _| ui.patch(json!({"recycle_deleted_mods":false})),
                );
            } else {
                ui.patch(json!({(key):!value}));
            }
        };
        let hint = match key {
            "recycle_deleted_mods" => "recycle.whenOffDeletedFilesAreRemovedPermanently",
            "developer_mode" => "settings.developerModeHint",
            "proxy_enabled" => "settings.proxyEnabledHint",
            _ => "",
        };
        let row = self
            .row()
            .w_full()
            .flex_nowrap()
            .min_h_12()
            .px_4()
            .py_3()
            .gap_4()
            .child(
                self.column()
                    .flex_1()
                    .gap_1()
                    .child(div().text_sm().child(self.tr(label)))
                    .when(!hint.is_empty(), |text| {
                        text.child(self.sub(hint).text_xs())
                    }),
            )
            .child(self.toggle_control(value, false, label, cx, change));
        self.interactive_row(row, label, cx, change)
            .debug_selector(|| key.into())
    }

    fn setting_picker(
        &self,
        label: &'static str,
        description: &str,
        current: &str,
        cx: &Cx,
        select: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let (target, select) = menu::trigger(self, label, select);
        let p = self.palette();
        let heading = self
            .row()
            .w_full()
            .flex_nowrap()
            .child(div().flex_1().min_w_0().text_sm().child(self.tr(label)))
            .child(
                self.row()
                    .relative()
                    .child(target)
                    .gap_2()
                    .rounded_lg()
                    .px_2()
                    .py_1()
                    .bg(rgb(p.tile))
                    .child(div().text_sm().child(self.tr(current)))
                    .child(glyph("chevron-down", p.muted)),
            );
        let row = self
            .column()
            .gap_1()
            .w_full()
            .px_4()
            .py_3()
            .child(heading)
            .when(!description.is_empty(), |row| {
                row.child(self.sub(description).text_xs())
            });
        self.interactive_row(row, label, cx, select)
            .debug_selector(|| label.into())
    }

    fn number_label(&self, network: bool, value: u64) -> String {
        if network {
            self.tr(&format!("settings.downloadSeconds?seconds={value}"))
        } else if value == 0 {
            self.tr("settings.allCores")
        } else {
            value.to_string()
        }
    }

    fn number_settings(&self, network: bool, cx: &Cx) -> Div {
        let config = self.data("config");
        let (values, keys, icon, title) = if network {
            (
                &config["network"],
                &NETWORK[..],
                "cloud-download",
                "settings.downloadSettings",
            )
        } else {
            (config, &PERFORMANCE[..], "cpu", "settings.performance")
        };
        let mut card = self.section(icon, title);
        for &(key, label) in keys {
            let range = number_range(network);
            let default = DEFAULTS[key].as_u64().unwrap_or_default();
            let number = values[key]
                .as_u64()
                .unwrap_or(default)
                .clamp(*range.start(), *range.end());
            let selected = (number - range.start()) as usize;
            let current = self.number_label(network, number);
            let hint = self.tr(&format!("{label}Hint?value={default}"));
            card = card.child(
                self.setting_picker(label, &hint, &current, cx, move |ui, w, c| {
                    let choices = number_range(network)
                        .map(|value| {
                            (
                                ui.number_label(network, value),
                                Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                                    ui.patch(json!({(key):value}))
                                }) as Handler,
                            )
                        })
                        .collect();
                    ui.dropdown(label, choices, Some(selected), w, c);
                }),
            );
        }
        card
    }

    fn credentials(&mut self, w: &mut Window, c: &mut Cx) {
        let fields = ["GitHub", "Gitee", "GitCode"].map(|name| (name, String::new(), true));
        self.form("tools.apiCredentials",&fields,w,c,|ui,values,_,_|{
            ui.perform("save_tokens",json!({"patch":{
                "github_token":values[0].trim(),"gitee_token":values[1].trim(),"gitcode_token":values[2].trim()
            }}));
        });
        let hint = self.tr("tools.savedLeaveBlankToKeep");
        let clear = self.tr("tools.clearAll");
        let dialog = self.dialog.as_mut().unwrap();
        dialog.body = hint;
        dialog.actions.insert(0, (clear, Rc::new(|ui, _, _| {
            ui.ask("tools.clearAll", "tools.accessTokens", |ui, _, _| {
                ui.perform("save_tokens", json!({"patch":{"clear":true,"github_token":"","gitee_token":"","gitcode_token":""}}));
            });
        })));
    }

    fn token_settings(&self, cx: &Cx) -> Div {
        let config = self.data("config");
        let p = self.palette();
        let mut badges = self.row();
        for (key, label) in [
            ("github_token_set", "GitHub"),
            ("gitee_token_set", "Gitee"),
            ("gitcode_token_set", "GitCode"),
        ] {
            badges = badges.child(if yes(&config[key]) {
                self.badge(&format!("✓ {label}"), self.positive())
            } else {
                self.badge(label, p.muted)
            });
        }
        let credentials = self
            .row()
            .flex_nowrap()
            .px_4()
            .py_3()
            .gap_3()
            .w_full()
            .child(
                self.column()
                    .flex_1()
                    .gap_2()
                    .child(div().text_sm().child(self.tr("tools.accessTokens")))
                    .child(
                        self.sub(
                            "tools.withATokenApiRequestsUseItDirectlyInsteadOfTheAnonymousQuota",
                        )
                        .text_xs(),
                    )
                    .child(badges),
            )
            .child(glyph("chevron-right", p.muted));
        self.section("key-round", "tools.apiCredentials")
            .child(
                self.interactive_row(credentials, "tools.accessTokens", cx, Self::credentials)
                    .debug_selector(|| "tools.accessTokens".into()),
            )
            .child(self.setting(
                "official_api_only",
                "API · GitHub / Gitee / GitCode",
                yes(&config["official_api_only"]),
                cx,
            ))
    }

    fn selection(&self, cx: &Cx) -> Div {
        let config = self.data("config");
        let mut panel = self.section("globe", "settings.dataSources");
        let regions = [
            ("cn", "tools.mainlandChina"),
            ("global", "tools.international"),
        ];
        let providers = [
            ("github", "GitHub"),
            ("gitee", "Gitee"),
            ("gitcode", "GitCode"),
            ("cloudflare", "Cloudflare"),
            ("edgeone", "EdgeOne"),
            ("builtin", "settings.dataProviderBuiltinShort"),
        ];
        for (key, label, hint, options) in [
            (
                "region",
                "settings.region",
                "settings.regionHint",
                &regions[..],
            ),
            (
                "data_provider",
                "settings.dataSources",
                "settings.dataProviderHint",
                &providers[..],
            ),
        ] {
            let selected = options.iter().position(|(code, _)| config[key] == *code);
            let name = selected.map(|i| options[i].1).unwrap_or("—");
            let options = options.to_vec();
            panel = panel.child(self.setting_picker(label, hint, name, cx, move |ui, w, c| {
                let choices = options
                    .iter()
                    .map(|&(code, title)| {
                        (
                            ui.tr(title),
                            Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                                if ui.data("config")[key] == code {
                                    return;
                                }
                                ui.updates.catalog_loaded = false;
                                if key == "region" {
                                    ui.check_update(true, Some(code));
                                } else {
                                    ui.patch(json!({"data_provider":code}));
                                }
                            }) as Handler,
                        )
                    })
                    .collect();
                ui.dropdown(label, choices, selected, w, c);
            }));
        }
        panel
            .child(self.setting(
                "developer_mode",
                "settings.developerMode",
                yes(&config["developer"]["enabled"]),
                cx,
            ))
            .child(
                self.entry_row("folder-tree", "source.customSource", "", cx, |ui, w, c| {
                    ui.navigate(Page::Sources, w, c)
                }),
            )
    }

    pub(super) fn settings(&self, width: f32, cx: &Cx) -> Div {
        let config = self.data("config");
        let game = self.data("game");
        let permission = self.data("permission_status");
        let p = self.palette();
        let write = yes(&permission["game_writable"]);
        let stacked = width / self.zoom() < 820.;
        let mut buttons = self
            .row()
            .child(
                self.primary_button("folder-open", "settings.choosePath", cx, |ui, w, c| {
                    ui.pick(true, w, c, |ui, path, _, _| {
                        ui.perform("set_game_path", json!({"path":path}))
                    });
                }),
            )
            .child(
                self.action_button("pencil", "source.editSource", cx, |ui, w, c| {
                    let path = display_path(text(&ui.data("game")["path"]));
                    ui.form(
                        "settings.gameDirectory",
                        &[("settings.gameDirectory", path, false)],
                        w,
                        c,
                        |ui, values, _, _| ui.perform("set_game_path", json!({"path":values[0]})),
                    );
                }),
            )
            .child(self.run_button(
                "settings.openFolder",
                "open_game_directory",
                Value::Null,
                cx,
            ))
            .child(self.run_button("settings.resetPath", "reset_game_path", Value::Null, cx));
        if cfg!(target_os = "macos") {
            let mut runtimes = self.row();
            for (runtime, label) in [("native", "framework.native"), ("wine", "CrossOver")] {
                runtimes = runtimes.child(
                    self.button(label, cx, move |ui, _, _| {
                        ui.patch(json!({"game_runtime":runtime}));
                    })
                    .when(text(&config["game"]["runtime"]) == runtime, |b| {
                        b.text_color(rgb(self.palette().accent))
                    }),
                );
            }
            buttons = buttons.child(runtimes.tutorial_target(self, "settings-game-runtime"));
        }
        let mut launch = self.row();
        if yes(&game["kitchen_running"]) {
            launch = launch.child(self.confirm_button(
                "overview.stopGame",
                self.tr("overview.stopGame"),
                "stop_game",
                Value::Null,
                cx,
            ));
        } else {
            launch = launch
                .child(self.run_button("overview.launchGame", "launch_normal", Value::Null, cx))
                .child(self.run_button("native.noMods", "launch_no_mod", Value::Null, cx))
                .child(self.run_button("common.action.restore", "restore_mod", Value::Null, cx));
        }
        if cfg!(target_os = "macos") && text(&config["game"]["runtime"]) == "native" {
            launch = launch.child(self.confirm_button(
                "Steam Overlay",
                self.tr("framework.native"),
                "repair_native_bepinex_overlay",
                Value::Null,
                cx,
            ));
        }
        let paths = self
            .card()
            .child(
                self.row()
                    .justify_between()
                    .child(self.section_title("gamepad-2", "settings.gameDirectory"))
                    .child(self.badge(
                        if write {
                            "dialogs.writable"
                        } else {
                            "dialogs.notWritable"
                        },
                        if write { self.positive() } else { p.danger },
                    )),
            )
            .child(
                self.sub(&display_path(
                    game["path"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("overview.cannotDetectGameDirectory"),
                )),
            )
            .child(
                self.row()
                    .gap_2()
                    .justify_between()
                    .child(buttons)
                    .child(launch),
            )
            .when(
                cfg!(windows) && !write && !yes(&permission["elevated"]),
                |panel| {
                    panel.child(self.row().child(self.confirm_button(
                        "dialogs.restartAsAdministrator",
                        self.tr("dialogs.onlyNeededWhenTheGameFolderIsNotWritable"),
                        "relaunch_as_admin",
                        Value::Null,
                        cx,
                    )))
                },
            );
        let framework_row = |diy| {
            let (info, label, target) = if diy {
                (
                    self.data("get_diy_level_info"),
                    "framework.diyLevel.title",
                    "settings-diylevel",
                )
            } else {
                (
                    &game["bepinex"],
                    "framework.bepinex.title",
                    "settings-bepinex",
                )
            };
            self.interactive_row(
                self.framework_header(diy, info, cx)
                    .when(diy, |row| row.border_b_0()),
                label,
                cx,
                move |ui, w, c| {
                    ui.open_tool(Panel::Framework, w, c);
                    ui.diy_first = diy;
                },
            )
            .tutorial_target(self, target)
            .debug_selector(|| label.into())
        };
        let frameworks = self
            .section("layers", "nav.framework")
            .child(framework_row(false))
            .child(framework_row(true));
        let general = self
            .section("sliders-horizontal", "overview.general")
            .child(self.setting(
                "recycle_deleted_mods",
                "recycle.moveDeletedModsToTheRecycleBin",
                yes(&config["recycle_deleted_mods"]),
                cx,
            ))
            .child(self.setting(
                "hide_unidentified_mods",
                "native.hideDependencies",
                yes(&config["hide_unidentified_mods"]),
                cx,
            ));
        let updates = self
            .section("refresh-cw", "update.managerUpdate")
            .child(self.entry_row(
                "cloud-download",
                "overview.check",
                &self.updates.version,
                cx,
                |ui, _, _| ui.check_update(true, None),
            ));
        self.column()
            .gap_4()
            .child(paths.tutorial_target(self, "settings-game-path"))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .when(stacked, |el| el.flex_col())
                    .child(
                        self.column()
                            .gap_4()
                            .when(!stacked, |col| col.flex_1())
                            .child(frameworks)
                            .child(general.tutorial_target(self, "settings-switches"))
                            .child(
                                self.selection(cx)
                                    .tutorial_target(self, "settings-data-sources"),
                            )
                            .child(self.token_settings(cx)),
                    )
                    .child(
                        self.column()
                            .gap_4()
                            .when(!stacked, |col| col.flex_1())
                            .child(
                                self.number_settings(true, cx)
                                    .tutorial_target(self, "settings-download"),
                            )
                            .child(
                                self.number_settings(false, cx)
                                    .tutorial_target(self, "settings-performance"),
                            )
                            .child(self.proxy_settings(cx))
                            .child(updates),
                    ),
            )
    }
}
