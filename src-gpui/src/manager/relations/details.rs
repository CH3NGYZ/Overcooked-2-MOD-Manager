use super::*;
use gpui_kit::component::tooltip::Tooltip;

pub(in crate::manager) struct RelationFrame {
    assessment: Option<Rc<Assessment>>,
    pending: bool,
}

fn verdict(row: &Value, file: bool) -> &'static str {
    match text(&row["state"]) {
        "satisfied" => "tools.relationPassed",
        "optional" => "native.optional",
        "missing" if file => "modChanges.relation.fileMissing",
        "conflict" if file => "modChanges.relation.fileConflict",
        "missing" => "modChanges.relation.missing",
        "conflict" => "modsOnline.conflict",
        "version_mismatch" => "modChanges.relation.versionMismatch",
        "disabled" => "modChanges.relation.disabled",
        "unknown" if file => "modChanges.relation.fileUnconfirmed",
        "unknown" => match text(&row["reason"]) {
            "duplicate_enabled_providers" => "modChanges.diagnostic.duplicateProviders",
            "relation_metadata_unknown" => "modChanges.reason.metadata",
            _ => UNKNOWN,
        },
        _ => "tools.relationPendingCheck",
    }
}

const COLUMNS: [(&str, f32); 4] = [
    ("tools.relationTarget", 0.34),
    ("tools.relation", 0.16),
    ("tools.requirement", 0.27),
    ("tools.status", 0.23),
];

// A stable and a beta repository can provide the same GUID. Show a name
// only when the repository could actually provide the requested release line.
fn publishes(repo: &Value, beta: bool) -> Option<bool> {
    let mut releases = list(&repo["cached_releases"])
        .iter()
        .filter(|r| !yes(&r["draft"]))
        .peekable();
    if releases.peek().is_some() {
        return Some(releases.any(|r| {
            r["apiPrerelease"]
                .as_bool()
                .unwrap_or_else(|| yes(&r["prerelease"]))
                == beta
        }));
    }
    match text(&repo["channel"]) {
        "beta" => Some(beta),
        "stable" => Some(!beta),
        _ => None,
    }
}

fn requirement(row: &Value, rule: &Value) -> String {
    let mut parts = vec![];
    let version = text(&rule["version"]);
    if !version.is_empty() {
        parts.push(version);
    }
    let paths = list(&row["paths"]);
    if paths.is_empty() {
        parts.extend(list(&rule["location"]).iter().map(text));
        parts.extend(
            [text(&rule["filepath"]), text(&rule["location"])]
                .into_iter()
                .filter(|v| !v.is_empty()),
        );
        if parts.is_empty() && !text(&rule["filename"]).is_empty() {
            parts.push("BepInEx/plugins");
        }
    } else {
        parts.extend(paths.iter().map(text));
    }
    if let Some(hash) = rule["hash"].as_str().filter(|value| !value.is_empty()) {
        parts.push(hash);
    }
    if parts.is_empty() {
        "—".into()
    } else {
        parts.join(" · ")
    }
}

fn cell(index: usize, header: bool) -> Stateful<Div> {
    let role = if header {
        Role::ColumnHeader
    } else if index == 0 {
        Role::RowHeader
    } else {
        Role::Cell
    };
    div()
        .id(("cell", index))
        .role(role)
        .min_w_0()
        .w(relative(COLUMNS[index].1))
        .flex_shrink_0()
        .px_2()
        .py_2()
        .overflow_hidden()
}

