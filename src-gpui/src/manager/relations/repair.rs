//! A dependency action is about the owner of the rule. The backend plans
//! the entire chain and decides which files, if any, should change.
use super::*;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Target {
    Installed {
        map: bool,
        path: String,
        node: String,
    },
    Release {
        repo: String,
        tag: String,
        candidate: String,
    },
}

impl Target {
    pub(super) fn release(node: &Value) -> Option<Self> {
        if node["kind"] != "mod" {
            return None;
        }
        let tag = node["subject_tag"].as_str().filter(|s| !s.is_empty())?;
        let repo = node["repository_id"].as_str().filter(|s| !s.is_empty())?;
        let mut matches = list(&node["candidates"]).iter().filter(|c| c["tag"] == tag);
        let id = matches.next()?["id"].as_str().filter(|s| !s.is_empty())?;
        if matches.next().is_some() {
            return None;
        }
        Some(Self::Release {
            repo: repo.into(),
            tag: tag.into(),
            candidate: id.into(),
        })
    }

    pub(super) fn for_table(
        assessment: &Assessment,
        item: &Value,
        installed: Option<bool>,
    ) -> Option<Self> {
        if assessment.label() != Some(ATTENTION) || assessment.node.is_empty() {
            return None;
        }
        let Some(map) = installed else {
            return assessment.release.clone();
        };
        if map && !text(&item["error"]).is_empty() {
            return None;
        }
        let path = item[if map { "dir_name" } else { "dll_file" }]
            .as_str()
            .filter(|s| !s.is_empty())?;
        Some(Self::Installed {
            map,
            path: path.into(),
            node: assessment.node.clone(),
        })
    }

    fn subject(&self) -> Option<Value> {
        match self {
            Self::Release { repo, tag, .. } => Some(json!({"repository_id":repo,"tag":tag})),
            Self::Installed { .. } => None,
        }
    }

    fn resolve<'a>(&self, snapshot: &'a Snapshot) -> Option<&'a Assessment> {
        let result = match self {
            Self::Installed { map, path, node } => snapshot.installed[usize::from(*map)]
                .get(path)?
                .as_deref()
                .filter(|a| a.node == *node),
            Self::Release { repo, tag, .. } => snapshot
                .releases
                .get(&(false, repo.clone(), tag.clone()))?
                .as_deref()
                .filter(|a| a.release.as_ref() == Some(self)),
        }?;
        (result.assessed && result.label() == Some(ATTENTION)).then_some(result)
    }

    fn plan(&self) -> Value {
        match self {
            Self::Installed { node, .. } => json!({"repair_dependencies_of":node}),
            Self::Release {
                repo, candidate, ..
            } => json!({"roots":[{
                "node_id":format!("mod:{repo}"),"candidate_id":candidate,"enabled":true
            }]}),
        }
    }
}

impl Manager {
    pub(super) fn review_dependency(&mut self, target: Target, issue: Value) {
        if self.changing() {
            return;
        }
        let subject = target.subject();
        if target.resolve(&self.relations.snapshot).is_none() || self.relation_subject() != subject
        {
            self.report("modChanges.targetChanged", true);
            return;
        }
        // Re-read before planning. A watcher can replace the owner, fix a
        // missing rule or change the selected release while a table is open.
        let args = json!({"subjects":subject.iter().collect::<Vec<_>>()});
        self.call("evaluate_mod_changes", args, move |ui, inventory, _, _| {
            let fresh = Snapshot::bind(&inventory, list(&ui.data("get_local_mods")["mods"]));
            let valid = ui.relation_subject() == subject
                && target
                    .resolve(&fresh)
                    .is_some_and(|a| a.rows.contains(&issue) || a.conflicts.contains(&issue));
            if !valid {
                ui.report("modChanges.targetChanged", true);
                if ui.relation_subject() == subject {
                    ui.relations.snapshot = fresh;
                }
                return;
            }
            ui.relations.snapshot = fresh;
            if ui
                .dialog
                .as_ref()
                .is_some_and(|d| d.kind == DialogKind::Release)
            {
                ui.dialog = None;
            }
            ui.plan(target.plan());
        });
    }
}

#[cfg(all(test, feature = "visual-check", debug_assertions))]
mod tests {
    use crate::manager::{Message, Page, Value, interaction_tests::Desktop, json};
    use gpui_kit::TestAppContext;

    fn preview(cx: &mut TestAppContext) -> Desktop {
        let desktop = Desktop::new(cx);
        desktop.request("native_preferences");
        desktop.update(cx, |ui, _, _| {
            ui.updates.locked = false;
            ui.data.insert("config", json!({"repositories":[{}]}));
            ui.data.insert(
                "get_local_mods",
                json!({"mods":[{"dll_file":"tool.dll","enabled":true,"name":"Kitchen"}]}),
            );
        });
        desktop.update(cx,|ui,_,_|{
            ui.data.get_mut("config").unwrap()["repositories"][0]=json!({
                "id":"tool","enabled":true,"name":"Kitchen","download_mode":"release","latest_tag":"v3",
                "cached_releases":[{"tag_name":"v3"},{"tag_name":"v2"}]
            });
            ui.reindex(false);
            ui.page=Page::OnlineMods;
            ui.open_detail("tool",true);
        });
        desktop
    }

