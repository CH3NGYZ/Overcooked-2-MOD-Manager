//! Pair ordinary Release entries in the official catalog by plugin identity.
use super::{SourceLocation, package_document_path, replacements};
use crate::config::{
    mod_repository_is_available, normalize_repository_region, repo_key, same_repository_group,
};
use crate::mod_changes::evaluate::same_guid;
use crate::models::{
    AppConfig, ModDownloadMode, ModRepositoryBinding, ModRepositoryConfig, ModRepositoryExport,
    Provider, RepositorySource,
};
use std::{collections::BTreeMap, sync::OnceLock};

const WLOADER_SOURCE: &str = "mods/mods-guojia99.toml";
type AssetDigests = BTreeMap<String, String>;

fn package_path(source: &RepositorySource) -> Option<String> {
    package_document_path(&SourceLocation::parse(&source.url).ok()?)
}

pub(super) fn is_wloader_document(source: &RepositorySource) -> bool {
    package_path(source).is_some_and(|path| path.eq_ignore_ascii_case(WLOADER_SOURCE))
}

fn official_source(config: &AppConfig, repo: &ModRepositoryConfig) -> bool {
    let Some(source_id) = repo.source_id.as_deref() else {
        return false;
    };
    let mut sources = config
        .repository_sources
        .iter()
        .filter(|source| source.id == source_id);
    sources.next().is_some_and(|source| {
        sources.next().is_none()
            && (replacements::is_official_root(config, source)
                || replacements::was_authorized(config, source))
    })
}

pub(crate) fn official_release_group(config: &AppConfig, repo: &ModRepositoryConfig) -> bool {
    repo.repository_group
        .as_deref()
        .is_some_and(|group| !group.trim().is_empty())
        && repo.download_mode == ModDownloadMode::Release
        && !repo.plugin_guid.trim().is_empty()
        && official_source(config, repo)
}

/// A deliberate switch names both endpoints; only the trusted declaration can
/// authorize replacing files belonging to another publisher's Release.
pub(crate) fn official_group_switch(
    config: &AppConfig,
    next: &ModRepositoryConfig,
    previous: &ModRepositoryConfig,
) -> bool {
    official_release_group(config, next)
        && crate::config::explicit_repository::same_members(next, previous)
        && (next.provider != previous.provider
            || !next.username.eq_ignore_ascii_case(&previous.username)
            || !next.repository.eq_ignore_ascii_case(&previous.repository))
        && crate::config::explicit_repository::selectable(config, next)
        && mod_repository_is_available(
            config,
            previous,
            previous.region.as_deref().unwrap_or(&config.region),
        )
}

fn counterpart<'a>(
    config: &'a AppConfig,
    repo: &ModRepositoryConfig,
) -> Option<&'a ModRepositoryConfig> {
    if repo.download_mode != ModDownloadMode::Release
        || repo.plugin_guid.trim().is_empty()
        || !mod_repository_is_available(config, repo, &config.region)
        || !official_source(config, repo)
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
    // Never bridge an explicit group to a different declaration. Keep the
    // unique GUID-based pairing only for two legacy, ungrouped entries.
    if current.repository_group != repo.repository_group
        || ((current.repository_group.is_some() || opposite.repository_group.is_some())
            && !same_repository_group(current, opposite))
    {
        return None;
    }
    (current.id == repo.id
        && opposite.id != current.id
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

/// Trust the catalog pair, not a guess about which endpoint supplied a loose DLL.
pub(crate) fn official_regional_mirror_pair(
    config: &AppConfig,
    left: &ModRepositoryConfig,
    right: &ModRepositoryConfig,
) -> bool {
    counterpart(config, left).is_some_and(|peer| peer.id == right.id)
        || counterpart(config, right).is_some_and(|peer| peer.id == left.id)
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

// Older saved WLoader installations have no digest field. Retain the original
// built-in pins and historical ID migration for both source document formats.
fn bundled_wloader() -> Result<&'static [ModRepositoryExport], String> {
    static WLOADER: OnceLock<Result<Vec<ModRepositoryExport>, String>> = OnceLock::new();
    WLOADER
        .get_or_init(|| {
            let text = include_str!("../../resources/mods/mods-guojia99.toml");
            let location = SourceLocation::Bundled(WLOADER_SOURCE.into());
            let mut document = super::document::decode_mod_source(text, &location)?;
            document.repositories.retain(|repo| {
                same_guid(
                    &repo.plugin_guid,
                    crate::mods::plugin_target::RUNTIME_WLOADER_GUID,
                )
            });
            for repo in &document.repositories {
                crate::config::validate_release_asset_digests(repo).map_err(|e| e.to_string())?;
            }
            Ok(document.repositories)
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

pub(crate) fn regional_mirror_digests<'a>(
    repo: &'a ModRepositoryConfig,
    tag: &str,
) -> Result<Option<&'a AssetDigests>, String> {
    if repo.download_mode != ModDownloadMode::Release {
        return Ok(None);
    }
    let declared = repo.release_asset_digests.get(tag);
    if repo.provider != Provider::Gitee
        || !same_guid(
            &repo.plugin_guid,
            crate::mods::plugin_target::RUNTIME_WLOADER_GUID,
        )
    {
        return Ok(declared);
    }
    let mut matches = bundled_wloader()?
        .iter()
        .filter(|endpoint| matches_bundled_endpoint(repo, endpoint));
    let pinned = matches
        .next()
        .and_then(|endpoint| endpoint.release_asset_digests.get(tag));
    // A source or restored backup must not replace or partially shadow a built-in pin.
    if matches.next().is_some() {
        return Err("download.checksumFailed".into());
    }
    if let (Some(pins), Some(actual)) = (pinned, declared) {
        if pins.len() != actual.len() {
            return Err("download.checksumFailed".into());
        }
        for (name, digest) in pins {
            let hex = actual
                .get(name)
                .and_then(|value| crate::archive::normalize_sha256(value))
                .ok_or("download.checksumFailed")?;
            crate::archive::validate_download_digest(hex, digest)?;
        }
    }
    Ok(pinned.or(declared))
}

pub(super) fn historical_primary_repo_key(repo: &ModRepositoryConfig) -> Option<String> {
    if repo.provider != Provider::Github
        || !bundled_wloader()
            .ok()?
            .iter()
            .any(|endpoint| matches_bundled_endpoint(repo, endpoint))
    {
        return None;
    }
    let mut historical = repo.clone();
    historical.region = None;
    Some(repo_key(&historical))
}

#[cfg(test)]
mod tests;
