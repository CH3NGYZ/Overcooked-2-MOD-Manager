//! Only explicit source selection may cross regions. Local ZIP inference and
//! automatic dependency resolution keep the ordinary regional filter.
use super::state::map_is_available;
use crate::models::{AppConfig, MapRepositoryConfig as Map, is_developer_source};
use std::collections::{HashMap, HashSet};

pub(super) fn other_region(region: &str) -> &'static str {
    if crate::config::region_matches(Some(crate::config::REGION_CHINESE_MAINLAND), region) {
        crate::config::REGION_INTERNATIONAL
    } else {
        crate::config::REGION_CHINESE_MAINLAND
    }
}

fn official(map: &Map) -> bool {
    !is_developer_source(map.source_id.as_deref())
        && !map
            .source_id
            .as_deref()
            .is_some_and(crate::community::is_source)
}

// Match installed identities without joining user-controlled strings with delimiters.
type Identity = [String; 3];
fn identity(map: &Map) -> Identity {
    [&map.author, &map.level_set_name, &map.level_set_name_zh]
        .map(|value| value.trim().to_ascii_lowercase())
}

fn id_key(id: Option<&str>) -> Option<String> {
    crate::map_identity::normalize(id?).map(|id| id.to_ascii_lowercase())
}

pub(crate) fn same_mapid(left: Option<&str>, right: Option<&str>) -> bool {
    id_key(left) == id_key(right)
}

/// The ZIP has no mapid. Compare the selected source to the installed marker
/// (including a withdrawn source) before replacing its directory or binding.
pub(crate) fn installed_id_matches(
    config: &AppConfig,
    source: &Map,
    installed: Option<&str>,
) -> bool {
    if installed.is_some() && source.mapid.is_some() {
        return same_mapid(installed, source.mapid.as_deref());
    }
    let key = identity(source);
    if key.iter().any(String::is_empty) {
        return false;
    }
    let catalog = Catalog::new(&config.map_repositories, &config.region);
    let mut ids = catalog.ids.get(&key).cloned().unwrap_or_default();
    ids.extend(id_key(installed));
    ids.extend(id_key(source.mapid.as_deref()));
    ids.len() <= 1 && ids.is_disjoint(&catalog.conflicts)
}

fn usable(map: &Map) -> bool {
    if map.username.trim().is_empty()
        || map.repository.trim().is_empty()
        || map.asset_rules.is_empty()
    {
        return false;
    }
    if map.cached_releases.is_empty() {
        // Ordinary repositories can be selected before their first version check.
        return !map.release_derived
            && map.releases_cached_at.is_none()
            && map.last_error.is_none();
    }
    map.cached_releases.iter().any(|release| {
        !release.draft
            && super::select_map_stage_asset(map, release, None)
                .is_some_and(|asset| !asset.download_url.trim().is_empty())
    })
}

fn refresh_declaration(map: &Map) -> bool {
    fn known_region(region: &str) -> bool {
        region.trim().is_empty()
            || !crate::config::normalize_repository_region(Some(region)).is_empty()
    }
    map.source_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty())
        && map
            .source_regions
            .as_ref()
            .is_some_and(|regions| regions.iter().all(|region| known_region(region)))
        && map.region.as_deref().is_none_or(known_region)
        && crate::config::validate_repository_platform(map.platform.as_deref(), &map.id).is_ok()
        && crate::config::platform_matches(
            map.platform.as_deref(),
            crate::config::current_platform(),
        )
        && map.kind == crate::models::RepositoryKind::Map
        && crate::providers::repository_coordinates(&map.username, &map.repository).is_ok()
        && !map.asset_rules.is_empty()
        && (!map.release_derived || super::identity::map_tag(map).is_some())
}

pub(crate) fn same_refresh_identity(before: &Map, refreshed: &Map) -> bool {
    same_mapid(before.mapid.as_deref(), refreshed.mapid.as_deref())
        && identity(before) == identity(refreshed)
        && before.platform == refreshed.platform
        && before.region == refreshed.region
        && before.source_regions == refreshed.source_regions
}

#[derive(PartialEq, Eq, Hash)]
enum Group {
    Id(String),
    Legacy(Identity),
}

/// A mapid cannot join conflicting identities. A legacy map must have a complete
/// triple and cannot bridge two different IDs, even through a third source.
#[derive(Default)]
pub(super) struct Catalog<'a> {
    duplicates: HashSet<&'a str>,
    conflicts: HashSet<String>,
    ids: HashMap<Identity, HashSet<String>>,
    anchors: HashMap<Group, &'a Map>,
    region: &'a str,
    refresh_only: bool,
}

