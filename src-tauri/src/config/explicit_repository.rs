//! A specific repository ID may opt into another region of the same declaration.
//! Never use this predicate to enumerate background refresh or dependency candidates.
use super::{mod_repository_is_available, unique_mod_repository_by_id};
use crate::mod_changes::evaluate::same_guid;
use crate::models::{AppConfig, ModDownloadMode, ModRepositoryBinding, ModRepositoryConfig};

pub(crate) fn selectable(config: &AppConfig, repo: &ModRepositoryConfig) -> bool {
    if mod_repository_is_available(config, repo, &config.region) {
        return true;
    }
    let (Some(source), Some(region)) = (repo.source_id.as_deref(), repo.region.as_deref()) else {
        return false;
    };
    if repo.repository_group.is_none()
        || repo
            .cross_region_for
            .as_deref()
            .is_some_and(|region| region != config.region)
        || source.trim().is_empty()
        || repo.plugin_guid.trim().is_empty()
        || repo.download_mode != ModDownloadMode::Release
        || !matches!(region, "cn" | "global")
        || region == config.region
        || !mod_repository_is_available(config, repo, region)
        || unique_mod_repository_by_id(config, &repo.id).is_none()
        || config
            .repository_sources
            .iter()
            .filter(|s| s.id == source)
            .count()
            != 1
    {
        return false;
    }
    // Availability on the local sibling checks the source and its entire ancestry
    // in the user's region too. Never change the user's network/region snapshot.
    config.repositories.iter().any(|peer| {
        same_members(repo, peer)
            && mod_repository_is_available(config, peer, &config.region)
            && unique_mod_repository_by_id(config, &peer.id).is_some()
    })
}

pub(crate) fn same_members(repo: &ModRepositoryConfig, peer: &ModRepositoryConfig) -> bool {
    peer.id != repo.id
        && super::same_repository_group(peer, repo)
        && peer.download_mode == repo.download_mode
        && peer.channel == repo.channel
        && peer.install_target == repo.install_target
        && peer.bundled_plugin_guids == repo.bundled_plugin_guids
        && same_guid(&peer.plugin_guid, &repo.plugin_guid)
}

/// An installed out-of-region Release must still have its exact manifest endpoint.
pub(crate) fn bound(
    config: &AppConfig,
    repo: &ModRepositoryConfig,
    package_id: Option<&str>,
    binding: Option<&ModRepositoryBinding>,
) -> bool {
    package_id == Some(&repo.id)
        && binding.is_some_and(|binding| {
            binding.is_valid()
                && binding.channel == repo.channel
                && binding.matches_repository(repo)
        })
        && selectable(config, repo)
}
