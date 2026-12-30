//! Refresh source trees before their releases. Keep the current cards usable
//! while requests finish. Failed entries do not invalidate successful peers.
mod bound;
mod tree;
use super::*;
use std::collections::{HashSet, VecDeque};

#[derive(Default)]
pub(super) struct Refresh {
    batches: [Option<Batch>; 2],
    pub(super) map_tree: tree::MapTree,
    revision: u64,
    queued_mod_sources: VecDeque<String>,
    releases_changed: bool,
    errors: [Vec<(String, String)>; 2],
    checked: [Option<usize>; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Startup,
    Manual,
    Installed,
}

struct Batch {
    id: u64,
    queue: VecDeque<String>,
    total: usize,
    active: usize,
    trigger: Trigger,
    waiting_for_bindings: bool,
    succeeded: usize,
}

#[cfg(feature = "visual-check")]
impl Refresh {
    pub(super) fn sample_progress(&mut self, active: bool) {
        self.batches[0] = active.then(|| Batch {
            id: 0,
            queue: (0..29).map(|i| format!("sample-{i}")).collect(),
            total: 32,
            active: 1,
            trigger: Trigger::Manual,
            waiting_for_bindings: false,
            succeeded: 2,
        });
    }
}

fn map_targets(maps: &[Value], nodes: &[Value], source_id: Option<&str>) -> Vec<String> {
    let sources = source_id.map(|id| tree::descendants(nodes, id));
    maps.iter()
        .filter(|map| {
            map["enabled"] != false
                && !yes(&map["release_derived"])
                && !yes(&map["region_alternative"])
                && !text(&map["source_id"]).starts_with("dev-")
                && !text(&map["id"]).is_empty()
                && sources
                    .as_ref()
                    .is_none_or(|ids| ids.contains(text(&map["source_id"])))
        })
        .map(|map| text(&map["id"]).to_owned())
        .collect()
}

fn prioritize(ids: &mut Vec<String>, installed: &[Value]) {
    let mut seen = HashSet::new();
    ids.retain(|id| !id.is_empty() && seen.insert(id.clone()));
    let mut priority = HashSet::new();
    for item in installed {
        for key in [
            "repository_id",
            "replacement_repository_id",
            "map_id",
            "installed_repository_id",
        ] {
            priority.insert(text(&item[key]));
        }
        priority.extend(list(&item["repository_ids"]).iter().map(text));
    }
    ids.sort_by_key(|id| !priority.contains(id.as_str()));
}

impl Manager {
    pub(super) fn provider_changed(&mut self) {
        // Release requests and scans finish independently. An older provider
        // may have used the same IDs for an entirely different source tree.
        self.invalidate_relations();
        self.refresh = Refresh {
            revision: self.refresh.revision + 1,
            ..Default::default()
        };
        self.updates.catalog_loaded = false;
        self.online = Default::default();
        self.selected_sources = Default::default();
        self.expand_package(None);
        if self.dialog.as_ref().is_some_and(|d| {
            matches!(
                d.kind,
                DialogKind::ReleaseLoading(_)
                    | DialogKind::ReleaseList
                    | DialogKind::Release
                    | DialogKind::RepositoryFile
            )
        }) {
            self.dialog = None;
        }
        for key in ["updates", "get_maps", "map_status"] {
            self.data.remove(key);
        }
        if let Some(config) = self.data.get_mut("config").and_then(Value::as_object_mut) {
            for key in [
                "repositories",
                "alternatives",
                "regional_repositories",
                "available_sources",
            ] {
                config.remove(key);
            }
        }
        for command in [
            "native_catalog",
            "get_maps",
            "native_map_status",
            "preview_mod_install_note",
            "refresh_map_releases",
            "refresh_mod_repository",
        ] {
            self.latest.insert(command, self.next + 1);
        }
        if !self.updates.locked {
            self.reload();
        }
    }

    pub(super) fn accept_catalog(&mut self, catalog: Value) {
        if self.replace_catalog(catalog) {
            self.load_updates(true);
        }
    }

    fn replace_catalog(&mut self, catalog: Value) -> bool {
        // A batch merges release metadata directly into the displayed rows.
        // The final snapshot may therefore compare equal while the grouping
        // and version indexes still reflect the start of the pass.
        let changed = std::mem::take(&mut self.refresh.releases_changed);
        let previous = self.data("config");
        let rebind = changed
            || previous["repositories"] != catalog["repositories"]
            || previous["regional_repositories"] != catalog["regional_repositories"]
            || previous["alternatives"] != catalog["alternatives"]
            || previous["region"] != catalog["region"];
        self.data.insert("config", catalog);
        if rebind {
            self.reindex(false);
        }
        rebind
    }

