//! The host decides version ranges, conflicts and readiness. Bind its verdict
//! to one installed path or one exact release. Never reuse a verdict after a scan.
use super::*;

mod details;
mod repair;
use repair::Target;

#[derive(Default)]
pub(super) struct Relations {
    pub pending: Option<u64>,
    repeat: bool,
    review: Option<(bool, String, String)>,
    snapshot: Snapshot,
}

#[derive(Default)]
struct Snapshot {
    installed: [HashMap<String, Option<Rc<Assessment>>>; 2],
    releases: HashMap<(bool, String, String), Option<Rc<Assessment>>>,
}

pub(super) use details::RelationFrame;

struct Assessment {
    node: String,
    release: Option<Target>,
    rows: Vec<Value>,
    conflicts: Vec<Value>,
    known: bool,
    assessed: bool,
}

pub(super) const ATTENTION: &str = "tools.relationNeedsAction";
pub(super) const UNKNOWN: &str = "tools.relationUnconfirmed";

impl Assessment {
    fn label(&self) -> Option<&'static str> {
        if !self.assessed {
            return None;
        }
        let mut pending = false;
        for row in self.rows.iter().chain(&self.conflicts) {
            match text(&row["state"]) {
                "missing" | "disabled" | "version_mismatch" | "conflict" => return Some(ATTENTION),
                "satisfied" | "optional" => {}
                _ => pending = true,
            }
        }
        pending.then_some(UNKNOWN)
    }
}

impl Snapshot {
    fn bind(snapshot: &Value, mods: &[Value]) -> Self {
        let mut result = Self::default();
        let statuses = list(&snapshot["evaluations"])
            .iter()
            .map(|status| (text(&status["node_id"]), status))
            .collect::<HashMap<_, _>>();
        let enabled = mods
            .iter()
            .map(|item| (text(&item["dll_file"]), yes(&item["enabled"])))
            .collect::<HashMap<_, _>>();
        for node in list(&snapshot["nodes"]) {
            let tag = text(&node["subject_tag"]);
            let map = node["kind"] == "map";
            let value = statuses.get(text(&node["node_id"])).map(|status| {
                let members = list(&node["members"]);
                let active = yes(&status["enabled"]);
                let current = if members.is_empty() {
                    list(&node["dll_files"])
                        .iter()
                        .any(|file| enabled.get(text(file)) == Some(&true))
                } else {
                    members
                        .iter()
                        .all(|m| enabled.get(text(&m["dll_file"])) == Some(&yes(&m["enabled"])))
                };
                // An inactive MOD only exposes declarations. Its dependencies
                // must not turn into runtime failures on the overview.
                let assessed = map || !tag.is_empty() || (active && current);
                let key = if active && assessed {
                    "runtime"
                } else {
                    "readiness"
                };
                Rc::new(Assessment {
                    node: text(&node["node_id"]).to_owned(),
                    release: Target::release(node),
                    rows: list(&status[key]).to_vec(),
                    conflicts: list(&status["file_conflicts"]).to_vec(),
                    known: yes(&status["metadata_known"]),
                    assessed,
                })
            });
            if !tag.is_empty() {
                let id = text(&node[if map { "map_id" } else { "repository_id" }]);
                if !id.is_empty() {
                    result
                        .releases
                        .entry((map, id.into(), tag.into()))
                        .and_modify(|old| *old = None)
                        .or_insert(value);
                }
            } else {
                let paths = if map {
                    std::slice::from_ref(&node["map_dir_name"])
                } else {
                    list(&node["dll_files"])
                };
                for path in paths.iter().map(text).filter(|path| !path.is_empty()) {
                    result.installed[usize::from(map)]
                        .entry(path.into())
                        .and_modify(|old| *old = None)
                        .or_insert_with(|| value.clone());
                }
            }
        }
        result
    }

    fn local(&self, item: &Value, map: bool) -> Option<&Assessment> {
        let key = text(&item[if map { "dir_name" } else { "dll_file" }]);
        self.installed[usize::from(map)].get(key)?.as_deref()
    }
}

