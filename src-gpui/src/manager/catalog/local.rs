//! Search and status filters operate on individual DLLs. Package actions must
//! always include the full membership, including hidden dependencies.
use super::*;
use std::collections::{HashMap, HashSet};

pub(in crate::manager) struct Package<'a> {
    pub(super) key: String,
    pub members: Vec<&'a Value>,
}

pub(in crate::manager) fn packages(items: &[Value]) -> Vec<Package<'_>> {
    let by_path = items
        .iter()
        .map(|item| (text(&item["dll_file"]), item))
        .collect::<HashMap<_, _>>();
    let mut anchors = HashSet::new();
    let mut positions = HashMap::new();
    let mut packages: Vec<Package> = vec![];
    for item in items {
        let core = item["bundled_with_dll"]
            .as_str()
            .filter(|_| text(&item["package_id"]).is_empty())
            .and_then(|dll| by_path.get(dll).copied())
            .filter(|core| {
                text(&core["bundled_with_dll"]).is_empty() && core["dll_file"] != item["dll_file"]
            });
        if let Some(core) = core {
            anchors.insert(text(&core["dll_file"]));
        }
        let owner = core.unwrap_or(item);
        let key = match text(&owner["package_id"]) {
            "" => format!("dll:{}", text(&owner["dll_file"])),
            id => format!("pkg:{id}"),
        };
        let index = *positions.entry(key.clone()).or_insert_with(|| {
            packages.push(Package {
                key,
                members: vec![],
            });
            packages.len() - 1
        });
        packages[index].members.push(item);
    }
    for package in &mut packages {
        package.members.sort_by_key(|item| {
            (
                !anchors.contains(text(&item["dll_file"])),
                yes(&item["is_dependency"]),
                yes(&item["release_companion"]),
            )
        });
    }
    packages
}

/// Prefer install-time names so a renamed or offline repository does not
/// strand an installed package in a different category.
pub(super) fn category(ui: &Manager, item: &Value) -> (String, String) {
    let repo = ui.mod_repository(item, false);
    if repo.is_none() && yes(&item["manual_install"]) {
        return ("__local_install__".into(), ui.tr("tools.localInstall"));
    }
    let snapshot = item["group_i18n"]
        .as_object()
        .is_some_and(|t| !t.is_empty());
    let source = if snapshot {
        item
    } else if let Some(repo) = repo {
        repo
    } else {
        return ("__unbound__".into(), ui.tr("modsLocal.unbound"));
    };
    let label = ui.localized(source, "group");
    let canonical = [
        text(&source["group_i18n"]["zh-CN"]),
        text(&source["group"]),
        &label,
    ]
    .into_iter()
    .find(|v| !v.trim().is_empty())
    .unwrap_or_default()
    .trim();
    if canonical.is_empty() {
        ("__ungrouped__".into(), ui.tr("dialogs.ungrouped"))
    } else {
        (format!("group:{}", canonical.to_lowercase()), label)
    }
}

