//! Translate solver evidence once, without parsing presentation text as identity.
use super::*;

fn reason_text(ui: &Manager, raw: &str) -> String {
    let key = match raw {
        "version_required_by_plan" => "modChanges.reason.version",
        "enable_required_plugin" => "modChanges.reason.enable",
        "disable_conflict_or_dependent" => "modChanges.reason.disable",
        "member_state_required_by_plan" => "modChanges.reason.member",
        "root_missing" | "root_member_missing" => "modChanges.targetChanged",
        "root_candidate_missing" => "modChanges.reason.candidateMissing",
        "root_candidate_not_installable" => "modChanges.reason.candidateUnavailable",
        "contradictory_roots" => "modChanges.reason.contradictoryRoots",
        "root_ownership_unsafe" | "duplicate_active_identity" => "modChanges.reason.ownership",
        "candidate_relations_unknown" => "modChanges.reason.metadata",
        "relation_has_no_solution" => "modChanges.reason.noSolution",
        "search_exhausted" => "modChanges.reason.searchLimit",
        _ => {
            let tag = raw.split(['?', ':', '：']).next().unwrap_or_default();
            if ui.tr(tag) != tag {
                return crate::locale::backend_message(&ui.prefs.locale, raw);
            }
            return ui.tr("modChanges.relation.unknown");
        }
    };
    ui.tr(key)
}

fn condition(ui: &Manager, range: &str, prerelease: Option<bool>, conflict: bool) -> String {
    let mut parts = vec![];
    if !range.is_empty() {
        let key = if conflict {
            "modChanges.cause.conflictRange"
        } else {
            "modChanges.cause.requiredRange"
        };
        parts.push(ui.tr(key).replace("{range}", range));
    }
    if let Some(beta) = prerelease {
        parts.push(ui.tr(if beta {
            "modChanges.cause.prereleaseOnly"
        } else {
            "modChanges.cause.stableOnly"
        }));
    }
    parts.join(" · ")
}

fn names(labels: &Labels<'_>, items: &[&str]) -> String {
    items.join(
        if labels.ui.prefs.locale.starts_with("zh") || labels.ui.prefs.locale.is_empty() {
            "、"
        } else {
            ", "
        },
    )
}

pub(super) fn action_reasons(labels: &Labels<'_>, action: &Value) -> Vec<String> {
    let ui = labels.ui;
    let id = field(action, "node_id");
    let mut seen = HashSet::new();
    let mut lines = vec![];
    for reason in list(&action["reason_details"]) {
        let kind = field(reason, "kind");
        let mut related = labels.related(&reason["related_node_ids"], id);
        if related.is_empty()
            && let Some(guid) = some(field(reason, "target_guid").trim())
        {
            related.push(labels.target(guid));
        }
        if related.is_empty() && kind != "requested" {
            continue;
        }
        let related = names(labels, &related);
        let mut line = ui.change_term("cause", kind).replace("{names}", &related);
        let mut rule = condition(
            ui,
            field(reason, "requirement"),
            reason["prerelease"].as_bool(),
            kind == "conflicts_with",
        );
        if !rule.is_empty() && matches!(kind, "conflicts_with" | "incompatible_with") {
            let subject = if yes(&reason["condition_on_related"]) {
                related
            } else {
                ui.tr("modChanges.cause.thisItem")
            };
            rule = ui
                .tr("modChanges.cause.condition")
                .replace("{rule}", &rule)
                .replace("{subject}", &subject);
        }
        if !rule.is_empty() {
            line.push_str(&format!(" · {rule}"));
        }
        if !line.is_empty() && seen.insert(line.clone()) {
            lines.push(line);
        }
    }
    if lines.is_empty() {
        if let Some(raw) = some(field(action, "reason")) {
            lines.push(reason_text(ui, raw));
        }
        let related = labels.related(&action["caused_by"], id);
        if !related.is_empty() {
            lines.push(
                ui.tr("modChanges.causedBy")
                    .replace("{names}", &names(labels, &related)),
            );
        }
    }
    lines
}

pub(super) fn selected(labels: &Labels<'_>, root: &Value) -> ReviewRow {
    let id = field(root, "node_id");
    ReviewRow {
        item: labels.label(id).into(),
        category: labels.ui.change_term("category", labels.category(id)),
        version: field(root, "tag").into(),
        reasons: vec![labels.ui.tr("modChanges.detailsSelection")],
        ..Default::default()
    }
}

