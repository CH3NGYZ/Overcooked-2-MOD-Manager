//! A card's selected download mirror may change. Its source path and category
//! always belong to the anchor supplied by the catalog.
use super::*;
use std::collections::HashSet;

const BRANCH_INDENT: f32 = 1.4;
// The same spacing as pl_10: past the heading's padding, chevron and gap.
pub(super) const CARD_INDENT: f32 = 2.5;

fn branch_indent(depth: usize) -> f32 {
    depth.min(4) as f32 * BRANCH_INDENT
}

#[derive(Clone)]
struct Source {
    id: String,
    key: String,
    label: String,
    note: String,
    refreshable: bool,
}

pub(super) struct Group {
    pub key: String,
    pub name: String,
    pub order: usize,
    sources: Vec<Source>,
    targets: Vec<String>,
    flat: bool,
}

impl Group {
    pub fn matches(&self, filter: &str) -> bool {
        self.key == filter || self.sources.iter().any(|source| source.key == filter)
    }

    pub fn matches_search(&self, query: &str) -> bool {
        let path = self.caption().to_lowercase();
        query
            .split_whitespace()
            .all(|word| path.contains(&word.to_lowercase()))
    }

    fn caption(&self) -> String {
        self.sources
            .iter()
            .map(|source| source.label.as_str())
            .chain((!self.flat).then_some(self.name.as_str()))
            .collect::<Vec<_>>()
            .join("  /  ")
    }
}

pub(super) struct Groups<'a> {
    declarations: HashMap<&'a str, (usize, &'a Value)>,
    ranks: HashMap<String, usize>,
    by_key: HashMap<String, usize>,
    counts: HashMap<String, usize>,
    pub entries: Vec<Group>,
    map: bool,
    local: bool,
}

impl<'a> Groups<'a> {
    pub fn new(ui: &'a Manager, map: bool, local: bool) -> Self {
        let declarations = if map {
            &ui.refresh.map_tree.nodes
        } else {
            list(&ui.data("config")["repository_sources"])
        };
        Self {
            declarations: sources::ordered(declarations)
                .into_iter()
                .enumerate()
                .map(|(i, (_, v))| (text(&v["id"]), (i, v)))
                .collect(),
            ranks: HashMap::new(),
            by_key: HashMap::new(),
            counts: HashMap::new(),
            entries: Vec::new(),
            map,
            local,
        }
    }

    fn path(&self, ui: &Manager, item: &Value) -> Vec<Source> {
        let mut path = Vec::new();
        let mut seen = HashSet::new();
        let mut id = text(&item["source_id"]);
        while !id.is_empty() && seen.insert(id) {
            let node = self.declarations.get(id).map_or(&Value::Null, |(_, v)| *v);
            let mut label = ui.localized(node, if self.map { "label" } else { "nickname" });
            if label.is_empty() && path.is_empty() {
                label = ui.localized(item, "source_name");
            }
            if label.is_empty() {
                label = id.into();
            }
            let refreshable = if self.map {
                !node.is_null() && !id.starts_with("dev-")
            } else {
                list(&ui.data("config")["available_sources"])
                    .iter()
                    .any(|v| v == id)
            };
            path.push(Source {
                key: format!("source:{id}"),
                id: id.into(),
                label,
                refreshable,
                note: if node.is_null() && path.is_empty() {
                    ui.localized(item, "source_note")
                } else {
                    ui.localized(node, "note")
                },
            });
            id = text(&node["parent_id"]);
        }
        path.reverse();
        path
    }

