//! A source group has one stable position but can expose several download
//! providers. Keep the directory anchor independent from the preferred release.
use super::*;
use regex::Regex;
use std::{cell::RefCell, collections::HashSet};

#[derive(Default)]
pub(crate) struct Index {
    groups: Vec<Group>,
    by_id: HashMap<String, usize>,
    positions: HashMap<String, (bool, usize)>,
    release_tags: HashMap<String, String>,
    notes: RefCell<HashMap<String, (String, SharedString)>>,
}

#[derive(Default)]
pub(crate) struct Group {
    pub anchor: String,
    pub preferred: String,
    pub members: Vec<String>,
    pub time: (u8, i64),
}

type Triple = [String; 3];

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Explicit(String),
    Legacy(Triple),
    Single(String),
}

fn triple(map: &Value) -> Triple {
    ["author", "level_set_name", "level_set_name_zh"]
        .map(|field| text(&map[field]).trim().to_ascii_lowercase())
}

// A shared spelling alone is not evidence that an old entry without a mapid
// belongs to a new source. Require an unambiguous, complete identity.
fn map_keys(maps: &[Value]) -> HashMap<String, Key> {
    let mut identities: HashMap<String, Triple> = HashMap::new();
    let mut conflicts = HashSet::new();
    let mut declared: HashMap<Triple, BTreeSet<String>> = HashMap::new();
    let mut records = vec![];
    for map in maps.iter().filter(|m| m["enabled"] != false) {
        let parts = triple(map);
        let complete = parts.iter().all(|part| !part.is_empty());
        let id = text(&map["mapid"]).trim().to_ascii_lowercase();
        if !id.is_empty() {
            let previous = identities.entry(id.clone()).or_default();
            for (old, part) in previous.iter_mut().zip(&parts) {
                if part.is_empty() {
                    continue;
                }
                if !old.is_empty() && old != part {
                    conflicts.insert(id.clone());
                }
                old.clone_from(part);
            }
            if complete {
                declared
                    .entry(parts.clone())
                    .or_default()
                    .insert(id.clone());
            }
        }
        records.push((text(&map["id"]).to_owned(), id, complete.then_some(parts)));
    }
    let mut keys = HashMap::new();
    for (source, id, parts) in records {
        let mut key = Key::Single(source.clone());
        if !id.is_empty() {
            if !conflicts.contains(&id) {
                key = Key::Explicit(id);
            }
        } else if let Some(parts) = parts {
            match declared.get(&parts) {
                None => key = Key::Legacy(parts),
                Some(ids) if ids.len() == 1 => {
                    let id = ids.first().unwrap();
                    if !conflicts.contains(id) {
                        key = Key::Explicit(id.clone());
                    }
                }
                _ => {}
            }
        }
        keys.insert(source, key);
    }
    keys
}

enum Rule {
    Exact(String),
    Pattern(Regex),
}

fn asset_rules(repo: &Value) -> Vec<Rule> {
    list(&repo["asset_rules"])
        .iter()
        .filter_map(|rule| {
            let value = text(&rule["value"]);
            let pattern = match text(&rule["type"]) {
                "exact" => return Some(Rule::Exact(value.into())),
                "glob" => format!(
                    "^{}$",
                    regex::escape(value)
                        .replace(r"\*", ".*")
                        .replace(r"\?", ".")
                ),
                "regex" => value.into(),
                _ => return None,
            };
            regex::RegexBuilder::new(&pattern)
                .case_insensitive(true)
                .build()
                .ok()
                .map(Rule::Pattern)
        })
        .collect()
}

fn downloadable(asset: &Value) -> bool {
    !text(&asset["name"]).trim().is_empty() && !text(&asset["download_url"]).trim().is_empty()
}

fn matches_rules(asset: &Value, rules: &[Rule]) -> bool {
    let name = text(&asset["name"]);
    downloadable(asset)
        && rules.iter().any(|rule| match rule {
            Rule::Exact(value) => value.eq_ignore_ascii_case(name),
            Rule::Pattern(regex) => regex.is_match(name),
        })
}

fn matched<'a>(release: &'a Value, rules: &[Rule]) -> Option<&'a Value> {
    list(&release["assets"])
        .iter()
        .find(|asset| matches_rules(asset, rules))
}

