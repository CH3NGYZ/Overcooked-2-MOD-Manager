//! Native review of one authoritative plan snapshot. Progress can update status,
//! but cannot add rows, change versions or replace the evidence under review.
use super::*;
use std::collections::{BTreeMap, HashSet};

mod evidence;
mod view;

const COLUMNS: [(&str, f32); 6] = [
    ("operation", 0.13),
    ("category", 0.11),
    ("status", 0.14),
    ("item", 0.23),
    ("version", 0.13),
    ("reason", 0.26),
];
const STAGES: [(&str, &str); 12] = [
    ("queued", "modChanges.item.queued"),
    ("downloading", "modChanges.item.downloading"),
    ("verifying", "modChanges.item.verifying"),
    ("ready", "modChanges.item.prepared"),
    ("failed", "modChanges.item.failed"),
    ("applying", "modChanges.apply.applying"),
    ("processed", "modChanges.apply.processed"),
    ("applied", "modChanges.apply.applied"),
    ("failed", "modChanges.apply.failed"),
    ("rolled_back", "modChanges.apply.rolledBack"),
    ("not_applied", "modChanges.apply.notApplied"),
    ("", "modChanges.item.queued"),
];

pub(in crate::manager) struct ChangeReview {
    plan_id: String,
    prepared: bool,
    title: String,
    columns: [String; 6],
    stages: [String; STAGES.len()],
    rows: Vec<ReviewRow>,
    resource_title: String,
    resources: Vec<ResourceGroup>,
    risks: Vec<String>,
    evidence: Vec<evidence::EvidenceGroup>,
    empty: String,
}

#[derive(Default)]
struct ReviewRow {
    operation: String,
    category: String,
    item: String,
    version: String,
    reasons: Vec<String>,
    paths: Vec<String>,
    depth: usize,
    blocked: String,
    status_key: Option<(String, Option<String>)>,
    candidate: Option<String>,
}

struct ResourceGroup {
    action: String,
    owner: String,
    paths: Vec<(String, String)>,
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    text(&v[key])
}

fn some(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

fn version(from: &str, to: &str) -> String {
    if from.is_empty() {
        to.into()
    } else {
        format!("{from} → {}", some(to).unwrap_or("—"))
    }
}

fn package(kind: &str) -> bool {
    matches!(kind, "install" | "upgrade" | "downgrade" | "replace")
}

fn retired_package_path<'a>(plan: &Value, node: &'a Value, id: &str) -> Option<&'a str> {
    if !yes(&plan["prepared"])
        || node["kind"] != "mod"
        || list(&plan["retired_mod_copies"][id]).is_empty()
    {
        return None;
    }
    let [member] = list(&node["members"]) else {
        return None;
    };
    some(field(member, "dll_file"))
}

fn plugin(path: &str) -> Option<&str> {
    let name = path.trim().rsplit(['/', '\\']).next()?;
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".dll.disabled") {
        Some(&name[..name.len() - 9])
    } else {
        lower.ends_with(".dll").then_some(name)
    }
}

fn words(value: &str) -> Div {
    // GPUI wraps at Unicode line breaks and falls back to grapheme boundaries
    // on an oversized path component, including unspaced Windows paths.
    div()
        .min_w_0()
        .max_w_full()
        .whitespace_normal()
        .child(value.to_owned())
}

fn cell(index: usize, header: bool) -> Stateful<Div> {
    let (name, width) = COLUMNS[index];
    div()
        .id(name)
        .role(if header {
            Role::ColumnHeader
        } else if index == 3 {
            Role::RowHeader
        } else {
            Role::Cell
        })
        .min_w_0()
        .w(relative(width))
        .flex_shrink_0()
        .px_1()
        .debug_selector(move || format!("change-column-{name}"))
}

struct Labels<'a> {
    ui: &'a Manager,
    nodes: HashMap<&'a str, &'a Value>,
    names: HashMap<&'a str, String>,
    relations: HashMap<&'a str, String>,
    unnamed: String,
    unnamed_plugin: String,
}

