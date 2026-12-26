use super::*;
use regex::Regex;

fn asset_rule(release: &Value) -> Option<Regex> {
    let mut template = text(&release["metadata"]["asset"]).trim().to_owned();
    if template.is_empty() {
        template = format!("{}_v{PLACEHOLDER}.zip", text(&release["tag"]).trim());
    }
    if !template.contains(PLACEHOLDER) {
        return None;
    }
    let anchored = template
        .split(PLACEHOLDER)
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join("([0-9][0-9A-Za-z._+-]*)");
    Regex::new(&format!("^{anchored}$")).ok()
}

fn numeric_parts(version: &str) -> Vec<u64> {
    version
        .split(|ch: char| !ch.is_ascii_digit())
        .filter_map(|s| s.parse().ok())
        .collect()
}

// The persisted sequence runs oldest to newest. Only releases backed by an
// existing asset participate, and new attachments follow the saved sequence.
pub(super) fn rows(release: &Value) -> Vec<Value> {
    let Some(rule) = asset_rule(release) else {
        return vec![];
    };
    let mut versions = std::collections::BTreeSet::new();
    let mut remaining = list(&release["assets"])
        .iter()
        .filter_map(|asset| {
            let version = rule.captures(text(&asset["name"]).trim())?.get(1)?.as_str();
            versions.insert(version).then_some(version)
        })
        .collect::<Vec<_>>();
    let mut rows = vec![];
    for row in list(&release["metadata"]["asset_versions"]) {
        let version = text(&row["mapset_version"]).trim();
        if versions.remove(version) {
            rows.push(row.clone());
        }
    }
    remaining.retain(|v| versions.contains(v));
    remaining.sort_by_cached_key(|v| numeric_parts(v));
    rows.extend(
        remaining
            .into_iter()
            .map(|version| json!({"mapset_version":version,"info_version":""})),
    );
    rows
}

#[derive(Clone)]
struct VersionDrag {
    index: usize,
    label: String,
}

impl Render for VersionDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded_md()
            .bg(rgb(0x273341))
            .text_color(rgb(0xffffff))
            .px_3()
            .py_2()
            .child(self.label.clone())
    }
}

fn reorder(rows: &mut Vec<Value>, from: usize, to: usize) -> bool {
    if from == to || from >= rows.len() || to >= rows.len() {
        return false;
    }
    let row = rows.remove(from);
    rows.insert(to, row);
    true
}

impl Manager {
    fn move_version(&mut self, from: usize, to: usize) {
        if let Some(draft) = &mut self.publish.draft
            && let Some(rows) = draft.request["metadata"]["asset_versions"].as_array_mut()
            && reorder(rows, from, to)
        {
            draft.dirty = true;
        }
    }

    pub(super) fn version_editor(&self, metadata: &Value, active: Option<&Value>, cx: &Cx) -> Div {
        let rows = list(&metadata["asset_versions"]);
        let mut view = self
            .column()
            .child(self.heading("mapPublish.versionMapTitle"))
            .child(self.sub("mapPublish.versionOrderHint"));
        if rows.is_empty() {
            view = view.child(self.sub("mapPublish.versionMapEmpty"));
        }
        for (index, row) in rows.iter().enumerate().rev() {
            let version = text(&row["mapset_version"]).to_owned();
            let label = format!(
                "{}   {}    ·    {}   {}",
                self.tr("mapPublish.versionMapMapset"),
                version,
                self.tr("mapPublish.versionMapInfo"),
                text(&row["info_version"])
            );
            let drag = VersionDrag {
                index,
                label: version.clone(),
            };
            let mut actions = self.row();
            if index + 1 < rows.len() {
                actions = actions
                    .child(self.button("↑", cx, move |ui, _, _| ui.move_version(index, index + 1)));
            } else {
                actions = actions.child(
                    self.sub("mapPublish.versionMapLatest")
                        .text_color(rgb(self.palette().accent)),
                );
            }
            if index > 0 {
                actions = actions
                    .child(self.button("↓", cx, move |ui, _, _| ui.move_version(index, index - 1)));
            }
            let asset = version.clone();
            if active.is_none() {
                actions = actions.child(self.button(
                    "mapPublish.assetRelations",
                    cx,
                    move |ui, _, _| ui.edit_asset_rules(asset.clone()),
                ));
            }
            let mut card = self.card().child(
                self.row()
                    .justify_between()
                    .child(
                        div()
                            .id(("drag-version", index))
                            .cursor_move()
                            .child(label)
                            .on_drag(drag, |value, _, _, c| c.new(|_| value.clone())),
                    )
                    .child(actions),
            );
            if let Some(entry) = active.filter(|v| super::relations::exact(v, &version)) {
                card = card.child(self.relation_editor(entry, Some(version), cx));
            }
            view = view.child(card.id(("asset-version", index)).on_drop(cx.listener(
                move |ui, value: &VersionDrag, _, c| {
                    ui.move_version(value.index, index);
                    c.notify();
                },
            )));
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::{PLACEHOLDER, json, reorder, rows};

    #[test]
    fn ordering_reconciles_only_matching_assets_and_drag_moves_whole_rows() {
        let release = json!({
            "tag":"Kitchen","metadata":{"asset":format!("Kitchen (v{PLACEHOLDER}).zip"),
                "asset_versions":[{"mapset_version":"gone"},{"mapset_version":"1.2-fix","info_version":"1.2"}]},
            "assets":[{"name":"Kitchen (v10).zip"},{"name":"Other (v3).zip"},{"name":"Kitchen (v2).zip"},{"name":"Kitchen (v1.2-fix).zip"}]
        });
        let mut rows = rows(&release);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["mapset_version"], "1.2-fix");
        assert_eq!(rows[1]["mapset_version"], "2");
        assert!(reorder(&mut rows, 0, 2));
        assert_eq!(rows[2]["info_version"], "1.2");
        assert!(!reorder(&mut rows, 12, 0));
    }
}