    pub(super) fn load_updates(&mut self, rebind: bool) {
        self.refresh.revision += 1;
        let revision = self.refresh.revision;
        let installed = &self.data("get_local_mods")["mods"];
        if list(installed).is_empty() {
            self.data.remove("updates");
            self.bindings_ready(false, None);
            return;
        }
        let command = if rebind {
            "rebind_local_mods"
        } else {
            "get_mod_updates"
        };
        self.call_result(
            command,
            json!({"installed":installed}),
            move |ui, result, _, _| {
                // A later scan, source refresh or provider switch owns the current rows.
                if revision != ui.refresh.revision {
                    return;
                }
                let result = match result {
                    Ok(value) if value.is_array() => value,
                    other => {
                        let error = other
                            .err()
                            .unwrap_or_else(|| "modChanges.targetChanged".into());
                        ui.bindings_ready(false, Some(&error));
                        ui.report(&error, true);
                        return;
                    }
                };
                if rebind {
                    if let Some(snapshot) = ui.data.get_mut("get_local_mods") {
                        snapshot["mods"] = result;
                    }
                    if ui.refresh.batches[0]
                        .as_ref()
                        .is_some_and(|b| b.waiting_for_bindings)
                    {
                        ui.refresh.releases_changed = true;
                        ui.bindings_ready(false, None);
                        return;
                    }
                    ui.load_updates(false);
                    ui.invalidate_relations();
                    ui.refresh_relations();
                } else {
                    ui.data.insert("updates", result);
                    ui.bindings_ready(false, None);
                    ui.report_checked(false);
                }
            },
        );
    }

    // A developer source saved during startup must still get its own pass
    // after the current catalog snapshot has finished.
    pub(super) fn refresh_developer_mod(&mut self, id: String) {
        if !self.refresh.queued_mod_sources.contains(&id) {
            self.refresh.queued_mod_sources.push_back(id);
        }
        self.next_developer_mod();
    }

    fn next_developer_mod(&mut self) {
        if self.refresh.batches[0].is_none()
            && !self.updates.locked
            && let Some(id) = self.refresh.queued_mod_sources.pop_front()
        {
            self.refresh_tree(false, Some(id), true);
        }
    }

    pub(super) fn refresh_sources(&mut self, map: bool) {
        self.refresh_tree(map, None, true);
    }

    pub(super) fn refresh_group(&mut self, map: bool, mut ids: Vec<String>) {
        let index = usize::from(map);
        if self.updates.locked || self.applying() || self.refresh.batches[index].is_some() {
            return;
        }
        let installed = if map {
            self.data("get_level_sets")
        } else {
            &self.data("get_local_mods")["mods"]
        };
        prioritize(&mut ids, list(installed));
        if ids.is_empty() {
            return;
        }
        let id = self.next + 1;
        self.refresh.errors[index].clear();
        self.refresh.checked[index] = None;
        self.refresh.batches[index] = Some(Batch {
            id,
            total: ids.len(),
            queue: ids.into(),
            active: 0,
            trigger: Trigger::Manual,
            waiting_for_bindings: false,
            succeeded: 0,
        });
        self.fetch_releases(map, id);
    }

    pub(super) fn refresh_tree(&mut self, map: bool, source_id: Option<String>, force: bool) {
        self.start_tree(
            map,
            source_id,
            if force {
                Trigger::Manual
            } else {
                Trigger::Startup
            },
        );
    }

