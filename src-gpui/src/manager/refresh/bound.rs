//! Installed-only refreshes still read source declarations first. Selecting
//! targets before rebinding would miss moved or newly published packages.
use super::*;

impl Manager {
    pub(in crate::manager) fn check_installed(&mut self, map: bool) {
        if self.applying()
            || self.busy("get_local_mods")
            || (map && self.busy("get_level_sets"))
            || self.refresh.batches[usize::from(map)].is_some()
        {
            self.report("cache.busy", true);
            return;
        }
        self.start_tree(map, None, Trigger::Installed);
    }

    fn installed_targets(&self, map: bool) -> Vec<String> {
        if map {
            let mut choices = HashSet::new();
            let mut pinned = HashSet::new();
            for set in list(self.data("get_level_sets")) {
                if !set["error"].is_null() {
                    continue;
                }
                let status = &self.data("map_status")[text(&set["path"])];
                choices.extend(list(&status["choices"]).iter().map(text));
                pinned.insert(text(&set["installed_repository_id"]));
            }
            return list(self.data("get_maps"))
                .iter()
                .filter(|repo| {
                    let id = text(&repo["id"]);
                    choices.contains(id)
                        && repo["enabled"] != false
                        && !yes(&repo["release_derived"])
                        && (!yes(&repo["region_alternative"]) || pinned.contains(id))
                        && !text(&repo["source_id"]).starts_with("dev-")
                })
                .map(|repo| text(&repo["id"]).to_owned())
                .collect();
        }
        let config = self.data("config");
        let regional = list(&config["regional_repositories"])
            .iter()
            .map(|repo| text(&repo["id"]))
            .collect::<HashSet<_>>();
        list(&self.data("get_local_mods")["mods"])
            .iter()
            .filter_map(|item| {
                if yes(&item["is_dependency"]) || yes(&item["release_companion"]) {
                    return None;
                }
                let repo = self.mod_repository(item, true)?;
                let id = text(&repo["id"]);
                if repo["download_mode"] != "release" || repo["enabled"] == false {
                    return None;
                }
                if regional.contains(id) {
                    // An off-region source is eligible only for the exact installed
                    // manifest, with a selectable peer in the current region.
                    let binding = &item["repository_binding"];
                    if item["package_id"] != id
                        || item["repository_id"] != id
                        || text(&binding["tag"]).trim().is_empty()
                        || binding["channel"] != repo["channel"]
                        || !catalog::binding_matches(binding, repo)
                        || self
                            .group(id, false)
                            .is_none_or(|group| group.anchor.is_empty() || group.anchor == id)
                    {
                        return None;
                    }
                }
                Some(id.to_owned())
            })
            .collect()
    }

    /// Binding queries can be superseded by a newer inventory scan. Resume
    /// this batch only from the callback that actually committed its result.
    pub(in crate::manager) fn bindings_ready(&mut self, map: bool, error: Option<&str>) {
        let index = usize::from(map);
        let Some(batch) = self.refresh.batches[index]
            .as_mut()
            .filter(|b| b.waiting_for_bindings)
        else {
            return;
        };
        let id = batch.id;
        batch.waiting_for_bindings = false;
        if let Some(error) = error {
            self.refresh.batches[index] = None;
            self.report(error, true);
            return;
        }
        let ids = self.installed_targets(map);
        if ids.is_empty() && self.refresh.errors[index].is_empty() {
            self.report(
                if map {
                    "levelSet.noBoundMaps"
                } else {
                    "overview.noInstalledModIsBoundToAnAvailableOnlineRepository"
                },
                false,
            );
        }
        self.queue_releases(map, id, ids);
    }

    pub(in crate::manager) fn report_checked(&mut self, map: bool) {
        let index = usize::from(map);
        let Some(checked) = self.refresh.checked[index].take() else {
            return;
        };
        let installed = if map {
            list(self.data("get_level_sets"))
        } else {
            list(&self.data("get_local_mods")["mods"])
        };
        let updates = installed
            .iter()
            .filter(|item| self.has_update(item, true, map))
            .count();
        let failed = self.refresh.errors[index].len();
        let label = if map {
            "refresh.checkedMaps"
        } else {
            "refresh.checkedRepositories"
        };
        let mut parts = vec![self.tr(&format!("{label}?count={checked}"))];
        if updates > 0 {
            parts.push(self.tr(&format!("refresh.updated?count={updates}")));
        }
        if failed > 0 {
            parts.push(self.tr(&format!("refresh.failed?count={failed}")));
        }
        self.report(&parts.join(" · "), failed > 0);
    }
}

#[cfg(all(test, feature = "visual-check"))]
mod tests {
    use super::{Value, json};
    use crate::manager::{Message, interaction_tests::Desktop};
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn installed_check_uses_fresh_bindings_and_ignores_companions(cx: &mut TestAppContext) {
        let desktop = Desktop::new(cx);
        while desktop.requests.try_recv().is_ok() {}
        desktop.update(cx, |ui, _, _| {
            ui.updates.locked = false;
            ui.data.insert(
                "get_local_mods",
                json!({"mods":[{"repository_id":"retired"}]}),
            );
            ui.check_installed(false);
        });
        desktop.answer(cx,"native_refresh_sources",json!({
            "catalog":{"repositories":[{"id":"a","enabled":true,"download_mode":"release"},{"id":"b","enabled":true,"download_mode":"release"}]},
            "targets":["a","b"]
        }));
        desktop.answer(cx,"rebind_local_mods",json!([
            {"repository_id":"a","release_companion":true},{"repository_id":"a","is_dependency":true},
            {"repository_id":"b"},{"repository_id":"b"}]));
        let request = desktop.request("refresh_mod_repository");
        assert_eq!(request.args, json!({"repository_id":"b","force":false}));
        assert!(desktop.requests.try_recv().is_err());
        desktop.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id: request.id,
                    result: Ok(json!({})),
                },
                w,
                c,
            )
        });
        let log = desktop.request("write_frontend_log");
        assert_eq!(log.args["level"], "info");
        assert_eq!(
            log.args["message"],
            "检查更新：匹配到 1 个仓库（已安装 MOD 共 4 个）"
        );
        desktop.request("native_catalog");
        desktop.request("sync_dependency_snapshots");
    }

    #[gpui_kit::test]
    fn installed_maps_only_refresh_verified_sources_and_pinned_regional_alternatives(
        cx: &mut TestAppContext,
    ) {
        let desktop = Desktop::new(cx);
        while desktop.requests.try_recv().is_ok() {}
        desktop.update(cx, |ui, _, _| {
            ui.updates.locked = false;
            ui.data.insert(
                "get_level_sets",
                json!([{"path":"set","installed_repository_id":"pin"}]),
            );
            ui.check_installed(true);
        });
        desktop.answer(cx,"refresh_map_sources",json!({"nodes":[],"maps":[
            {"id":"a"},{"id":"b","release_derived":true},{"id":"c","region_alternative":true},{"id":"pin","region_alternative":true},{"id":"irrelevant"}
        ]}));
        desktop.answer(
            cx,
            "native_map_status",
            json!({"set":{"choices":["a","b","c","pin"]}}),
        );
        let targets = [
            desktop.request("refresh_map_releases"),
            desktop.request("refresh_map_releases"),
        ]
        .map(|request| request.args["map_id"].clone());
        assert_eq!(targets, [Value::from("pin"), Value::from("a")]);
        assert!(desktop.requests.try_recv().is_err());
    }
}
