//! Download snapshots exist only while the official catalog command owns them.
//! A page can start a download without making a partial catalog authoritative.
use super::{SourceObserver, SourceRegistry};
use crate::archive::release_download::asset_set;
use crate::models::{AppConfig, DataProvider, MapRepositoryConfig, ReleaseAsset, ReleaseInfo};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

pub(super) struct CatalogDownloads {
    selection: (DataProvider, u64),
    maps: Mutex<BTreeMap<String, MapRepositoryConfig>>,
    saved: watch::Sender<bool>,
}

impl SourceObserver {
    pub(crate) fn with_catalog_downloads(mut self, selection: (DataProvider, u64)) -> Self {
        let (saved, _) = watch::channel(false);
        let downloads = Arc::new(CatalogDownloads {
            selection,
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
            .filter(|map| {
                map.release_derived && map.last_error.is_none() && !map.cached_releases.is_empty()
            })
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
        id: &str,
    ) -> Option<(MapRepositoryConfig, watch::Receiver<bool>)> {
        let downloads = self.downloads.lock().ok()?.upgrade()?;
        if downloads.selection != selection {
            return None;
        }
        let map = downloads.maps.lock().ok()?.get(id)?.clone();
        Some((map, downloads.saved.subscribe()))
    }
}

/// On handoff to the installation planner, confirm the committed map still
/// selects the bytes already downloaded. Cache timestamps and download counts
/// are not asset identity. Ordinary downloads retain their existing check.
pub(crate) fn check_catalog_download<'a>(
    config: &'a AppConfig,
    before: &MapRepositoryConfig,
    release: &ReleaseInfo,
    asset: &ReleaseAsset,
) -> Result<&'a MapRepositoryConfig, String> {
    let changed = "source.repositoryConfigChanged";
    let after = crate::level_sets::map_repository_by_id(&config.map_repositories, &before.id)
        .filter(|map| super::super::state::map_is_available(map, &config.region))
        .filter(|map| {
            map.last_error.is_none()
                && map.source_id == before.source_id
                && super::super::same_release_binding(before, map)
        })
        .ok_or(changed)?;
    let current = crate::releases::select_cached_release(
        &after.cached_releases,
        Some(&release.tag_name),
        None,
    )
    .filter(|current| !current.draft && current.shared_release_tag == release.shared_release_tag)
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
    Ok(after)
}