    pub fn insert(&mut self, ui: &Manager, item: &Value) -> usize {
        let source = if self.local {
            ""
        } else {
            text(&item["source_id"])
        };
        let category = (self.local && !self.map).then(|| super::local::category(ui, item));
        let flat = !self.local && source.ends_with("-community");
        let raw = if self.local {
            [
                "group",
                "map_group",
                "author",
                "source_name",
                "company",
                "provider",
            ]
            .iter()
            .map(|key| text(&item[*key]))
            .find(|s| !s.trim().is_empty())
            .unwrap_or_default()
        } else if flat {
            ""
        } else {
            text(&item["group"])
        };
        let raw = raw.trim().to_lowercase();
        let key = if let Some((key, _)) = &category {
            key.clone()
        } else if raw.is_empty() {
            format!("{source}::__ungrouped__")
        } else {
            format!("{source}::group:{raw}")
        };
        if let Some(index) = self.by_key.get(&key) {
            return *index;
        }
        let sources = if self.local {
            vec![]
        } else {
            self.path(ui, item)
        };
        let name = if let Some((_, label)) = category {
            label
        } else if self.local {
            ui.group_name(item)
        } else {
            let display = ui.localized(item, "group");
            if display.is_empty() {
                ui.tr("common.other")
            } else {
                display
            }
        };
        let order = if self.local
            && !self.map
            && !matches!(key.as_str(), "__unbound__" | "__ungrouped__")
        {
            0
        } else if source.is_empty() {
            usize::MAX
        } else if let Some((order, _)) = self.declarations.get(source) {
            *order
        } else {
            let next = self.declarations.len() + self.ranks.len();
            *self.ranks.entry(source.into()).or_insert(next)
        };
        let index = self.entries.len();
        self.by_key.insert(key.clone(), index);
        self.entries.push(Group {
            key,
            name,
            sources,
            targets: Vec::new(),
            order,
            flat,
        });
        index
    }

    pub(super) fn add_map_bundles(&mut self, ui: &Manager) -> usize {
        let index = self.entries.len();
        self.entries.push(Group {
            key: plugins::GROUP.into(),
            name: ui.tr("modsLocal.mapBundledDlls"),
            order: usize::MAX,
            sources: vec![],
            targets: vec![],
            flat: false,
        });
        index
    }

    pub fn add_target(&mut self, index: usize, item: &Value) {
        if !self.local
            && item["download_mode"] != "repository_file"
            && !yes(&item["region_alternative"])
        {
            self.entries[index]
                .targets
                .push(text(&item["id"]).to_owned());
        }
    }

    pub fn options(&self) -> Vec<(String, String)> {
        let mut entries = self.entries.iter().collect::<Vec<_>>();
        entries.sort_by_key(|v| v.order);
        let mut leaves = HashMap::new();
        for source in self.entries.iter().flat_map(|g| &g.sources) {
            *leaves.entry(&source.key).or_insert(0) += 1;
        }
        let mut seen = HashSet::new();
        let mut result = vec![];
        for group in entries {
            for source in group.sources.iter().filter(|source| !source.transparent()) {
                if seen.insert(&source.key) {
                    result.push((source.key.clone(), source.label.clone()));
                }
            }
            // A source containing one leaf already filters to exactly that set.
            let leaf = group.sources.last().filter(|source| !source.transparent());
            if !group.flat && leaf.is_none_or(|source| leaves[&source.key] > 1) {
                result.push((group.key.clone(), group.name.clone()));
            }
        }
        result
    }

    pub fn count(&mut self, index: usize) {
        let group = &self.entries[index];
        for key in group
            .sources
            .iter()
            .map(|source| &source.key)
            .chain([&group.key])
        {
            *self.counts.entry(key.clone()).or_default() += 1;
        }
    }

