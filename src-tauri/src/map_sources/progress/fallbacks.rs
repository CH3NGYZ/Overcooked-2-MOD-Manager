//! Refresh permission is not catalog membership or install evidence.
use super::{SourceObserver, SourceRegistry, SourceTarget, catalog_releases::declaration};
use crate::map_sources::alternatives::Catalog;
use crate::models::{
    AppConfig, DataProvider, MapInfo, MapRepositoryConfig as Map, ReleaseRefreshError,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_PASSES: usize = 16;
const PASS_LIFETIME: Duration = Duration::from_secs(600);
const CHANGED: &str = "source.repositoryConfigChanged";

#[derive(Clone, Serialize)]
pub struct MapReleaseFallback {
    pub source_id: String,
    pub map_id: String,
    pub candidate_ids: Vec<String>,
    pub anchor: MapInfo,
    pub candidates: Vec<MapInfo>,
}

pub(crate) struct ReleaseFallbacks {
    selection: (DataProvider, u64),
    region: String,
    pass: String,
    started: Instant,
    state: Mutex<FallbackState>,
}

struct FallbackState {
    ready: bool,
    failed: BTreeMap<String, FailedMap>,
}

struct FailedMap {
    anchor: Map,
    detached: bool,
    // A pending ordinary anchor has no candidate proof until the catalog is saved.
    candidates: Option<BTreeMap<String, serde_json::Value>>,
}

fn refresh_peers<'a>(
    config: &'a AppConfig,
    anchor: &'a Map,
    detached: bool,
) -> impl Iterator<Item = &'a Map> {
    let catalog = Catalog::for_refresh(
        &config.map_repositories,
        &config.region,
        detached.then_some(anchor),
    );
    config
        .map_repositories
        .iter()
        .filter(move |map| catalog.refresh_equivalent(anchor, map))
}

fn browse(map: &Map, region: &str) -> MapInfo {
    let mut info = crate::map_sources::view::map_history_to_info(map);
    info.region_alternative = !crate::map_sources::map_is_available(map, region);
    info
}

pub(crate) fn first_page_failed(error: &ReleaseRefreshError) -> bool {
    matches!(
        error,
        ReleaseRefreshError::Listing {
            release_source_failed: true,
            ..
        }
    )
}

impl SourceRegistry {
    pub(crate) fn release_fallbacks(
        &self,
        selection: (DataProvider, u64),
        region: &str,
        pass: Option<&str>,
        start_catalog: bool,
        create: bool,
    ) -> Option<Arc<ReleaseFallbacks>> {
        let mut scopes = self.fallbacks.lock().ok()?;
        if start_catalog {
            scopes.clear();
        }
        let pass = pass.filter(|pass| !pass.trim().is_empty())?;
        scopes.retain(|scope| scope.started.elapsed() < PASS_LIFETIME);
        if let Some(scope) = scopes.iter().find(|scope| {
            scope.selection == selection && scope.region == region && scope.pass == pass
        }) {
            return Some(scope.clone());
        }
        if !create {
            return None;
        }
        let scope = Arc::new(ReleaseFallbacks {
            selection,
            region: region.into(),
            pass: pass.into(),
            started: Instant::now(),
            state: Mutex::new(FallbackState {
                ready: !start_catalog,
                failed: BTreeMap::new(),
            }),
        });
        if scopes.len() == MAX_PASSES {
            scopes.pop_front();
        }
        scopes.push_back(scope.clone());
        Some(scope)
    }

    pub(crate) fn current_release_fallbacks(&self, scope: &Arc<ReleaseFallbacks>) -> bool {
        scope.started.elapsed() < PASS_LIFETIME
            && self
                .fallbacks
                .lock()
                .is_ok_and(|scopes| scopes.iter().any(|current| Arc::ptr_eq(current, scope)))
    }
}

impl ReleaseFallbacks {
    fn matches_config(&self, config: &AppConfig) -> bool {
        self.selection.0 == config.data_provider && self.region == config.region
    }

