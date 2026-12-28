use super::*;
pub(super) mod avatars;
mod detail;
mod expansion;
mod filters;
mod plugins;
use controls::glyph;
pub(super) use detail::{Detail, DrawerEcho};
pub(super) use expansion::Expansion;
mod groups;
mod layout;
pub(super) mod local;
pub(super) mod online;
mod releases;
use catalog_status::bound_map;
use std::collections::BTreeSet;

pub(super) fn binding_matches(binding: &Value, repo: &Value) -> bool {
    !binding.is_null()
        && repo["provider"] == binding["provider"]
        && text(&repo["username"]).eq_ignore_ascii_case(text(&binding["owner"]))
        && text(&repo["repository"]).eq_ignore_ascii_case(text(&binding["repository"]))
}

pub(super) fn mod_matches(item: &Value, repo: &Value) -> bool {
    let id = &repo["id"];
    item["repository_id"] == *id
        || list(&item["repository_ids"]).contains(id)
        || binding_matches(&item["repository_binding"], repo)
        || (yes(&repo["enabled"])
            && repo["download_mode"] == "release"
            && item["replacement_repository_id"] == *id
            && !text(&repo["source_id"]).starts_with("dev-"))
}

fn row_key(item: &Value) -> &str {
    ["id", "dll_file", "dir_name"]
        .iter()
        .map(|k| text(&item[*k]))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn matches_query(item: &Value, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let fields = [
        "name",
        "name_zh",
        "name_i18n",
        "group",
        "group_i18n",
        "title",
        "guid",
        "plugin_guid",
        "plugin_name",
        "author",
        "note",
        "note_i18n",
        "mapid",
        "dir_name",
        "dll_file",
        "file_name",
        "product_name",
        "original_filename",
        "company",
        "username",
        "repository",
        "package_name",
        "description",
        "level_set_name",
        "level_set_name_zh",
        "version",
        "source_name",
    ];
    let mut haystack = String::new();
    for field in fields {
        let value = &item[field];
        if let Some(names) = value.as_object() {
            for v in names.values() {
                haystack.push_str(text(v));
                haystack.push(' ');
            }
        } else {
            haystack.push_str(text(value));
            haystack.push(' ');
        }
    }
    for level in list(&item["levels"]) {
        for key in ["name", "name_zh", "scene_name"] {
            haystack.push_str(text(&level[key]));
            haystack.push(' ');
        }
    }
    let haystack = haystack.to_lowercase();
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}

impl Manager {
    fn group_name(&self, item: &Value) -> String {
        for key in [
            "group",
            "map_group",
            "author",
            "source_name",
            "company",
            "provider",
        ] {
            let label = self.localized(item, key);
            if !label.is_empty() {
                return label;
            }
        }
        self.tr("common.other")
    }

    pub(super) fn title(&self, item: &Value) -> String {
        if !text(&item["name_zh"]).is_empty()
            && (self.prefs.locale.starts_with("zh") || self.prefs.locale.is_empty())
        {
            return text(&item["name_zh"]).into();
        }
        for key in [
            "name",
            "plugin_name",
            "title",
            "level_set_name",
            "repository",
            "dir_name",
            "dll_file",
            "label",
        ] {
            let label = self.localized(item, key);
            if !label.is_empty() {
                return label;
            }
        }
        row_key(item).into()
    }

    pub(super) fn catalog(&self, width: f32, opacity: f32, cx: &Cx) -> Div {
        let map = matches!(self.page, Page::LocalMaps | Page::OnlineMaps);
        let local = matches!(self.page, Page::LocalMaps | Page::LocalMods);
        let items = match (local, map) {
            (true, true) => list(self.data("get_level_sets")),
            (true, false) => list(&self.data("get_local_mods")["mods"]),
            (false, true) => list(self.data("get_maps")),
            (false, false) => list(&self.data("config")["repositories"]),
        };
        let query = self.search.read(cx).value();
        let mut groups = groups::Groups::new(self, map, local);
        let by_time = self.by_time(map);
        let mut rows = vec![];
        let mut packages = HashMap::new();
        let installed_mods = local && !map;
        let mut counts = filters::Counts::default();
        if installed_mods {
            let all = local::packages(items);
            for package in all {
                let anchor = package.representative();
                let group = groups.insert(self, anchor);
                let visible = package.visible(self, &groups.entries[group], &query, &mut counts);
                if !visible.is_empty() {
                    packages.insert(row_key(anchor), (package, visible));
                    rows.push((
                        group,
                        anchor,
                        (0, 0),
                        self.title(anchor).to_lowercase(),
                        None,
                    ));
                }
            }
        }
        for anchor in if installed_mods { &[] } else { items } {
            let mut item = anchor;
            if !local && (item["enabled"] == false || yes(&item["region_alternative"])) {
                continue;
            }
            let mut time = (0, 0);
            let mut tags = BTreeSet::new();
            let mut matched = matches_query(anchor, &query)
                || (local
                    && map
                    && list(&anchor["plugins"])
                        .iter()
                        .any(|plugin| plugins::match_plugin(anchor, plugin, &query)));
            if !local {
                let id = text(&anchor["id"]);
                if let Some(group) = self.group(id, map) {
                    if group.anchor != id {
                        continue;
                    }
                    time = group.time;
                    let selected = self.selected_sources[usize::from(map)]
                        .get(id)
                        .filter(|key| group.members.contains(key))
                        .unwrap_or(&group.preferred);
                    item = self.repository(selected, map).unwrap_or(anchor);
                    if self.filter == "tools.refreshFailed" {
                        item = group
                            .members
                            .iter()
                            .filter_map(|id| self.repository(id, map))
                            .find(|repo| {
                                !yes(&repo["region_alternative"])
                                    && !text(&repo["last_error"]).is_empty()
                                    && (map
                                        || !list(&self.data("config")["regional_repositories"])
                                            .iter()
                                            .any(|v| v["id"] == repo["id"]))
                            })
                            .unwrap_or(item);
                    }
                    for member in &group.members {
                        if let Some(repo) = self.repository(member, map) {
                            if !matched {
                                matched = matches_query(repo, &query);
                            }
                            if repo["id"] != item["id"] {
                                self.online_filters(repo, map, &mut tags);
                            }
                        }
                    }
                }
            }
            if local {
                tags = self.local_filters(item, map);
            } else {
                self.online_filters(item, map, &mut tags);
                if !tags.contains("common.state.installed") {
                    tags.insert("common.state.notInstalled");
                }
            }
            let group = groups.insert(self, anchor);
            if !matched {
                matched = groups.entries[group].matches_search(&query);
            }
            let shown = (self.filter.is_empty() || tags.contains(self.filter.as_str()))
                && (self.catalog_scope.is_empty()
                    || groups.entries[group].matches(&self.catalog_scope));
            counts.add(tags);
            if shown && matched {
                groups.add_target(
                    group,
                    if yes(&item["region_alternative"]) {
                        anchor
                    } else {
                        item
                    },
                );
                rows.push((group, item, time, self.title(anchor).to_lowercase(), None));
            }
        }
        rows.sort_by(|a, b| {
            if !local && by_time {
                b.2.cmp(&a.2).then_with(|| a.3.cmp(&b.3))
            } else {
                let (left, right) = (&groups.entries[a.0], &groups.entries[b.0]);
                left.order
                    .cmp(&right.order)
                    .then_with(|| {
                        if installed_mods {
                            left.name.cmp(&right.name)
                        } else {
                            std::cmp::Ordering::Equal
                        }
                    })
                    .then_with(|| a.0.cmp(&b.0))
                    .then_with(|| a.3.cmp(&b.3))
            }
        });
        if installed_mods {
            let mut bundle_group = None;
            for set in list(self.data("get_level_sets")) {
                for plugin in list(&set["plugins"]) {
                    let group = *bundle_group.get_or_insert_with(|| groups.add_map_bundles(self));
                    let mut tags = BTreeSet::from([if yes(&plugin["enabled"]) {
                        "common.state.enabled"
                    } else {
                        "common.state.disabled"
                    }]);
                    if plugin["role"] == "dependency" {
                        tags.insert("modsLocal.bundledDependency");
                    }
                    let shown = (self.filter.is_empty() || tags.contains(self.filter.as_str()))
                        && (self.catalog_scope.is_empty() || self.catalog_scope == plugins::GROUP);
                    counts.add(tags);
                    if shown && plugins::match_plugin(set, plugin, &query) {
                        rows.push((group, plugin, (0, 0), String::new(), Some(set)));
                    }
                }
            }
        }
        let total = counts.total;
        let matches = rows.len();
        let filtering =
            !query.trim().is_empty() || !self.filter.is_empty() || !self.catalog_scope.is_empty();
        let grouped = local || !by_time;
        if grouped {
            for (group, ..) in &rows {
                groups.count(*group);
            }
            if !filtering {
                let mut seen = std::collections::HashSet::new();
                rows.retain(|(group, ..)| {
                    groups
                        .folded(self, *group)
                        .is_none_or(|key| seen.insert(key))
                });
            }
        }
        let p = self.palette();
        let filters = self
            .status_filters(&counts, cx)
            .tutorial_target(self, "mods-local-tags")
            .when(filtering, |line| {
                line.child(
                    self.tool("x", "common.clearFilters", cx, |ui, w, c| {
                        ui.filter.clear();
                        ui.catalog_scope.clear();
                        ui.search.update(c, |s, c| s.set_value("", w, c));
                        ui.scroll_to_top();
                    })
                    .debug_selector(|| "clear-filters".into()),
                )
            });
        let inline = !local && counts.fit_in_header(width / self.zoom());
        let mut filters = (total > 0 || filtering).then_some(filters);
        let mut bar = self
            .row()
            .gap_2()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .child(self.tr(self.page.label())),
            )
            .child(self.badge(
                &if !filtering {
                    total.to_string()
                } else {
                    format!("{matches} / {total}")
                },
                p.accent,
            ))
            .when(inline, |bar| bar.children(filters.take()))
            .child(div().flex_1())
            .child(
                div()
                    .w(px((width * 0.24).clamp(165., 290.)))
                    .child(
                        Input::new(&self.search)
                            .prefix(glyph("search", p.muted))
                            .cleanable(true),
                    )
                    .tutorial_target(self, "mods-online-search"),
            )
            .when(
                !local && yes(&self.data("config")["developer"]["enabled"]),
                |bar| {
                    bar.child(
                        self.tool("folder-tree", "source.customSource", cx, move |ui, _, _| {
                            ui.browse_developer_sources(map)
                        })
                        .debug_selector(|| "developer-sources".into()),
                    )
                },
            );
        bar = bar.child(div().h_5().w_px().bg(rgb(p.line)));
        if local {
            bar = bar
                .when(!filtering, |bar| {
                    bar.child(
                        self.row()
                            .gap_2()
                            .flex_nowrap()
                            .child(
                                self.tool(
                                    "circle-check",
                                    "overview.enableAll",
                                    cx,
                                    move |ui, _, _| ui.toggle(map, None, true),
                                )
                                .debug_selector(|| "bulk-enable".into()),
                            )
                            .child(
                                self.tool(
                                    "circle-x",
                                    "overview.disableAll",
                                    cx,
                                    move |ui, _, _| ui.toggle(map, None, false),
                                )
                                .debug_selector(|| "bulk-disable".into()),
                            )
                            .tutorial_target(self, "mods-local-bulk"),
                    )
                })
                .child(
                    self.action_button("cloud-download", "overview.check", cx, move |ui, _, _| {
                        ui.check_installed(map)
                    })
                    .tutorial_target(self, "mods-local-actions"),
                )
                .child(
                    self.tool("refresh-cw", "common.action.refresh", cx, |ui, _, _| {
                        ui.load("get_local_mods")
                    }),
                )
                .child(
                    self.tool("folder", "modsLocal.openFolder", cx, move |ui, _, _| {
                        ui.perform(
                            if map {
                                "open_diy_level_directory"
                            } else {
                                "open_mod_directory"
                            },
                            Value::Null,
                        );
                    })
                    .tutorial_target(self, "mods-local-open-dir"),
                );
            if map {
                bar = bar.child(self.action_button(
                    "folder-tree",
                    "levelSet.organize",
                    cx,
                    |ui, _, _| ui.organize(),
                ));
            }
        } else {
            let sort_label = match (map, by_time) {
                (true, true) => "levelSet.sortByTime",
                (true, false) => "levelSet.sortByName",
                (false, true) => "modsOnline.sortByTime",
                (false, false) => "modsOnline.sortByName",
            };
            bar = bar.child(
                self.action_button("arrow-up-down", sort_label, cx, move |ui, _, _| {
                    ui.prefs.sort_modes[usize::from(map)] =
                        if by_time { "name" } else { "time" }.into();
                    ui.scroll_to_top();
                    ui.save_prefs();
                })
                .debug_selector(|| "catalog-sort".into()),
            );
            bar = bar.child(self.tool(
                "refresh-cw",
                "common.action.refreshAll",
                cx,
                move |ui, _, _| ui.refresh_sources(map),
            ));
            if !map && yes(&self.data("config")["community_enabled"]) {
                bar = bar.child(self.button("GitHub · Gitee · GitCode", cx, |ui, _, _| {
                    let choices = ["github", "gitee", "gitcode"]
                        .into_iter()
                        .map(|provider| {
                            (
                                provider.into(),
                                Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                                    ui.perform(
                                        "refresh_community_repositories",
                                        json!({"provider":provider}),
                                    );
                                }) as Handler,
                            )
                        })
                        .collect();
                    ui.choices("nav.modInstall", choices);
                }));
            }
        }
        bar = bar.child(
            self.primary_button(
                "plus",
                if map {
                    "levelSet.installMap"
                } else {
                    "tools.installMod"
                },
                cx,
                Self::open_install,
            )
            .debug_selector(|| "catalog-install".into()),
        );
        let mut page = self
            .column()
            .gap_3()
            .opacity(opacity)
            .children(filters)
            .children(self.source_filters(&groups, cx));
        if rows.is_empty() {
            page = page.child(
                self.card()
                    .items_center()
                    .justify_center()
                    .min_h_48()
                    .child(glyph(if local { "folder-search" } else { "search" }, p.muted).size_8())
                    .child(self.sub(if query.trim().is_empty() && filtering {
                        "common.noStatusMatch"
                    } else {
                        "tools.noMatchingRepositories"
                    }))
                    .when(!local, |card| {
                        card.child(self.button("common.action.refresh", cx, move |ui, _, _| {
                            ui.refresh_sources(map)
                        }))
                    }),
            );
        }
        let columns = |available: f32| {
            ((available / (360. * self.zoom().max(0.75))).floor() as u16).clamp(1, 4)
        };
        let section_cards = |tiles: Vec<Div>, group: Option<usize>| {
            let indent = group.map_or(px(0.), |index| groups.card_indent(self, index));
            div()
                .when(local, |cards| cards.flex().flex_col())
                .when(!local, |cards| {
                    cards.grid().grid_cols(columns(width - f32::from(indent)))
                })
                .items_start()
                .gap_3()
                .w_full()
                .pl(indent)
                .children(tiles)
        };
        let flat_single_column = !grouped && columns(width) == 1;
        let mut tiles = Vec::new();
        let mut last = None;
        let mut closed = false;
        for (group, item, _, _, bundle) in rows {
            if grouped {
                if last != Some(group) {
                    if !tiles.is_empty() {
                        page = page.child(section_cards(std::mem::take(&mut tiles), last));
                    }
                    page = page.children(groups.headings(self, group, last, filtering, cx));
                    last = Some(group);
                    closed = !filtering && groups.folded(self, group).is_some();
                }
                if closed {
                    continue;
                }
            }
            let card = if let Some(set) = bundle {
                self.bundled_plugin(set, item, false, cx)
            } else if let Some((package, visible)) = packages.get(row_key(item)) {
                package.render(self, visible, cx)
            } else {
                self.catalog_card(item, local, map, None, cx)
            };
            #[cfg(all(test, feature = "visual-check", debug_assertions))]
            let card = card.when(local, |card| {
                card.debug_selector(|| format!("managed-card-{}", row_key(item)))
            });
            if flat_single_column {
                page = page.child(card.w_full());
            } else {
                tiles.push(card.when(local, |card| card.w_full()));
            }
        }
        if !tiles.is_empty() {
            page = page.child(section_cards(tiles, last));
        }
        self.column()
            .gap_3()
            .child(bar.mb_1())
            .child(page)
            .when(map, |page| {
                page.tutorial_target(
                    self,
                    if local {
                        "levels-page"
                    } else {
                        "maps-online-page"
                    },
                )
            })
    }

    pub(super) fn installed(&self, repo: &Value, map: bool) -> Option<&Value> {
        let id = &repo["id"];
        if text(id).is_empty() {
            return None;
        }
        if map {
            list(self.data("get_level_sets")).iter().find(|v| {
                bound_map(v) == text(id)
                    || list(&self.data("map_status")[text(&v["path"])]["choices"]).contains(id)
            })
        } else {
            list(&self.data("get_local_mods")["mods"])
                .iter()
                .find(|v| mod_matches(v, repo))
        }
    }

    fn catalog_card(
        &self,
        item: &Value,
        local: bool,
        map: bool,
        parent: Option<&str>,
        cx: &Cx,
    ) -> Div {
        let key = row_key(item).to_owned();
        let expanded = self.card_open(&key, parent);
        let p = self.palette();
        if !local {
            let tile = self
                .card()
                .px_4()
                .py(rems(0.875))
                .w_full()
                .min_w_0()
                .child(self.online_tile(item, map, cx));
            let tile = self
                .interactive_row(tile, &self.title(item), cx, move |ui, _, _| {
                    ui.open_detail(&key, false);
                })
                .debug_selector(|| "online-card".into())
                .tutorial_target(self, "mods-online-card");
            let card = self.column().child(tile);
            #[cfg(all(test, feature = "visual-check", debug_assertions))]
            let card = card.debug_selector(|| format!("catalog-card-{}", row_key(item)));
            return card;
        }
        let note = self.localized(item, "note");
        let header = self
            .column()
            .w_full()
            .gap_1()
            .px_3()
            .py_2()
            .child(self.managed_row(item, map, expanded, cx))
            .when(!note.is_empty(), |row| {
                row.child(
                    self.sub(&note)
                        .pl_10()
                        .when(!expanded, |note| note.truncate()),
                )
            });
        let target = key.clone();
        #[cfg(all(test, feature = "visual-check", debug_assertions))]
        let nested = parent.is_some();
        let parent = parent.map(str::to_owned);
        let header = self
            .interactive_row(header, &self.title(item), cx, move |ui, w, c| {
                ui.toggle_card_from_header(&target, parent.as_deref(), false, w, c);
            })
            .aria_expanded(expanded)
            .debug_selector(|| "managed-row".into());
        let card = self
            .card()
            .p_0()
            .gap_0()
            .overflow_hidden()
            .when(expanded, |card| card.border_color(rgb(p.accent)))
            .child(header);
        #[cfg(all(test, feature = "visual-check", debug_assertions))]
        let card = card.when(nested, |card| {
            card.debug_selector(|| format!("managed-member-{key}"))
        });
        let card = self
            .reveal_card(card, &key, expanded)
            .when(expanded, |card| {
                card.tutorial_target(self, "mods-local-card")
            });
        if !expanded {
            return card;
        }
        const BODY_PADDING: f32 = 1.;
        let mut content = self
            .column()
            .gap_3()
            .px(rems(BODY_PADDING))
            .pb_4()
            .child(self.metadata_grid(item, true, map));
        let mut actions = self.row();
        let alternatives = self.source_choices(item, true, map, true, cx);
        let show_actions = !map || alternatives.is_some();
        if let Some(alternatives) = alternatives {
            actions = actions.child(alternatives);
        }
        let bound = self.target_repository(item, map);
        if let Some(repo) = self.repository(bound, map) {
            let id = bound.to_owned();
            let destination = if map {
                Page::OnlineMaps
            } else {
                Page::OnlineMods
            };
            let label = if map {
                "levelSet.viewInMapDownload"
            } else {
                "modsOnline.goToInstall"
            };
            let row = self
                .row()
                .flex_nowrap()
                .px_3()
                .py_2()
                .w_full()
                .rounded_lg()
                .bg(rgb(p.tile))
                .child(glyph(if map { "map" } else { "package" }, p.accent))
                .child(self.heading(&self.title(repo)).text_sm().flex_1().min_w_0())
                .child(self.sub(label).text_xs().text_color(rgb(p.accent)))
                .child(glyph("chevron-right", p.muted));
            content = content.child(
                self.interactive_row(row, label, cx, move |ui, w, c| {
                    ui.navigate(destination, w, c);
                    if ui.page == destination {
                        ui.open_detail(&id, false);
                    }
                })
                .debug_selector(|| "bound-repository".into()),
            );
        }
        if map {
            for plugin in list(&item["plugins"]) {
                content = content.child(
                    div()
                        .pl(rems(groups::CARD_INDENT - BODY_PADDING))
                        .child(self.bundled_plugin(item, plugin, true, cx)),
                );
            }
        } else {
            let save = key.clone();
            actions = actions.child(self.action_button(
                "pencil",
                "tools.details",
                cx,
                move |ui, w, c| {
                    let save = save.clone();
                    ui.form(
                        "tools.details",
                        &[("tools.details", note.clone(), false)],
                        w,
                        c,
                        move |ui, values, _, _| {
                            ui.perform("save_mod_note", json!({"dll_file":save,"note":values[0]}));
                        },
                    );
                },
            ));
        }
        if let Some(relations) = self.installed_relation_details(item, map, cx) {
            content = content.child(relations);
        }
        let body = content
            .when(show_actions, |content| content.child(actions))
            .id("local-item-details")
            .debug_selector(|| "managed-details".into())
            .on_click(|_, _, cx| cx.stop_propagation());
        card.child(self.card_body(&key, body))
    }

    fn refresh_repo(&mut self, map: bool, id: &str) {
        let (command, args) = if map {
            ("refresh_map_releases", json!({"map_id":id,"force":true}))
        } else {
            (
                "refresh_mod_repository",
                json!({"repository_id":id,"force":true}),
            )
        };
        self.call(command, args, move |ui, _, _, _| {
            ui.load(if map { "get_maps" } else { "native_catalog" })
        });
    }

    fn repair_button(&self, item: &Value, map: bool, cx: &Cx) -> Option<Stateful<Div>> {
        let target = self.repair_target(item, map)?.to_owned();
        let path = row_key(item).to_owned();
        let action = move |ui: &mut Manager, _: &mut Window, _: &mut Cx| {
            ui.repair_deps(map, path.clone(), target.clone());
        };
        let label = "modChanges.repairDependencies";
        let button = if self.zoom() > 1.25 {
            self.tool("wrench", label, cx, action)
        } else {
            self.action_button("wrench", label, cx, action)
                .text_xs()
                .min_h_7()
        };
        Some(button.debug_selector(|| "repair-dependencies".into()))
    }

    fn repair_deps(&mut self, map: bool, path: String, target: String) {
        if self.changing() {
            return;
        }
        self.call(
            "evaluate_mod_changes",
            Value::Null,
            move |ui, inventory, _, _| {
                let nodes = list(&inventory["nodes"])
                    .iter()
                    .filter(|n| {
                        n["subject_tag"].is_null()
                            && if map {
                                text(&n["map_dir_name"]) == path
                            } else {
                                list(&n["dll_files"]).iter().any(|v| text(v) == path)
                            }
                    })
                    .collect::<Vec<_>>();
                if let [node] = nodes.as_slice()
                    && node["node_id"] == target
                {
                    ui.plan(json!({"repair_dependencies_of":node["node_id"]}));
                } else {
                    ui.report("modChanges.targetChanged", true);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{json, matches_query};
    #[test]
    fn search_matches_multiple_fields_and_localized_names() {
        let item =
            json!({"name_i18n":{"en":"Chef"},"author":"Alice","levels":[{"scene_name":"Volcano"}]});
        assert!(matches_query(&item, "alice CHEF volcano"));
        assert!(!matches_query(&item, "chef missing"));
    }
}