fn terminal(ui: &Manager, step: &Value) -> String {
    let file = !field(&step["relation"], "filename").is_empty();
    let key = match (field(step, "reason"), field(step, "state")) {
        ("candidate_relations_unknown", _) => "modChanges.reason.metadata",
        ("duplicate_enabled_providers", _) => "modChanges.diagnostic.duplicateProviders",
        ("modChanges.multipleInstalledCopies", _) => "modChanges.multipleInstalledCopies",
        (_, "missing" | "installable") if file => "modChanges.relation.fileMissing",
        (_, "conflict") if file => "modChanges.relation.fileConflict",
        (_, "unknown") if file => "modChanges.relation.fileUnconfirmed",
        (_, "missing") => "modChanges.relation.missing",
        (_, "disabled") => "modChanges.relation.disabled",
        (_, "version_mismatch") => "modChanges.relation.versionMismatch",
        (_, "conflict") if step["relation"]["kind"] == "compatible" => "modsOnline.incompatible",
        (_, "conflict") => "modsOnline.conflict",
        _ => "modChanges.relation.unknown",
    };
    ui.tr(key)
}

fn blocked(ui: &Manager, reason: &str) -> String {
    ui.tr("modChanges.diagnostic.blocked")
        .replace("{reason}", reason)
}

pub(super) fn blocked_rows(plan: &Value, labels: &Labels<'_>) -> Vec<ReviewRow> {
    let ui = labels.ui;
    let roots = list(&plan["roots"]);
    let mut first_tag = HashMap::new();
    let mut covered = HashSet::new();
    for root in roots {
        first_tag
            .entry(field(root, "node_id"))
            .or_insert(field(root, "tag"));
    }
    let mut rows = vec![];
    let mut number = 0;
    for issue in list(&plan["blockers"]) {
        let mut has_trace = false;
        for trace in list(&issue["traces"])
            .iter()
            .map(list)
            .filter(|trace| !trace.is_empty())
        {
            has_trace = true;
            number += 1;
            let first = &trace[0];
            let id = field(first, "owner_id");
            let tag = some(field(first, "owner_version"))
                .unwrap_or_else(|| first_tag.get(id).copied().unwrap_or_default());
            covered.insert((id, tag));
            covered.insert((id, ""));
            let mut start = ReviewRow {
                item: labels.label(id).into(),
                category: ui.change_term("category", labels.category(id)),
                version: tag.into(),
                reasons: vec![
                    ui.tr("modChanges.diagnostic.path")
                        .replace("{number}", &number.to_string()),
                ],
                ..Default::default()
            };
            if first_tag
                .get(id)
                .is_some_and(|first| first.is_empty() || *first == tag)
            {
                start.reasons.push(ui.tr("modChanges.detailsSelection"));
            }
            if trace.len() == 1 && first["relation"].is_null() {
                start.blocked = blocked(ui, &terminal(ui, first));
                rows.push(start);
                continue;
            }
            rows.push(start);
            for (i, step) in trace.iter().enumerate() {
                let id = field(step, "owner_id");
                let owner_version = field(step, "owner_version");
                let rel = &step["relation"];
                let mut row = ReviewRow {
                    depth: i + 1,
                    ..Default::default()
                };
                if i + 1 == trace.len() {
                    row.blocked = blocked(ui, &terminal(ui, step));
                }
                if rel.is_null() {
                    row.item = labels.label(id).into();
                    row.category = ui.change_term("category", labels.category(id));
                    row.version = owner_version.into();
                } else {
                    let guid = field(rel, "guid");
                    let dependency = some(guid)
                        .map(|guid| labels.target(guid))
                        .or_else(|| some(field(rel, "filename")))
                        .or_else(|| some(field(rel, "mapid")))
                        .unwrap_or(&labels.unnamed);
                    let targets = list(&step["targets"]);
                    row.item = dependency.into();
                    if let [provider] = targets {
                        let id = field(provider, "node_id");
                        if let Some(label) = labels.names.get(id) {
                            row.item = label.clone();
                        }
                        row.category = ui.change_term("category", labels.category(id));
                        row.version = field(provider, "version").into();
                    } else if targets.is_empty() {
                        row.version = "—".into();
                    }
                    let owner = labels.label(id);
                    let owner = if owner_version.is_empty() {
                        owner.into()
                    } else {
                        format!("{owner} ({owner_version})")
                    };
                    let kind = field(rel, "kind");
                    let tag = match kind {
                        "conflicts" => "modChanges.cause.conflicts_with",
                        "compatible" => "modChanges.diagnostic.compatibleWith",
                        _ => "modChanges.cause.required_by",
                    };
                    row.reasons.push(ui.tr(tag).replace("{names}", &owner));
                    let rule = condition(
                        ui,
                        field(rel, "version"),
                        rel["prerelease"].as_bool(),
                        kind == "conflicts",
                    );
                    if !rule.is_empty() {
                        row.reasons.push(rule);
                    }
                    if targets.len() > 1 {
                        for target in targets {
                            let label = labels
                                .names
                                .get(field(target, "node_id"))
                                .map(String::as_str)
                                .unwrap_or(dependency);
                            let version = some(field(target, "version")).unwrap_or("—");
                            let state = ui.tr(if yes(&target["enabled"]) {
                                "common.state.enabled"
                            } else {
                                "common.state.disabled"
                            });
                            row.reasons.push(format!("{label} · {version} · {state}"));
                        }
                    } else if targets
                        .first()
                        .is_some_and(|target| target["enabled"].as_bool() == Some(false))
                        && step["state"] != "disabled"
                    {
                        row.reasons.push(ui.tr("common.state.disabled"));
                    }
                }
                rows.push(row);
            }
        }
        if !has_trace {
            let id = field(issue, "owner_id");
            let message = reason_text(ui, field(issue, "message"));
            rows.push(ReviewRow {
                item: labels.label(id).into(),
                category: ui.change_term("category", labels.category(id)),
                blocked: blocked(ui, &message),
                ..Default::default()
            });
        }
    }
    roots
        .iter()
        .filter(|r| !covered.contains(&(field(r, "node_id"), field(r, "tag"))))
        .map(|r| selected(labels, r))
        .chain(rows)
        .collect()
}