impl<'a> Catalog<'a> {
    pub(super) fn new(maps: &'a [Map], region: &'a str) -> Self {
        Self::build(maps.iter(), region, false)
    }

    pub(super) fn for_refresh(maps: &'a [Map], region: &'a str, absent: Option<&'a Map>) -> Self {
        Self::build(maps.iter().chain(absent), region, true)
    }

    fn build(
        maps: impl Iterator<Item = &'a Map> + Clone,
        region: &'a str,
        refresh_only: bool,
    ) -> Self {
        let mut seen = HashSet::new();
        let mut catalog = Self {
            region,
            refresh_only,
            ..Self::default()
        };
        // Duplicate repository IDs are not addressable even if one owner is disabled.
        for map in maps.clone() {
            if !seen.insert(map.id.as_str()) {
                catalog.duplicates.insert(&map.id);
            }
        }
        let mut identities = HashMap::<String, Identity>::new();
        for map in maps.clone() {
            let Some(id) = id_key(map.mapid.as_deref()) else {
                continue;
            };
            if !catalog.eligible(map) {
                continue;
            }
            let parts = identity(map);
            let known = identities.entry(id.clone()).or_default();
            for (old, part) in known.iter_mut().zip(&parts) {
                if !part.is_empty() {
                    if !old.is_empty() && old != part {
                        catalog.conflicts.insert(id.clone());
                    }
                    old.clone_from(part);
                }
            }
            if parts.iter().all(|part| !part.is_empty()) {
                catalog.ids.entry(parts).or_default().insert(id);
            }
        }
        if !refresh_only {
            for map in maps {
                if map_is_available(map, region)
                    && let Some(key) = catalog.key(map)
                {
                    catalog.anchors.entry(key).or_insert(map);
                }
            }
        }
        catalog
    }

    fn eligible(&self, map: &Map) -> bool {
        official(map)
            && !map.id.trim().is_empty()
            && !self.duplicates.contains(map.id.as_str())
            && !map.level_set_name.trim().is_empty()
            && (map_is_available(map, self.region)
                || map_is_available(map, other_region(self.region)))
            && if self.refresh_only {
                refresh_declaration(map)
            } else {
                usable(map)
            }
    }

    pub(super) fn refresh_equivalent(&self, anchor: &Map, candidate: &Map) -> bool {
        debug_assert!(self.refresh_only);
        anchor.id != candidate.id
            && map_is_available(anchor, self.region)
            && self
                .key(anchor)
                .is_some_and(|key| self.key(candidate) == Some(key))
    }

    fn key(&self, map: &Map) -> Option<Group> {
        if !self.eligible(map) {
            return None;
        }
        let id = if let Some(id) = id_key(map.mapid.as_deref()) {
            id
        } else {
            let parts = identity(map);
            if parts.iter().any(String::is_empty) {
                return None;
            }
            let Some(ids) = self.ids.get(&parts) else {
                return Some(Group::Legacy(parts));
            };
            if ids.len() != 1 {
                return None;
            }
            ids.iter().next()?.clone()
        };
        (!self.conflicts.contains(&id)).then_some(Group::Id(id))
    }

    pub(super) fn anchor(&self, map: &Map) -> Option<&'a Map> {
        self.anchors.get(&self.key(map)?).copied()
    }
}

pub(crate) fn map_is_selectable(config: &AppConfig, map: &Map) -> bool {
    map_is_available(map, &config.region)
        || Catalog::new(&config.map_repositories, &config.region)
            .anchor(map)
            .is_some()
}

pub(crate) fn discovery_anchor<'a>(config: &'a AppConfig, id: &str) -> Result<&'a Map, String> {
    let map = crate::level_sets::map_repository_by_id(&config.map_repositories, id)
        .ok_or("mapSource.mapMissing")?;
    Catalog::new(&config.map_repositories, &config.region)
        .anchor(map)
        .ok_or_else(|| "source.repositoryUnavailableInRegion".into())
}

/// A normal tree/branch refresh must not discard another region's cache, or
/// replace a concurrently refreshed alternative with a stale branch snapshot.
pub(crate) fn preserve_other_region(config: &AppConfig, fresh: &mut Vec<Map>) {
    let outside = |map: &Map| official(map) && !super::state::matches_region(map, &config.region);
    fresh.retain(|map| !outside(map));
    let ids: HashSet<_> = fresh.iter().map(|map| map.id.clone()).collect();
    fresh.extend(
        config
            .map_repositories
            .iter()
            .filter(|map| outside(map) && !ids.contains(&map.id))
            .cloned(),
    );
}