impl<'a> Labels<'a> {
    fn new(ui: &'a Manager, plan: &'a Value) -> Self {
        let mut labels = Self {
            ui,
            nodes: HashMap::new(),
            names: HashMap::new(),
            relations: HashMap::new(),
            unnamed: ui.tr("modChanges.unnamedItem"),
            unnamed_plugin: ui.tr("modChanges.unnamedPlugin"),
        };
        for node in list(&plan["roots"]).iter().chain(list(&plan["nodes"])) {
            let name = labels.named(node, "map_name_zh");
            if !name.is_empty() {
                labels.names.insert(field(node, "node_id"), name);
            }
        }
        labels.nodes.extend(
            list(&plan["nodes"])
                .iter()
                .map(|n| (field(n, "node_id"), n)),
        );
        if let Some(relations) = plan["relation_labels"].as_object() {
            labels.relations.extend(
                relations
                    .iter()
                    .map(|(key, value)| (key.as_str(), labels.named(value, "")))
                    .collect::<Vec<_>>(),
            );
        }
        labels
    }

    fn named(&self, item: &Value, chinese: &str) -> String {
        let code = self.ui.prefs.locale.as_str();
        let code = if code.is_empty() { "zh-CN" } else { code };
        let table = &item["name_i18n"];
        [
            &table[code],
            if code.starts_with("zh") {
                &item[chinese]
            } else {
                &Value::Null
            },
            &item["label"],
            &item["map_dir_name"],
            &table["en"],
            &table["zh-CN"],
        ]
        .into_iter()
        .map(|v| text(v).trim())
        .find(|s| !s.is_empty())
        .unwrap_or_default()
        .into()
    }

    fn label(&self, id: &str) -> &str {
        self.names
            .get(id)
            .map(String::as_str)
            .unwrap_or(&self.unnamed)
    }

    fn target<'b>(&'b self, guid: &'b str) -> &'b str {
        self.relations
            .get(guid.trim().to_ascii_lowercase().as_str())
            .and_then(|name| some(name))
            .unwrap_or(guid)
    }

    fn node(&self, id: &str) -> &'a Value {
        self.nodes.get(id).copied().unwrap_or(&Value::Null)
    }

    fn category(&self, id: &str) -> &str {
        let node = self.node(id);
        some(field(node, "presentation_kind")).unwrap_or_else(|| field(node, "kind"))
    }

    fn related(&self, ids: &Value, id: &str) -> Vec<&str> {
        let mut seen = HashSet::new();
        list(ids)
            .iter()
            .map(text)
            .filter(|other| *other != id)
            .filter_map(|other| self.names.get(other).map(String::as_str))
            .filter(|label| seen.insert(*label))
            .collect()
    }
}

fn action_key(action: &Value) -> (&str, &str, &str, &str) {
    (
        field(action, "node_id"),
        field(action, "member_key"),
        field(action, "kind"),
        field(action, "to_candidate_id"),
    )
}

fn member_category(member: &Value, bundled: bool) -> &str {
    match field(member, "role") {
        "dependency" => "dependency",
        "mod" => "plugin",
        "" if !bundled && !field(member, "guid").trim().is_empty() => "plugin",
        "" => "",
        _ if bundled => "plugin",
        _ => "",
    }
}

impl Manager {
    fn change_term(&self, domain: &str, key: &str) -> String {
        if key.is_empty() {
            return String::new();
        }
        let tag = format!("modChanges.{domain}.{key}");
        let translated = self.tr(&tag);
        if translated == tag {
            self.tr("modChanges.relation.unknown")
        } else {
            translated
        }
    }

    fn change_action_row(
        &self,
        labels: &Labels<'_>,
        action: &Value,
        member: &Value,
        child: bool,
    ) -> ReviewRow {
        let (id, key, kind, candidate) = action_key(action);
        let category = labels.category(id);
        let path = some(field(member, "dll_file")).unwrap_or(key);
        let item = if !key.is_empty() {
            plugin(path).unwrap_or(&labels.unnamed_plugin)
        } else {
            labels.label(id)
        };
        let mut row = ReviewRow {
            operation: self.change_term("action", kind),
            category: self.change_term(
                "category",
                if !key.is_empty() && matches!(category, "map" | "mod_package") {
                    member_category(member, false)
                } else {
                    category
                },
            ),
            item: item.into(),
            depth: usize::from(child),
            status_key: Some((id.into(), some(key).map(str::to_owned))),
            candidate: if package(kind) {
                some(candidate).map(str::to_owned)
            } else {
                None
            },
            version: if package(kind) {
                version(field(action, "from_tag"), field(action, "to_tag"))
            } else {
                String::new()
            },
            reasons: evidence::action_reasons(labels, action),
            ..Default::default()
        };
        if key.is_empty()
            && package(kind)
            && labels.node(id)["kind"] == "map"
            && labels.node(id)["enabled"].as_bool() == Some(false)
        {
            row.reasons.push(self.tr("modChanges.remainsDisabled"));
        }
        row
    }

