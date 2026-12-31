//! Trusted ordinary declarations live only for one source command and its Release jobs.
use super::{SourceObserver, SourceRegistry};
use crate::models::{DataProvider, MapRepositoryConfig};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(crate) struct CatalogReleases {
    selection: (DataProvider, u64),
    region: String,
    pass: String,
    source: Option<String>,
    state: Mutex<CatalogState>,
}

#[derive(Default)]
struct CatalogState {
    maps: BTreeMap<String, MapRepositoryConfig>,
    committed: bool,
    failed: bool,
}

impl SourceObserver {
    pub(crate) fn with_catalog_releases(
        mut self,
        selection: (DataProvider, u64),
        pass: Option<&str>,
        source: Option<&str>,
    ) -> Self {
        if let Some(pass) = pass {
            let catalog = Arc::new(CatalogReleases {
                selection,
                region: self.region.clone(),
                pass: pass.into(),
                source: source
                    .filter(|id| *id != "official-map-index")
                    .map(str::to_owned),
                state: Mutex::default(),
            });
            *self
                .registry
                .releases
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&catalog);
            self.releases = Some(catalog);
        }
        self
    }

    pub(crate) fn merge_catalog_releases(&self, maps: &mut [MapRepositoryConfig]) {
        if let Some(catalog) = &self.releases {
            let state = catalog.state.lock().unwrap_or_else(|e| e.into_inner());
            for map in maps {
                if let Some(current) = state.maps.get(&map.id)
                    && same_declaration(map, current)
                {
                    *map = current.clone();
                }
            }
        }
    }
}

impl Drop for SourceObserver {
    fn drop(&mut self) {
        if let Some(catalog) = &self.releases {
            let mut state = catalog.state.lock().unwrap_or_else(|e| e.into_inner());
            state.failed = !state.committed;
        }
    }
}

impl SourceRegistry {
    pub(crate) fn active_catalog_releases(
        &self,
        selection: (DataProvider, u64),
        region: &str,
    ) -> Option<Arc<CatalogReleases>> {
        let catalog = self.releases.lock().ok()?.upgrade()?;
        (catalog.selection == selection && catalog.region == region).then_some(catalog)
    }

    pub(crate) fn catalog_releases(
        &self,
        selection: (DataProvider, u64),
        region: &str,
        pass: Option<&str>,
    ) -> Option<Arc<CatalogReleases>> {
        let catalog = self.releases.lock().ok()?.upgrade()?;
        (catalog.selection == selection
            && catalog.region == region
            && Some(catalog.pass.as_str()) == pass)
            .then_some(catalog)
    }
}

impl CatalogReleases {
    pub(super) fn update(&self, maps: &[&MapRepositoryConfig], nodes: &[super::SourceNode]) {
        let mut scope = std::collections::HashSet::new();
        if let Some(source) = &self.source {
            scope.insert(source.clone());
            loop {
                let previous = scope.len();
                for node in nodes {
                    if node.parent_id.as_ref().is_some_and(|id| scope.contains(id)) {
                        scope.insert(node.id.clone());
                    }
                }
                if scope.len() == previous {
                    break;
                }
            }
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.maps = maps
            .iter()
            .filter(|map| {
                !map.release_derived
                    && (self.source.is_none()
                        || map.source_id.as_ref().is_some_and(|id| scope.contains(id)))
            })
            .map(|&map| {
                let current = state
                    .maps
                    .get(&map.id)
                    .filter(|old| same_declaration(old, map));
                (map.id.clone(), current.unwrap_or(map).clone())
            })
            .collect();
    }

    pub(crate) fn map(&self, id: &str) -> Option<(MapRepositoryConfig, bool)> {
        let state = self.state.lock().ok()?;
        if state.failed {
            return None;
        }
        Some((state.maps.get(id)?.clone(), state.committed))
    }

    pub(crate) fn store(
        &self,
        before: &MapRepositoryConfig,
        after: MapRepositoryConfig,
    ) -> Result<(), String> {
        let mut state = self.state.lock().map_err(|_| "lock.poisoned")?;
        let current = state
            .maps
            .get(&before.id)
            .ok_or("source.repositoryConfigChanged")?;
        if state.committed || state.failed || !same_declaration(before, current) {
            return Err("source.repositoryConfigChanged".into());
        }
        state.maps.insert(before.id.clone(), after);
        Ok(())
    }

    pub(super) fn commit(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .committed = true;
    }
}

// Compare the complete declaration, including inherited routes and selection restrictions.
pub(crate) fn same_declaration(left: &MapRepositoryConfig, right: &MapRepositoryConfig) -> bool {
    fn declaration(map: &MapRepositoryConfig) -> serde_json::Value {
        let mut value = serde_json::to_value(map).expect("map configuration serializes");
        for field in [
            "cached_releases",
            "cached_level_names",
            "releases_cached_at",
            "releases_cache_expires_at",
            "last_error",
        ] {
            value.as_object_mut().unwrap().remove(field);
        }
        value
    }
    declaration(left) == declaration(right)
}