impl<'a> Package<'a> {
    pub(super) fn representative(&self) -> &'a Value {
        self.members
            .iter()
            .copied()
            .find(|v| !yes(&v["is_dependency"]) && !text(&v["repository_id"]).is_empty())
            .unwrap_or(self.members[0])
    }

    fn version(&self, compare: crate::ReleaseOrder) -> &'a str {
        let mut tags = HashSet::new();
        let mut plugins = vec![];
        for member in &self.members {
            if !text(&member["bundled_with_dll"]).is_empty() {
                continue;
            }
            let tag = text(&member["repository_binding"]["tag"]).trim();
            if !tag.is_empty() {
                tags.insert(tag);
            }
            if !yes(&member["is_dependency"]) {
                plugins.push(*member);
            }
        }
        let tag = if tags.len() == 1 {
            *tags.iter().next().unwrap()
        } else {
            ""
        };
        for kind in ["guid", "metadata", ""] {
            let matching = plugins
                .iter()
                .filter(|v| {
                    if kind.is_empty() {
                        tags.is_empty()
                    } else {
                        v["repository_identity_match"] == kind
                    }
                })
                .collect::<Vec<_>>();
            if matching.is_empty() {
                continue;
            }
            if let [core] = matching.as_slice() {
                let actual = text(&core["version"]).trim();
                if !actual.is_empty()
                    && (tag.is_empty() || compare(tag, actual) != Some(std::cmp::Ordering::Equal))
                {
                    return actual;
                }
            }
            break;
        }
        tag
    }

    pub(super) fn visible(
        &self,
        ui: &Manager,
        group: &groups::Group,
        query: &str,
        counts: &mut filters::Counts,
    ) -> Vec<&'a Value> {
        let hide = yes(&ui.data("config")["hide_unidentified_mods"]);
        let group_matched = group.matches_search(query);
        let mut statuses = BTreeSet::new();
        let mut visible = vec![];
        for &item in &self.members {
            if hide && yes(&item["is_dependency"]) {
                continue;
            }
            let tags = ui.local_filters(item, false);
            if (ui.filter.is_empty() || tags.contains(ui.filter.as_str()))
                && (ui.catalog_scope.is_empty() || group.matches(&ui.catalog_scope))
                && (group_matched || matches_query(item, query))
            {
                visible.push(item);
            }
            statuses.extend(tags);
        }
        if !statuses.is_empty() {
            counts.add(statuses);
        }
        visible
    }

    pub(super) fn render(&self, ui: &Manager, visible: &[&Value], cx: &Cx) -> Div {
        if self.members.len() == 1 {
            return ui.catalog_card(visible[0], true, false, None, cx);
        }
        let opened = ui.card_open(&self.key, None);
        let enabled = self.members.iter().filter(|v| yes(&v["enabled"])).count();
        let all = enabled == self.members.len();
        let paths = self
            .members
            .iter()
            .map(|v| text(&v["dll_file"]).to_owned())
            .collect::<Vec<_>>();
        let main = self.representative();
        let mut name = ui.localized(main, "package_name");
        if name.is_empty() {
            name = ui.title(main);
        }
        let key = self.key.clone();
        let mut header = ui
            .row()
            .child(ui.toggle_control(
                all,
                enabled > 0 && !all,
                "modsLocal.packageSwitchHint",
                cx,
                move |ui, _, _| {
                    ui.toggle_package(paths.clone(), !all);
                },
            ))
            .child(ui.item_title(&name, self.version(ui.release_order), opened))
            .child(ui.sub(&format!("{enabled} / {}", self.members.len())));
        if let Some(repair) = self
            .members
            .iter()
            .find_map(|item| ui.repair_button(item, false, cx))
        {
            header = header.child(repair);
        } else if let Some(status) = self
            .members
            .iter()
            .find_map(|item| ui.relation_label(item, false))
        {
            header = header.child(ui.sub(status).text_xs());
        }
        if let Some(repo) = self
            .members
            .iter()
            .filter(|v| ui.has_update(v, true, false))
            .find_map(|v| ui.repository(ui.target_repository(v, false), false))
            .cloned()
        {
            header = header.child(ui.tool(
                "download",
                "common.action.update",
                cx,
                move |ui, _, _| ui.releases(repo.clone(), false, None),
            ));
        }
        if !text(&main["package_id"]).is_empty()
            && self
                .members
                .iter()
                .all(|v| v["package_id"] == main["package_id"])
        {
            let path = text(&main["dll_file"]).to_owned();
            let body = ui.removal_message(
                &name,
                &self
                    .members
                    .iter()
                    .map(|m| text(&m["dll_file"]))
                    .collect::<Vec<_>>()
                    .join("\n"),
                false,
            );
            header =
                header.child(
                    ui.tool("trash", "modsLocal.deletePackage", cx, move |ui, _, _| {
                        if !ui.changing() {
                            let path = path.clone();
                            ui.ask("modsLocal.deletePackage", &body, move |ui, _, _| {
                                ui.remove_mod(path.clone(), false, false)
                            });
                        }
                    }),
                );
        }
        let header = ui
            .interactive_row(
                header.px_3().py_2().w_full().min_h_12(),
                &name,
                cx,
                move |ui, w, c| {
                    ui.toggle_card_from_header(&key, None, true, w, c);
                },
            )
            .aria_expanded(opened)
            .debug_selector(|| "package-row".into());
        let mut card = ui.card().p_0().gap_0().overflow_hidden().child(header);
        if opened {
            let mut children = ui
                .column()
                .gap_2()
                .pl(rems(groups::CARD_INDENT))
                .pr_3()
                .pb_3();
            for item in visible {
                children = children.child(ui.catalog_card(item, true, false, Some(&self.key), cx));
            }
            card = card.child(ui.card_body(&self.key, children));
        }
        ui.reveal_card(card, &self.key, opened)
    }
}

#[cfg(test)]
mod tests {
    use super::{json, packages};

    #[test]
    fn hidden_dependencies_stay_with_the_package_and_only_explicit_links_join_members() {
        let items = [
            json!({"dll_file":"helper.dll","bundled_with_dll":"core.dll","is_dependency":true}),
            json!({"dll_file":"core.dll","package_id":"kit","repository_identity_match":"guid",
                "version":"1.2","repository_binding":{"tag":"1.3"}}),
            json!({"dll_file":"partner.dll","package_id":"kit"}),
            json!({"dll_file":"other.dll","bundled_with_dll":"helper.dll"}),
            json!({"dll_file":"a.dll","bundled_with_dll":"b.dll"}),
            json!({"dll_file":"b.dll","bundled_with_dll":"a.dll"}),
        ];
        let groups = packages(&items);
        assert_eq!(groups.len(), 4);
        assert_eq!(groups[0].members.len(), 3);
        assert_eq!(groups[0].representative()["dll_file"], "core.dll");
        assert_eq!(groups[0].version(|a, b| Some(a.cmp(b))), "1.2");
    }
}
