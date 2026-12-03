//! Pair ordinary Release entries in the official catalog by plugin identity.
use super::{SourceLocation, package_document_path, replacements};
use crate::config::{mod_repository_is_available, normalize_repository_region, repo_key};
use crate::mod_changes::evaluate::same_guid;
use crate::models::{
    AppConfig, ModDownloadMode, ModRepositoryBinding, ModRepositoryConfig, ModRepositoryExport,
    Provider, RepositorySource,
};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::OnceLock};

const WLOADER_SOURCE: &str = "mods/mods-guojia99.toml";
type AssetDigests = BTreeMap<String, String>;

fn package_path(source: &RepositorySource) -> Option<String> {
    package_document_path(&SourceLocation::parse(&source.url).ok()?)
}

pub(super) fn is_wloader_document(source: &RepositorySource) -> bool {
    package_path(source).is_some_and(|path| path.eq_ignore_ascii_case(WLOADER_SOURCE))
}

fn counterpart<'a>(
    config: &'a AppConfig,
    repo: &ModRepositoryConfig,
) -> Option<&'a ModRepositoryConfig> {
    if repo.download_mode != ModDownloadMode::Release
        || repo.plugin_guid.trim().is_empty()
        || !mod_repository_is_available(config, repo, &config.region)
    {
        return None;
    }
    let source_id = repo.source_id.as_deref()?;
    let mut sources = config
        .repository_sources
        .iter()
        .filter(|source| source.id == source_id);
    let source = sources.next()?;
    if sources.next().is_some()
        || (!replacements::is_official_root(config, source)
            && !replacements::was_authorized(config, source))
    {
        return None;
    }
    let opposite_region = match repo.region.as_deref()? {
        "cn" => "global",
        "global" => "cn",
        _ => return None,
    };
    let mut current = None;
    let mut opposite = None;
    for candidate in &config.repositories {
        if candidate.source_id != repo.source_id
            || !same_guid(&candidate.plugin_guid, &repo.plugin_guid)
            || candidate.download_mode != ModDownloadMode::Release
            || candidate.channel != repo.channel
            || candidate.install_target != repo.install_target
        {
            continue;
        }
        let Some(region) = candidate.region.as_deref() else {
            if mod_repository_is_available(config, candidate, &config.region) {
                return None;
            }
            continue;
        };
        if !mod_repository_is_available(config, candidate, region) {
            continue;
        }
        let slot = if region == opposite_region {
            &mut opposite
        } else if candidate.region == repo.region {
            &mut current
        } else {
            continue;
        };
        if slot.replace(candidate).is_some() {
            return None;
        }
    }
    let current = current?;
    let opposite = opposite?;
    (current.id == repo.id
        && current.provider == repo.provider
        && current.username.eq_ignore_ascii_case(&repo.username)
        && current.repository.eq_ignore_ascii_case(&repo.repository)
        && (opposite.provider != repo.provider
            || !opposite.username.eq_ignore_ascii_case(&repo.username)
            || !opposite.repository.eq_ignore_ascii_case(&repo.repository)))
    .then_some(opposite)
}

pub(crate) fn official_regional_mirror_target(
    config: &AppConfig,
    repo: &ModRepositoryConfig,
) -> bool {
    counterpart(config, repo).is_some()
}

/// The GUID pairs the two catalog entries. The old manifest's binding proves
/// which of those actual Release endpoints supplied the installation.
pub(crate) fn regional_mirror_binding(
    config: &AppConfig,
    repo: &ModRepositoryConfig,
    binding: &ModRepositoryBinding,
) -> bool {
    binding.is_valid()
        && counterpart(config, repo).is_some_and(|endpoint| {
            binding.matches_identity(endpoint) && binding.channel == endpoint.channel
        })
}

#[derive(Deserialize)]
struct BundledEndpoint {
    #[serde(flatten)]
    repository: ModRepositoryExport,
    #[serde(default)]
    release_asset_digests: BTreeMap<String, AssetDigests>,
}

fn bundled_wloader() -> Result<&'static [BundledEndpoint], String> {
    #[derive(Deserialize)]
    struct Document {
        repositories: Vec<BundledEndpoint>,
    }

    static WLOADER: OnceLock<Result<Vec<BundledEndpoint>, String>> = OnceLock::new();
    WLOADER
        .get_or_init(|| {
            let text = include_str!("../../resources/mods/mods-guojia99.toml");
            let document = toml::from_str::<Document>(text).map_err(|error| error.to_string())?;
            let endpoints = document
                .repositories
                .into_iter()
                .filter(|endpoint| {
                    same_guid(
                        &endpoint.repository.plugin_guid,
                        crate::mods::plugin_target::RUNTIME_WLOADER_GUID,
                    )
                })
                .collect::<Vec<_>>();
            if endpoints.iter().any(|endpoint| {
                endpoint.release_asset_digests.iter().any(|(tag, digests)| {
                    tag.trim().is_empty()
                        || tag.chars().any(char::is_control)
                        || digests.is_empty()
                        || digests.iter().any(|(name, digest)| {
                            name.trim().is_empty()
                                || name.contains(['/', '\\'])
                                || name.chars().any(char::is_control)
                                || crate::archive::normalize_sha256(digest).is_none()
                        })
                })
            }) {
                return Err("invalid bundled Release asset digest".into());
            }
            Ok(endpoints)
        })
        .as_ref()
        .map(Vec::as_slice)
        .map_err(|error| {
            log::error!("WLoader regional sources are invalid: {error}");
            "download.checksumFailed".into()
        })
}

fn matches_bundled_endpoint(repo: &ModRepositoryConfig, endpoint: &ModRepositoryExport) -> bool {
    repo.provider == endpoint.provider
        && repo.username.eq_ignore_ascii_case(&endpoint.username)
        && repo.repository.eq_ignore_ascii_case(&endpoint.repository)
        && repo.channel == endpoint.channel
        && repo.download_mode == endpoint.download_mode
        && repo.install_target == endpoint.install_target
        && same_guid(&repo.plugin_guid, &endpoint.plugin_guid)
        && normalize_repository_region(repo.region.as_deref())
            == normalize_repository_region(endpoint.region.as_deref())
}

pub(crate) fn regional_mirror_digests(
    repo: &ModRepositoryConfig,
    tag: &str,
) -> Result<Option<&'static AssetDigests>, String> {
    if repo.provider != Provider::Gitee
        || !same_guid(
            &repo.plugin_guid,
            crate::mods::plugin_target::RUNTIME_WLOADER_GUID,
        )
    {
        return Ok(None);
    }
    Ok(bundled_wloader()?
        .iter()
        .find(|endpoint| matches_bundled_endpoint(repo, &endpoint.repository))
        .and_then(|endpoint| endpoint.release_asset_digests.get(tag)))
}

pub(super) fn historical_primary_repo_key(repo: &ModRepositoryConfig) -> Option<String> {
    if repo.provider != Provider::Github
        || !bundled_wloader()
            .ok()?
            .iter()
            .any(|endpoint| matches_bundled_endpoint(repo, &endpoint.repository))
    {
        return None;
    }
    let mut historical = repo.clone();
    historical.region = None;
    Some(repo_key(&historical))
}

#[cfg(test)]
mod tests;
