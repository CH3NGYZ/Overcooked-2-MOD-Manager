//! Render the evidence supplied by the solver. Keep file paths and manifest
//! details as plain text even when they contain Markdown punctuation.
use super::*;

fn relation(value: &Value) -> String {
    let name = ["guid", "filename", "mapid"]
        .iter()
        .map(|key| text(&value[*key]))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    format!("{name} {}", text(&value["version"]))
        .trim()
        .to_owned()
}

impl Manager {
    fn provider_evidence(&self, plan: &Value) -> Vec<String> {
        let mut lines = vec![];
        for choice in list(&plan["provider_choices"]) {
            lines.push(format!(
                "{}   {}",
                self.tr("modChanges.evidence.providers"),
                text(&choice["guid"])
            ));
            for item in list(&choice["rows"]) {
                let name = self.localized(item, "name");
                let name = if name.is_empty() {
                    text(&item["label"])
                } else {
                    &name
                };
                let origin = self.tr(&format!("modChanges.evidence.{}", text(&item["origin"])));
                let state = self.tr(if yes(&item["enabled"]) {
                    "common.state.enabled"
                } else {
                    "common.state.disabled"
                });
                lines.push(format!(
                    "    {origin}   {name}   {}   {state}",
                    text(&item["version"])
                ));
                if let Some(path) = item["path"].as_str() {
                    lines.push(format!("    {path}"));
                }
                if let Some(path) = item["projected_path"].as_str() {
                    lines.push(format!(
                        "    {}  {path}",
                        self.tr("modChanges.evidence.projectedPath")
                    ));
                }
                let repo = &item["repository"];
                if repo.is_object() {
                    lines.push(format!(
                        "    {}   {}/{}",
                        text(&repo["provider"]),
                        text(&repo["owner"]),
                        text(&repo["repository"])
                    ));
                }
            }
            if yes(&choice["truncated"]) {
                lines.push(self.tr("modChanges.evidence.truncated"));
            }
        }
        lines
    }

