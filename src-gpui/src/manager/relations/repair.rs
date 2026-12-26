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
