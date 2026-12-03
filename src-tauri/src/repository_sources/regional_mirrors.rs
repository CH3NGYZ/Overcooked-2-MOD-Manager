//! Regional Release endpoints share plugin metadata but retain independent install bindings.
use super::{SourceLocation, package_document_path, replacements};
use crate::config::{mod_repository_is_available, normalize_repository_region, repo_key};
use crate::models::{
    AppConfig, AssetRule, ModDownloadMode, ModRepositoryBinding, ModRepositoryConfig,
    ModRepositoryExport, Provider, RepositorySource,
};
use serde::{Deserialize, Deserializer, de::Error as _};
use std::{collections::BTreeMap, sync::OnceLock};

const WLOADER_SOURCE: &str = "mods/mods-guojia99.toml";

type AssetDigests = BTreeMap<String, String>;

#[derive(Deserialize)]
struct RepositoryEntry {
    #[serde(flatten)]
    primary: ModRepositoryExport,
    #[serde(default)]
    mirror_primary_region: Option<String>,
    #[serde(default)]
    mirrors: Vec<Mirror>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mirror {
    provider: Provider,
    username: String,
    repository: String,
    region: String,
    asset_rules: Vec<AssetRule>,
    #[serde(default)]
    release_asset_digests: BTreeMap<String, AssetDigests>,
}

impl RepositoryEntry {
    fn project(mut self) -> Result<RegionalRepositories, &'static str> {
        let Some(primary_region) = self.mirror_primary_region.as_deref() else {
            if self.mirrors.is_empty() {
                return Ok(RegionalRepositories {
                    primary: self.primary,
                    mirror: None,
                });
            }
            return Err("mirrors require mirror_primary_region");
        };
        let [mirror] = self.mirrors.as_mut_slice() else {
            return Err("mirror_primary_region requires one regional mirror");
        };
        let primary_region = normalize_repository_region(Some(primary_region));
        let mirror_region = normalize_repository_region(Some(&mirror.region));
        if primary_region.is_empty()
            || mirror_region.is_empty()
            || primary_region == mirror_region
            || self
                .primary
                .region
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
            || self.primary.download_mode != ModDownloadMode::Release
            || self.primary.plugin_guid.trim().is_empty()
            || self.primary.provider == mirror.provider
        {
            return Err("mirrors require a Release plugin and different providers and regions");
        }
        for (tag, digests) in &mirror.release_asset_digests {
            if tag.trim().is_empty()
                || tag.chars().any(char::is_control)
                || digests.is_empty()
                || digests.iter().any(|(name, digest)| {
                    name.trim().is_empty()
                        || name.contains(['/', '\\'])
                        || name.chars().any(char::is_control)
                        || crate::archive::normalize_sha256(digest).is_none()
                })
            {
                return Err("invalid regional mirror Release asset digest");
            }
        }
        self.primary.region = Some(primary_region);
        let mut repository = self.primary.clone();
        repository.provider = mirror.provider.clone();
        repository.username.clone_from(&mirror.username);
        repository.repository.clone_from(&mirror.repository);
        repository.region = Some(mirror_region);
        repository.asset_rules.clone_from(&mirror.asset_rules);
        repository.release_prerelease_metadata.clear();
        Ok(RegionalRepositories {
            primary: self.primary,
            mirror: Some((
                repository,
                std::mem::take(&mut mirror.release_asset_digests),
            )),
        })
    }
}

struct RegionalRepositories {
    primary: ModRepositoryExport,
    mirror: Option<(ModRepositoryExport, BTreeMap<String, AssetDigests>)>,
}

pub(super) fn deserialize_repositories<'de, D>(
    deserializer: D,
) -> Result<Vec<ModRepositoryExport>, D::Error>
where
    D: Deserializer<'de>,
{
    let mut repositories = Vec::new();
    for entry in Vec::<RepositoryEntry>::deserialize(deserializer)? {
        let RegionalRepositories { primary, mirror } = entry.project().map_err(D::Error::custom)?;
        repositories.push(primary);
        repositories.extend(mirror.map(|(entry, _)| entry));
    }
    Ok(repositories)
}