impl Manager {
    pub(super) fn relation_label(&self, item: &Value, map: bool) -> Option<&'static str> {
        self.relations.snapshot.local(item, map)?.label()
    }

    pub(super) fn repair_target(&self, item: &Value, map: bool) -> Option<&str> {
        let assessment = self.relations.snapshot.local(item, map)?;
        (assessment.label() == Some(ATTENTION)
            && !assessment.node.is_empty()
            && (!map || text(&item["error"]).is_empty()))
        .then_some(&assessment.node)
    }

    pub(super) fn invalidate_relations(&mut self) {
        self.relations.snapshot = Snapshot::default();
        self.relations.repeat = self.relations.pending.is_some();
    }

    pub(super) fn expand_package(&mut self, key: Option<String>) {
        if key.is_some() {
            self.trace_catalog_detail(crate::protocol::CatalogDetailStage::Expand);
        }
        self.detail = Default::default();
        self.cards = Default::default();
        self.expanded = key;
        if self.expanded.is_some() && matches!(self.page, Page::OnlineMaps | Page::OnlineMods) {
            self.refresh_relations();
        }
    }

    pub(super) fn review_relations(&mut self, map: bool, id: &str, tag: &str) {
        self.relations.review = Some((map, id.into(), tag.into()));
        self.refresh_relations();
    }

    fn relation_subject(&self) -> Option<Value> {
        if self
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.kind == DialogKind::Release)
        {
            let (map, id, tag) = self.relations.review.as_ref()?;
            return Some(if *map {
                json!({"map_id":id,"tag":tag})
            } else {
                json!({"repository_id":id,"tag":tag})
            });
        }
        let map = match self.page {
            Page::OnlineMaps => true,
            Page::OnlineMods => false,
            _ => return None,
        };
        let id = self.expanded.as_deref()?;
        let tag = self.detail_tag(id, map).filter(|tag| !tag.is_empty())?;
        Some(if map {
            json!({"map_id":id,"tag":tag})
        } else {
            json!({"repository_id":id,"tag":tag})
        })
    }

    /// Background evaluations are read-only. The request for a toggle or
    /// repair has its own callback and always uses a fresh inventory.
    pub(super) fn refresh_relations(&mut self) {
        if self.relations.pending.is_some() {
            self.relations.repeat = true;
            return;
        }
        if self.updates.locked || self.busy("get_local_mods") || self.busy("get_level_sets") {
            return;
        }
        let subject = self.relation_subject();
        if subject.is_none()
            && list(&self.data("get_local_mods")["mods"]).is_empty()
            && list(self.data("get_level_sets")).is_empty()
        {
            self.invalidate_relations();
            return;
        }
        let args = json!({"subjects":subject.into_iter().collect::<Vec<_>>()});
        let id = self.call_result("evaluate_mod_changes", args, |ui, result, _, _| {
            ui.relations.pending = None;
            if std::mem::take(&mut ui.relations.repeat) {
                ui.refresh_relations();
            } else if let Ok(snapshot) = result {
                ui.relations.snapshot =
                    Snapshot::bind(&snapshot, list(&ui.data("get_local_mods")["mods"]));
            }
        });
        self.relations.pending = self.pending.contains_key(&id).then_some(id);
    }
}

#[cfg(test)]
mod tests {
    use super::{ATTENTION, Snapshot, UNKNOWN, json};

