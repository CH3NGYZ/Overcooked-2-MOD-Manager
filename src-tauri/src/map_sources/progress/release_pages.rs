//! Transient page evidence for an individual map refresh. Only the owning
//! command can publish it, and a failed command cannot authorize an install.
use super::SourceRegistry;
use crate::models::{DataProvider, MapInfo, MapRepositoryConfig};
use std::sync::{Arc, Mutex};

pub(crate) fn mark_install_preview(info: &mut MapInfo, map: &MapRepositoryConfig) {
    info.pending_catalog_commit = true;
    if !info.region_alternative {
        info.preview_installable_tags = map
            .cached_releases
            .iter()
            .filter(|release| {
                !release.draft
                    && super::has_install_relations(map, &release.tag_name)
                    && crate::map_sources::select_map_stage_asset(map, release, None).is_some()
            })
            .map(|release| release.tag_name.clone())
            .collect();
    }
}

pub(crate) struct MapReleasePages {
    selection: (DataProvider, u64),
    region: String,
    state: Mutex<PageState>,
}

enum PageState {
    Pending(Option<Box<MapRepositoryConfig>>),
    Saved,
    Failed,
}

pub(crate) struct MapPageRefresh(Arc<MapReleasePages>);

impl SourceRegistry {
    pub(crate) fn begin_map_pages(
        &self,
        selection: (DataProvider, u64),
        region: &str,
        id: &str,
    ) -> MapPageRefresh {
        let pages = Arc::new(MapReleasePages {
            selection,
            region: region.into(),
            state: Mutex::new(PageState::Pending(None)),
        });
        let mut active = self.pages.lock().unwrap_or_else(|error| error.into_inner());
        active.retain(|_, entry| entry.strong_count() != 0);
        active.insert(id.into(), Arc::downgrade(&pages));
        MapPageRefresh(pages)
    }

    pub(super) fn map_page_preview(
        &self,
        selection: (DataProvider, u64),
        region: &str,
        id: &str,
    ) -> Option<(MapRepositoryConfig, Arc<MapReleasePages>)> {
        let pages = self.pages.lock().ok()?.get(id)?.upgrade()?;
        if (pages.selection, pages.region.as_str()) != (selection, region) {
            return None;
        }
        let map = match &*pages.state.lock().ok()? {
            PageState::Pending(Some(map)) => (**map).clone(),
            _ => return None,
        };
        Some((map, pages))
    }
}

impl MapReleasePages {
    pub(super) fn saved(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|state| matches!(*state, PageState::Saved))
    }
}

impl MapPageRefresh {
    pub(crate) fn publish(&self, map: Option<MapRepositoryConfig>) {
        if let Ok(mut state) = self.0.state.lock() {
            *state = PageState::Pending(map.map(Box::new));
        }
    }

    pub(crate) fn commit(&self) {
        if let Ok(mut state) = self.0.state.lock() {
            *state = PageState::Saved;
        }
    }
}

impl Drop for MapPageRefresh {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.state.lock()
            && matches!(*state, PageState::Pending(_))
        {
            *state = PageState::Failed;
        }
    }
}