/// A shared map release already represents one synthesized ZIP. For other
/// maps the release itself can supply candidates when no rule matched.
pub(super) fn available_assets<'a>(repo: &Value, release: &'a Value, map: bool) -> Vec<&'a Value> {
    let assets = list(&release["assets"]);
    if map && yes(&repo["shared_release_notes"]) {
        return assets
            .first()
            .filter(|file| downloadable(file))
            .into_iter()
            .collect();
    }
    let rules = asset_rules(repo);
    let matching = assets
        .iter()
        .filter(|asset| matches_rules(asset, &rules))
        .collect::<Vec<_>>();
    if map && matching.is_empty() {
        assets.iter().filter(|file| downloadable(file)).collect()
    } else {
        matching
    }
}

fn timestamp(value: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text(value))
        .ok()
        .map(|date| date.timestamp_millis())
}

#[derive(Default)]
struct Summary {
    version: String,
    time: (u8, i64),
    label: String,
    provider: u8,
    community: bool,
}

fn summary(item: &Value, map: bool, compare: crate::ReleaseOrder) -> Summary {
    let mut view = Summary {
        provider: match text(&item["provider"]) {
            "gitcode" => 0,
            "gitee" => 1,
            _ => 2,
        },
        community: text(&item["source_id"]).ends_with("-community"),
        ..Default::default()
    };
    let releases = list(&item["cached_releases"]);
    let mut candidates = vec![];
    if map {
        let release = item
            .get("latest_release")
            .filter(|v| v.is_object())
            .or_else(|| {
                releases
                    .iter()
                    .find(|v| v["tag_name"] == item["latest_tag"])
            });
        view.time = if let Some(time) = item["latest_package_uploaded_at"].as_i64() {
            (2, time)
        } else {
            (
                1,
                release
                    .and_then(|r| timestamp(&r["tag_created_at"]))
                    .unwrap_or_default(),
            )
        };
        view.label = text(&item["latest_tag"]).into();
        candidates.push(text(&item["latest_tag"]));
        if let Some(row) = list(&item["asset_versions"]).last() {
            candidates.push(text(&row["mapset_version"]));
        }
    } else if item["download_mode"] != "repository_file" {
        let rules = asset_rules(item);
        let chosen = if let Some(pin) = item["pinned_version"].as_str() {
            releases
                .iter()
                .find(|r| r["tag_name"] == pin)
                .or_else(|| releases.iter().find(|r| r["version"] == pin))
        } else {
            releases
                .iter()
                .find(|r| matched(r, &rules).is_some())
                .or_else(|| releases.first())
        };
        if let Some(release) = chosen {
            let time = matched(release, &rules)
                .and_then(|asset| timestamp(&asset["created_at"]))
                .or_else(|| {
                    [
                        "tag_created_at",
                        "release_published_at",
                        "release_created_at",
                    ]
                    .into_iter()
                    .find_map(|field| timestamp(&release[field]))
                });
            view.time = (1, time.unwrap_or_default());
            view.label = text(&release["tag_name"]).into();
            candidates.extend([text(&release["tag_name"]), text(&release["version"])]);
        }
    }
    view.version = candidates
        .into_iter()
        .find(|v| compare(v, v).is_some())
        .unwrap_or_default()
        .into();
    view
}

impl Index {
    pub fn group(&self, id: &str) -> Option<&Group> {
        self.by_id.get(id).map(|idx| &self.groups[*idx])
    }