fn same_release_bundle(left: &Map, right: &Map) -> bool {
    left.release_derived
        && right.release_derived
        && left.source_id.is_some()
        && left.source_id == right.source_id
        && left.provider == right.provider
        && left
            .username
            .trim()
            .eq_ignore_ascii_case(right.username.trim())
        && left
            .repository
            .trim()
            .eq_ignore_ascii_case(right.repository.trim())
}

/// Publish only the selected identity and matching siblings from its release bundle.
/// Source failures do not revoke previously cached or installed maps.
pub(crate) fn merge_discovered(
    config: &mut AppConfig,
    id: &str,
    found: Vec<Map>,
    loaded: &HashSet<String>,
) -> Result<bool, String> {
    let anchor = discovery_anchor(config, id)?;
    let region = &config.region;
    let previous = &config.map_repositories;
    let selected =
        crate::level_sets::map_repository_by_id(previous, id).ok_or("mapSource.mapMissing")?;
    let home = if map_is_available(selected, region) {
        selected
    } else {
        anchor
    };
    let before = Catalog::new(previous, region);
    let group = before.key(anchor).ok_or("mapSource.mapMissing")?;
    let mut remaining = Vec::new();
    let mut reserved = HashSet::new();
    for map in previous {
        let reloaded = map
            .source_id
            .as_ref()
            .is_some_and(|source| loaded.contains(source));
        if reloaded && !map_is_available(map, region) && before.key(map).as_ref() == Some(&group) {
            continue;
        }
        reserved.insert(map.id.as_str());
        remaining.push(map.clone());
    }
    let first_new = remaining.len();
    remaining.extend(found.into_iter().filter(|map| {
        !reserved.contains(map.id.as_str())
            && official(map)
            && !map_is_available(map, region)
            && map_is_available(map, other_region(region))
    }));
    // Include the whole newly read directory when checking for ambiguous IDs,
    // before filtering to the chosen groups. Never publish the rest of the tree.
    let catalog = Catalog::new(&remaining, region);
    let target = catalog.key(anchor);
    let candidates = &remaining[first_new..];
    let mut mirrors: Vec<_> = candidates
        .iter()
        .filter(|map| target.is_some() && catalog.key(map) == target)
        .collect();
    let mut accepted: HashSet<_> = mirrors.iter().map(|map| map.id.clone()).collect();
    if selected.release_derived && home.release_derived {
        let siblings: HashSet<_> = previous
            .iter()
            .filter(|map| map_is_available(map, region) && same_release_bundle(home, map))
            .filter_map(|map| catalog.key(map))
            .collect();
        // Prefer bundles confirmed by this card; without one, match each visible sibling independently.
        mirrors.retain(|map| map.release_derived);
        accepted.extend(
            candidates
                .iter()
                .filter(|map| {
                    map.release_derived
                        && (mirrors.is_empty()
                            || mirrors
                                .iter()
                                .any(|mirror| same_release_bundle(mirror, map)))
                        && catalog.key(map).is_some_and(|key| siblings.contains(&key))
                })
                .map(|map| map.id.clone()),
        );
    }
    remaining.retain(|map| reserved.contains(map.id.as_str()) || accepted.contains(&map.id));
    Ok(super::state::replace_maps_keeping_runtime_state(
        config, remaining,
    ))
}

/// Recheck selected source and anchor after I/O. A request may not overwrite a
/// newer cache, follow a changed binding, or bring a disabled source back to life.
pub(crate) fn check_selection(
    before: &AppConfig,
    after: &AppConfig,
    id: &str,
) -> Result<(), String> {
    let changed = "source.repositoryConfigChanged";
    let old =
        crate::level_sets::map_repository_by_id(&before.map_repositories, id).ok_or(changed)?;
    let new =
        crate::level_sets::map_repository_by_id(&after.map_repositories, id).ok_or(changed)?;
    if before.region != after.region
        || before.data_provider != after.data_provider
        || !map_is_selectable(after, new)
        || !super::same_release_binding(old, new)
        || old.source_id != new.source_id
        || old.source_regions != new.source_regions
        || old.region != new.region
        || old.releases_cached_at != new.releases_cached_at
        || old.last_error != new.last_error
    {
        return Err(changed.into());
    }
    if !map_is_available(old, &before.region) {
        let anchor = discovery_anchor(before, id)?;
        let next = discovery_anchor(after, id)?;
        if anchor.id != next.id || !super::same_release_binding(anchor, next) {
            return Err(changed.into());
        }
    }
    Ok(())
}
