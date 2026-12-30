use super::*;
use controls::glyph;
use std::{collections::HashSet, sync::LazyLock};

static KITCHEN: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../assets/kitchen.svg").to_vec(),
    ))
});

#[derive(Default)]
struct LocalCounts {
    enabled: usize,
    total: usize,
    pending: usize,
    updates: usize,
}

#[derive(Default)]
struct OnlineCounts {
    count: Option<usize>,
    failed: usize,
    complete: bool,
}

impl Manager {
    fn local_counts(&self, items: &[Value], map: bool) -> LocalCounts {
        let mut counts = LocalCounts {
            enabled: items.iter().filter(|item| yes(&item["enabled"])).count(),
            total: items.len(),
            ..Default::default()
        };
        let mut add = |members: &[&Value]| {
            if members
                .iter()
                .any(|item| self.relation_label(item, map) == Some(relations::ATTENTION))
            {
                counts.pending += 1;
            }
            if members
                .iter()
                .any(|item| !yes(&item["is_dependency"]) && self.has_update(item, true, map))
            {
                counts.updates += 1;
            }
        };
        if map {
            for item in items {
                add(&[item]);
            }
        } else {
            for package in catalog::local::packages(items) {
                add(&package.members);
            }
        }
        counts
    }

    fn online_counts(&self, items: &Value, map: bool) -> OnlineCounts {
        let mut identities = HashSet::new();
        let mut failures = HashSet::new();
        let mut complete = !map || self.refresh.map_tree.ready();
        for item in list(items) {
            if item["enabled"] == false || yes(&item["region_alternative"]) {
                continue;
            }
            let id = text(&item["id"]);
            let key = if map && text(&item["map_identity"]).is_empty() {
                complete = false;
                continue;
            } else if map
                && text(&item["level_set_name"]).is_empty()
                && text(&item["mapid"]).is_empty()
            {
                text(&item["map_identity"])
            } else {
                self.group(id, map)
                    .map(|group| group.anchor.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id)
            };
            identities.insert(key);
            if !text(&item["last_error"]).is_empty() {
                failures.insert(key);
            }
        }
        let known = items.is_array() && (complete || !identities.is_empty());
        OnlineCounts {
            count: known.then_some(identities.len()),
            failed: failures.len(),
            complete,
        }
    }

    fn overview_link(
        &self,
        label: &str,
        summary: Div,
        page: Page,
        filter: &'static str,
        cx: &Cx,
    ) -> Stateful<Div> {
        self.interactive_row(
            self.row()
                .w_full()
                .gap_3()
                .px_5()
                .py_4()
                .min_h_20()
                .child(summary),
            label,
            cx,
            move |ui, w, c| {
                ui.navigate(page, w, c);
                if ui.page == page {
                    ui.filter = filter.into();
                }
            },
        )
        .debug_selector(|| page.label().into())
    }