    pub(in crate::manager) fn change_review(&self, plan: &Value) -> ChangeReview {
        let labels = Labels::new(self, plan);
        let rows = if plan["status"] == "ready" {
            self.ready_change_rows(plan, &labels)
        } else {
            evidence::blocked_rows(plan, &labels)
        };
        let mut resources: Vec<ResourceGroup> = vec![];
        let mut groups = HashMap::new();
        for file in list(&plan["file_changes"]) {
            let id = field(file, "node_id");
            let kind = field(file, "kind");
            let index = *groups.entry((kind, id)).or_insert_with(|| {
                let index = resources.len();
                resources.push(ResourceGroup {
                    action: self.change_term("fileChanges", kind),
                    owner: labels.label(id).into(),
                    paths: vec![],
                });
                index
            });
            resources[index]
                .paths
                .push((field(file, "from_path").into(), field(file, "path").into()));
        }
        ChangeReview {
            plan_id: field(plan, "plan_id").into(),
            prepared: yes(&plan["prepared"]),
            title: self.tr("modChanges.detailsTable"),
            columns: COLUMNS.map(|(name, _)| self.tr(&format!("modChanges.column.{name}"))),
            stages: STAGES.map(|(_, key)| self.tr(key)),
            rows,
            resources,
            risks: evidence::risk_summary(plan, self),
            evidence: evidence::groups(plan, &labels),
            resource_title: self
                .tr("modChanges.fileChanges.title")
                .replace("{count}", &list(&plan["file_changes"]).len().to_string()),
            empty: self.tr("modChanges.noChanges"),
        }
    }