    // Keep a single heading for a folded branch, including its nested sources.
    pub fn folded<'b>(&'b self, ui: &Manager, index: usize) -> Option<&'b str> {
        let closed = ui.prefs.collapsed.get(ui.page.label())?;
        let group = &self.entries[index];
        group
            .sources
            .iter()
            .filter(|source| !source.transparent())
            .map(|source| source.key.as_str())
            .chain((!group.flat).then_some(group.key.as_str()))
            .find(|key| closed.contains(*key))
    }

    pub fn card_indent(&self, ui: &Manager, index: usize) -> Pixels {
        let group = &self.entries[index];
        // Local catch-all buckets keep the same left edge as the page.
        if self.local
            && matches!(
                group.key.as_str(),
                "__unbound__" | "__ungrouped__" | "::__ungrouped__"
            )
        {
            return px(0.);
        }
        let sources = group
            .sources
            .iter()
            .filter(|source| !source.transparent())
            .count();
        // Community cards sit directly below the last visible source heading.
        let heading_depth = if group.flat {
            let Some(depth) = sources.checked_sub(1) else {
                return px(0.);
            };
            depth
        } else {
            sources
        };
        ui.rem_size() * (branch_indent(heading_depth) + CARD_INDENT)
    }

    pub fn headings(
        &self,
        ui: &Manager,
        current: usize,
        previous: Option<usize>,
        filtering: bool,
        cx: &Cx,
    ) -> Vec<Div> {
        let group = &self.entries[current];
        let previous = previous.map(|index| &self.entries[index]);
        let mut headings = vec![];
        let closed = (!filtering).then(|| self.folded(ui, current)).flatten();
        let map = self.map;
        let mut indent = 0;
        for (depth, source) in group.sources.iter().enumerate() {
            if source.transparent() {
                continue;
            }
            let hidden = closed == Some(source.key.as_str());
            if !previous
                .is_some_and(|prev| prev.sources.get(depth).is_some_and(|s| s.id == source.id))
            {
                let refresh = source.refreshable.then(|| {
                    let id = source.id.clone();
                    ui.tool(
                        "refresh-cw",
                        "common.action.refresh",
                        cx,
                        move |ui, _, _| ui.refresh_tree(map, Some(id.clone()), true),
                    )
                    .debug_selector(|| "refresh-source".into())
                });
                headings.push(ui.branch(
                    Branch {
                        key: &source.key,
                        name: &source.label,
                        note: &source.note,
                        count: self.counts[&source.key],
                        indent,
                        source: true,
                        hidden,
                        filtering,
                        refresh,
                    },
                    cx,
                ));
            }
            if hidden {
                return headings;
            }
            indent += 1;
        }
        if !group.flat {
            let refresh = (!group.targets.is_empty()).then(|| {
                let targets = group.targets.clone();
                ui.tool(
                    "refresh-cw",
                    "common.action.refresh",
                    cx,
                    move |ui, _, _| ui.refresh_group(map, targets.clone()),
                )
                .debug_selector(|| "refresh-group".into())
            });
            headings.push(ui.branch(
                Branch {
                    key: &group.key,
                    name: &group.name,
                    note: "",
                    count: self.counts[&group.key],
                    indent,
                    source: false,
                    hidden: closed == Some(group.key.as_str()),
                    filtering,
                    refresh,
                },
                cx,
            ));
        }
        headings
    }
}

impl Source {
    fn transparent(&self) -> bool {
        matches!(
            self.id.as_str(),
            "official-repository-index" | "official-map-index"
        )
    }
}

struct Branch<'a> {
    key: &'a str,
    name: &'a str,
    note: &'a str,
    count: usize,
    indent: usize,
    source: bool,
    hidden: bool,
    filtering: bool,
    refresh: Option<Stateful<Div>>,
}