    pub(crate) fn remember_card(
        &self,
        before: &AppConfig,
        config: &AppConfig,
        map: &Map,
    ) -> Vec<MapInfo> {
        let Ok(mut state) = self.state.lock() else {
            return Vec::new();
        };
        if !self.matches_config(config) {
            return Vec::new();
        }
        state.failed.remove(&map.id);
        let Some(old) = crate::level_sets::map_repository_by_id(&before.map_repositories, &map.id)
            .filter(|old| super::same_declaration(old, map))
        else {
            return Vec::new();
        };
        let mut failed = FailedMap::known(map, false, refresh_peers(before, old, false));
        let candidates = failed.finalize(config);
        if !candidates.is_empty() {
            state.failed.insert(map.id.clone(), failed);
        }
        if state.ready { candidates } else { Vec::new() }
    }

    pub(crate) fn remember_pending(&self, anchor: &Map) {
        if let Ok(mut state) = self.state.lock()
            && !state.ready
        {
            state
                .failed
                .insert(anchor.id.clone(), FailedMap::new(anchor, false, None));
        }
    }

    pub(crate) fn check(
        &self,
        config: &AppConfig,
        anchor: &str,
        target: &Map,
    ) -> Result<(), &'static str> {
        let state = self.state.lock().map_err(|_| CHANGED)?;
        if !self.matches_config(config)
            || !state.ready
            || !state.failed.get(anchor).is_some_and(|failed| {
                failed.candidates.is_some()
                    && failed
                        .peers(config)
                        .any(|map| map.id == target.id && super::same_declaration(map, target))
            })
        {
            return Err(CHANGED);
        }
        Ok(())
    }
}

impl FailedMap {
    fn new(
        anchor: &Map,
        detached: bool,
        candidates: Option<BTreeMap<String, serde_json::Value>>,
    ) -> Self {
        let mut anchor = anchor.clone();
        anchor.cached_releases = Vec::new();
        anchor.cached_level_names = Vec::new();
        Self {
            anchor,
            detached,
            candidates,
        }
    }

    fn known<'a>(anchor: &Map, detached: bool, peers: impl Iterator<Item = &'a Map>) -> Self {
        let candidates = peers
            .map(|map| (map.id.clone(), declaration(map)))
            .collect();
        Self::new(anchor, detached, Some(candidates))
    }

    fn same_failure(&self, map: &Map) -> bool {
        map.last_error == self.anchor.last_error
            && map.releases_cached_at == self.anchor.releases_cached_at
            && map.releases_cache_expires_at == self.anchor.releases_cache_expires_at
            && super::same_declaration(map, &self.anchor)
    }

    fn saved_anchor<'a>(&'a self, config: &'a AppConfig) -> Option<&'a Map> {
        let maps = &config.map_repositories;
        if self.detached {
            // A reappearing entry (even a duplicate) revokes a missing anchor's proof.
            (!maps.iter().any(|map| map.id == self.anchor.id)).then_some(&self.anchor)
        } else {
            crate::level_sets::map_repository_by_id(maps, &self.anchor.id)
                .filter(|map| self.same_failure(map))
        }
    }

    fn peers<'a>(&'a self, config: &'a AppConfig) -> impl Iterator<Item = &'a Map> {
        self.saved_anchor(config)
            .into_iter()
            .flat_map(move |anchor| refresh_peers(config, anchor, self.detached))
            .filter(move |map| {
                self.candidates.as_ref().is_none_or(|known| {
                    known
                        .get(&map.id)
                        .is_some_and(|old| *old == declaration(map))
                })
            })
    }

    fn finalize(&mut self, config: &AppConfig) -> Vec<MapInfo> {
        let (proof, views) = self
            .peers(config)
            .map(|map| {
                (
                    (map.id.clone(), declaration(map)),
                    browse(map, &config.region),
                )
            })
            .unzip();
        self.candidates = Some(proof);
        views
    }
}

