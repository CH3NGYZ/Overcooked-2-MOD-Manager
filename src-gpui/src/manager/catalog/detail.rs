//! The online catalog stays mounted behind the details drawer. Never use a
//! list index as the user's version or file choice: refreshes can reorder both.
use super::*;
use crate::manager::motion::Surface;

pub(in crate::manager) struct DrawerEcho {
    title: String,
    body: String,
    install: bool,
    tag: Option<String>,
    file: Option<String>,
}

#[derive(Default)]
pub(in crate::manager) struct Detail {
    pub(in crate::manager) install: bool,
    tag: Option<String>,
    file: Option<String>,
}

fn releases(repo: &Value) -> impl Iterator<Item = &Value> {
    list(&repo["cached_releases"])
        .iter()
        .filter(|release| !yes(&release["draft"]) && !text(&release["tag_name"]).is_empty())
}

fn binding(repo: &Value) -> Option<(String, String)> {
    if text(&repo["source_id"]).starts_with("dev-local-") {
        return None;
    }
    let mut url = url::Url::parse(match text(&repo["provider"]) {
        "github" => "https://github.com",
        "gitee" => "https://gitee.com",
        "gitcode" => "https://gitcode.com",
        _ => return None,
    })
    .ok()?;
    let segments = ["username", "repository"].map(|key| text(&repo[key]).trim());
    if segments.iter().any(|part| {
        matches!(*part, "" | "." | "..")
            || part.contains(['/', '\\', ':', '?', '#'])
            || part.chars().any(|c| c.is_control() || c.is_whitespace())
    }) {
        return None;
    }
    url.path_segments_mut().ok()?.extend(segments);
    Some((segments.join("/"), url.into()))
}

impl Manager {
    // The host has already checked the installed map identity, including its
    // author and both names. Never choose a replacement from an ambiguous list.
    fn map_switch_path(&self, repo: &Value) -> Option<String> {
        let mut candidates = list(self.data("get_level_sets")).iter().filter(|set| {
            let bound = bound_map(set);
            let path = text(&set["path"]);
            !bound.is_empty()
                && !path.is_empty()
                && set["error"].is_null()
                && list(&self.data("map_status")[path]["choices"]).contains(&repo["id"])
        });
        let set = candidates.next()?;
        (candidates.next().is_none() && bound_map(set) != text(&repo["id"]))
            .then(|| text(&set["path"]).to_owned())
    }

    pub(in crate::manager) fn open_detail(&mut self, id: &str, install: bool) {
        self.expand_package(Some(id.to_owned()));
        self.detail.install = install;
    }