    fn start_tree(&mut self, map: bool, source_id: Option<String>, trigger: Trigger) {
        let force = trigger == Trigger::Manual;
        let index = usize::from(map);
        if self.updates.locked || self.refresh.batches[index].is_some() {
            return;
        }
        let id = self.next + 1;
        self.refresh.errors[index].clear();
        self.refresh.checked[index] = None;
        self.refresh.batches[index] = Some(Batch {
            id,
            queue: VecDeque::new(),
            total: 0,
            active: 0,
            trigger,
            waiting_for_bindings: false,
            succeeded: 0,
        });
        let branch = source_id
            .as_deref()
            .filter(|id| *id != "official-map-index")
            .map(str::to_owned);
        let command = if map {
            self.refresh.map_tree.begin(branch.as_deref());
            "refresh_map_sources"
        } else {
            "native_refresh_sources"
        };
        let args = json!({"force":force,"source_id":source_id,"pass_id":format!("native-{id}")});
        self.call_result(command, args, move |ui, result, _, _| {
            if !ui.current_batch(map, id) {
                return;
            }
            let mut result = match result {
                Err(error) => {
                    ui.refresh.batches[index] = None;
                    ui.report(&error, true);
                    ui.load(if map { "get_maps" } else { "native_catalog" });
                    if !map {
                        ui.next_developer_mod();
                    }
                    return;
                }
                Ok(value) => value,
            };
            let ids = if map {
                let ids = map_targets(
                    list(&result["maps"]),
                    list(&result["nodes"]),
                    branch.as_deref(),
                );
                for node in list(&result["nodes"]) {
                    if let Some(error) = node["error"].as_str() {
                        let label = ui.localized(node, "label");
                        ui.refresh.errors[index].push((label, error.into()));
                    }
                }
                let maps = result["maps"].take();
                ui.refresh.map_tree.commit(&mut result, branch.as_deref());
                ui.data.insert("get_maps", maps);
                ui.reindex(true);
                ids
            } else {
                if let Some(errors) = result["errors"].as_object() {
                    ui.refresh.errors[index]
                        .extend(errors.iter().map(|(k, v)| (k.clone(), text(v).to_owned())));
                }
                let catalog = result["catalog"].take();
                if trigger == Trigger::Installed {
                    ui.replace_catalog(catalog);
                } else {
                    ui.accept_catalog(catalog);
                }
                list(&result["targets"])
                    .iter()
                    .map(|id| text(id).into())
                    .collect()
            };
            if trigger == Trigger::Installed {
                ui.refresh.batches[index]
                    .as_mut()
                    .unwrap()
                    .waiting_for_bindings = true;
                if map {
                    ui.load_map_status();
                } else {
                    ui.load_updates(true);
                }
            } else {
                ui.queue_releases(map, id, ids);
            }
        });
    }

    fn queue_releases(&mut self, map: bool, id: u64, mut ids: Vec<String>) {
        let installed = if map {
            self.data("get_level_sets")
        } else {
            &self.data("get_local_mods")["mods"]
        };
        prioritize(&mut ids, list(installed));
        let batch = self.refresh.batches[usize::from(map)].as_mut().unwrap();
        batch.total = ids.len();
        batch.queue = ids.into();
        self.fetch_releases(map, id);
    }

    fn current_batch(&self, map: bool, id: u64) -> bool {
        self.refresh.batches[usize::from(map)]
            .as_ref()
            .is_some_and(|batch| batch.id == id)
    }

    fn fetch_releases(&mut self, map: bool, id: u64) {
        let index = usize::from(map);
        let setting = if map {
            "map_info_concurrency"
        } else {
            "mod_metadata_concurrency"
        };
        let limit = self.data("config")[setting]
            .as_u64()
            .unwrap_or(4)
            .clamp(1, 32) as usize;
        while let Some(batch) = &mut self.refresh.batches[index] {
            if self.updates.locked {
                self.refresh.batches[index] = None;
                return;
            }
            if batch.active >= limit {
                return;
            }
            let Some(target) = batch.queue.pop_front() else {
                if batch.active == 0 {
                    if batch.trigger == Trigger::Installed && batch.succeeded > 0 {
                        self.refresh.checked[index] = Some(batch.succeeded);
                    }
                    let log_count =
                        (!map && batch.trigger == Trigger::Installed).then_some(batch.total);
                    self.refresh.batches[index] = None;
                    if let Some(targets) = log_count {
                        let installed = list(&self.data("get_local_mods")["mods"]).len();
                        let message = format!(
                            "检查更新：匹配到 {targets} 个仓库（已安装 MOD 共 {installed} 个）"
                        );
                        self.call_result(
                            "write_frontend_log",
                            json!({"level":"info","message":message}),
                            |_, _, _, _| {},
                        );
                    }
                    self.load(if map { "get_maps" } else { "native_catalog" });
                    if map {
                        self.load("get_level_sets");
                    } else {
                        self.next_developer_mod();
                    }
                    self.call_result(
                        "sync_dependency_snapshots",
                        Value::Null,
                        |ui, result, _, _| {
                            // The existing host returns this tag when synchronizing
                            // would implicitly recover a pending transaction.
                            if let Err(error) = result
                                && error.split('?').next() != Some("modChanges.recoveryRequired")
                            {
                                ui.report(&error, true);
                            }
                        },
                    );
                }
                return;
            };
            batch.active += 1;
            let force = batch.trigger == Trigger::Manual;
            let (command, args) = if map {
                (
                    "refresh_map_releases",
                    json!({"map_id":target,"pass_id":format!("native-{id}"),"force":force}),
                )
            } else {
                (
                    "refresh_mod_repository",
                    json!({"repository_id":target,"force":force}),
                )
            };
            self.call_result(command, args, move |ui, result, _, _| {
                if !ui.current_batch(map, id) {
                    return;
                }
                let batch = ui.refresh.batches[index].as_mut().unwrap();
                batch.active -= 1;
                batch.succeeded += usize::from(result.is_ok());
                if let Err(error) = &result {
                    ui.refresh.errors[index].push((target.clone(), error.clone()));
                }
                let rows = if map {
                    ui.data.get_mut("get_maps")
                } else {
                    ui.data
                        .get_mut("config")
                        .and_then(|cfg| cfg.get_mut("repositories"))
                };
                if let Some(row) = rows
                    .and_then(Value::as_array_mut)
                    .and_then(|items| items.iter_mut().find(|entry| text(&entry["id"]) == target))
                {
                    if !map {
                        ui.refresh.releases_changed = true;
                    }
                    match result {
                        Ok(value) if map && value["id"] == target => *row = value,
                        Ok(Value::Object(snapshot)) if !map => {
                            if let Some(fields) = row.as_object_mut() {
                                fields.extend(snapshot);
                                fields.remove("last_error");
                            }
                        }
                        Err(error) => row["last_error"] = Value::String(error),
                        _ => {}
                    }
                }
                ui.fetch_releases(map, id);
            });
        }
    }