impl Manager {
    fn branch(&self, branch: Branch<'_>, cx: &Cx) -> Div {
        let p = self.palette();
        let Branch {
            key,
            name,
            note,
            count,
            indent,
            source,
            hidden,
            filtering,
            refresh,
        } = branch;
        let label = self.tr(name);
        let title = label.clone();
        let heading = div()
            .min_w_0()
            .font_weight(FontWeight::SEMIBOLD)
            .truncate()
            .when(!source, |name| name.text_sm().text_color(rgb(p.accent)))
            .child(label);
        #[cfg(all(test, feature = "visual-check", debug_assertions))]
        let heading = heading.debug_selector(|| format!("directory-label-{key}"));
        let mut row = self
            .row()
            .gap_2()
            .w_full()
            .flex_nowrap()
            .rounded_lg()
            .px_3()
            .min_h_8()
            .py_1()
            .when(source, |r| {
                r.min_h_11()
                    .border_1()
                    .border_color(rgb(p.line))
                    .bg(rgb(p.rail))
            })
            .when(!filtering, |r| {
                r.child(glyph(
                    if hidden {
                        "chevron-right"
                    } else {
                        "chevron-down"
                    },
                    p.muted,
                ))
            })
            .child(heading)
            .child(self.badge(&count.to_string(), p.muted));
        if !note.trim().is_empty() {
            let full = note.to_owned();
            row = row.child(
                self.sub(note)
                    .id(SharedString::from(format!("note:{key}")))
                    .text_xs()
                    .min_w_0()
                    .truncate()
                    .tooltip(move |w, c| {
                        gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(w, c)
                    }),
            );
        }
        row = row.child(div().flex_1()).children(refresh);
        let wrapper = div().w_full().pl(rems(branch_indent(indent)));
        if filtering {
            // Search and filters force matching sections open temporarily.
            return wrapper.child(row);
        }
        let key = key.to_owned();
        let selector = format!("directory-{key}");
        wrapper.child(
            self.interactive_row(row, &title, cx, move |ui, _, _| {
                let set = ui
                    .prefs
                    .collapsed
                    .entry(ui.page.label().into())
                    .or_default();
                if !set.remove(&key) {
                    set.insert(key.clone());
                }
                ui.save_prefs();
            })
            .aria_expanded(!hidden)
            .debug_selector(move || selector),
        )
    }
}

#[cfg(all(test, feature = "visual-check"))]
mod tests {
    use super::{Groups, json};
    use crate::manager::interaction_tests::Desktop;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn source_identity_and_declared_order_survive_translations_and_repeated_labels(
        cx: &mut TestAppContext,
    ) {
        let desktop = Desktop::new(cx);
        desktop.boot(cx);
        desktop.update(cx,|ui,_,_|{
            ui.data.insert("config",json!({"repository_sources":[
                {"id":"root", "nickname":"Base"},
                {"id":"second", "parent_id":"root", "nickname":"Second"},
                {"id":"first", "nickname":"First"}
            ]}));
            let a=json!({"source_id":"first","group":"Common","group_i18n":{"en":"Tools","ja":"道具"}});
            let b=json!({"source_id":"second","group":"Common"});
            let mut groups=Groups::new(ui,false,false);
            let first=groups.insert(ui,&a);
            let other=groups.insert(ui,&b);
            assert_ne!(first,other);
            assert_eq!(groups.insert(ui,&json!({"source_id":"first","group":"  common "})),first);
            assert!(groups.entries[other].matches("source:root"));
            assert!(groups.entries[other].order < groups.entries[first].order);
            assert_eq!(groups.entries[first].name,"Tools");
            let key=groups.entries[first].key.clone();
            ui.prefs.locale="ja".into();
            let mut translated=Groups::new(ui,false,false);
            let index=translated.insert(ui,&a);
            assert_eq!(translated.entries[index].key,key);
            assert_eq!(translated.entries[index].name,"道具");
        });
    }

    #[gpui_kit::test]
    fn a_cyclic_parent_chain_cannot_block_browsing_or_trigger_another_tree_fetch(
        cx: &mut TestAppContext,
    ) {
        let desktop = Desktop::new(cx);
        desktop.boot(cx);
        while desktop.requests.try_recv().is_ok() {}
        desktop.update(cx, |ui, _, _| {
            ui.refresh.map_tree.nodes = vec![
                json!({"id":"a","parent_id":"b"}),
                json!({"id":"b","parent_id":"a"}),
            ];
            let mut groups = Groups::new(ui, true, false);
            let item = json!({"id":"map","source_id":"a"});
            let index = groups.insert(ui, &item);
            assert_eq!(groups.entries[index].sources.len(), 2);
            groups.add_target(index, &item);
            groups.add_target(index, &item);
            ui.refresh_group(true, groups.entries[index].targets.clone());
        });
        let request = desktop.request("refresh_map_releases");
        assert_eq!(request.args["map_id"], "map");
        assert_eq!(request.args["force"], true);
        assert!(desktop.requests.try_recv().is_err());
    }
}