    pub(super) fn describe_plan(&self, plan: &Value) -> String {
        let mut lines = vec![];
        let fallback = |id: &Value| {
            let raw = text(id);
            let localized = self.localized(&plan["relation_labels"][raw], "name");
            if !localized.is_empty() {
                return localized;
            }
            plan["relation_labels"][raw]["label"]
                .as_str()
                .unwrap_or(raw)
                .into()
        };
        let label = |id: &Value| {
            list(&plan["nodes"])
                .iter()
                .find(|node| node["node_id"] == *id)
                .map(|node| {
                    if self.prefs.locale.starts_with("zh") && !text(&node["map_name_zh"]).is_empty()
                    {
                        return text(&node["map_name_zh"]).to_owned();
                    }
                    let localized = self.localized(node, "name");
                    if localized.is_empty() {
                        text(&node["label"]).into()
                    } else {
                        localized
                    }
                })
                .unwrap_or_else(|| fallback(id))
        };
        for note in list(&plan["install_notes"]) {
            lines.push(format!(
                "{}\n{}",
                self.localized(note, "name"),
                self.localized(note, "note")
            ));
        }
        if !list(&plan["actions"]).is_empty() {
            lines.push(self.tr("modChanges.detailsTable"));
        }
        for item in list(&plan["actions"]) {
            lines.push(format!(
                "{}   {}   {} → {}   {}",
                self.tr(&format!("modChanges.action.{}", text(&item["kind"]))),
                label(&item["node_id"]),
                text(&item["from_tag"]),
                text(&item["to_tag"]),
                self.tr(text(&item["reason"]))
            ));
            let names = list(&item["caused_by"])
                .iter()
                .map(label)
                .collect::<Vec<_>>();
            if !names.is_empty() {
                lines.push(
                    self.tr("modChanges.causedBy")
                        .replace("{names}", &names.join(", ")),
                );
            }
            for reason in list(&item["reason_details"]) {
                let related = list(&reason["related_node_ids"])
                    .iter()
                    .map(label)
                    .collect::<Vec<_>>()
                    .join(", ");
                let requirement = format!(
                    "{}  {}  {}",
                    related,
                    text(&reason["target_guid"]),
                    text(&reason["requirement"])
                );
                if !requirement.trim().is_empty() {
                    lines.push(format!("    {}", requirement.trim()));
                }
            }
        }
        if let Some(bundles) = plan["bundled_dlls"].as_object() {
            for (parent, items) in bundles {
                for item in list(items) {
                    lines.push(format!(
                        "    {}   {}   {}   {} → {}",
                        label(&json!(parent)),
                        self.tr(&format!("modChanges.action.{}", text(&item["action_kind"]))),
                        text(&item["dll_file"]),
                        text(&item["from_version"]),
                        text(&item["to_version"])
                    ));
                }
            }
        }
        for issue in list(&plan["blockers"]) {
            lines.push(format!(
                "{}  {}",
                label(&issue["owner_id"]),
                self.tr(text(&issue["message"]))
            ));
            let traces = list(&issue["traces"]);
            if !traces.is_empty() {
                lines.push(self.tr("modChanges.diagnostic.note"));
            }
            for (index, trace) in traces.iter().enumerate() {
                lines.push(self.tr(&format!("modChanges.diagnostic.path?number={}", index + 1)));
                for step in list(trace) {
                    let targets = list(&step["targets"])
                        .iter()
                        .map(|item| {
                            format!("{} {}", label(&item["node_id"]), text(&item["version"]))
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    lines.push(format!(
                        "    {} {} → {}  {}  {}",
                        label(&step["owner_id"]),
                        text(&step["owner_version"]),
                        relation(&step["relation"]),
                        targets,
                        self.tr(text(&step["reason"]))
                    ));
                }
            }
            if yes(&issue["traces_truncated"]) {
                lines.push(self.tr("modChanges.diagnostic.truncated"));
            }
        }
        lines.extend(list(&plan["notices"]).iter().map(|m| self.tr(text(m))));
        let impacted = list(&plan["impacts"]).iter().map(label).collect::<Vec<_>>();
        if !impacted.is_empty() {
            lines.push(
                self.tr("modChanges.causedBy")
                    .replace("{names}", &impacted.join(", ")),
            );
        }
        lines.extend(self.provider_evidence(plan));
        if !list(&plan["untracked_overwrites"]).is_empty() {
            lines.push(self.tr("modChanges.overwrite.description"));
        }
        if !list(&plan["file_changes"]).is_empty() {
            lines.push(self.tr(&format!(
                "modChanges.fileChanges.title?count={}",
                list(&plan["file_changes"]).len()
            )));
        }
        for key in [
            "untracked_overwrites",
            "file_conflict_removals",
            "file_changes",
        ] {
            for file in list(&plan[key]) {
                let action = match key {
                    "untracked_overwrites" => self.tr("modChanges.overwrite.title"),
                    "file_conflict_removals" => self.tr("common.action.delete"),
                    _ => self.tr(&format!("modChanges.fileChanges.{}", text(&file["kind"]))),
                };
                lines.push(format!(
                    "{}  {}  {}",
                    action,
                    text(&file["from_path"]),
                    text(&file["path"])
                ));
                if yes(&file["unverified_source"]) {
                    lines.push(self.tr("modChanges.overwrite.unverifiedSource"));
                }
                if let Some(path) = file["backup_path"].as_str() {
                    lines.push(format!(
                        "{}   {path}",
                        self.tr("modChanges.overwrite.backupLocation")
                    ));
                }
            }
        }
        if let Some(copies) = plan["retired_mod_copies"].as_object() {
            for copy in copies.values().flat_map(list) {
                lines.push(format!(
                    "{} {} {}",
                    self.tr("modChanges.action.retire"),
                    text(&copy["label"]),
                    text(&copy["dll_file"])
                ));
                lines.extend(list(&copy["resource_files"]).iter().map(|v| text(v).into()));
            }
        }
        if !list(&plan["recovery_conflicts"]).is_empty() {
            lines.push(self.tr("modChanges.transactionRecovery.conflictDescription"));
        }
        for conflict in list(&plan["recovery_conflicts"]) {
            lines.push(text(&conflict["transaction_id"]).into());
            lines.extend(list(&conflict["paths"]).iter().map(|v| text(v).into()));
        }
        if lines.is_empty() {
            return self.tr("modChanges.noChanges");
        }
        lines.join("\n")
    }
}