    pub(in crate::manager) fn detail_tag<'a>(&'a self, id: &str, map: bool) -> Option<&'a str> {
        if self.expanded.as_deref() == Some(id)
            && let Some(tag) = self.detail.tag.as_deref()
        {
            return Some(tag);
        }
        self.release_tag(id, map)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let repo = self.repository(id, map)?;
                if !map && let Some(pin) = repo["pinned_version"].as_str().filter(|s| !s.is_empty())
                {
                    return Some(pin);
                }
                releases(repo).next().map(|r| text(&r["tag_name"]))
            })
    }

    fn detail_tabs(&self, install_tab: bool, cx: Option<&Cx>) -> Div {
        let p = self.palette();
        let mut tabs = self
            .row()
            .flex_nowrap()
            .gap_1()
            .p_1()
            .rounded_lg()
            .bg(rgb(p.body));
        for (install, icon, label) in [
            (false, "file-text", "tools.details"),
            (true, "download", "modsOnline.downloadAndInstall"),
        ] {
            let active = install_tab == install;
            let color = if active { p.text } else { p.muted };
            let tab = if let Some(cx) = cx {
                self.clickable(cx, move |ui, _, _| ui.detail.install = install)
                    .debug_selector(|| label.into())
                    .aria_label(self.tr(label))
            } else {
                div()
                    .id(label)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
            };
            tabs = tabs.child(
                tab.flex_1()
                    .flex_shrink(1.)
                    .min_w_0()
                    .min_h_9()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .text_sm()
                    .text_color(rgb(color))
                    .when(active, |tab| {
                        tab.bg(rgb(p.tile)).font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(glyph(icon, if active { p.accent } else { color }))
                    .child(self.tr(label)),
            );
        }
        tabs
    }

    fn detail_info(&self, repo: &Value, map: bool, cx: &Cx) -> Div {
        let p = self.palette();
        let mut content = self
            .column()
            .gap_4()
            .p_5()
            .child(self.heading(&self.title(repo)).text_lg());
        let note = self.localized(repo, "note");
        let levels = list(&repo["level_names"]);
        if map && !levels.is_empty() {
            let mut table = self
                .column()
                .gap_1()
                .rounded_lg()
                .border_1()
                .border_color(rgb(p.line))
                .p_3()
                .child(
                    self.row()
                        .flex_nowrap()
                        .child(self.sub("levelPreview.nameEnglish").flex_1())
                        .child(self.sub("levelPreview.nameChinese").flex_1()),
                );
            for level in levels {
                let name = |field: &str| {
                    div().flex_1().min_w_0().child(
                        level[field]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("—")
                            .to_owned(),
                    )
                };
                table = table.child(
                    self.row()
                        .flex_nowrap()
                        .py_1()
                        .text_sm()
                        .child(name("name"))
                        .child(name("name_zh")),
                );
            }
            content = content.child(table);
        }
        content = if note.trim().is_empty() {
            content.child(self.sub(if map {
                "levelSet.mapNoNote"
            } else {
                "tools.thisRepositoryHasNoNote"
            }))
        } else {
            content.child(self.document("detail-note", &note, cx))
        };
        let mut actions = self.row();
        if !map {
            let key = text(&repo["id"]).to_owned();
            actions = actions.child(self.action_button(
                "book-open",
                "README",
                cx,
                move |ui, _, _| ui.read_repository(&key),
            ));
        }
        if let Some(choices) = self.source_choices(repo, false, map, cx) {
            actions = actions.child(choices);
        }
        content
            .child(actions)
            .child(self.metadata_grid(repo, false, map))
    }

    fn version_menu(&mut self, map: bool, window: &mut Window, cx: &mut Cx) {
        let Some(id) = self.expanded.as_deref() else {
            return;
        };
        let Some(repo) = self.repository(id, map) else {
            return;
        };
        let selected =
            releases(repo).position(|r| Some(text(&r["tag_name"])) == self.detail_tag(id, map));
        let choices = releases(repo)
            .map(|r| {
                let tag = text(&r["tag_name"]).to_owned();
                let label = if yes(&r["prerelease"]) {
                    format!("{tag} · {}", self.tr("modsOnline.preRelease"))
                } else {
                    tag.clone()
                };
                (
                    label,
                    Rc::new(move |ui: &mut Manager, _: &mut Window, _: &mut Cx| {
                        ui.detail.tag = Some(tag.clone());
                        ui.detail.file = None;
                        ui.refresh_relations();
                    }) as Handler,
                )
            })
            .collect();
        self.dropdown("tools.selectVersion", choices, selected, window, cx);
    }

    fn file_menu(&mut self, map: bool, w: &mut Window, c: &mut Cx) {
        let Some(id) = self.expanded.as_deref() else {
            return;
        };
        let Some(repo) = self.repository(id, map) else {
            return;
        };
        let Some(tag) = self.detail_tag(id, map) else {
            return;
        };
        let Some(release) = releases(repo).find(|r| r["tag_name"] == tag) else {
            return;
        };
        let files = online::available_assets(repo, release, map);
        let selected = match self.detail.file.as_deref() {
            Some(name) => files.iter().position(|f| f["name"] == name),
            None => Some(0),
        };
        let choices = files
            .into_iter()
            .map(|file| {
                let name = text(&file["name"]).to_owned();
                let mut details = Vec::new();
                if let Some(date) = release["published_at"].as_str().filter(|s| !s.is_empty()) {
                    details.push(storage::local_time(date));
                }
                if file["size"].as_u64().is_some_and(|n| n > 0) {
                    details.push(framework::size_text(&file["size"]));
                }
                if let Some(count) = file["download_count"].as_u64() {
                    details.push(format!("{} {count}", self.tr("dialogs.downloads")));
                }
                let label = if details.is_empty() {
                    name.clone()
                } else {
                    format!(
                        "{}\n{}",
                        name.replace(['\r', '\n'], " "),
                        details.join("  ·  ")
                    )
                };
                let tag = tag.to_owned();
                (
                    label,
                    Rc::new(move |ui: &mut Manager, _: &mut Window, _: &mut Cx| {
                        ui.detail.tag = Some(tag.clone());
                        ui.detail.file = Some(name.clone());
                        ui.refresh_relations();
                    }) as Handler,
                )
            })
            .collect();
        self.dropdown("tools.selectFile", choices, selected, w, c);
    }

    fn version_summary(&self, repo: &Value, map: bool, tag: Option<&str>, cx: &Cx) -> Div {
        let p = self.palette();
        let (target, open) = menu::trigger(self, "detail-version", move |ui, w, c| {
            ui.version_menu(map, w, c)
        });
        let mut version = self
            .column()
            .gap_1()
            .max_w(relative(0.52))
            .child(self.sub("tools.selectVersion").text_xs());
        if releases(repo).next().is_some() {
            let value = tag.unwrap_or("tools.selectVersion");
            version = version.child(
                self.clickable(cx, open)
                    .relative()
                    .child(target)
                    .aria_label(self.tr("tools.selectVersion"))
                    .debug_selector(|| "detail-version".into())
                    .tutorial_target(self, "mods-detail-version")
                    .min_h_8()
                    .min_w_24()
                    .px_3()
                    .gap_3()
                    .text_sm()
                    .bg(rgb(p.body))
                    .border_1()
                    .border_color(rgb(p.line))
                    .child(div().min_w_0().truncate().child(self.tr(value)))
                    .child(glyph("chevron-down", p.muted)),
            );
        } else {
            version = version.child(self.heading(tag.unwrap_or("—")).text_sm());
        }
        let mut row = self
            .row()
            .gap_6()
            .flex_nowrap()
            .items_start()
            .child(version);
        if let Some((name, url)) = binding(repo) {
            row = row.child(
                self.column()
                    .flex_1()
                    .items_start()
                    .gap_1()
                    .child(self.sub("tools.versionBinding").text_xs())
                    .child(
                        self.clickable(cx, move |ui, _, _| ui.open_release_link(&url))
                            .debug_selector(|| "detail-binding".into())
                            .aria_label(name.clone())
                            .h_8()
                            .max_w_full()
                            .text_sm()
                            .text_color(rgb(p.accent))
                            .gap_2()
                            .child(div().min_w_0().truncate().child(name))
                            .child(glyph("external-link", p.accent).size_3()),
                    ),
            );
        }
        row
    }

    fn release_log(&self, release: &Value, cx: &Cx) -> Div {
        let p = self.palette();
        let notes = documents::section(text(&release["body"]), &self.prefs.locale, true);
        let header = self
            .row()
            .flex_nowrap()
            .flex_shrink_0()
            .child(self.heading("dialogs.packageReleaseNotes").text_sm())
            .child(self.sub(text(&release["tag_name"])).truncate())
            .when(yes(&release["prerelease"]), |row| {
                row.child(self.badge("modsOnline.preRelease", p.accent))
            });
        let body = if notes.trim().is_empty() {
            self.sub("modsLocal.thisReleaseHasNoNotes")
                .into_any_element()
        } else {
            self.document("detail-release-notes", notes, cx)
                .into_any_element()
        };
        self.column()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(header)
            .child(
                self.column()
                    .flex_1()
                    .min_h_0()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(p.line))
                    .bg(rgb(p.body))
                    .overflow_hidden()
                    .debug_selector(|| "release-log".into())
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .id(SharedString::from(format!(
                                "release-log:{}",
                                text(&release["tag_name"])
                            )))
                            .child(
                                div()
                                    .p_4()
                                    .debug_selector(|| "release-log-content".into())
                                    .child(body),
                            ),
                    ),
            )
    }

    fn file_picker(&self, file: Option<&Value>, map: bool, cx: &Cx) -> Stateful<Div> {
        let p = self.palette();
        let name = file
            .map(|f| text(&f["name"]).to_owned())
            .unwrap_or_else(|| self.tr("tools.selectFile"));
        let (target, open) =
            menu::trigger(self, "detail-file", move |ui, w, c| ui.file_menu(map, w, c));
        self.clickable(cx, open)
            .relative()
            .child(target)
            .debug_selector(|| "detail-file".into())
            .aria_label(self.tr("tools.selectFile"))
            .flex_1()
            .flex_shrink(1.)
            .min_w_0()
            .h_9()
            .justify_start()
            .px_3()
            .gap_2()
            .text_sm()
            .bg(rgb(p.body))
            .border_1()
            .border_color(rgb(p.line))
            .child(glyph("file", p.muted))
            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
            .child(glyph("chevron-down", p.muted))
            .tooltip(move |w, c| {
                gpui_kit::component::tooltip::Tooltip::new(name.clone()).build(w, c)
            })
    }

    fn detail_install(&self, repo: &Value, map: bool, cx: &Cx) -> (Div, Div) {
        let p = self.palette();
        let id = text(&repo["id"]);
        let tag = self.detail_tag(id, map);
        let release = releases(repo).find(|r| Some(text(&r["tag_name"])) == tag);
        let raw = !map && repo["download_mode"] == "repository_file";
        let mut content = self.column().flex_1().min_h_0().gap_4().px_5().py_4();
        let mut footer = self
            .row()
            .flex_nowrap()
            .flex_shrink_0()
            .px_5()
            .py_4()
            .gap_3()
            .border_t_1()
            .border_color(rgb(p.line));
        let mut file = None;
        if raw {
            content = content
                .child(self.section_title("file", "modsOnline.repositoryFile"))
                .child(self.sub("tools.repositoryFileModeDownloadsThisFileDirectly"));
            footer = footer.child(div().flex_1().min_w_0().text_sm().truncate().child(format!(
                "{}/{}",
                text(&repo["branch"]),
                text(&repo["file_path"])
            )));
        } else {
            let summary = self
                .column()
                .gap_4()
                .child(self.version_summary(repo, map, tag, cx))
                .children(release.and_then(|_| self.relation_details(repo, false, map, cx)));
            // Even a release with dozens of rules must leave the log and
            // the primary action reachable at the smallest window size.
            content = content.child(
                div()
                    .min_h_0()
                    .h_auto()
                    .max_h(relative(0.62))
                    .overflow_y_scrollbar()
                    .id("release-summary")
                    .child(summary),
            );
            if let Some(release) = release {
                content = content.child(self.release_log(release, cx));
                let files = online::available_assets(repo, release, map);
                file = match self.detail.file.as_deref() {
                    Some(name) => files.iter().find(|asset| asset["name"] == name).copied(),
                    None => files.first().copied(),
                };
                footer = if files.is_empty() {
                    footer.child(
                        self.sub("tools.noAssetInThisReleaseMatchesTheAssetRules")
                            .flex_1()
                            .min_w_0(),
                    )
                } else {
                    footer.child(self.file_picker(file, map, cx))
                };
            } else {
                footer = footer.child(
                    self.sub(
                        if self.detail.tag.is_some() || repo["pinned_version"].is_string() {
                            "modsOnline.requestedReleaseUnavailable"
                        } else if tag.is_some() {
                            "source.noInstallableRelease"
                        } else {
                            "modsOnline.notRefreshed"
                        },
                    )
                    .flex_1()
                    .min_w_0(),
                );
            }
        }
        // Capture precisely what the user reviewed. A refresh between painting
        // the button and clicking it must not silently select a different file.
        let source = repo.clone();
        if raw || file.is_some() {
            let chosen = release.cloned().unwrap_or_default();
            let asset = file.map(|f| text(&f["name"]).to_owned());
            let replacement = if map {
                self.map_switch_path(repo)
            } else {
                None
            };
            let switch = replacement.is_some()
                || (!map
                    && self.installed(repo, false).is_none()
                    && self.group(id, false).is_some_and(|group| {
                        group.members.iter().any(|peer| {
                            self.repository(peer, false)
                                .and_then(|r| self.installed(r, false))
                                .is_some()
                        })
                    }));
            let action = if switch {
                "mapVersion.switchSource"
            } else {
                "common.action.install"
            };
            footer = footer.child(
                self.primary_button("download", action, cx, move |ui, _, _| {
                    if ui.changing() || ui.updates.locked {
                        return;
                    }
                    ui.expand_package(None);
                    ui.install_release(&source, map, &chosen, asset.clone(), replacement.clone());
                })
                .min_h_9()
                .debug_selector(|| "detail-submit".into()),
            );
        } else if release.is_none() {
            footer = footer.child(self.primary_button(
                "refresh-cw",
                "common.action.refresh",
                cx,
                move |ui, _, _| ui.refresh_repo(map, text(&source["id"])),
            ));
        } else {
            footer = footer.child(self.sub("common.action.install").opacity(0.5));
        }
        (content, footer)
    }

    pub(in crate::manager) fn catalog_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Option<Div> {
        let active = match (self.page, self.expanded.as_deref()) {
            (Page::OnlineMaps, Some(id)) => self.repository(id, true).map(|repo| (id, repo, true)),
            (Page::OnlineMods, Some(id)) => {
                self.repository(id, false).map(|repo| (id, repo, false))
            }
            _ => None,
        };
        let sample = Surface::Drawer.sample(active.is_some(), window, cx);
        if let Some((id, repo, map)) = active {
            let live = self.live_drawer(id, repo, map, sample.progress, cx);
            self.drawer_echo = (!cx.reduce_motion()).then(|| self.drawer_echo(repo, map));
            return Some(live);
        }
        if !sample.should_render() {
            self.drawer_echo = None;
            return None;
        }
        self.drawer_echo
            .as_ref()
            .map(|echo| self.drawer_exit(echo, sample.progress))
    }

    fn drawer_echo(&self, repo: &Value, map: bool) -> DrawerEcho {
        let install = self.detail.install;
        let tag = self.detail_tag(text(&repo["id"]), map);
        let release = releases(repo).find(|release| Some(text(&release["tag_name"])) == tag);
        let file = release.and_then(|release| {
            let files = online::available_assets(repo, release, map);
            match self.detail.file.as_deref() {
                Some(name) => files.into_iter().find(|file| file["name"] == name),
                None => files.into_iter().next(),
            }
        });
        DrawerEcho {
            title: self.title(repo),
            body: if install {
                release
                    .map(|release| {
                        documents::section(text(&release["body"]), &self.prefs.locale, true)
                            .to_owned()
                    })
                    .unwrap_or_default()
            } else {
                self.localized(repo, "note")
            },
            install,
            tag: tag.map(str::to_owned),
            file: file.map(|file| text(&file["name"]).to_owned()),
        }
    }

    fn drawer_header(&self) -> Div {
        self.row()
            .flex_nowrap()
            .gap_2()
            .px_5()
            .py_4()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(self.palette().line))
    }

    fn drawer_panel(&self) -> Div {
        let p = self.palette();
        self.column()
            .h_full()
            .w(px(720. * self.zoom()))
            .max_w(relative(0.98))
            .gap_0()
            .bg(rgb(p.card))
            .border_l_1()
            .border_color(rgb(p.line))
            .shadow_xl()
    }

    fn drawer_layer(progress: f32) -> Div {
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .flex()
            .justify_end()
            .child(Surface::Drawer.backdrop(progress))
    }

    fn drawer_exit(&self, echo: &DrawerEcho, progress: f32) -> Div {
        let p = self.palette();
        let mut panel = self
            .drawer_panel()
            .child(
                self.drawer_header()
                    .child(self.detail_tabs(echo.install, None).flex_1().min_w_0())
                    .child(div().p_2().child(glyph("refresh-cw", p.muted)))
                    .child(div().p_2().child(glyph("x", p.muted))),
            )
            .child(
                self.column()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .gap_4()
                    .p_5()
                    .child(self.heading(&echo.title).text_lg())
                    .children(
                        echo.install
                            .then_some(echo.tag.as_deref())
                            .flatten()
                            .map(|tag| self.sub(tag)),
                    )
                    .when(!echo.body.trim().is_empty(), |body| {
                        body.child(documents::inert_markdown(
                            "retiring-drawer-document",
                            &echo.body,
                        ))
                    }),
            );
        if echo.install {
            panel = panel.child(
                self.row()
                    .flex_nowrap()
                    .flex_shrink_0()
                    .px_5()
                    .py_4()
                    .gap_3()
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(echo.file.clone().unwrap_or_default()),
                    )
                    .child(self.sub("common.action.install")),
            );
        }
        Self::drawer_layer(progress).child(Surface::Drawer.panel(panel, progress, None))
    }

    fn live_drawer(&self, id: &str, repo: &Value, map: bool, progress: f32, cx: &Cx) -> Div {
        let key = id.to_owned();
        let header = self
            .drawer_header()
            .child(
                self.detail_tabs(self.detail.install, Some(cx))
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| "detail-tabs".into())
                    .tutorial_target(self, "mods-detail-tabs"),
            )
            .child(self.tool(
                "refresh-cw",
                "common.action.refresh",
                cx,
                move |ui, _, _| ui.refresh_repo(map, &key),
            ))
            .child(
                self.tool("x", "nav.close", cx, |ui, _, _| ui.expand_package(None))
                    .debug_selector(|| "detail-close".into()),
            );
        let (content, footer) = if self.detail.install {
            let (body, footer) = self.detail_install(repo, map, cx);
            (
                body.into_any_element(),
                Some(footer.tutorial_target(self, "mods-detail-install")),
            )
        } else {
            (
                div()
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .id("info-pane")
                    .child(self.detail_info(repo, map, cx))
                    .into_any_element(),
                None,
            )
        };
        let panel = self
            .drawer_panel()
            .id("catalog-detail")
            .occlude()
            .debug_selector(|| "catalog-detail".into())
            .tutorial_target(self, "mods-online-detail")
            .child(header)
            .child(content)
            .children(footer);
        Self::drawer_layer(progress)
            .child(
                div()
                    .id("detail-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .debug_selector(|| "detail-backdrop".into())
                    .on_click(cx.listener(|ui, _, _, c| {
                        c.stop_propagation();
                        ui.expand_package(None);
                        c.notify();
                    })),
            )
            .child(Surface::Drawer.panel(panel, progress, None))
    }
}