impl Manager {
    fn relation_name(&self, rule: &Value, owner: &str) -> (String, String) {
        if let Some(name) = rule["filename"].as_str() {
            return (name.into(), name.into());
        }
        if let Some(id) = rule["mapid"].as_str() {
            let name = list(self.data("get_maps"))
                .iter()
                .chain(list(self.data("get_level_sets")))
                .find(|m| text(&m["mapid"]).eq_ignore_ascii_case(id))
                .map(|m| self.title(m))
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| id.into());
            return (name, id.into());
        }
        let guid = text(&rule["guid"]).trim();
        if guid.is_empty() {
            return ("—".into(), String::new());
        }
        let beta = rule["prerelease"].as_bool();
        let mut unknown = vec![];
        for repo in list(&self.data("config")["repositories"]) {
            if repo["id"] == owner || !text(&repo["plugin_guid"]).trim().eq_ignore_ascii_case(guid)
            {
                continue;
            }
            match beta.map_or(Some(true), |want| publishes(repo, want)) {
                Some(true) => return (self.title(repo), guid.into()),
                None => unknown.push(repo),
                Some(false) => {}
            }
        }
        if let [repo] = unknown.as_slice() {
            return (self.title(repo), guid.into());
        }
        let installed = list(&self.data("get_local_mods")["mods"])
            .iter()
            .filter(|item| {
                ["guid", "plugin_guid"]
                    .into_iter()
                    .any(|field| text(&item[field]).trim().eq_ignore_ascii_case(guid))
            })
            .min_by_key(|item| beta.is_some_and(|want| yes(&item["prerelease"]) != want));
        if let Some(item) = installed {
            for key in ["package_name", "title", "name"] {
                let label = self.localized(item, key);
                if !label.is_empty() {
                    return (label, guid.into());
                }
            }
        }
        (guid.into(), guid.into())
    }

    fn relation_line(
        &self,
        index: usize,
        rule: RelationRow<'_>,
        owner: &str,
        repair: Option<&Target>,
        live: bool,
        cx: &Cx,
    ) -> Stateful<Div> {
        let RelationRow {
            status: row,
            rule,
            assessed,
            conflict,
            member,
            issue,
        } = rule;
        let action = repair.zip(issue);
        let p = self.palette();
        let kind = match text(&rule["kind"]) {
            "conflicts" => "tools.relationConflicts",
            "compatible" => "tools.relationCompatible",
            _ if conflict => "tools.relationConflicts",
            _ => "tools.relationRequires",
        };
        let required = kind == "tools.relationRequires" && !yes(&rule["optional"]);
        let file = !text(&rule["filename"]).is_empty();
        let state = if assessed {
            verdict(row, file)
        } else {
            "tools.relationPendingCheck"
        };
        let color = match text(&row["state"]) {
            "satisfied" if assessed => self.positive(),
            "missing" | "disabled" | "version_mismatch" | "conflict" if assessed => p.danger,
            _ => p.muted,
        };
        let (name, target) = self.relation_name(rule, owner);
        let tooltip = if name == target || target.is_empty() {
            name.clone()
        } else {
            format!("{name} · {target}")
        };
        let mut status = self.column().gap_1().items_start().child(
            self.row()
                .gap_1()
                .flex_nowrap()
                .max_w_full()
                .child(
                    self.badge(state, color)
                        .min_w_0()
                        .max_w_full()
                        .flex_shrink(1.)
                        .line_clamp(2)
                        .text_ellipsis(),
                )
                .when(action.is_some(), |el| {
                    el.child(controls::glyph("wrench", p.accent).size_3())
                }),
        );
        let conflicts = list(&row["conflicts_with"]);
        if !conflicts.is_empty() {
            let targets = conflicts.iter().map(text).collect::<Vec<_>>().join(", ");
            let targets =
                percent_encoding::utf8_percent_encode(&targets, percent_encoding::NON_ALPHANUMERIC);
            status = status.child(
                self.sub(&format!("tools.relationConflictsWith?targets={targets}"))
                    .text_xs(),
            );
        }
        let value = requirement(row, rule);
        let line = rule["prerelease"].as_bool().filter(|_| !file).map(|beta| {
            self.sub(if beta {
                "tools.testLine"
            } else {
                "tools.stableLine"
            })
            .text_xs()
        });
        self.row()
            .id(("dependency", index))
            .role(Role::Row)
            .w_full()
            .gap_0()
            .flex_nowrap()
            .text_sm()
            .border_t_1()
            .border_color(rgb(p.line))
            .when_some(action.filter(|_| live), |el, (target, issue)| {
                let target = target.clone();
                let issue = issue.clone();
                let label = self.tr("modChanges.reviewSelection");
                el.cursor_pointer()
                    .aria_label(format!("{} · {} · {}", name, self.tr(state), label))
                    .debug_selector(move || format!("dependency-review-{index}"))
                    .hover(move |style| style.bg(p.tint(p.accent)))
                    .tooltip(move |w, c| Tooltip::new(label.clone()).build(w, c))
                    .on_click(cx.listener(move |ui, _, _, c| {
                        c.stop_propagation();
                        ui.review_dependency(target.clone(), issue.clone());
                        c.notify();
                    }))
            })
            .child(
                cell(0, false)
                    .when(member, |c| c.pl_5())
                    .child(div().font_weight(FontWeight::MEDIUM).truncate().child(name))
                    .when(live, |cell| {
                        cell.tooltip(move |w, c| Tooltip::new(tooltip.clone()).build(w, c))
                    })
                    .when(!live, motion::passive),
            )
            .child(
                cell(1, false)
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().min_w_0().child(self.tr(kind)))
                    .when(required, |el| {
                        el.child(div().text_color(rgb(p.danger)).child("*"))
                    })
                    .when(!live, motion::passive),
            )
            .child(
                cell(2, false)
                    .child(div().truncate().child(value.clone()))
                    .children(line)
                    .when(live, |cell| {
                        cell.tooltip(move |w, c| Tooltip::new(value.clone()).build(w, c))
                    })
                    .when(!live, motion::passive),
            )
            .child(cell(3, false).child(status).when(!live, motion::passive))
            .when(!live, motion::passive)
    }

    pub(in crate::manager) fn installed_relation_details(
        &self,
        item: &Value,
        map: bool,
        cx: &Cx,
    ) -> Option<Div> {
        let assessment = self.relations.snapshot.local(item, map);
        self.assessment_table(assessment, item, Some(map), true, cx)
    }

    pub(in crate::manager) fn release_relation_frame(
        &self,
        key: (bool, String, String),
    ) -> RelationFrame {
        RelationFrame {
            assessment: self
                .relations
                .snapshot
                .releases
                .get(&key)
                .and_then(Clone::clone),
            pending: false,
        }
    }

    pub(in crate::manager) fn reviewed_relation_frame(&self) -> Option<RelationFrame> {
        let mut frame = self.release_relation_frame(self.relations.review.clone()?);
        frame.pending = frame.assessment.is_none() && self.relations.pending.is_some();
        Some(frame)
    }

    pub(in crate::manager) fn paint_relation_frame(
        &self,
        frame: &RelationFrame,
        item: &Value,
        live: bool,
        cx: &Cx,
    ) -> Option<Div> {
        // Review dialogs have no current repository fallback: only the host's
        // verdict for the exact release can supply its declarations.
        if frame.pending {
            return Some(self.sub("tools.relationPendingCheck"));
        }
        self.assessment_table(frame.assessment.as_deref(), item, None, live, cx)
    }

    fn assessment_table(
        &self,
        assessment: Option<&Assessment>,
        item: &Value,
        installed: Option<bool>,
        live: bool,
        cx: &Cx,
    ) -> Option<Div> {
        let repair = assessment.and_then(|a| Target::for_table(a, item, installed));
        let mut rows = Vec::new();
        if let Some(a) =
            assessment.filter(|a| a.known || !a.rows.is_empty() || !a.conflicts.is_empty())
        {
            for status in &a.rows {
                let group = list(&status["group_members"]);
                if group.is_empty() {
                    rows.push(RelationRow::new(status, &status["relation"], a.assessed));
                } else {
                    for member in visible_members(group, list(&self.data("get_local_mods")["mods"]))
                    {
                        let selected = member["relation"] == status["relation"];
                        let verdict = if selected && member["state"].is_null() {
                            status
                        } else {
                            member
                        };
                        rows.push(RelationRow {
                            member: true,
                            issue: (selected && needs_action(status, a.assessed)).then_some(status),
                            ..RelationRow::new(verdict, &member["relation"], a.assessed)
                        });
                    }
                }
            }
            for status in &a.conflicts {
                rows.push(RelationRow {
                    conflict: true,
                    ..RelationRow::new(status, &status["rule"], a.assessed)
                });
            }
        } else {
            let mut declarations = list(&item["relations"]);
            if declarations.is_empty() {
                declarations = list(&item["required_frameworks"]);
            }
            for rule in declarations {
                rows.push(RelationRow::new(&Value::Null, rule, false));
            }
            for rule in list(&item["file_conflicts"]) {
                rows.push(RelationRow {
                    conflict: true,
                    ..RelationRow::new(&Value::Null, rule, false)
                });
            }
        }
        if rows.is_empty() {
            return None;
        }
        let p = self.palette();
        let header = self
            .row()
            .id("columns")
            .role(Role::Row)
            .gap_0()
            .w_full()
            .flex_nowrap()
            .bg(rgb(p.tile))
            .text_xs()
            .text_color(rgb(p.muted))
            .font_weight(FontWeight::SEMIBOLD)
            .children(COLUMNS.into_iter().enumerate().map(|(column, (label, _))| {
                cell(column, true)
                    .child(self.tr(label))
                    .when(!live, motion::passive)
            }))
            .when(!live, motion::passive);
        let id = self.button_id.get();
        self.button_id.set(id + 1);
        let table = self
            .column()
            .id(("dependencies", id))
            .role(Role::Table)
            .aria_label(self.tr("tools.dependencyTable"))
            .gap_0()
            .w_full()
            .rounded_lg()
            .border_1()
            .border_color(rgb(p.line))
            .overflow_hidden()
            .child(header)
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                self.relation_line(index, row, text(&item["id"]), repair.as_ref(), live, cx)
            }))
            .when(!live, motion::passive)
            .debug_selector(|| "dependency-table".into());
        Some(div().w_full().child(table))
    }
}