    fn build(items: &[Value], config: &Value, map: bool, compare: crate::ReleaseOrder) -> Self {
        let mut keys = if map { map_keys(items) } else { HashMap::new() };
        if !map {
            for repo in items {
                let id = text(&repo["id"]);
                let members = list(&config["alternatives"][id])
                    .iter()
                    .map(text)
                    .chain(std::iter::once(id));
                let Some(first) = members.clone().min() else {
                    continue;
                };
                for member in members {
                    keys.insert(member.to_string(), Key::Explicit(first.into()));
                }
            }
        }
        let mut index = Self::default();
        let mut buckets = HashMap::<Key, usize>::new();
        let mut ranks = HashMap::new();
        for (regional, sources) in [
            (false, items),
            (
                true,
                if map {
                    &[]
                } else {
                    list(&config["regional_repositories"])
                },
            ),
        ] {
            for (position, item) in sources.iter().enumerate() {
                let id = text(&item["id"]);
                if id.is_empty() || item["enabled"] == false {
                    continue;
                }
                let Some(key) = keys.remove(id) else {
                    continue;
                };
                let i = *buckets.entry(key).or_insert_with(|| {
                    index.groups.push(Group::default());
                    index.groups.len() - 1
                });
                let group = &mut index.groups[i];
                if group.anchor.is_empty() && !regional && !yes(&item["region_alternative"]) {
                    group.anchor = id.into();
                }
                let info = summary(item, map, compare);
                group.time = group.time.max(info.time);
                group.members.push(id.to_owned());
                index.positions.insert(id.into(), (regional, position));
                index.release_tags.insert(id.into(), info.label.clone());
                ranks.insert(id, info);
                index.by_id.insert(id.to_string(), i);
            }
        }
        for group in &mut index.groups {
            group.members.sort_by(|a, b| {
                let (a, b) = (&ranks[a.as_str()], &ranks[b.as_str()]);
                a.version
                    .is_empty()
                    .cmp(&b.version.is_empty())
                    .then_with(|| {
                        compare(&b.version, &a.version).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.provider.cmp(&b.provider))
                    .then_with(|| a.community.cmp(&b.community))
            });
            group.preferred = group
                .members
                .first()
                .filter(|id| !ranks[id.as_str()].version.is_empty())
                .unwrap_or(&group.anchor)
                .clone();
        }
        index
    }
}

impl Manager {
    pub(super) fn card_note(&self, item: &Value, map: bool) -> SharedString {
        // Parse only visible cards, once per catalog snapshot and language.
        let id = row_key(item);
        let locale = &self.prefs.locale;
        let mut notes = self.online[usize::from(map)].notes.borrow_mut();
        if let Some((language, note)) = notes.get(id)
            && language == locale
        {
            return note.clone();
        }
        let mut note = String::new();
        if map
            && yes(&item["release_derived"])
            && let Some(body) = item["latest_release"]["body"].as_str()
        {
            note = documents::summary(documents::section(body, locale, true));
        }
        if note.is_empty() {
            note = documents::summary(&self.localized(item, "note"));
        }
        if note.is_empty() {
            note = if map {
                self.tr("levelSet.mapNoNote")
            } else {
                text(&item["repository"]).into()
            };
        }
        let note = SharedString::from(note);
        notes.insert(id.into(), (locale.clone(), note.clone()));
        note
    }

    pub(super) fn by_time(&self, map: bool) -> bool {
        match self.prefs.sort_modes[usize::from(map)].as_str() {
            "time" => true,
            "name" => false,
            _ => map,
        }
    }

    pub(super) fn choose_source(
        &mut self,
        anchor: &str,
        members: &[String],
        map: bool,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        let selected = self.selected_sources[usize::from(map)]
            .get(anchor)
            .or_else(|| self.group(anchor, map).map(|group| &group.preferred));
        let selected = members
            .iter()
            .filter(|id| self.repository(id, map).is_some())
            .position(|id| Some(id) == selected);
        let actions = members
            .iter()
            .filter_map(|id| {
                let repo = self.repository(id, map)?;
                let label = format!(
                    "{}   {}/{}   {}   {}",
                    text(&repo["provider"]),
                    text(&repo["username"]),
                    text(&repo["repository"]),
                    text(&repo["region"]),
                    text(&repo["latest_tag"])
                );
                let id = id.to_owned();
                let anchor = anchor.to_owned();
                Some((
                    label,
                    Rc::new(move |ui: &mut Manager, _: &mut Window, _: &mut Cx| {
                        ui.selected_sources[usize::from(map)].insert(anchor.clone(), id.clone());
                        if ui.expanded.is_some() {
                            ui.expand_package(Some(id.clone()));
                        }
                    }) as Handler,
                ))
            })
            .collect();
        self.dropdown("mapVersion.switchSource", actions, selected, window, cx);
    }