    fn source_progress(&self, id: u64) -> String {
        let fallback = self.tr("tools.refreshing");
        let Some(job) = self.pending.get(&id) else {
            return fallback;
        };
        if let Some(source_id) = job.progress.as_str() {
            let nickname = list(&self.data("config")["repository_sources"])
                .iter()
                .find(|node| node["id"] == source_id)
                .map(|node| self.localized(node, "nickname"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| source_id.into());
            return format!("{fallback} · {nickname}");
        }
        let nodes = list(&job.progress["nodes"]);
        if nodes.is_empty() {
            return fallback;
        }
        let done = nodes
            .iter()
            .filter(|node| matches!(text(&node["status"]), "ready" | "error"))
            .count();
        let current = nodes
            .iter()
            .find(|node| node["status"] == "loading")
            .map(|node| self.localized(node, "label"))
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback);
        format!("{current} · {done}/{}", nodes.len())
    }

    // Refreshing is independent of the active page. Keep its feedback
    // in the title bar so a new batch never shifts rows under the pointer.
    pub(super) fn refresh_status(&self, compact: bool, cx: &Cx) -> Option<Div> {
        use gpui_kit::component::tooltip::Tooltip;
        let p = self.palette();
        let mut status = self
            .row()
            .gap_2()
            .mr_2()
            .flex_nowrap()
            .min_w_0()
            .max_w(relative(if compact { 0.22 } else { 0.32 }));
        let mut visible = false;
        for (index, key) in ["nav.modInstall", "levelSet.download"]
            .into_iter()
            .enumerate()
        {
            let label = self.tr(key);
            if let Some(batch) = &self.refresh.batches[index] {
                let detail = if batch.total == 0 {
                    self.source_progress(batch.id)
                } else {
                    format!(
                        "{}/{}",
                        batch.total - batch.queue.len() - batch.active,
                        batch.total
                    )
                };
                let title = format!("{label} · {detail}");
                let detail = if compact && batch.total == 0 {
                    self.tr("tools.refreshing")
                } else {
                    detail
                };
                let progress = self
                    .row()
                    .gap_1()
                    .flex_nowrap()
                    .min_w_0()
                    .id(("catalog-progress", index))
                    .debug_selector(move || format!("catalog-progress-{index}"))
                    .role(Role::ProgressIndicator)
                    .aria_label(label.clone())
                    .aria_value(detail.clone())
                    .when(batch.total > 0, |progress| {
                        progress.aria_numeric_value(
                            100. * (batch.total - batch.queue.len() - batch.active) as f64
                                / batch.total as f64,
                        )
                    })
                    .tooltip(move |w, c| Tooltip::new(title.clone()).build(w, c))
                    .child(
                        controls::glyph(if index == 0 { "package" } else { "map" }, p.accent)
                            .size_4()
                            .flex_shrink_0(),
                    )
                    .child(self.sub(&detail).text_xs().min_w_0().truncate());
                status = status.child(progress);
                visible = true;
            }
            let errors = &self.refresh.errors[index];
            if !errors.is_empty() {
                visible = true;
                let title = format!(
                    "{label} · {} ({})",
                    self.tr("tools.refreshFailed"),
                    errors.len()
                );
                status = status.child(
                    self.clickable(cx, move |ui, _, _| {
                        let errors = ui.refresh.errors[index]
                            .iter()
                            .map(|(id, tag)| format!("{id}  {}", ui.tr(tag)))
                            .collect::<Vec<_>>();
                        ui.info(key, &errors.join("\n"));
                    })
                    .debug_selector(move || format!("catalog-errors-{index}"))
                    .aria_label(title.clone())
                    .tooltip(move |w, c| Tooltip::new(title.clone()).build(w, c))
                    .h_8()
                    .px_2()
                    .text_xs()
                    .gap_1()
                    .text_color(rgb(p.danger))
                    .bg(p.tint(p.danger))
                    .child(controls::glyph("triangle-alert", p.danger).size_4())
                    .child(errors.len().to_string()),
                );
            }
        }
        visible.then_some(status)
    }
}

#[cfg(all(test, feature = "visual-check", debug_assertions))]
mod interaction_tests {
    use crate::manager::{Page, interaction_tests::Desktop, json};
    use gpui_kit::{TestAppContext, VisualTestContext, px};
    #[gpui_kit::test]
    fn title_bar_progress_never_moves_catalog_controls_or_intercepts_its_actions(
        cx: &mut TestAppContext,
    ) {
        let desktop = Desktop::new(cx);
        desktop.overview_fixture(cx);
        desktop.update(cx, |ui, w, c| {
            ui.navigate(Page::OnlineMods, w, c);
            ui.prefs.locale = "zh-CN".into();
            ui.data
                .insert("get_preferred_ip_status", json!({"configured":true}));
        });
        for (zoom, language) in [(1.0, "zh-CN"), (1.25, "de"), (2.0, "en")] {
            let draw = |cx: &mut TestAppContext, progress| {
                desktop.update(cx, |ui, _, c| {
                    ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(zoom);
                    ui.prefs.locale = language.into();
                    ui.refresh.sample_progress(progress);
                    ui.refresh.errors[1].clear();
                    if progress {
                        ui.refresh.errors[1]
                            .push(("Snow".into(), "download.firstByteTimeout".into()));
                    }
                    c.notify();
                });
                let mut visual = VisualTestContext::from_window(desktop.window.into(), cx);
                visual.update(|w, c| {
                    w.refresh();
                    w.draw(c).clear(c);
                });
                let sort = visual.debug_bounds("catalog-sort").unwrap();
                if progress {
                    let badge = visual.debug_bounds("catalog-progress-0").unwrap();
                    let errors = visual.debug_bounds("catalog-errors-1").unwrap();
                    let toolbar = visual.debug_bounds("toolbar-Announcements").unwrap();
                    assert!(
                        badge.size.width > px(8.) && badge.bottom() <= sort.top(),
                        "{zoom} {badge:?} {sort:?}"
                    );
                    assert!(
                        badge.right() <= errors.left() && errors.right() <= toolbar.left(),
                        "{zoom} {badge:?} {errors:?} {toolbar:?}"
                    );
                    assert!(visual.debug_bounds("nav.accent").unwrap().right() <= px(1280.));
                }
                sort
            };
            assert_eq!(draw(cx, false), draw(cx, true));
        }
        desktop.click_at(cx, "catalog-errors-1", 0.5, 0.5);
        desktop.update(cx, |ui, _, _| {
            assert!(ui.dialog.as_ref().unwrap().body.contains("Snow"));
            assert_eq!(ui.page, Page::OnlineMods);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{json, map_targets, prioritize};

    #[test]
    fn background_pass_excludes_other_regions_and_already_expanded_releases() {
        let maps = json!([
            {"id":"main","source_id":"a"}, {"id":"other","source_id":"b"},
            {"id":"off","enabled":false}, {"id":"tags","release_derived":true},
            {"id":"dev","source_id":"dev-test"}, {"id":"global","region_alternative":true}
        ]);
        assert_eq!(
            map_targets(maps.as_array().unwrap(), &[], None),
            ["main", "other"]
        );
        assert_eq!(
            map_targets(maps.as_array().unwrap(), &[], Some("a")),
            ["main"]
        );
        let nodes = json!([{"id":"a","parent_id":"root"},{"id":"root","parent_id":"a"}]);
        assert_eq!(
            map_targets(
                maps.as_array().unwrap(),
                nodes.as_array().unwrap(),
                Some("root")
            ),
            ["main"]
        );
    }

    #[test]
    fn installed_bindings_come_first_without_duplicating_requests() {
        let mut ids = ["new", "old", "map", "old", "last", ""]
            .map(str::to_string)
            .to_vec();
        prioritize(
            &mut ids,
            &[
                json!({"repository_ids":["old"]}),
                json!({"installed_repository_id":"map"}),
            ],
        );
        assert_eq!(ids, ["old", "map", "new", "last"]);
    }
}
