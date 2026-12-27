use super::*;
use std::collections::BTreeSet;

pub(super) fn bound_map(set: &Value) -> &str {
    set["installed_repository_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| text(&set["map_id"]))
}

fn map_source_ids(anchor: &Value, maps: &[Value]) -> Vec<String> {
    // Old declarations can join an explicit map ID only through a complete,
    // unambiguous triple. A reused English name alone is not an identity.
    let triple = |v: &Value| {
        ["author", "level_set_name", "level_set_name_zh"]
            .map(|k| text(&v[k]).trim().to_ascii_lowercase())
    };
    let id = |v: &Value| text(&v["mapid"]).trim().to_ascii_lowercase();
    let needle = triple(anchor);
    let complete = needle.iter().all(|field| !field.is_empty());
    let explicit = maps
        .iter()
        .filter(|map| complete && triple(map) == needle && map["enabled"] != false)
        .map(id)
        .filter(|s| !s.is_empty())
        .collect::<BTreeSet<_>>();
    let mut target = id(anchor);
    if target.is_empty() && explicit.len() == 1 {
        target = explicit.first().unwrap().clone();
    }
    let mut fields = needle.clone();
    if !target.is_empty() {
        for map in maps
            .iter()
            .filter(|map| map["enabled"] != false && id(map) == target)
        {
            for (seen, next) in fields.iter_mut().zip(triple(map)) {
                if !next.is_empty() {
                    if !seen.is_empty() && *seen != next {
                        return vec![];
                    }
                    *seen = next;
                }
            }
        }
    }
    maps.iter()
        .filter(|other| {
            if other["enabled"] == false || other["id"] == anchor["id"] {
                return false;
            }
            let peer = id(other);
            (!target.is_empty() && target == peer)
                || (complete && explicit.len() <= 1 && peer.is_empty() && triple(other) == needle)
        })
        .map(|map| text(&map["id"]).into())
        .collect()
}

impl Manager {
    pub(super) fn load_map_status(&mut self) {
        let installed = list(self.data("get_level_sets"));
        if installed.is_empty() || !self.data("get_maps").is_array() {
            self.data.remove("map_status");
            self.latest.insert("native_map_status", self.next + 1);
            self.bindings_ready(true, None);
            return;
        }
        let rows: Vec<_> = installed
            .iter()
            .map(|set| {
                let mut row = json!({});
                for key in [
                    "dir_name",
                    "enabled",
                    "path",
                    "name",
                    "name_zh",
                    "author",
                    "version",
                    "installed_mapset_version",
                    "installed_release_published_at",
                    "error",
                    "map_id",
                    "mapid",
                    "installed_repository_id",
                    "has_map_source_snapshot",
                ] {
                    if let Some(field) = set.get(key) {
                        row[key] = field.clone();
                    }
                }
                row
            })
            .collect();
        let id = self.call_result(
            "native_map_status",
            json!({"installed":rows}),
            |ui, result, _, _| match result {
                Ok(value) => {
                    ui.data.insert("map_status", value);
                    ui.bindings_ready(true, None);
                    ui.report_checked(true);
                }
                Err(error) => {
                    ui.bindings_ready(true, Some(&error));
                    ui.report(&error, true);
                }
            },
        );
        self.latest.insert("native_map_status", id);
    }

    pub(super) fn repository(&self, id: &str, map: bool) -> Option<&Value> {
        if id.is_empty() {
            return None;
        }
        if let Some(row) = self.indexed_repository(id, map) {
            return Some(row);
        }
        if map {
            return list(self.data("get_maps"))
                .iter()
                .find(|repo| text(&repo["id"]) == id);
        }
        let config = self.data("config");
        list(&config["repositories"])
            .iter()
            .chain(list(&config["regional_repositories"]))
            .find(|repo| text(&repo["id"]) == id)
    }

    pub(super) fn mod_repository(&self, item: &Value, update: bool) -> Option<&Value> {
        if update
            && let Some(repo) = self.repository(text(&item["replacement_repository_id"]), false)
            && yes(&repo["enabled"])
            && repo["download_mode"] == "release"
            && !text(&repo["source_id"]).starts_with("dev-")
        {
            return Some(repo);
        }
        let config = self.data("config");
        let repo = self
            .repository(text(&item["repository_id"]), false)
            .or_else(|| {
                let binding = item["repository_binding"].as_object()?;
                if binding.is_empty() {
                    return None;
                }
                list(&config["repositories"])
                    .iter()
                    .chain(list(&config["regional_repositories"]))
                    .find(|repo| catalog::binding_matches(&item["repository_binding"], repo))
            })
            .or_else(|| {
                list(&item["repository_ids"])
                    .iter()
                    .find_map(|id| self.repository(text(id), false))
            })?;
        (!update || !text(&repo["source_id"]).starts_with("dev-")).then_some(repo)
    }

    pub(super) fn target_repository<'a>(&'a self, item: &'a Value, map: bool) -> &'a str {
        if map {
            let status = &self.data("map_status")[text(&item["path"])];
            status["repository_id"]
                .as_str()
                .unwrap_or_else(|| bound_map(item))
        } else {
            self.mod_repository(item, true)
                .map(|repo| text(&repo["id"]))
                .unwrap_or_default()
        }
    }

    fn update_state<'a>(&'a self, item: &'a Value, local: bool, map: bool) -> &'a str {
        if map {
            let Some(set) = (if local {
                Some(item)
            } else {
                self.installed(item, true)
            }) else {
                return "";
            };
            let state = text(&self.data("map_status")[text(&set["path"])]["state"]);
            return match state {
                "update_available" => state,
                _ if set["enabled"] == false => "disabled",
                "unlisted" if !self.refresh.map_tree.confirms_absence(set) => "source_unconfirmed",
                _ => state,
            };
        }
        if local {
            if yes(&item["update_available"]) {
                return "update_available";
            }
            return text(&item["status"]);
        }
        list(self.data("updates"))
            .iter()
            .find(|status| status["repository_id"] == item["id"])
            .map(|status| text(&status["state"]))
            .unwrap_or_default()
    }

    pub(super) fn has_update(&self, item: &Value, local: bool, map: bool) -> bool {
        self.update_state(item, local, map) == "update_available"
    }

    pub(super) fn status_tag(
        &self,
        item: &Value,
        local: bool,
        map: bool,
    ) -> Option<(&'static str, u32)> {
        let state = self.update_state(item, local, map);
        let p = self.palette();
        let (label, color) = match state {
            "update_available" => ("common.action.update", p.accent),
            "latest" => ("modsLocal.latest", self.positive()),
            "ahead" => ("levelSet.higherVersion", p.muted),
            "unreadable" => ("levelSet.parseFailed", p.danger),
            "unlisted" => ("modsLocal.unlisted", p.muted),
            "source_unconfirmed" => ("modsLocal.sourceUnconfirmed", p.muted),
            "duplicate_lower_version" => ("modsLocal.duplicate", p.danger),
            _ if yes(&item["duplicate_guid"]) => ("modsLocal.duplicate", p.danger),
            _ if yes(&item["prerelease"]) => ("modsLocal.preReleaseVersion", p.accent),
            _ => return None,
        };
        Some((label, color))
    }

    pub(super) fn status_label(&self, item: &Value, local: bool, map: bool) -> Option<Div> {
        self.status_tag(item, local, map)
            .map(|(label, color)| self.badge(label, color))
    }

    pub(super) fn source_choices(
        &self,
        item: &Value,
        local: bool,
        map: bool,
        live: bool,
        cx: &Cx,
    ) -> Option<Div> {
        let id = if local {
            self.target_repository(item, map)
        } else {
            text(&item["id"])
        };
        let repo = self.repository(id, map)?;
        let alternatives = if map && local {
            list(&self.data("map_status")[text(&item["path"])]["choices"])
                .iter()
                .map(|v| text(v).to_owned())
                .collect()
        } else if let Some(group) = self.group(id, map) {
            group.members.clone()
        } else if map {
            map_source_ids(repo, list(self.data("get_maps")))
        } else {
            list(&self.data("config")["alternatives"][id])
                .iter()
                .map(|v| text(v).to_owned())
                .collect()
        };
        let mut actions = self.row();
        let mut shown = false;
        if alternatives.iter().any(|other| other != id) {
            let target = (map && local).then(|| text(&item["path"]).to_owned());
            let id = id.to_owned();
            shown = true;
            actions = actions.child(
                self.button("mapVersion.otherSources", cx, move |ui, _, _| {
                    let mut choices = vec![];
                    for choice in std::iter::once(&id)
                        .chain(alternatives.iter().filter(|choice| **choice != id))
                    {
                        let Some(repo) = ui.repository(choice, map) else {
                            continue;
                        };
                        let label = format!(
                            "{}  {}/{}  {}  {}",
                            text(&repo["provider"]),
                            text(&repo["username"]),
                            text(&repo["repository"]),
                            text(&repo["region"]),
                            text(&repo["latest_tag"])
                        );
                        let repo = repo.clone();
                        let target = target.clone();
                        choices.push((
                            label,
                            Rc::new(move |ui: &mut Manager, _: &mut Window, _: &mut Cx| {
                                ui.releases(repo.clone(), map, target.clone());
                            }) as Handler,
                        ));
                    }
                    ui.choices("mapVersion.otherSources", choices);
                })
                .when(!live, motion::passive),
            );
        }
        if map && !yes(&repo["region_alternative"]) && !text(&repo["source_id"]).starts_with("dev-")
        {
            let id = id.to_owned();
            shown = true;
            actions = actions.child(
                self.button("mapVersion.findSources", cx, move |ui, _, _| {
                    if ui.busy("discover_map_sources") {
                        return;
                    }
                    ui.call(
                        "discover_map_sources",
                        json!({"map_id":id,"force":true,"pass_id":format!("native-{}",ui.next+1)}),
                        |ui, value, _, _| {
                            ui.data.insert("get_maps", value);
                            ui.load_map_status();
                            ui.report("common.action.done", false);
                        },
                    );
                })
                .when(!live, motion::passive),
            );
        }
        shown.then_some(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::{bound_map, json, map_source_ids};

    #[test]
    fn mirrors_need_a_unique_identity_and_an_installed_binding_wins() {
        let mut map =
            json!({"id":"a","author":"Studio","level_set_name":"L","level_set_name_zh":"图"});
        let mut mirror = map.clone();
        mirror["id"] = json!("b");
        mirror["mapid"] = json!("first");
        let mut other = mirror.clone();
        other["id"] = json!("c");
        other["mapid"] = json!("second");
        assert_eq!(map_source_ids(&map, &[map.clone(), mirror.clone()]), ["b"]);
        assert!(map_source_ids(&map, &[map.clone(), mirror, other]).is_empty());
        map["map_id"] = json!("a");
        map["installed_repository_id"] = json!("b");
        assert_eq!(bound_map(&map), "b");
    }
}
