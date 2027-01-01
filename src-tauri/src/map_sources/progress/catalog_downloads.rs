//! Download snapshots exist only while the official catalog command owns them.
//! A page can start a download without making a partial catalog authoritative.
use super::{SourceObserver, SourceRegistry};
use crate::app_state::AppState;
use crate::archive::release_download::asset_set;
use crate::models::{AppConfig, DataProvider, MapRepositoryConfig, ReleaseAsset, ReleaseInfo};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

pub(super) struct CatalogDownloads {
    pub(super) selection: (DataProvider, u64),
    region: String,
    maps: Mutex<BTreeMap<String, MapRepositoryConfig>>,
    saved: watch::Sender<bool>,
}

impl SourceObserver {
    pub(crate) fn with_catalog_downloads(mut self, selection: (DataProvider, u64)) -> Self {
        let (saved, _) = watch::channel(false);
        let downloads = Arc::new(CatalogDownloads {
            selection,
            region: self.region.clone(),
            maps: Mutex::default(),
            saved,
        });
        *self
            .registry
            .downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&downloads);
        self.downloads = Some(downloads);
        self
    }
}

impl CatalogDownloads {
    pub(super) fn update(&self, maps: &[&MapRepositoryConfig]) {
        *self.maps.lock().unwrap_or_else(|e| e.into_inner()) = maps
            .iter()
            .filter(|map| map.release_derived && !map.cached_releases.is_empty())
            .map(|&map| (map.id.clone(), map.clone()))
            .collect();
    }

    pub(super) fn commit(&self) {
        self.saved.send_replace(true);
    }
}

impl SourceRegistry {
    pub(crate) fn catalog_download(
        &self,
        selection: (DataProvider, u64),
        region: &str,
        id: &str,
    ) -> Option<(MapRepositoryConfig, watch::Receiver<bool>)> {
        let downloads = self.downloads.lock().ok()?.upgrade()?;
        if downloads.selection != selection || downloads.region != region {
            return None;
        }
        let map = downloads.maps.lock().ok()?.get(id)?.clone();
        Some((map, downloads.saved.subscribe()))
    }
}

#[derive(Clone)]
pub(crate) enum MapCatalogTicket {
    Derived(watch::Receiver<bool>),
    Ordinary(Arc<super::CatalogReleases>),
    Page(Arc<super::release_pages::MapReleasePages>),
}

impl SourceRegistry {
    pub(crate) fn installation_preview(
        &self,
        selection: (DataProvider, u64),
        region: &str,
        id: &str,
    ) -> Option<(MapRepositoryConfig, MapCatalogTicket)> {
        if let Some((map, pages)) = self.map_page_preview(selection, region, id) {
            return Some((map, MapCatalogTicket::Page(pages)));
        }
        if let Some((map, saved)) = self.catalog_download(selection, region, id)
            && !*saved.borrow()
        {
            return Some((map, MapCatalogTicket::Derived(saved)));
        }
        let catalog = self.active_catalog_releases(selection, region)?;
        let (map, committed) = catalog.map(id)?;
        (!committed).then_some((map, MapCatalogTicket::Ordinary(catalog)))
    }
}

/// A staged selection belongs to the backend download receipt, not the IPC origin.
#[derive(Clone)]
pub(crate) struct MapReleaseClaim {
    pub(crate) selection: (DataProvider, u64),
    pub(crate) region: String,
    pub(crate) map: MapRepositoryConfig,
    pub(crate) release: ReleaseInfo,
    pub(crate) asset: ReleaseAsset,
    pub(crate) preview: Option<MapCatalogTicket>,
    pub(crate) anchor: Option<MapRepositoryConfig>,
}

impl MapReleaseClaim {
    pub(crate) fn verify(&self, state: &AppState) -> Result<(), String> {
        if self.selection != state.config.data_selection() {
            return Err("source.addressMismatch".into());
        }
        let config = state.config.load().map_err(|error| error.to_string())?;
        let registry = &state.map_source_registry;
        self.verify_current(&config, registry)
    }