fn needs_action(row: &Value, assessed: bool) -> bool {
    assessed
        && matches!(
            text(&row["state"]),
            "missing" | "disabled" | "conflict" | "version_mismatch"
        )
}

// A group represents alternatives. Prefer the installed choices and only
// show the default provider if none are active. Do not list it twice.
fn visible_members<'a>(members: &'a [Value], mods: &[Value]) -> Vec<&'a Value> {
    let enabled = |m: &Value| {
        m["installed_enabled"].as_bool().or_else(|| {
            let guid = m["relation"]["guid"].as_str().filter(|s| !s.is_empty())?;
            mods.iter()
                .filter(|item| text(&item["guid"]).eq_ignore_ascii_case(guid))
                .map(|item| yes(&item["enabled"]))
                .reduce(|a, b| a || b)
        })
    };
    let active = members
        .iter()
        .filter(|m| enabled(m) == Some(true))
        .collect::<Vec<_>>();
    if !active.is_empty() {
        return active;
    }
    if let Some(default) = members
        .iter()
        .find(|m| yes(&m["relation"]["install_by_default"]))
    {
        return (enabled(default) != Some(false))
            .then_some(default)
            .into_iter()
            .collect();
    }
    members
        .iter()
        .filter(|m| enabled(m) != Some(false))
        .collect()
}