    fn ready_change_rows(&self, plan: &Value, labels: &Labels<'_>) -> Vec<ReviewRow> {
        let actions = list(&plan["actions"]);
        let indexed: HashMap<_, _> = actions
            .iter()
            .enumerate()
            .map(|(i, a)| (action_key(a), i))
            .collect();
        let mut members = HashMap::new();
        for (&id, node) in &labels.nodes {
            members.extend(
                list(&node["members"])
                    .iter()
                    .map(|m| ((id, field(m, "key")), m)),
            );
        }
        let mut children = BTreeMap::<&str, Vec<ReviewRow>>::new();
        let mut bundled_retirements = HashMap::<&str, Vec<&str>>::new();
        let mut grouped = HashSet::new();
        let mut retired = HashMap::<&str, Vec<ReviewRow>>::new();
        if let Some(groups) = plan["retired_mod_copies"].as_object() {
            for (id, copies) in groups {
                let map = labels.node(id)["kind"] == "map";
                retired.insert(
                    id,
                    list(copies)
                        .iter()
                        .map(|copy| {
                            let dll = field(copy, "dll_file");
                            let item = (!map)
                                .then(|| labels.names.get(id.as_str()))
                                .flatten()
                                .map(String::as_str)
                                .or_else(|| some(field(copy, "label").trim()))
                                .or_else(|| plugin(dll))
                                .unwrap_or(&labels.unnamed);
                            ReviewRow {
                                operation: self.change_term(
                                    "action",
                                    if yes(&copy["recycle"]) {
                                        "recycle_file"
                                    } else {
                                        "retire"
                                    },
                                ),
                                category: self.change_term("category", "mod"),
                                item: item.into(),
                                version: field(copy, "version").into(),
                                depth: 1,
                                reasons: vec![if map {
                                    self.tr("modChanges.cause.conflicts_with")
                                        .replace("{names}", labels.label(id))
                                } else {
                                    self.tr("modChanges.retireReason")
                                }],
                                paths: std::iter::once(dll)
                                    .chain(list(&copy["resource_files"]).iter().map(text))
                                    .map(str::to_owned)
                                    .collect(),
                                status_key: Some((
                                    id.clone(),
                                    Some(field(copy, "member_key").into()),
                                )),
                                ..Default::default()
                            }
                        })
                        .collect(),
                );
            }
        }
        let mut covered = HashSet::new();
        let mut tags = HashSet::new();
        let mut parent_actions = HashMap::new();
        for (i, action) in actions.iter().enumerate() {
            let (id, key, kind, _) = action_key(action);
            if key.is_empty() && (!parent_actions.contains_key(id) || package(kind)) {
                parent_actions.insert(id, i);
            }
            covered.insert(id);
            if package(kind) {
                tags.insert((id, field(action, "to_tag")));
            }
        }
        if let Some(bundles) = plan["bundled_dlls"].as_object() {
            for (parent, entries) in bundles {
                for entry in list(entries) {
                    let parent = some(field(entry, "parent_node_id")).unwrap_or(parent.as_str());
                    let key = (
                        field(entry, "node_id"),
                        field(entry, "status_member_key"),
                        field(entry, "action_kind"),
                        field(entry, "candidate_id"),
                    );
                    let Some(&index) = indexed.get(&key) else {
                        continue;
                    };
                    let mut row =
                        self.change_action_row(labels, &actions[index], &Value::Null, true);
                    let path = field(entry, "dll_file");
                    row.item = plugin(path).unwrap_or(&labels.unnamed_plugin).into();
                    row.paths = some(path).into_iter().map(str::to_owned).collect();
                    row.category = self.change_term("category", member_category(entry, true));
                    row.operation =
                        self.change_term("action", some(field(entry, "kind")).unwrap_or(key.2));
                    row.version = version(field(entry, "from_version"), field(entry, "to_version"));
                    if list(&actions[index]["reason_details"]).is_empty() {
                        row.reasons = vec![self.change_term(
                            "bundle",
                            if package(key.2) {
                                "included"
                            } else if key.2 == "enable" {
                                "enabled"
                            } else {
                                "disabled"
                            },
                        )];
                    }
                    let map = labels.named(&entry["map_name"], "name_zh");
                    if !map.is_empty() {
                        row.reasons.insert(0, map);
                    }
                    children.entry(parent).or_default().push(row);
                    if key.0 != parent || !key.1.is_empty() {
                        grouped.insert(index);
                    }
                    if key.0 != parent && package(key.2) {
                        bundled_retirements.entry(parent).or_default().push(key.0);
                    }
                }
            }
        }
        let mut rows = vec![];
        let mut main = vec![];
        for (i, action) in actions.iter().enumerate() {
            if grouped.contains(&i) {
                continue;
            }
            let (id, key, _, _) = action_key(action);
            let attached =
                !key.is_empty() && parent_actions.get(id).is_some_and(|i| !grouped.contains(i));
            let row = self.change_action_row(
                labels,
                action,
                members.get(&(id, key)).copied().unwrap_or(&Value::Null),
                attached,
            );
            if attached {
                children.entry(id).or_default().push(row);
            } else {
                main.push((i, id, row));
            }
        }
        let mut append_group = |rows: &mut Vec<ReviewRow>, id, children: Vec<ReviewRow>| {
            rows.extend(children);
            for child in bundled_retirements.remove(id).into_iter().flatten() {
                rows.extend(retired.remove(child).unwrap_or_default());
            }
            rows.extend(retired.remove(id).unwrap_or_default());
        };
        for (i, id, mut row) in main {
            if parent_actions.get(id).is_some_and(|index| *index == i) {
                if package(field(&actions[i], "kind")) {
                    row.paths
                        .extend(retired_package_path(plan, labels.node(id), id).map(str::to_owned));
                }
                rows.push(row);
                append_group(&mut rows, id, children.remove(id).unwrap_or_default());
            } else {
                rows.push(row);
            }
        }
        for (id, children) in children {
            covered.insert(id);
            rows.push(ReviewRow {
                item: labels.label(id).into(),
                category: self.change_term("category", labels.category(id)),
                ..Default::default()
            });
            append_group(&mut rows, id, children);
        }
        for (_, copies) in retired.into_iter().collect::<BTreeMap<_, _>>() {
            rows.extend(copies);
        }
        for root in list(&plan["roots"]) {
            let id = field(root, "node_id");
            let tag = field(root, "tag");
            if (tag.is_empty() && covered.contains(id)) || tags.contains(&(id, tag)) {
                continue;
            }
            rows.push(evidence::selected(labels, root));
        }
        for file in list(&plan["file_conflict_removals"]) {
            let id = field(file, "node_id");
            let path = field(file, "path");
            rows.push(ReviewRow {
                operation: self.change_term("action", "recycle_file"),
                category: self.change_term("category", "file"),
                item: path.into(),
                status_key: Some((id.into(), Some(path.into()))),
                reasons: vec![
                    self.tr("modChanges.cause.conflicts_with")
                        .replace("{names}", labels.label(id)),
                ],
                ..Default::default()
            });
        }
        rows
    }
}