    fn verify_current(&self, config: &AppConfig, registry: &SourceRegistry) -> Result<(), String> {
        let changed = "source.repositoryConfigChanged";
        if config.region != self.region || config.data_provider != self.selection.0 {
            return Err(changed.into());
        }
        let preview = registry.installation_preview(self.selection, &self.region, &self.map.id);
        match &self.preview {
            Some(MapCatalogTicket::Page(pages)) => {
                if let Some((map, current)) =
                    registry.map_page_preview(self.selection, &self.region, &self.map.id)
                {
                    if !Arc::ptr_eq(&current, pages) {
                        return Err(changed.into());
                    }
                    return self.verify_preview(&map, config);
                }
                if !pages.saved() {
                    return Err(changed.into());
                }
                if let Some((map, _)) = preview.as_ref() {
                    return self.verify_preview(map, config);
                }
            }
            Some(MapCatalogTicket::Derived(saved)) if !*saved.borrow() => {
                let (map, _) = preview
                    .filter(|(_, ticket)| {
                        matches!(ticket,
                    MapCatalogTicket::Derived(current) if current.same_channel(saved))
                    })
                    .ok_or(changed)?;
                return self.verify_preview(&map, config);
            }
            Some(MapCatalogTicket::Ordinary(catalog)) => {
                let (_, committed) = catalog.map(&self.map.id).ok_or(changed)?;
                if !committed {
                    let (map, _) = preview
                        .filter(|(_, ticket)| {
                            matches!(ticket,
                        MapCatalogTicket::Ordinary(current) if Arc::ptr_eq(current, catalog))
                        })
                        .ok_or(changed)?;
                    return self.verify_preview(&map, config);
                }
            }
            _ => (),
        }
        if let Some((map, _)) = preview {
            // Unseen pages cannot invalidate a persisted version. If the incoming
            // declaration or the selected release actually changed, do reject it.
            if !super::same_declaration(&self.map, &map) {
                return Err(changed.into());
            }
            if map
                .cached_releases
                .iter()
                .any(|release| release.tag_name == self.release.tag_name)
            {
                check_download_map(&map, &self.map, &self.release, &self.asset)?;
            }
        }
        if let Some(anchor) = &self.anchor {
            let next = super::super::alternatives::discovery_anchor(config, &self.map.id)?;
            if anchor.id != next.id || !super::super::same_release_binding(anchor, next) {
                return Err(changed.into());
            }
        }
        check_catalog_download(config, &self.map, &self.release, &self.asset).map(|_| ())
    }

    fn verify_preview(&self, map: &MapRepositoryConfig, config: &AppConfig) -> Result<(), String> {
        check_download_map(map, &self.map, &self.release, &self.asset)?;
        if !has_install_relations(map, &self.release.tag_name)
            && check_catalog_download(config, &self.map, &self.release, &self.asset).is_err()
        {
            return Err("modChanges.missingMetadata".into());
        }
        Ok(())
    }
}

pub(crate) fn has_install_relations(map: &MapRepositoryConfig, tag: &str) -> bool {
    map.relations_declared
        || !map.relations.is_empty()
        || !map.file_conflicts.is_empty()
        || crate::mods::select_release_relation_override(&map.release_relations, Some(tag))
            .is_some()
}

/// Cache timings, refresh errors and download counts are not asset identity.
pub(crate) fn check_catalog_download<'a>(
    config: &'a AppConfig,
    before: &MapRepositoryConfig,
    release: &ReleaseInfo,
    asset: &ReleaseAsset,
) -> Result<&'a MapRepositoryConfig, String> {
    let changed = "source.repositoryConfigChanged";
    let after = crate::level_sets::map_repository_by_id(&config.map_repositories, &before.id)
        .filter(|map| super::super::alternatives::map_is_selectable(config, map))
        .ok_or(changed)?;
    check_download_map(after, before, release, asset)?;
    Ok(after)
}

fn check_download_map(
    after: &MapRepositoryConfig,
    before: &MapRepositoryConfig,
    release: &ReleaseInfo,
    asset: &ReleaseAsset,
) -> Result<(), String> {
    let changed = "source.repositoryConfigChanged";
    if !super::same_declaration(before, after) {
        return Err(changed.into());
    }
    let current = crate::releases::select_cached_release(
        &after.cached_releases,
        Some(&release.tag_name),
        None,
    )
    .filter(|current| {
        !current.draft
            && current.prerelease == release.prerelease
            && current.shared_release_tag == release.shared_release_tag
    })
    .ok_or(changed)?;
    let selected =
        super::super::select_map_stage_asset(after, current, Some(&asset.name)).ok_or(changed)?;
    let old_files = asset_set(asset, &release.assets)?;
    let new_files = asset_set(selected, &current.assets)?;
    if old_files.len() != new_files.len()
        || old_files.iter().zip(new_files).any(|(old, new)| {
            old.name != new.name
                || old.size != new.size
                || old.download_url != new.download_url
                || old.digest != new.digest
                || old.created_at != new.created_at
        })
    {
        return Err(changed.into());
    }
    Ok(())
}