pub(super) struct EvidenceGroup {
    pub(super) before_resources: bool,
    title: String,
    description: String,
    entries: Vec<EvidenceEntry>,
}

#[derive(Default)]
struct EvidenceEntry {
    heading: String,
    facts: Vec<String>,
    paths: Vec<String>,
    related_paths: Vec<(String, String)>,
}

impl EvidenceGroup {
    pub(super) fn paint(&self, index: usize, border: u32, muted: u32) -> Stateful<Div> {
        div()
            .id(("change-evidence", index))
            .w_full()
            .min_w_0()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(rgb(border))
            .debug_selector(move || format!("change-evidence-{index}"))
            .when(!self.title.is_empty(), |d| {
                d.child(words(&self.title).font_weight(FontWeight::SEMIBOLD))
            })
            .when(!self.description.is_empty(), |d| {
                d.child(words(&self.description))
            })
            .children(self.entries.iter().enumerate().map(|(item, entry)| {
                div()
                    .id(("entry", item))
                    .w_full()
                    .min_w_0()
                    .pt_1()
                    .debug_selector(move || format!("change-evidence-{index}-entry-{item}"))
                    .when(!entry.heading.is_empty(), |d| {
                        d.child(words(&entry.heading).font_weight(FontWeight::SEMIBOLD))
                    })
                    .children(entry.facts.iter().map(|fact| words(fact)))
                    .children(entry.paths.iter().enumerate().map(|(path_index, path)| {
                        words(path).text_color(rgb(muted)).debug_selector(move || {
                            format!("change-evidence-{index}-entry-{item}-path-{path_index}")
                        })
                    }))
                    .children(entry.related_paths.iter().map(|(title, path)| {
                        div()
                            .min_w_0()
                            .child(words(title))
                            .child(words(path).text_color(rgb(muted)))
                    }))
            }))
    }
}

fn backup_path(file: &Value) -> Option<&str> {
    some(field(file, "backup_path").trim()).map(|_| field(file, "backup_path"))
}

pub(super) fn risk_summary(plan: &Value, ui: &Manager) -> Vec<String> {
    let mut lines = vec![];
    if !yes(&plan["prepared"]) {
        return lines;
    }
    let overwrites = list(&plan["untracked_overwrites"]);
    let without_backup = overwrites
        .iter()
        .filter(|f| backup_path(f).is_none())
        .count();
    for (key, count) in [
        ("native.riskOverwriteCount", overwrites.len()),
        ("native.riskWithoutBackup", without_backup),
    ] {
        if count > 0 {
            lines.push(ui.tr(key).replace("{count}", &count.to_string()));
        }
    }
    if !list(&plan["recovery_conflicts"]).is_empty() {
        lines.push(ui.tr("native.riskRecoveryApproval"));
    }
    lines
}