    #[test]
    fn runtime_verdict_needs_unique_live_members_and_confirmed_issues_win() {
        let mut snapshot = json!({"nodes":[{"node_id":"owner","kind":"mod","dll_files":["a","b"],
            "members":[{"dll_file":"a","enabled":true},{"dll_file":"b","enabled":false}]}],
            "evaluations":[{"node_id":"owner","enabled":true,
            "runtime":[{"state":"unknown"},{"state":"missing"}],"readiness":[{"state":"missing"}]}]});
        let installed = [
            json!({"dll_file":"a","enabled":true}),
            json!({"dll_file":"b","enabled":false}),
        ];
        let index = Snapshot::bind(&snapshot, &installed);
        assert_eq!(
            index.local(&installed[0], false).unwrap().label(),
            Some(ATTENTION)
        );
        assert_eq!(
            Snapshot::bind(&snapshot, &installed[..1])
                .local(&installed[0], false)
                .unwrap()
                .label(),
            None
        );
        snapshot["evaluations"][0]["runtime"][1]["state"] = json!("satisfied");
        assert_eq!(
            Snapshot::bind(&snapshot, &installed)
                .local(&installed[0], false)
                .unwrap()
                .label(),
            Some(UNKNOWN)
        );
        snapshot["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"node_id":"peer","kind":"mod","dll_files":["a"]}));
        assert!(
            Snapshot::bind(&snapshot, &installed)
                .local(&installed[0], false)
                .is_none()
        );
    }

    #[test]
    fn disabled_maps_use_readiness_and_release_rows_do_not_shadow_installed_rows() {
        let snapshot = json!({"nodes":[
            {"node_id":"set","kind":"map","map_dir_name":"snow"},
            {"node_id":"release","kind":"map","map_id":"source","map_dir_name":"snow","subject_tag":"v2"}],
            "evaluations":[
            {"node_id":"set","enabled":false,"readiness":[{"state":"satisfied"}],"file_conflicts":[{"state":"conflict"}]},
            {"node_id":"release","enabled":true,"runtime":[{"state":"optional"}]}]});
        let index = Snapshot::bind(&snapshot, &[]);
        assert_eq!(
            index
                .local(&json!({"dir_name":"snow"}), true)
                .unwrap()
                .label(),
            Some(ATTENTION)
        );
        assert_eq!(
            index.releases[&(true, "source".into(), "v2".into())]
                .as_ref()
                .unwrap()
                .label(),
            None
        );
        assert!(
            !index
                .releases
                .contains_key(&(true, "source".into(), "v1".into()))
        );
    }
}

#[cfg(all(test, feature = "visual-check"))]
mod interaction_tests {
    use super::{ATTENTION, Message, Page, json};
    use crate::manager::interaction_tests::Desktop;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn changing_a_release_while_evaluating_discards_partial_runtime_evidence(
        cx: &mut TestAppContext,
    ) {
        let desktop = Desktop::new(cx);
        while desktop.requests.try_recv().is_ok() {}
        desktop.update(cx, |ui, _, _| {
            ui.updates.locked = false;
            ui.data.insert(
                "get_local_mods",
                json!({"mods":[{"dll_file":"a.dll","enabled":true}]}),
            );
            ui.data.insert(
                "get_maps",
                json!([{"id":"one","latest_tag":"v1"},{"id":"two","latest_tag":"v2"}]),
            );
            ui.reindex(true);
            ui.page = Page::OnlineMaps;
            ui.expand_package(Some("one".into()));
            assert!(!ui.applying());
            ui.expand_package(Some("two".into()));
        });
        let first = desktop.request("evaluate_mod_changes");
        assert_eq!(first.args["subjects"], json!([{"map_id":"one","tag":"v1"}]));
        assert!(desktop.requests.try_recv().is_err());
        let snapshot = json!({"nodes":[{"node_id":"mod","kind":"mod","dll_files":["a.dll"]}],
            "evaluations":[{"node_id":"mod","enabled":true,"runtime":[{"state":"missing"}]}]});
        desktop.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id: first.id,
                    result: Ok(snapshot.clone()),
                },
                w,
                c,
            );
            assert_eq!(ui.relation_label(&json!({"dll_file":"a.dll"}), false), None);
        });
        let next = desktop.request("evaluate_mod_changes");
        assert_eq!(next.args["subjects"], json!([{"map_id":"two","tag":"v2"}]));
        desktop.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id: next.id,
                    result: Ok(snapshot),
                },
                w,
                c,
            );
            assert_eq!(
                ui.relation_label(&json!({"dll_file":"a.dll"}), false),
                Some(ATTENTION)
            );
            ui.load("get_local_mods");
            assert_eq!(ui.relation_label(&json!({"dll_file":"a.dll"}), false), None);
        });
    }
}