impl SourceObserver {
    pub(crate) fn with_release_fallbacks(
        mut self,
        selection: (DataProvider, u64),
        pass: Option<&str>,
    ) -> Self {
        self.fallbacks = self
            .registry
            .release_fallbacks(selection, &self.region, pass, true, true);
        self
    }

    pub(in crate::map_sources) fn remember_failed_bundle(
        &self,
        target: &SourceTarget,
        config: &AppConfig,
    ) {
        let Some(scope) = &self.fallbacks else {
            return;
        };
        let Some(declaration) = &target.declaration else {
            return;
        };
        let probe = crate::map_sources::release_tags::declaration_request(declaration);
        let catalog = Catalog::for_refresh(&config.map_repositories, &config.region, None);
        let Ok(mut state) = scope.state.lock() else {
            return;
        };
        for map in config.map_repositories.iter().filter(|map| {
            map.release_derived
                && map.source_id.as_deref() == Some(&target.label.id)
                && map.source_regions.as_ref() == Some(&target.label.regions)
                && map.provider == probe.provider
                && map.username.trim().eq_ignore_ascii_case(&probe.username)
                && map
                    .repository
                    .trim()
                    .eq_ignore_ascii_case(&probe.repository)
                && map.network_plan == target.label.network_plan
                && map.builtin == target.builtin
        }) {
            let peers = config
                .map_repositories
                .iter()
                .filter(|peer| catalog.refresh_equivalent(map, peer));
            let failed = FailedMap::known(map, true, peers);
            if failed
                .candidates
                .as_ref()
                .is_some_and(|peers| !peers.is_empty())
            {
                state.failed.insert(map.id.clone(), failed);
            }
        }
    }

