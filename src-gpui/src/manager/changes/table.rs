//! One compact summary per authoritative plan. File-level details are separate
//! data, not part of the project summary or its rendered tree by default.
use super::*;
use std::collections::HashSet;

mod evidence;
mod resources;
mod view;
pub(super) use resources::relative as resource_path;

pub(in crate::manager) struct ChangeReview {
    title: String,
    projects: Vec<ProjectChange>,
    more: String,
    notes: Vec<String>,
    resources: resources::Resources,
    risks: Vec<String>,
    overwrite: bool,
    empty: String,
}

impl ChangeReview {
    pub(in crate::manager) fn has_resources(&self) -> bool {
        !self.resources.rows.is_empty()
    }

    pub(in crate::manager) fn warns_overwrite(&self) -> bool {
        self.overwrite
    }
}

struct ProjectChange {
    action: String,
    name: String,
    version: String,
    remains_disabled: bool,
    disruptive: bool,
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    text(&v[key])
}

fn some(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

fn package(kind: &str) -> bool {
    matches!(kind, "install" | "upgrade" | "downgrade" | "replace")
}

fn disruptive(kind: &str) -> bool {
    matches!(kind, "disable" | "retire" | "recycle_file")
}

fn version(from: &str, to: &str) -> String {
    match (some(from), some(to)) {
        (Some(from), Some(to)) if from != to => format!("{from} → {to}"),
        (Some(v), _) | (_, Some(v)) => v.into(),
        _ => String::new(),
    }
}

fn words(value: &str) -> Div {
    div()
        .min_w_0()
        .max_w_full()
        .whitespace_normal()
        .child(value.to_owned())
}

fn names<'a>(ui: &Manager, node: &'a Value) -> Option<&'a str> {
    let code = ui.prefs.locale.as_str();
    let code = if code.is_empty() { "zh-CN" } else { code };
    let table = &node["name_i18n"];
    [
        &table[code],
        if code.starts_with("zh") {
            &node["map_name_zh"]
        } else {
            &Value::Null
        },
        &node["label"],
        &node["map_dir_name"],
        &table["en"],
        &table["zh-CN"],
    ]
    .into_iter()
    .map(|candidate| text(candidate).trim())
    .find(|candidate| !candidate.is_empty() && !candidate.contains(['/', '\\']))
}

impl Manager {
    fn change_term(&self, domain: &str, key: &str) -> String {
        let tag = format!("modChanges.{domain}.{key}");
        let translated = self.tr(&tag);
        if translated == tag {
            self.tr("modChanges.relation.unknown")
        } else {
            translated
        }
    }

    pub(super) fn change_review(
        &self,
        plan: &Value,
        overwrite: bool,
        extra_paths: &[(String, &str)],
    ) -> ChangeReview {
        let (projects, more) = self.change_projects(plan);
        ChangeReview {
            title: self.tr("modChanges.detailsTable"),
            projects,
            more,
            notes: evidence::change_notes(plan, self),
            resources: resources::Resources::new(plan, self, overwrite, extra_paths),
            risks: evidence::risk_summary(plan, self, overwrite),
            overwrite,
            empty: if plan.is_null() {
                String::new()
            } else {
                self.tr("modChanges.noChanges")
            },
        }
    }

    fn change_projects(&self, plan: &Value) -> (Vec<ProjectChange>, String) {
        const FEATURED: usize = 3;
        let actions = list(&plan["actions"]);
        let roots = list(&plan["roots"]);
        let nodes: HashMap<_, _> = list(&plan["nodes"])
            .iter()
            .map(|node| (field(node, "node_id"), node))
            .collect();
        let bundled: HashSet<_> = plan["bundled_dlls"]
            .as_object()
            .into_iter()
            .flat_map(|bundles| bundles.values())
            .flat_map(list)
            .filter(|entry| entry["node_id"] != entry["parent_node_id"])
            .map(|entry| field(entry, "node_id"))
            .collect();
        let mut by_node = HashMap::new();
        for (index, action) in actions.iter().enumerate() {
            if some(field(action, "member_key")).is_some() {
                continue;
            }
            let key = field(action, "node_id");
            if package(field(action, "kind")) {
                by_node.insert(key, (index, action));
            } else {
                by_node.entry(key).or_insert((index, action));
            }
        }
        let mut projects = Vec::new();
        let mut featured_actions = HashSet::new();
        let mut seen = HashSet::new();
        for (id, root) in roots
            .iter()
            .map(|root| (field(root, "node_id"), root))
            .chain(
                actions
                    .iter()
                    .map(|action| (field(action, "node_id"), &Value::Null)),
            )
        {
            if projects.len() == FEATURED {
                break;
            }
            let selected = by_node.get(id).copied();
            if id.is_empty()
                || root.is_null() && (bundled.contains(id) || selected.is_none())
                || !seen.insert(id)
            {
                continue;
            }
            let node = nodes.get(id).copied().unwrap_or(&Value::Null);
            let (action, tag, remains_disabled) = if let Some((index, action)) = selected {
                featured_actions.insert(index);
                let kind = field(action, "kind");
                (
                    kind,
                    version(field(action, "from_tag"), field(action, "to_tag")),
                    package(kind) && node["kind"] == "map" && node["enabled"] == false,
                )
            } else {
                ("", field(root, "tag").into(), false)
            };
            projects.push(ProjectChange {
                action: some(action)
                    .map(|kind| self.change_term("action", kind))
                    .unwrap_or_default(),
                name: names(self, node)
                    .or_else(|| names(self, root))
                    .map_or_else(|| self.tr("modChanges.unnamedItem"), str::to_owned),
                version: tag,
                remains_disabled,
                disruptive: disruptive(action),
            });
        }
        let mut consequences = Vec::new();
        let mut count = 0;
        let mut add = |kind: &str| {
            count += 1;
            if disruptive(kind) {
                let label = self.change_term("action", kind);
                if !consequences.contains(&label) {
                    consequences.push(label);
                }
            }
        };
        for (index, action) in actions.iter().enumerate() {
            if !featured_actions.contains(&index) {
                add(field(action, "kind"));
            }
        }
        if let Some(groups) = plan["retired_mod_copies"].as_object() {
            for copy in groups.values().flat_map(list) {
                add(if yes(&copy["recycle"]) {
                    "recycle_file"
                } else {
                    "retire"
                });
            }
        }
        for _ in list(&plan["file_conflict_removals"]) {
            add("recycle_file");
        }
        // Unchanged or blocked roots may still need to be identified as context.
        count += roots
            .iter()
            .map(|root| field(root, "node_id"))
            .filter(|id| !seen.contains(id) && !by_node.contains_key(id))
            .collect::<HashSet<_>>()
            .len();
        let more = if count == 0 {
            String::new()
        } else {
            let text = self
                .tr("modChanges.review.moreChanges")
                .replace("{count}", &count.to_string());
            if consequences.is_empty() {
                text
            } else {
                format!("{text} · {}", consequences.join(" / "))
            }
        };
        (projects, more)
    }
}
