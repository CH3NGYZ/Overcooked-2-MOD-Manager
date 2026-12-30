use super::*;

pub(super) struct Resources {
    pub(super) title: String,
    pub(super) rows: Vec<ResourceRow>,
}

pub(super) struct ResourceRow {
    pub(super) action: String,
    pub(super) from: String,
    pub(super) path: String,
    pub(super) facts: Vec<(String, String)>,
}

// The new write-review wire fields always use relative game paths. Legacy
// diagnostics and journal evidence may still arrive as absolute display paths.
pub(in crate::manager::changes) fn relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains([':', '\0', '\r', '\n'])
        && !path
            .split(['/', '\\'])
            .any(|part| matches!(part, "" | "." | ".."))
}

pub(super) fn key(path: &str) -> String {
    let path = path.replace('\\', "/");
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path
    }
}

fn detail_path(ui: &Manager, path: &str) -> Option<String> {
    if relative(path) {
        return Some(path.into());
    }
    if path.contains(['\0', '\r', '\n']) || !std::path::Path::new(path).is_absolute() {
        return None;
    }
    let path = display_path(path).replace('\\', "/");
    for root in [text(&ui.data("game")["path"]), text(ui.data("get_manager_data_directory"))] {
        if !std::path::Path::new(root).is_absolute() {
            continue;
        }
        let root = display_path(root).replace('\\', "/");
        let mut components = path.split('/');
        if root.trim_end_matches('/').split('/').all(|prefix| {
            components.next().is_some_and(|component| key(component) == key(prefix))
        }) {
            let relative_path = components.collect::<Vec<_>>().join("/");
            if relative(&relative_path) {
                return Some(relative_path);
            }
        }
    }
    // Old recovery records can refer to files outside the configured roots.
    // Keep them inspectable only on explicit disclosure; never use them to
    // manufacture a write or an overwrite approval.
    Some(path)
}

impl Resources {
    pub(super) fn new(
        plan: &Value,
        ui: &Manager,
        overwrite: bool,
        extra: &[(String, &str)],
    ) -> Self {
        let mut rows = Vec::new();
        let mut targets = HashMap::new();
        let mut changes = HashSet::new();
        for file in list(&plan["file_changes"]) {
            let path = field(file, "path");
            let from = field(file, "from_path");
            let kind = field(file, "kind");
            if !relative(path) || !from.is_empty() && !relative(from) {
                continue;
            }
            let target = key(path);
            if changes.insert((target.clone(), kind, key(from))) {
                targets.entry(target).or_insert(rows.len());
                rows.push(ResourceRow {
                    action: ui.change_term("fileChanges", kind),
                    from: from.into(),
                    path: path.into(),
                    facts: vec![],
                });
            }
        }
        let mut add_detail = |path: &str, action: &str, fact: Option<(&str, &str)>| {
            let Some(path) = detail_path(ui, path) else { return; };
            let index = *targets.entry(key(&path)).or_insert_with(|| {
                let index = rows.len();
                rows.push(ResourceRow {
                    action: ui.tr(action),
                    from: String::new(),
                    path,
                    facts: vec![],
                });
                index
            });
            if let Some((label, value)) = fact {
                let fact = (ui.tr(label), value.to_owned());
                if !(fact.0 == rows[index].action && fact.1.is_empty())
                    && !rows[index].facts.contains(&fact)
                {
                    rows[index].facts.push(fact);
                }
            }
        };
        if overwrite {
            for path in list(&plan["overwrite_approval"]["paths"]).iter().map(text) {
                add_detail(path, "modChanges.fileChanges.replaced", None);
            }
        }
        for file in list(&plan["untracked_overwrites"]) {
            let backup = field(file, "backup_path");
            add_detail(
                field(file, "path"),
                "modChanges.fileChanges.replaced",
                if relative(backup) {
                    Some(("modChanges.overwrite.backupLocation", backup))
                } else if yes(&file["unverified_source"]) {
                    Some(("modChanges.overwrite.unverifiedSource", ""))
                } else {
                    None
                },
            );
        }
        for file in list(&plan["file_conflict_removals"]) {
            add_detail(field(file, "path"), "modChanges.fileChanges.removed", None);
        }
        for conflict in list(&plan["recovery_conflicts"]) {
            for path in list(&conflict["paths"]).iter().map(text) {
                add_detail(
                    path,
                    "modChanges.transactionRecovery.conflictTitle",
                    Some((
                        "modChanges.transactionRecovery.conflictTitle",
                        field(conflict, "transaction_id"),
                    )),
                );
            }
        }
        for (action, path) in extra {
            add_detail(path, action, Some((action, "")));
        }
        let title = ui
            .tr("modChanges.review.resourcesCount")
            .replace("{count}", &rows.len().to_string());
        Self { title, rows }
    }
}