fn bundled_wloader() -> Result<&'static RegionalRepositories, String> {
    #[derive(Deserialize)]
    struct Document {
        repositories: Vec<RepositoryEntry>,
    }

    static WLOADER: OnceLock<Result<RegionalRepositories, String>> = OnceLock::new();
    WLOADER
        .get_or_init(|| {
            let text = include_str!("../../resources/mods/mods-guojia99.toml");
            let document = toml::from_str::<Document>(text).map_err(|error| error.to_string())?;
            let mut entries = document.repositories.into_iter().filter(|entry| {
                entry
                    .primary
                    .plugin_guid
                    .eq_ignore_ascii_case(crate::mods::plugin_target::RUNTIME_WLOADER_GUID)
            });
            let Some(entry) = entries.next() else {
                return Err("missing bundled WLoader source".into());
            };
            if entries.next().is_some() {
                return Err("ambiguous bundled WLoader source".into());
            }
            let regional = entry.project().map_err(str::to_owned)?;
            if regional.mirror.is_none() {
                return Err("missing bundled WLoader mirror".into());
            }
            Ok(regional)
        })
        .as_ref()
        .map_err(|error| {
            log::error!("WLoader regional sources are invalid: {error}");
            "download.checksumFailed".into()
        })
}

fn same_release_line(binding: &ModRepositoryBinding, export: &ModRepositoryExport) -> bool {
    binding.provider == export.provider
        && binding.owner.eq_ignore_ascii_case(&export.username)
        && binding.repository.eq_ignore_ascii_case(&export.repository)
        && binding.channel == export.channel
}

fn matches_endpoint(repo: &ModRepositoryConfig, endpoint: &ModRepositoryExport) -> bool {
    repo.provider == endpoint.provider
        && repo.username.eq_ignore_ascii_case(&endpoint.username)
        && repo.repository.eq_ignore_ascii_case(&endpoint.repository)
        && repo.channel == endpoint.channel
        && repo.download_mode == endpoint.download_mode
        && repo.plugin_guid.eq_ignore_ascii_case(&endpoint.plugin_guid)
}

fn matches_projected_endpoint(repo: &ModRepositoryConfig, endpoint: &ModRepositoryExport) -> bool {
    matches_endpoint(repo, endpoint)
        && repo.region == endpoint.region
        && repo.install_target == endpoint.install_target
}

pub(super) fn is_wloader_document(source: &RepositorySource) -> bool {
    SourceLocation::parse(&source.url)
        .ok()
        .and_then(|location| package_document_path(&location))
        .is_some_and(|path| path.eq_ignore_ascii_case(WLOADER_SOURCE))
}

fn counterpart(
    config: &AppConfig,
    repo: &ModRepositoryConfig,
) -> Option<&'static ModRepositoryExport> {
    if !repo
        .plugin_guid
        .eq_ignore_ascii_case(crate::mods::plugin_target::RUNTIME_WLOADER_GUID)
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
        || !is_wloader_document(source)
        || !replacements::was_authorized(config, source)
    {
        return None;
    }
    let declared = bundled_wloader().ok()?;
    let (mirror, _) = declared.mirror.as_ref()?;
    if matches_projected_endpoint(repo, &declared.primary) {
        Some(mirror)
    } else if matches_projected_endpoint(repo, mirror) {
        Some(&declared.primary)
    } else {
        None
    }
}

pub(crate) fn official_regional_mirror_target(
    config: &AppConfig,
    repo: &ModRepositoryConfig,
) -> bool {
    counterpart(config, repo).is_some()
}

/// Historical manifests identify the actual Release coordinates and channel.
/// In particular, an older GitHub install did not record a region.
pub(crate) fn regional_mirror_binding(
    config: &AppConfig,
    repo: &ModRepositoryConfig,
    binding: &ModRepositoryBinding,
) -> bool {
    binding.is_valid()
        && counterpart(config, repo).is_some_and(|endpoint| same_release_line(binding, endpoint))
}

pub(crate) fn regional_mirror_digests(
    repo: &ModRepositoryConfig,
    tag: &str,
) -> Result<Option<&'static AssetDigests>, String> {
    if repo.provider != Provider::Gitee
        || !repo
            .plugin_guid
            .eq_ignore_ascii_case(crate::mods::plugin_target::RUNTIME_WLOADER_GUID)
    {
        return Ok(None);
    }
    Ok(bundled_wloader()?
        .mirror
        .as_ref()
        .filter(|(endpoint, _)| matches_endpoint(repo, endpoint))
        .and_then(|(_, digests)| digests.get(tag)))
}

pub(super) fn historical_primary_repo_key(repo: &ModRepositoryConfig) -> Option<String> {
    if !repo
        .plugin_guid
        .eq_ignore_ascii_case(crate::mods::plugin_target::RUNTIME_WLOADER_GUID)
    {
        return None;
    }
    let declared = bundled_wloader().ok()?;
    if !matches_projected_endpoint(repo, &declared.primary) {
        return None;
    }
    let mut historical = repo.clone();
    historical.region = None;
    Some(repo_key(&historical))
}

#[cfg(test)]
mod tests;