    fn game_banner(&self, width: f32, cx: &Cx) -> Div {
        let p = self.palette();
        let game = self.data("game");
        let installed = yes(&game["game_exists"]);
        let running = yes(&game["kitchen_running"]);
        let path = text(&game["path"]);
        let path = if path.is_empty() {
            self.tr("overview.cannotDetectGameDirectory")
        } else {
            display_path(path)
        };
        let status = if self.game_pending {
            "common.loading"
        } else if !installed {
            "overview.pathInvalid"
        } else if running {
            "game.started"
        } else {
            "overview.ready"
        };
        let tint = if installed { self.positive() } else { p.danger };
        let mut buttons = self.row().gap_3();
        if installed {
            buttons = buttons.child(
                if running {
                    self.action_button("square", "overview.stopGame", cx, |ui, _, _| {
                        ui.ask("overview.stopGame", "overview.stopGame", |ui, _, _| {
                            ui.toggle_game("stop_game");
                        });
                    })
                    .text_color(rgb(p.danger))
                    .px_5()
                    .min_h_9()
                } else {
                    self.primary_button("play", "overview.launchGame", cx, |ui, _, _| {
                        ui.toggle_game("launch_normal");
                    })
                    .px_5()
                    .min_h_9()
                }
                .when(self.game_pending, |b| b.opacity(0.6).cursor_default()),
            );
        }
        buttons = buttons.child(
            self.action_button("settings", "nav.settings", cx, |ui, w, c| {
                ui.navigate(Page::Settings, w, c);
            })
            .min_h_9(),
        );
        let caption = self
            .column()
            .flex_1()
            .gap_4()
            .p_6()
            .child(
                self.column()
                    .gap_1()
                    .child(
                        self.row()
                            .gap_3()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_3xl()
                                    .child("Overcooked! 2"),
                            )
                            .child(
                                self.row()
                                    .flex_nowrap()
                                    .gap_1()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .rounded_full()
                                    .px_2()
                                    .py_1()
                                    .text_color(rgb(tint))
                                    .bg(p.tint(tint))
                                    .child(div().rounded_full().size_1p5().bg(rgb(tint)))
                                    .child(self.tr(status)),
                            ),
                    )
                    .child(
                        self.row()
                            .flex_nowrap()
                            .text_color(rgb(p.muted))
                            .child(glyph("folder", p.muted))
                            .child(
                                self.sub(&path)
                                    .min_w_0()
                                    .truncate()
                                    .id("game-directory")
                                    .tooltip(move |w, c| {
                                        gpui_kit::component::tooltip::Tooltip::new(path.clone())
                                            .build(w, c)
                                    }),
                            ),
                    ),
            )
            .child(buttons);
        self.card()
            .flex_row()
            .items_center()
            .p_0()
            .gap_0()
            .overflow_hidden()
            .bg(linear_gradient(
                98.,
                linear_color_stop(rgb(p.card), 0.2),
                linear_color_stop(rgb(p.card).blend(rgba((self.brand() << 8) | 0x27)), 1.),
            ))
            .child(caption)
            .when(width / self.zoom() > 710., |banner| {
                banner.child(
                    img(KITCHEN.clone())
                        .w(relative(0.43))
                        .h(rems(12.5))
                        .object_fit(ObjectFit::Contain),
                )
            })
    }

    pub(super) fn overview(&self, width: f32, cx: &Cx) -> Div {
        let game = self.data("game");
        let bep = &game["bepinex"];
        let diy = self.data("get_diy_level_info");
        let section = |maps: bool| {
            let (
                title,
                framework,
                info,
                enabled,
                online,
                local,
                online_title,
                local_title,
                online_page,
                local_page,
            ) = if maps {
                (
                    "overview.mapsChain",
                    "framework.diyLevel.title",
                    diy,
                    yes(&diy["enabled"]),
                    self.data("get_maps"),
                    self.data("get_level_sets"),
                    "overview.onlineMaps",
                    "overview.localMaps",
                    Page::OnlineMaps,
                    Page::LocalMaps,
                )
            } else {
                (
                    "overview.modsChain",
                    "framework.bepinex.title",
                    bep,
                    text(&game["winhttp_state"]) == "modenabled",
                    &self.data("config")["repositories"],
                    &self.data("get_local_mods")["mods"],
                    "overview.onlineMods",
                    "overview.localMods",
                    Page::OnlineMods,
                    Page::LocalMods,
                )
            };
            let status = if !yes(&info["installed"]) {
                "common.state.notInstalled"
            } else if enabled {
                "common.state.enabled"
            } else {
                "common.state.disabled"
            };
            let remote = self.online_counts(online, maps);
            let summary = match (maps, remote.count, remote.complete, remote.failed) {
                (false, None | Some(0), _, _) => "overview.noModsLoadedYet",
                (true, None, _, _) => "overview.noMapsLoadedYet",
                (true, _, false, _) => "overview.mapsCatalogUnconfirmed",
                (true, _, _, 0) => "overview.mapsAllHealthy",
                (true, _, _, _) => "overview.mapsFailedToRefresh",
                (false, _, _, 0) => "overview.modsAllHealthy",
                (false, _, _, _) => "overview.modsFailedToRefresh",
            };
            let remote_count = remote.count.map_or_else(|| "—".into(), |n| n.to_string());
            let local_stats = self.local_counts(list(local), maps);
            let mut local_desc = if local.is_array() {
                self.tr(&format!(
                    "overview.installedCount?count={}",
                    local_stats.total
                ))
            } else if self.busy("get_local_mods") || self.busy("get_level_sets") {
                self.tr("levelSet.scanning")
            } else {
                self.tr("overview.localCountUnavailable")
            };
            let (action, filter) = if local_stats.pending > 0 {
                local_desc.push_str(&format!(
                    " · {} {}",
                    self.tr(relations::ATTENTION),
                    local_stats.pending
                ));
                ("overview.resolve", relations::ATTENTION)
            } else if local_stats.updates > 0 {
                local_desc.push_str(&format!(
                    " · {} {}",
                    self.tr("tools.update"),
                    local_stats.updates
                ));
                ("overview.review", "common.action.update")
            } else {
                ("overview.manage", "")
            };
            let p = self.palette();
            let summary_row = |icon: &str, heading: &str, description: String| {
                self.row()
                    .flex_1()
                    .min_w_0()
                    .flex_nowrap()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_lg()
                            .size_10()
                            .flex_shrink_0()
                            .bg(rgb(p.tile))
                            .child(glyph(icon, p.muted).size_5()),
                    )
                    .child(
                        self.column()
                            .gap_1()
                            .flex_1()
                            .child(self.heading(heading))
                            .child(self.sub(&description).text_xs()),
                    )
            };
            let link = |action: &str, active: bool| {
                self.row()
                    .flex_nowrap()
                    .gap_1()
                    .text_color(rgb(if active { p.accent } else { p.muted }))
                    .text_sm()
                    .child(self.tr(action))
                    .child(glyph(
                        "chevron-right",
                        if active { p.accent } else { p.muted },
                    ))
            };
            let number = |value: String| {
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .min_w_6()
                    .text_right()
                    .child(value)
            };
            let divider = || div().h_px().mx_5().bg(rgb(p.line));
            let framework_row = self
                .interactive_row(
                    self.row()
                        .w_full()
                        .min_h_20()
                        .px_5()
                        .py_4()
                        .gap_3()
                        .child(summary_row(
                            "layers",
                            framework,
                            text(&info["version"]).to_owned(),
                        )),
                    framework,
                    cx,
                    move |ui, w, c| {
                        ui.open_tool(Panel::Framework, w, c);
                        ui.diy_first = maps;
                    },
                )
                .debug_selector(|| framework.into())
                .child(self.badge(
                    status,
                    if enabled && yes(&info["installed"]) {
                        self.positive()
                    } else {
                        p.muted
                    },
                ))
                .when(yes(&info["installed"]), |row| {
                    row.child(self.framework_switch(maps, enabled, cx))
                })
                .when(!yes(&info["installed"]), |row| {
                    row.child(link("nav.framework", true))
                });
            let online_row = self
                .overview_link(
                    online_title,
                    summary_row(
                        "cloud-download",
                        online_title,
                        self.tr(&format!(
                            "{summary}?count={remote_count}&failed={}",
                            remote.failed
                        )),
                    ),
                    online_page,
                    if remote.failed > 0 {
                        "tools.refreshFailed"
                    } else {
                        ""
                    },
                    cx,
                )
                .child(number(remote_count))
                .child(link(
                    if remote.failed > 0 {
                        "overview.refresh"
                    } else {
                        "overview.browse"
                    },
                    remote.failed > 0,
                ));
            let local_row = self
                .overview_link(
                    local_title,
                    summary_row("hard-drive", local_title, local_desc),
                    local_page,
                    filter,
                    cx,
                )
                .child(number(if local.is_array() {
                    local_stats.enabled.to_string()
                } else {
                    "—".into()
                }))
                .child(link(action, !filter.is_empty()));
            self.card()
                .flex_1()
                .min_w_0()
                .p_0()
                .gap_0()
                .overflow_hidden()
                .child(
                    self.section_title(if maps { "map" } else { "package" }, title)
                        .px_5()
                        .py_4()
                        .border_b_1()
                        .border_color(rgb(p.line)),
                )
                .child(framework_row.tutorial_target(
                    self,
                    if maps {
                        "overview-card-diy-level"
                    } else {
                        "overview-card-bepinex"
                    },
                ))
                .child(divider())
                .child(online_row.tutorial_target(
                    self,
                    if maps {
                        "overview-card-online-maps"
                    } else {
                        "overview-card-online-mods"
                    },
                ))
                .child(divider())
                .child(local_row.tutorial_target(
                    self,
                    if maps {
                        "overview-card-local-maps"
                    } else {
                        "overview-card-local-mods"
                    },
                ))
        };
        let stacked = width / self.zoom() < 835.;
        self.column()
            .gap_5()
            .child(self.game_banner(width, cx))
            .child(
                div()
                    .flex()
                    .gap_5()
                    .when(stacked, |items| items.flex_col())
                    .child(section(false).tutorial_target(self, "overview-column-mods"))
                    .child(section(true).tutorial_target(self, "overview-column-maps")),
            )
    }
}