pub(super) fn groups(plan: &Value, labels: &Labels<'_>) -> Vec<EvidenceGroup> {
    let ui = labels.ui;
    let mut groups = vec![];
    let overwrites = list(&plan["untracked_overwrites"]);
    if !overwrites.is_empty() {
        let all_backed_up = overwrites.iter().all(|f| backup_path(f).is_some());
        let entries = overwrites
            .iter()
            .map(|file| {
                let mut entry = EvidenceEntry {
                    heading: labels.label(field(file, "node_id")).into(),
                    paths: vec![field(file, "path").into()],
                    ..Default::default()
                };
                if let Some(path) = backup_path(file) {
                    entry
                        .related_paths
                        .push((ui.tr("modChanges.overwrite.backupLocation"), path.into()));
                } else if yes(&file["unverified_source"]) {
                    entry
                        .facts
                        .push(ui.tr("modChanges.overwrite.unverifiedSource"));
                }
                entry
            })
            .collect();
        groups.push(EvidenceGroup {
            before_resources: true,
            title: ui.tr("modChanges.overwrite.title"),
            description: ui.tr(if all_backed_up {
                "modChanges.overwrite.backupDescription"
            } else {
                "modChanges.overwrite.description"
            }),
            entries,
        });
    }
    let conflicts = list(&plan["recovery_conflicts"]);
    if !conflicts.is_empty() {
        groups.push(EvidenceGroup {
            before_resources: true,
            title: ui.tr("modChanges.transactionRecovery.conflictTitle"),
            description: ui.tr("modChanges.transactionRecovery.conflictDescription"),
            entries: conflicts
                .iter()
                .map(|c| EvidenceEntry {
                    heading: field(c, "transaction_id").into(),
                    paths: list(&c["paths"]).iter().map(|p| text(p).into()).collect(),
                    ..Default::default()
                })
                .collect(),
        });
    }
    for note in list(&plan["install_notes"]) {
        groups.push(EvidenceGroup {
            before_resources: false,
            title: ui.localized(note, "name"),
            description: ui.localized(note, "note"),
            entries: vec![],
        });
    }
    for choice in list(&plan["provider_choices"]) {
        let guid = field(choice, "guid");
        let mut entries: Vec<_> = list(&choice["rows"])
            .iter()
            .map(|item| {
                let name = ui.localized(item, "name");
                let repo = &item["repository"];
                let mut facts = vec![
                    ui.change_term("evidence", field(item, "origin")),
                    field(item, "version").into(),
                    ui.tr(if yes(&item["enabled"]) {
                        "common.state.enabled"
                    } else {
                        "common.state.disabled"
                    }),
                ];
                if let Some(on_disk) = item["installed_enabled"].as_bool() {
                    let state = ui.tr(if on_disk {
                        "common.state.enabled"
                    } else {
                        "common.state.disabled"
                    });
                    facts.push(
                        ui.tr("modChanges.evidence.diskState")
                            .replace("{state}", &state),
                    );
                }
                if repo.is_object() {
                    facts.push(format!(
                        "{} {}/{}",
                        field(repo, "provider"),
                        field(repo, "owner"),
                        field(repo, "repository")
                    ));
                }
                let heading = some(&name)
                    .or_else(|| some(field(item, "label")))
                    .unwrap_or_else(|| labels.label(field(item, "node_id")))
                    .into();
                EvidenceEntry {
                    heading,
                    facts,
                    paths: some(field(item, "path"))
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                    related_paths: some(field(item, "projected_path"))
                        .into_iter()
                        .map(|path| (ui.tr("modChanges.evidence.projectedPath"), path.into()))
                        .collect(),
                }
            })
            .collect();
        if yes(&choice["truncated"]) {
            entries.push(EvidenceEntry {
                facts: vec![ui.tr("modChanges.evidence.truncated")],
                ..Default::default()
            });
        }
        if yes(&choice["runtime_conflict"]) {
            entries.push(EvidenceEntry {
                facts: vec![ui.tr("modChanges.duplicatePluginRuntime")],
                ..Default::default()
            });
        }
        groups.push(EvidenceGroup {
            before_resources: false,
            title: ui.tr("modChanges.evidence.providers"),
            description: guid.into(),
            entries,
        });
    }
    for issue in list(&plan["blockers"]) {
        let mut facts = vec![reason_text(ui, field(issue, "message"))];
        if !list(&issue["traces"]).is_empty() {
            facts.push(ui.tr("modChanges.diagnostic.note"));
        }
        if yes(&issue["traces_truncated"]) {
            facts.push(ui.tr("modChanges.diagnostic.truncated"));
        }
        if yes(&issue["incomplete"]) {
            facts.push(ui.tr("modChanges.incomplete"));
        }
        groups.push(EvidenceGroup {
            before_resources: false,
            title: labels.label(field(issue, "owner_id")).into(),
            description: String::new(),
            entries: vec![EvidenceEntry {
                heading: labels.target(field(issue, "target_guid")).into(),
                facts,
                ..Default::default()
            }],
        });
    }
    let mut facts: Vec<_> = list(&plan["notices"])
        .iter()
        .map(|n| reason_text(ui, text(n)))
        .collect();
    let impacted = labels.related(&plan["impacts"], "");
    if !impacted.is_empty() {
        facts.push(
            ui.tr("modChanges.causedBy")
                .replace("{names}", &names(labels, &impacted)),
        );
    }
    if !facts.is_empty() {
        groups.push(EvidenceGroup {
            before_resources: false,
            title: String::new(),
            description: String::new(),
            entries: vec![EvidenceEntry {
                facts,
                ..Default::default()
            }],
        });
    }
    groups
}
