//! A fingerprint is scoped to one backend offer. Selecting a manifest never
//! grants permission to replace the files named inside it.
use super::*;
use std::collections::BTreeSet;

fn binding(value: &Value) -> String {
    format!(
        "{}   {}/{}   {}",
        text(&value["provider"]),
        text(&value["owner"]),
        text(&value["repository"]),
        text(&value["tag"])
    )
}

impl Manager {
    pub(super) fn manifest_summary(&self, offer: &Value) -> String {
        let mut lines = Vec::new();
        let switch = &offer["sourceSwitch"];
        if switch.is_object() {
            lines.push(self.tr("modChanges.manifestOverwrite.sourceSwitch"));
            for key in ["previousSource", "nextSource"] {
                lines.push(format!(
                    "{}   {}",
                    self.tr(&format!("modChanges.manifestOverwrite.{key}")),
                    binding(&switch[key])
                ));
            }
            lines.push(self.tr(if switch["installedPath"].is_string() {
                "modChanges.manifestOverwrite.replaceInstalled"
            } else {
                "modChanges.manifestOverwrite.installMissing"
            }));
        }
        if !text(&offer["fingerprint"]).is_empty() {
            lines.push(self.tr("modChanges.manifestOverwrite.description"));
        }
        let conflicts = list(&offer["conflicts"]);
        if !conflicts.is_empty() {
            lines.push(self.tr("modChanges.manifestOverwrite.removeConflicts"));
        }
        lines.join("\n")
    }

    fn manifest_option(&self, index: usize) -> String {
        format!(
            "{} {}",
            self.tr("modChanges.manifestOverwrite.title"),
            index + 1
        )
    }

    pub(super) fn manifest_paths<'a>(&self, offer: &'a Value) -> Vec<(String, &'a str)> {
        let switch = &offer["sourceSwitch"];
        let mut paths = ["installedPath", "targetPath"]
            .map(|key| {
                (
                    self.tr(&format!("modChanges.manifestOverwrite.{key}")),
                    text(&switch[key]),
                )
            })
            .to_vec();
        let conflicts = list(&offer["conflicts"]);
        for (index, item) in conflicts
            .iter()
            .map(Some)
            .chain(std::iter::once(None))
            .enumerate()
        {
            let label = if item.is_some() {
                self.manifest_option(index)
            } else {
                self.tr("modChanges.manifestOverwrite.title")
            };
            let record = item.unwrap_or(offer);
            paths.extend(
                std::iter::once(&record["manifestPath"])
                    .chain(list(&record["recordedPaths"]))
                    .map(|path| (label.clone(), text(path))),
            );
        }
        paths
    }

    pub(super) fn overwrite(&mut self, offer: Rc<Value>, selected: BTreeSet<String>) {
        let conflicts = list(&offer["conflicts"]);
        let keys = conflicts
            .iter()
            .map(|v| text(&v["fingerprint"]))
            .collect::<BTreeSet<_>>();
        if keys.len() != conflicts.len()
            || keys.contains("")
            || (keys.is_empty() && text(&offer["fingerprint"]).is_empty())
        {
            self.failed_plan("modChanges.targetChanged");
            return;
        }
        let mut actions: Vec<(String, Handler)> = Vec::new();
        let mut body = self.manifest_summary(&offer);
        if !conflicts.is_empty() {
            body.push_str(&format!(
                "\n\n{}",
                self.tr("modChanges.manifestOverwrite.selectConflicts")
            ));
            for (index, item) in conflicts.iter().enumerate() {
                let id = text(&item["fingerprint"]).to_owned();
                let mark = if selected.contains(&id) { "☑" } else { "☐" };
                let label = format!("{mark}  {}", self.manifest_option(index));
                let offer = offer.clone();
                let mut next = selected.clone();
                if !next.remove(&id) {
                    next.insert(id);
                }
                actions.push((
                    label,
                    Rc::new(move |ui, _, _| ui.overwrite(offer.clone(), next.clone())),
                ));
            }
        }
        self.show_change_details(&self.manifest_paths(&offer), false);
        if keys.len() == selected.len() && keys.iter().all(|key| selected.contains(*key)) {
            let mut request = self.changes.request.clone();
            if !conflicts.is_empty() {
                request["manifestConflictSelections"] =
                    Value::Array(conflicts.iter().map(|v| v["fingerprint"].clone()).collect());
            }
            if !text(&offer["fingerprint"]).is_empty() {
                request["manifestOverwrite"] = json!({"repositoryId":offer["repositoryId"],"fingerprint":offer["fingerprint"]});
            }
            body.push_str(&format!(
                "\n\n{}",
                self.tr("modChanges.manifestOverwrite.recheck")
            ));
            actions.push((
                self.tr("modChanges.manifestOverwrite.action"),
                Rc::new(move |ui, _, _| {
                    // The selection scopes another *preview*, never a write.
                    // Present this same evidence with the new frozen plan.
                    ui.changes.manifest = Some(offer.clone());
                    ui.request_again(request.clone());
                }),
            ));
        }
        self.set_change_dialog(Phase::Conflict, body, actions);
    }
}