    pub(in crate::manager) fn read_repository(&mut self, id: &str) {
        self.cancel_readme();
        let ticket = format!("native-{}", self.next + 1);
        self.readme = Some(ticket.clone());
        self.info("README", &self.tr("readme.loading"));
        self.call_result(
            "get_repository_readme",
            json!({"repository_id":id,"request_id":ticket}),
            move |ui, result, _, _| {
                if ui.readme.as_ref() != Some(&ticket) {
                    return;
                }
                ui.readme = None;
                match result {
                    Err(error) => ui.info("README", &ui.tr(&error)),
                    Ok(value) => {
                        let url = text(&value["url"]).to_owned();
                        let label = ui.tr("common.action.open");
                        if value["exists"] == false {
                            ui.info("README", &ui.tr("readme.fileMissing"));
                        } else {
                            ui.info("README", text(&value["content"]));
                            ui.dialog.as_mut().unwrap().kind = DialogKind::Markdown;
                        };
                        if !url.is_empty() {
                            ui.dialog
                                .as_mut()
                                .unwrap()
                                .actions
                                .push((label, Rc::new(move |ui, _, _| ui.open_link(&url))));
                        }
                    }
                }
            },
        );
    }

    pub(in crate::manager) fn cancel_readme(&mut self) {
        if let Some(ticket) = self.readme.take() {
            self.call(
                "cancel_repository_readme",
                json!({"request_id":ticket}),
                |_, _, _, _| {},
            );
        }
    }

    pub(in crate::manager) fn group(&self, id: &str, map: bool) -> Option<&Group> {
        self.online[usize::from(map)].group(id)
    }

    pub(in crate::manager) fn release_tag(&self, id: &str, map: bool) -> Option<&str> {
        self.online[usize::from(map)]
            .release_tags
            .get(id)
            .map(String::as_str)
    }

    pub(in crate::manager) fn indexed_repository(&self, id: &str, map: bool) -> Option<&Value> {
        let (regional, index) = *self.online[usize::from(map)].positions.get(id)?;
        let list = if map {
            self.data("get_maps")
        } else if regional {
            &self.data("config")["regional_repositories"]
        } else {
            &self.data("config")["repositories"]
        };
        list.get(index).filter(|row| row["id"] == id)
    }

    pub(in crate::manager) fn reindex(&mut self, map: bool) {
        let items = if map {
            list(self.data("get_maps"))
        } else {
            list(&self.data("config")["repositories"])
        };
        self.online[usize::from(map)] =
            Index::build(items, self.data("config"), map, self.release_order);
        self.load_avatars();
    }
}

#[cfg(test)]
mod tests {
    use super::{Index, Value, json, list};

    #[cfg(feature = "visual-check")]
    #[gpui_kit::test]
    fn card_note_follows_the_active_language_and_catalog(cx: &mut gpui_kit::TestAppContext) {
        let desktop = crate::manager::interaction_tests::Desktop::new(cx);
        desktop.update(cx, |ui, _, _| {
            let map = json!({"id":"kitchen","release_derived":true,"note":"Original",
                "latest_release":{"body":"## 简体中文\n**新菜谱**\n## English\nNew recipes"}});
            ui.prefs.locale = "zh-CN".into();
            assert_eq!(ui.card_note(&map, true).as_str(), "新菜谱");
            ui.prefs.locale = "en".into();
            assert_eq!(ui.card_note(&map, true).as_str(), "New recipes");
            let updated = json!({"id":"kitchen","note":"Updated\n\n**description**"});
            ui.data.insert("get_maps", json!([updated]));
            ui.reindex(true);
            assert_eq!(ui.card_note(&updated, true).as_str(), "Updated description");
            assert_eq!(updated["note"], "Updated\n\n**description**");
        });
    }

    #[test]
    fn unique_map_ids_and_complete_legacy_triples_share_one_card() {
        let map = json!({"id":"b","mapid":"alpha","author":"a","level_set_name":"X","level_set_name_zh":"甲","latest_tag":"v2"});
        let legacy = json!({"id":"a","author":"a","level_set_name":"x","level_set_name_zh":"甲","latest_tag":"v1"});
        let items = json!([legacy, map]);
        let index = Index::build(list(&items), &Value::Null, true, |a, b| Some(a.cmp(b)));
        assert_eq!(index.group("a").unwrap().preferred, "b");
        assert_eq!(index.group("b").unwrap().anchor, "a");
        let mut conflicting = map.clone();
        conflicting["id"] = json!("c");
        conflicting["mapid"] = json!("beta");
        let items = json!([legacy, map, conflicting]);
        let index = Index::build(list(&items), &Value::Null, true, |a, b| Some(a.cmp(b)));
        assert_eq!(index.groups.len(), 3);
    }
}