#[cfg(all(test, feature = "visual-check"))]
mod tests {
    use super::json;
    use crate::manager::interaction_tests::Desktop;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn overview_counts_enabled_files_but_updates_and_failures_only_once_per_package(
        cx: &mut TestAppContext,
    ) {
        let desktop = Desktop::new(cx);
        desktop.update(cx, |ui,_,_| {
            let local = [
                json!({"dll_file":"main","enabled":true,"package_id":"pkg","update_available":true}),
                json!({"dll_file":"other","enabled":false,"package_id":"pkg","update_available":true}),
                json!({"dll_file":"tool","enabled":true,"is_dependency":true,"update_available":true})
            ];
            let counts = ui.local_counts(&local,false);
            assert_eq!((counts.enabled,counts.total,counts.updates),(2,3,1));
            ui.data.insert("config",json!({
                "alternatives":{"a":["a","b"],"b":["a","b"]},
                "repositories":[{"id":"a","last_error":"x"},{"id":"b","last_error":"x"},{"id":"c"},{"id":"d","enabled":false}]}));
            ui.reindex(false);
            let mods = ui.online_counts(&ui.data("config")["repositories"],false);
            assert_eq!((mods.count,mods.failed),(Some(2),1));
            let maps = ui.online_counts(&json!([{"id":"a","map_identity":"one"},{"id":"b","map_identity":"one"},{"id":"c","region_alternative":true}]),true);
            assert_eq!(maps.count,Some(1));
            assert!(!maps.complete);
            assert!(ui.online_counts(&json!([]),true).count.is_none());
        });
    }
}