struct RelationRow<'a> {
    issue: Option<&'a Value>,
    status: &'a Value,
    rule: &'a Value,
    assessed: bool,
    conflict: bool,
    member: bool,
}

impl<'a> RelationRow<'a> {
    fn new(status: &'a Value, rule: &'a Value, assessed: bool) -> Self {
        Self {
            issue: needs_action(status, assessed).then_some(status),
            status,
            rule,
            assessed,
            conflict: false,
            member: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Value, json, publishes, requirement, visible_members};

    #[test]
    fn a_group_only_shows_installed_choices_or_its_available_default() {
        let mut members = [
            json!({"relation":{"guid":"a","install_by_default":true}}),
            json!({"relation":{"guid":"b"}}),
        ];
        assert_eq!(visible_members(&members, &[]), vec![&members[0]]);
        let mods = [json!({"guid":"B","enabled":true})];
        assert_eq!(visible_members(&members, &mods), vec![&members[1]]);
        members[0]["installed_enabled"] = json!(false);
        assert!(visible_members(&members, &[]).is_empty());
        members[1]["installed_enabled"] = json!(true);
        assert_eq!(visible_members(&members, &[]), vec![&members[1]]);
    }

    #[test]
    fn release_line_and_assessed_paths_stay_with_the_right_target() {
        let repo = json!({"channel":"stable","cached_releases":[
            {"prerelease":false, "draft":true},{"prerelease":true}
        ]});
        assert_eq!(publishes(&repo, true), Some(true));
        assert_eq!(publishes(&repo, false), Some(false));
        assert_eq!(publishes(&json!({}), false), None);
        assert_eq!(publishes(&json!({"channel":"stable"}), false), Some(true));
        let rule = json!({"version":">=4.2.0,<5","location":["plugins","patchers"]});
        assert_eq!(
            requirement(&Value::Null, &rule),
            ">=4.2.0,<5 · plugins · patchers"
        );
        assert_eq!(
            requirement(&json!({"paths":["mods/lib"]}), &rule),
            ">=4.2.0,<5 · mods/lib"
        );
        assert_eq!(
            requirement(&Value::Null, &json!({"filename":"lib.dll"})),
            "BepInEx/plugins"
        );
    }
}
