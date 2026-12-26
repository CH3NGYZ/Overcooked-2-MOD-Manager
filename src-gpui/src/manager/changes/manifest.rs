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
    fn manifest_summary(&self, offer: &Value) -> String {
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
            for key in ["installedPath", "targetPath"] {
                if let Some(path) = switch[key].as_str() {
                    lines.push(format!(
                        "{}   {path}",
                        self.tr(&format!("modChanges.manifestOverwrite.{key}"))
                    ));
                }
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
        for item in std::iter::once(offer).chain(conflicts) {
            if let Some(path) = item["manifestPath"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("\n{path}"));
            }
            if !list(&item["recordedPaths"]).is_empty() {
                lines.push(self.tr("modChanges.manifestOverwrite.paths"));
                lines.extend(
                    list(&item["recordedPaths"])
                        .iter()
                        .map(|v| format!("    {}", text(v))),
                );
            }
        }
        lines.join("\n")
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
            for item in conflicts {
                let id = text(&item["fingerprint"]).to_owned();
                let mark = if selected.contains(&id) { "☑" } else { "☐" };
                let label = format!("{mark}  {}", text(&item["manifestPath"]));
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
        if keys.len() == selected.len() && keys.iter().all(|key| selected.contains(*key)) {
            let mut request = self.changes.request.clone();
            if !conflicts.is_empty() {
                request["manifestConflictSelections"] =
                    Value::Array(conflicts.iter().map(|v| v["fingerprint"].clone()).collect());
            }
            if !text(&offer["fingerprint"]).is_empty() {
                request["manifestOverwrite"] = json!({"repositoryId":offer["repositoryId"],"fingerprint":offer["fingerprint"]});
            }
            let summary = format!(
                "{}\n\n{}",
                self.manifest_summary(&offer),
                self.tr("modChanges.manifestOverwrite.recheck")
            );
            actions.push((
                self.tr("modChanges.manifestOverwrite.action"),
                Rc::new(move |ui, _, _| {
                    let request = request.clone();
                    ui.ask(
                        "modChanges.manifestOverwrite.confirm",
                        &summary,
                        move |ui, _, _| {
                            ui.request_again(request.clone());
                        },
                    );
                }),
            ));
        }
        self.choices("modChanges.manifestOverwrite.title", actions);
        self.dialog.as_mut().unwrap().body = body;
    }
}