#[cfg(test)]
mod tests {
    use super::{binding, json};
    #[test]
    fn binding_links_use_only_valid_coordinates_on_the_known_provider() {
        let mut repo = json!({"provider":"gitee","username":"Studio","repository":"Demo"});
        assert_eq!(binding(&repo).unwrap().1, "https://gitee.com/Studio/Demo");
        for bad in ["", "..", "path/subdir", "a#b", "a\\b", "a:b", "a b"] {
            repo["username"] = json!(bad);
            assert!(binding(&repo).is_none());
        }
        repo["username"] = json!("Studio");
        repo["source_id"] = json!("dev-local-file");
        assert!(binding(&repo).is_none());
    }

    #[cfg(feature = "visual-check")]
    #[gpui_kit::test]
    fn only_a_unique_host_verified_map_switch_proposes_a_replacement(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let desktop = crate::manager::interaction_tests::Desktop::new(cx);
        desktop.update(cx, |ui, _, _| {
            ui.data
                .insert("get_level_sets", json!([{"map_id":"old","path":"a"}]));
            let target = json!({"id":"new"});
            assert!(ui.map_switch_path(&target).is_none());
            ui.data.insert(
                "map_status",
                json!({"a":{"choices":["old","new"]},"b":{"choices":["new"]}}),
            );
            assert_eq!(ui.map_switch_path(&target).as_deref(), Some("a"));
            assert!(ui.map_switch_path(&json!({"id":"old"})).is_none());
            ui.data
                .get_mut("get_level_sets")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .push(json!({"path":"b","map_id":"old"}));
            assert!(ui.map_switch_path(&target).is_none());
        });
    }
}