    pub(crate) fn commit_release_fallbacks(&self, config: &AppConfig) -> Vec<MapReleaseFallback> {
        let Some(scope) = self.fallbacks.as_ref().filter(|scope| {
            scope.matches_config(config) && self.registry.current_release_fallbacks(scope)
        }) else {
            return Vec::new();
        };
        let Ok(mut state) = scope.state.lock() else {
            return Vec::new();
        };
        let mut fallbacks = Vec::new();
        state.failed.retain(|id, failed| {
            if failed.candidates.is_none()
                && !self
                    .releases
                    .as_ref()
                    .and_then(|catalog| catalog.map(id))
                    .is_some_and(|(map, _)| failed.same_failure(&map))
            {
                return false;
            }
            let candidates = failed.finalize(config);
            if candidates.is_empty() {
                return false;
            }
            fallbacks.push(MapReleaseFallback {
                source_id: failed.anchor.source_id.clone().unwrap_or_default(),
                map_id: id.clone(),
                candidate_ids: candidates.iter().map(|map| map.id.clone()).collect(),
                anchor: browse(&failed.anchor, &config.region),
                candidates,
            });
            true
        });
        state.ready = true;
        fallbacks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(id: &str, regions: &[&str]) -> Map {
        serde_json::from_value(serde_json::json!({
            "id": id, "source_id": id, "source_regions": regions,
            "mapid": "fixture-winter", "level_set_name": "Winter",
            "username": "author", "repository": id,
            "asset_rules": [{"type": "exact", "value": "winter.zip"}]
        }))
        .unwrap()
    }

    #[test]
    fn same_pass_failure_only_authorizes_unchanged_known_peers() {
        let mut config = crate::config::default_config();
        config.region = "global".into();
        let mut anchor = map("home", &[]);
        anchor.last_error = Some("offline".into());
        let candidate = map("mirror", &["cn"]);
        config.map_repositories = vec![anchor.clone(), candidate.clone()];
        let registry = SourceRegistry::default();
        let selection = (config.data_provider, 0);
        let scope = registry
            .release_fallbacks(selection, "global", Some("pass"), false, true)
            .unwrap();
        assert!(scope.check(&config, "home", &candidate).is_err());
        assert!(!first_page_failed(&ReleaseRefreshError::from(
            "after a valid page"
        )));
        assert!(first_page_failed(&ReleaseRefreshError::first_page(
            "offline".into()
        )));
        let cards = scope.remember_card(&config, &config, &anchor);
        assert_eq!(cards[0].id, "mirror");
        assert!(cards[0].release_history_only);
        assert!(cards[0].preview_installable_tags.is_empty());
        assert!(scope.check(&config, "home", &candidate).is_ok());
        for (selection, region, pass) in [
            ((selection.0, 1), "global", "pass"),
            (selection, "cn", "pass"),
            (selection, "global", "another-pass"),
        ] {
            assert!(
                registry
                    .release_fallbacks(selection, region, Some(pass), false, false)
                    .is_none()
            );
        }
        assert!(!crate::map_sources::alternatives::map_is_selectable(
            &config, &candidate
        ));

        let mut duplicate = config.clone();
        duplicate.map_repositories.push(candidate.clone());
        assert!(scope.check(&duplicate, "home", &candidate).is_err());
        for modify in [
            |map: &mut Map| map.enabled = false,
            |map: &mut Map| map.repository = "new-repository".into(),
            |map: &mut Map| map.source_regions = None,
        ] {
            let mut changed = config.clone();
            modify(&mut changed.map_repositories[1]);
            assert!(
                scope
                    .check(&changed, "home", &changed.map_repositories[1])
                    .is_err()
            );
        }
        let mut rebound = config.clone();
        rebound.map_repositories[1].repository = "new-repository".into();
        assert!(scope.remember_card(&config, &rebound, &anchor).is_empty());
        assert!(
            scope
                .check(&rebound, "home", &rebound.map_repositories[1])
                .is_err()
        );
        scope.remember_card(&config, &config, &anchor);
        config.map_repositories.push(anchor);
        assert!(scope.check(&config, "home", &candidate).is_err());
        config.map_repositories.pop();
        config.map_repositories[0].last_error = None;
        assert!(scope.check(&config, "home", &candidate).is_err());
    }

    #[test]
    fn removed_anchor_is_browse_only_and_requires_catalog_commit() {
        let mut config = crate::config::default_config();
        config.region = "global".into();
        let mut anchor = map("home", &[]);
        anchor.release_derived = true;
        anchor.tag = Some("winter".into());
        let candidate = map("mirror", &["cn"]);
        config.map_repositories = vec![anchor.clone(), candidate.clone()];
        let registry = Arc::new(SourceRegistry::default());
        let selection = (config.data_provider, 0);
        let observer =
            SourceObserver::with_registry(|_| {}, registry.clone(), String::new(), "global")
                .with_release_fallbacks(selection, Some("pass"));
        let scope = observer.fallbacks.as_ref().unwrap();
        scope.state.lock().unwrap().failed.insert(
            anchor.id.clone(),
            FailedMap::known(&anchor, true, refresh_peers(&config, &anchor, false)),
        );
        config.map_repositories.remove(0);
        assert!(scope.check(&config, "home", &candidate).is_err());
        assert!(crate::map_sources::available_maps(&config, &config.region).is_empty());

        let events = observer.commit_release_fallbacks(&config);
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.source_id, "home");
        assert_eq!(event.anchor.id, event.map_id);
        assert_eq!(event.candidate_ids, ["mirror"]);
        assert_eq!(event.candidates[0].id, "mirror");
        assert!(event.candidates[0].region_alternative);
        for map in std::iter::once(&event.anchor).chain(&event.candidates) {
            assert!(map.release_history_only);
            assert!(map.preview_installable_tags.is_empty());
        }
        assert!(scope.check(&config, "home", &candidate).is_ok());
        config.map_repositories.push(anchor);
        assert!(scope.check(&config, "home", &candidate).is_err());
        registry
            .release_fallbacks(selection, "global", Some("new-pass"), true, true)
            .unwrap();
        assert!(!registry.current_release_fallbacks(scope));
    }
}
