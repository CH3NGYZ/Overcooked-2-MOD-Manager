//! Map package versions and the version in the Unity info file can differ.
//! Follow the evidence rules in mapVersion.ts, including ambiguous identities.
use crate::{
    app_state::AppState,
    level_sets::{installed_map_identity_matches, level_set_identity_matches},
    map_sources::{self, alternatives::same_mapid},
    models::{AssetVersionEntry as Row, LevelSetInfo as Set, MapRepositoryConfig as Map},
    releases::compare_release_versions as compare,
};
use serde::Serialize;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};
use tauri::State;

#[derive(Serialize)]
pub(super) struct Status {
    state: &'static str,
    repository_id: Option<String>,
    choices: Vec<String>,
}

fn asset_index(table: &[Row], value: &str) -> Option<usize> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let mut exact = table
        .iter()
        .enumerate()
        .filter(|(_, row)| row.mapset_version.trim() == value);
    if let Some((index, _)) = exact.next() {
        return exact.next().is_none().then_some(index);
    }
    let value = value.to_lowercase();
    let mut aliases = table.iter().enumerate().filter(|(_, row)| {
        compare(&row.mapset_version.to_lowercase(), &value) == Some(Ordering::Equal)
    });
    let index = aliases.next()?.0;
    aliases.next().is_none().then_some(index)
}

fn complete(table: &[Row]) -> bool {
    table.last().is_some_and(|row| {
        !row.info_version.trim().is_empty() && !row.mapset_version.trim().is_empty()
    })
}

fn compatible(a: &[Row], b: &[Row]) -> bool {
    let mut previous = None;
    for row in a {
        let Some(i) = asset_index(b, &row.mapset_version) else {
            continue;
        };
        if previous.is_some_and(|p| i <= p)
            || (!row.info_version.is_empty()
                && !b[i].info_version.is_empty()
                && compare(&row.info_version, &b[i].info_version) != Some(Ordering::Equal))
        {
            return false;
        }
        previous = Some(i);
    }
    true
}

fn compare_rows(from: &Row, to: &Row, tables: &[&[Row]]) -> Option<Ordering> {
    let mut agreed = None;
    for table in tables {
        let (Some(left), Some(right)) = (
            asset_index(table, &from.mapset_version),
            asset_index(table, &to.mapset_version),
        ) else {
            continue;
        };
        if compare(&table[left].info_version, &from.info_version) != Some(Ordering::Equal)
            || compare(&table[right].info_version, &to.info_version) != Some(Ordering::Equal)
        {
            continue;
        }
        let order = left.cmp(&right);
        if agreed.is_some_and(|previous| previous != order) {
            return compare(&from.info_version, &to.info_version);
        }
        agreed = Some(order);
    }
    agreed.or_else(|| compare(&from.info_version, &to.info_version))
}

fn publication_order(set: &Set, map: &Map, target: &str) -> Option<Ordering> {
    let installed = set.installed_mapset_version.trim();
    if installed.is_empty()
        || target.is_empty()
        || map_sources::map_tag(map).is_some()
        || map.release_derived
        || !map.asset_versions.is_empty()
        || set.installed_repository_id.as_deref() != Some(&map.id)
    {
        return None;
    }
    if installed == target {
        return Some(Ordering::Equal);
    }
    let from = set
        .installed_release_published_at
        .clone()
        .or_else(|| map_sources::independent_published_at(map, installed))?;
    let to = map_sources::independent_published_at(map, target)?;
    let timestamp = |date: &str| chrono::DateTime::parse_from_rfc3339(date).ok();
    let order = timestamp(&from)?.cmp(&timestamp(&to)?);
    (order != Ordering::Equal).then_some(order)
}

fn matches(set: &Set, map: &Map, bound: Option<&str>) -> bool {
    if !map.enabled
        || set.error.is_some()
        || (set.mapid.is_some()
            && map.mapid.is_some()
            && !same_mapid(set.mapid.as_deref(), map.mapid.as_deref()))
    {
        return false;
    }
    let check = if bound.is_some_and(|id| id != map.id) {
        installed_map_identity_matches
    } else {
        level_set_identity_matches
    };
    check(
        &set.name,
        set.name_zh.as_deref(),
        &set.author,
        &map.level_set_name,
        Some(&map.level_set_name_zh),
        &map.author,
    )
}

fn downloadable(map: &Map) -> bool {
    map.last_error.is_none()
        && map.cached_releases.first().is_some_and(|release| {
            !release.draft
                && map_sources::select_map_stage_asset(map, release, None)
                    .is_some_and(|asset| !asset.download_url.is_empty())
        })
}