    fn release(candidate: &str, state: &str) -> Value {
        json!({"nodes":[{"node_id":"subject:tool:v3","kind":"mod","repository_id":"tool","subject_tag":"v3",
            "candidates":[{"id":candidate,"tag":"v3"}]}],
            "evaluations":[{"node_id":"subject:tool:v3","enabled":false,
              "readiness":[{"state":state,"relation":{"guid":"demo.shared"}}]}]})
    }

    #[gpui_kit::test]
    fn row_rechecks_the_exact_release_before_requesting_a_plan(cx: &mut TestAppContext) {
        let desktop = preview(cx);
        desktop.answer(
            cx,
            "evaluate_mod_changes",
            release("release:tool:v3", "missing"),
        );
        desktop.click_at(cx, "dependency-review-0", 0.03, 0.44);
        let check = desktop.request("evaluate_mod_changes");
        assert_eq!(
            check.args["subjects"],
            json!([{"repository_id":"tool","tag":"v3"}])
        );
        desktop.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id: check.id,
                    result: Ok(release("release:tool:v3", "missing")),
                },
                w,
                c,
            );
        });
        let plan = desktop.request("plan_mod_changes");
        assert_eq!(
            plan.args["request"],
            json!({"roots":[{"node_id":"mod:tool","candidate_id":"release:tool:v3","enabled":true}]})
        );
        assert!(desktop.requests.try_recv().is_err());
    }

    #[gpui_kit::test]
    fn dependency_row_cannot_plan_another_candidate_or_an_already_repaired_rule(
        cx: &mut TestAppContext,
    ) {
        let desktop = preview(cx);
        for (id, state) in [("changed", "missing"), ("original", "satisfied")] {
            if id == "original" {
                desktop.update(cx, |ui, _, _| {
                    ui.error = false;
                    ui.refresh_relations()
                });
            }
            desktop.answer(cx, "evaluate_mod_changes", release("original", "missing"));
            desktop.click_at(cx, "dependency-review-0", 0.92, 0.5);
            desktop.answer(cx, "evaluate_mod_changes", release(id, state));
            desktop.update(cx, |ui, _, _| assert!(ui.error));
            assert!(desktop.requests.try_recv().is_err());
        }
    }

    #[gpui_kit::test]
    fn recheck_does_not_follow_a_replaced_or_closed_drawer(cx: &mut TestAppContext) {
        let desktop = preview(cx);
        desktop.answer(cx, "evaluate_mod_changes", release("original", "missing"));
        desktop.click_at(cx, "dependency-review-0", 0.1, 0.5);
        desktop.update(cx, |ui, _, _| ui.expand_package(None));
        desktop.answer(cx, "evaluate_mod_changes", release("original", "missing"));
        desktop.update(cx, |ui, _, _| assert!(ui.error));
        assert!(desktop.requests.try_recv().is_err());
    }

    #[gpui_kit::test]
    fn table_repair_uses_the_current_installed_owner_and_never_a_release_root(
        cx: &mut TestAppContext,
    ) {
        let desktop = Desktop::new(cx);
        desktop.request("native_preferences");
        desktop.update(cx, |ui, _, _| {
            ui.updates.locked = false;
            ui.data.insert("config", json!({"repositories":[{}]}));
            ui.data.insert(
                "get_local_mods",
                json!({"mods":[{"dll_file":"tool.dll","enabled":true,"name":"Kitchen"}]}),
            );
        });
        desktop.update(cx, |ui, _, _| {
            ui.page = Page::LocalMods;
            ui.expand_package(Some("tool.dll".into()));
            ui.refresh_relations();
        });
        let snapshot = json!({"nodes":[{"node_id":"mod:kitchen","kind":"mod","dll_files":["tool.dll"]}],
        "evaluations":[{"node_id":"mod:kitchen","enabled":true,"runtime":[
            {"state":"version_mismatch","relation":{"guid":"demo.shared","version":">=4"}}
        ]}]});
        desktop.answer(cx, "evaluate_mod_changes", snapshot.clone());
        desktop.click_at(cx, "dependency-review-0", 0.7, 0.5);
        desktop.answer(cx, "evaluate_mod_changes", snapshot);
        let plan = desktop.request("plan_mod_changes");
        assert_eq!(
            plan.args["request"],
            json!({"repair_dependencies_of":"mod:kitchen"})
        );
    }
}
