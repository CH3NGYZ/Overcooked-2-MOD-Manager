//! User-initiated search in the other region. Its registry, progress and
//! directory contents must never replace the current region's tree.
use super::alternatives::{check_selection, discovery_anchor, merge_discovered, other_region};
use super::progress::SourceObserver;
use super::{MapSourceContext, tree};
use crate::models::{AppConfig, MapRepositoryConfig};
use std::collections::HashSet;

pub(crate) struct Discovery {
    pub(super) maps: Vec<MapRepositoryConfig>,
    pub(super) loaded: HashSet<String>,
    pub(super) error: Option<String>,
}

pub(crate) async fn load(ctx: &MapSourceContext<'_>) -> Result<Discovery, String> {
    let region = other_region(&ctx.config.region);
    let observer = SourceObserver::with_registry(|_| {}, Default::default(), String::new(), region);
    let ctx = MapSourceContext {
        observer: Some(&observer),
        ..*ctx
    };
    let maps = tree::load_regional_tree(region, ctx.config.data_provider, &ctx, true)
        .await
        .map_err(|error| error.to_string())?;
    let mut loaded = HashSet::new();
    let mut error = None;
    for node in observer.finish(Vec::new()).nodes {
        if node.status == "ready" {
            loaded.insert(node.id);
        } else if node.error.is_some() {
            error = error.or(node.error);
        }
    }
    Ok(Discovery {
        maps,
        loaded,
        error,
    })
}

impl Discovery {
    pub(crate) fn apply(
        self,
        before: &AppConfig,
        latest: &mut AppConfig,
        id: &str,
    ) -> Result<bool, String> {
        check_selection(before, latest, id)?;
        let anchor = discovery_anchor(before, id)?;
        let current = discovery_anchor(latest, id)?;
        if anchor.id != current.id || !super::same_release_binding(anchor, current) {
            return Err("source.repositoryConfigChanged".into());
        }
        // A simultaneous explicit refresh/removal of any candidate must win.
        let ids = self
            .maps
            .iter()
            .map(|map| map.id.as_str())
            .collect::<HashSet<_>>();
        let relevant = |map: &&MapRepositoryConfig| {
            ids.contains(map.id.as_str())
                || map
                    .source_id
                    .as_ref()
                    .is_some_and(|source| self.loaded.contains(source))
        };
        let old = before
            .map_repositories
            .iter()
            .filter(relevant)
            .collect::<Vec<_>>();
        let new = latest
            .map_repositories
            .iter()
            .filter(relevant)
            .collect::<Vec<_>>();
        if old.len() != new.len()
            || old.iter().zip(&new).any(|(a, b)| {
                a.id != b.id
                    || a.enabled != b.enabled
                    || a.region != b.region
                    || a.source_regions != b.source_regions
                    || a.source_id != b.source_id
                    || a.releases_cached_at != b.releases_cached_at
                    || a.last_error != b.last_error
                    || !super::same_release_binding(a, b)
            })
        {
            return Err("source.repositoryConfigChanged".into());
        }
        let changed = merge_discovered(latest, id, self.maps, &self.loaded)?;
        if !changed && let Some(error) = self.error {
            return Err(error);
        }
        Ok(changed)
    }
}