fn status(set: &Set, maps: &[Map], region: &str) -> Status {
    let bound = set
        .installed_repository_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(set.map_id.as_deref());
    let mut matching = maps
        .iter()
        .filter(|map| matches(set, map, bound))
        .collect::<Vec<_>>();
    matching.sort_by_key(|map| (Some(map.id.as_str()) != bound, &map.id));
    let choices = matching.iter().map(|map| map.id.clone()).collect();
    let ambiguous = set.name_zh.as_deref().is_none_or(|zh| zh.trim().is_empty())
        && matching
            .iter()
            .map(|map| map.level_set_name_zh.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect::<HashSet<_>>()
            .len()
            > 1;
    let mut result = Status {
        state: "unknown",
        repository_id: None,
        choices,
    };
    if set.error.is_some() {
        result.state = "unreadable";
        return result;
    }
    if ambiguous {
        return result;
    }
    if matching.is_empty() {
        result.state = if set.has_map_source_snapshot || bound.is_some() {
            "source_unconfirmed"
        } else {
            "unlisted"
        };
        return result;
    }
    let tables = matching
        .iter()
        .filter(|map| map.last_error.is_none() && complete(&map.asset_versions))
        .map(|map| map.asset_versions.as_slice())
        .collect::<Vec<_>>();
    let trusted = tables
        .iter()
        .enumerate()
        .filter(|(i, table)| {
            tables
                .iter()
                .enumerate()
                .all(|(j, peer)| i == &j || compatible(table, peer))
        })
        .map(|(_, table)| *table)
        .collect::<Vec<_>>();
    let local = Row {
        mapset_version: set.installed_mapset_version.clone(),
        info_version: set.version.clone(),
    };
    let pinned = matching.iter().any(|map| {
        Some(map.id.as_str()) == bound
            && (downloadable(map)
                || map
                    .cached_releases
                    .first()
                    .and_then(|r| publication_order(set, map, &r.tag_name))
                    .is_some())
    });
    let mut candidates = Vec::new();
    for map in matching {
        let active = Some(map.id.as_str()) == bound;
        if !active && (pinned || !map_sources::map_is_available(map, region)) {
            continue;
        }
        if result.repository_id.is_none() {
            result.repository_id = Some(map.id.clone());
        }
        let tag = map
            .cached_releases
            .first()
            .map(|v| v.tag_name.trim())
            .unwrap_or_default();
        let target = complete(&map.asset_versions)
            .then(|| asset_index(&map.asset_versions, tag))
            .flatten()
            .map(|index| &map.asset_versions[index]);
        let order = if map.last_error.is_some()
            || tag.is_empty()
            || (!active && bound.is_some() && !downloadable(map))
        {
            None
        } else if let Some(target) = target {
            compare_rows(&local, target, &trusted)
        } else {
            publication_order(set, map, tag)
        };
        candidates.push((map, order, target));
    }
    let updates = candidates
        .iter()
        .filter(|(_, order, _)| *order == Some(Ordering::Less))
        .collect::<Vec<_>>();
    let best = updates.iter().find(|candidate| {
        !updates.iter().any(|other| {
            let (Some(left), Some(right)) = (candidate.2, other.2) else {
                return false;
            };
            compare_rows(left, right, &trusted) == Some(Ordering::Less)
        })
    });
    if let Some(best) = best {
        result.repository_id = Some(best.0.id.clone());
        result.state = "update_available";
    } else if updates.is_empty()
        && !candidates.is_empty()
        && candidates.iter().all(|(_, order, _)| order.is_some())
    {
        result.state = if candidates
            .iter()
            .any(|(_, order, _)| *order == Some(Ordering::Equal))
        {
            "latest"
        } else {
            "ahead"
        };
    }
    result
}

pub(super) fn native_map_status(
    state: State<'_, AppState>,
    installed: Vec<Set>,
) -> Result<HashMap<String, Status>, String> {
    let config = state.config.load().map_err(|error| error.to_string())?;
    let maps = map_sources::available_maps(&config, &config.region);
    Ok(installed
        .iter()
        .map(|set| (set.path.clone(), status(set, &maps, &config.region)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(package: &str, info: &str) -> Row {
        Row {
            mapset_version: package.into(),
            info_version: info.into(),
        }
    }

    #[test]
    fn fixed_packages_with_the_same_info_version_keep_their_order() {
        let history = [row("3.4.1", "3.4.1"), row("3.4.1-fix", "3.4.1")];
        assert_eq!(
            compare_rows(&history[0], &history[1], &[&history]),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_rows(&history[0], &history[1], &[]),
            Some(Ordering::Equal)
        );
    }

    #[test]
    fn exact_spelling_beats_aliases_and_duplicate_names_are_ambiguous() {
        let history = [row("v1", "1"), row("1.0", "1")];
        assert_eq!(asset_index(&history, "1.0"), Some(1));
        assert_eq!(asset_index(&history, "1.0.0"), None);
        assert_eq!(asset_index(&[row("a", "1"), row("a", "1")], "a"), None);
    }

    #[test]
    fn contradictory_publishers_cannot_define_a_shared_history() {
        let history = [row("A", "1"), row("B", "2")];
        assert!(!compatible(&history, &[row("B", "2"), row("A", "1")]));
        assert!(!compatible(&history, &[row("A", "2")]));
        assert!(compatible(&history, &[row("B", "2"), row("C", "3")]));
    }
}
