//! Developer MOD roots and their derived source trees share the normal refresh pipeline.
use super::{RepositorySourceDocument, source_address_key};
use crate::config::{ConfigError, repository_address_key};
use crate::models::{AppConfig, DeveloperSource, ModRepositoryExport, RepositorySource};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

mod remote;
pub(crate) use remote::{load, load_public_document, url as public_document_url};

pub(crate) async fn probe(
    state: &crate::app_state::AppState,
    source: &DeveloperSource,
) -> Result<usize, String> {
    let config = state.config.developer_probe_snapshot()?;
    if !config.developer.enabled
        || !source.enabled
        || config
            .developer
            .sources
            .iter()
            .any(|saved| saved.id == source.id && !saved.enabled)
    {
        return Err("source.sourceMissing".into());
    }
    validate(source)?;
    let location = super::SourceLocation::parse(&source.url).map_err(|error| error.to_string())?;
    let policy = config
        .network_policy
        .clone()
        .map(Ok)
        .unwrap_or_else(crate::network_policy::NetworkPolicy::active)?;
    crate::network_policy::NetworkPolicy::in_snapshot(policy, async {
        let mut document = load(&source.id, &location, &Default::default(), &config.network)
            .await
            .map_err(|error| error.to_string())?;
        filter_repositories(&config, &source.id, &mut document.repositories);
        let count = document.repositories.len() + document.repository_sources.len();
        if count == 0 {
            return Err("source.addressExists".into());
        }
        Ok(count)
    })
    .await
}

pub(crate) fn managed(id: &str) -> bool {
    id.starts_with("dev-mod-")
}

// A regular bundle does not carry the opt-in declaration that owns these rows.
pub(crate) fn exclude_managed_imports(bundle: &mut crate::models::ModRepositoryBundle) {
    bundle
        .repository_sources
        .retain(|source| !managed(&source.id) && !source.parent_id.as_deref().is_some_and(managed));
    bundle
        .repositories
        .retain(|repo| !repo.source_id.as_deref().is_some_and(managed));
}

pub(crate) fn validate(source: &DeveloperSource) -> Result<(), String> {
    if source.kind != "mod"
        || !source.id.strip_prefix("dev-mod-").is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
    {
        return Err("config.repositoryIdInvalid".into());
    }
    remote::url(&source.url)
        .map(|_| ())
        .map_err(|_| "direct.invalidUrl".into())
}

// Descendants keep the root namespace even after a batch clear has removed the tree.
fn root_id(id: &str) -> &str {
    id.split_once('.').map_or(id, |(root, _)| root)
}

pub(crate) fn check_active(config: &AppConfig, source: &RepositorySource) -> Result<(), String> {
    if !managed(&source.id) {
        return Ok(());
    }
    let root = root_id(&source.id);
    let declaration = config
        .developer
        .active(root)
        .ok_or("source.sourceMissing")?;
    validate(declaration)?;
    if source.builtin
        || !config.repository_sources.iter().any(|item| {
            item.id == root
                && item.parent_id.is_none()
                && !item.builtin
                && item.url == declaration.url
        })
    {
        return Err("source.addressMismatch".into());
    }
    Ok(())
}

pub(crate) fn sync(config: &mut AppConfig) -> bool {
    let mut roots: Vec<RepositorySource> = Vec::new();
    let mut addresses = config
        .repository_sources
        .iter()
        .filter(|item| !managed(&item.id))
        .map(|item| source_address_key(&item.url, item.region.as_deref()))
        .collect::<HashSet<_>>();
    for source in &config.developer.sources {
        if !config.developer.enabled
            || !source.enabled
            || validate(source).is_err()
            || roots.iter().any(|root| root.id == source.id)
            || !addresses.insert(source_address_key(&source.url, None))
        {
            continue;
        }
        let name = if source.name.trim().is_empty() {
            &source.url
        } else {
            source.name.trim()
        };
        roots.push(RepositorySource {
            id: source.id.clone(),
            nickname: name.to_owned(),
            nickname_i18n: [("zh-CN".into(), name.to_owned())].into(),
            note_i18n: Default::default(),
            network_plan: Default::default(),
            url: source.url.clone(),
            region: None,
            builtin: false,
            parent_id: None,
        });
    }
    let retained = roots
        .iter()
        .filter(|root| {
            config.repository_sources.iter().any(|old| {
                old.id == root.id && old.url == root.url && old.parent_id.is_none() && !old.builtin
            })
        })
        .map(|root| root.id.clone())
        .collect::<HashSet<_>>();
    let stale = |id: &str| managed(id) && !retained.contains(root_id(id));
    let mut removed = config
        .repository_sources
        .iter()
        .filter(|s| stale(&s.id))
        .map(|s| s.id.clone())
        .collect::<HashSet<_>>();
    // Also clean descendants from older snapshots without a namespaced ID.
    while !removed.is_empty() {
        let before = removed.len();
        for source in &config.repository_sources {
            if source
                .parent_id
                .as_ref()
                .is_some_and(|parent| removed.contains(parent))
            {
                removed.insert(source.id.clone());
            }
        }
        if removed.len() == before {
            break;
        }
    }
    let discard = |id: &str| stale(id) || removed.contains(id);
    let mut dropped = HashSet::new();
    config.repositories.retain(|repo| {
        if repo.source_id.as_deref().is_some_and(discard) {
            dropped.insert(repo.id.clone());
            return false;
        }
        true
    });
    config.source_repository_ids.retain(|key, id| {
        // source_repository_key stores a byte length before the source ID.
        let owner = key
            .split_once(':')
            .and_then(|(len, rest)| rest.get(..len.parse::<usize>().ok()?));
        if owner.is_some_and(discard) {
            dropped.insert(id.clone());
            return false;
        }
        true
    });
    for id in &dropped {
        if !config.source_repository_ids.values().any(|kept| kept == id) {
            config.staged_release_cache.remove(id);
        }
    }
    config
        .repository_sources
        .retain(|item| !removed.contains(&item.id));
    let mut changed = !removed.is_empty() || !dropped.is_empty();
    for root in roots {
        if let Some(old) = config
            .repository_sources
            .iter_mut()
            .find(|s| s.id == root.id)
        {
            if *old != root {
                *old = root;
                changed = true;
            }
        } else {
            config.repository_sources.push(root);
            changed = true;
        }
    }
    changed
}

fn prepare_document(
    parent: &str,
    document: &mut RepositorySourceDocument,
) -> Result<(), ConfigError> {
    for child in &mut document.repository_sources {
        remote::url(&child.url)?;
        // Local IDs cannot collide with the official tree, other roots or reserved community IDs.
        let key = Sha256::digest(format!("{parent}\0{}\0{}", child.id, child.url));
        child.id = format!("{}.{key:x}", root_id(parent));
        child.builtin = Some(false);
    }
    for repo in &mut document.repositories {
        repo.source_id = None;
        repo.replaces.clear();
    }
    Ok(())
}

fn coordinate(repo: &ModRepositoryExport) -> (&'static str, String, String, String) {
    repository_address_key(&repo.provider, &repo.username, &repo.repository, None)
}

// Check at commit time too. Another source may have completed while this one was loading.
pub(crate) fn filter_repositories(
    config: &AppConfig,
    id: &str,
    repos: &mut Vec<ModRepositoryExport>,
) {
    if repos.is_empty() {
        return;
    }
    let mut occupied = super::bundled_repository_configs()
        .iter()
        .map(coordinate)
        .collect::<HashSet<_>>();
    occupied.extend(
        config
            .repositories
            .iter()
            .filter(|repo| repo.source_id.as_deref() != Some(id))
            .map(|repo| {
                repository_address_key(&repo.provider, &repo.username, &repo.repository, None)
            }),
    );
    // Keep valid channel/region variants within this document, but never accept a second owner.
    let mut seen = HashSet::new();
    repos.retain(|repo| {
        !occupied.contains(&coordinate(repo))
            && seen.insert((
                repository_address_key(
                    &repo.provider,
                    &repo.username,
                    &repo.repository,
                    repo.region.as_deref(),
                ),
                repo.channel,
            ))
    });
}

pub(crate) fn yield_to_existing_sources(config: &mut AppConfig, repos: &[ModRepositoryExport]) {
    if repos.is_empty()
        || !config
            .repositories
            .iter()
            .any(|repo| repo.source_id.as_deref().is_some_and(managed))
    {
        return;
    }
    let incoming = repos.iter().map(coordinate).collect::<HashSet<_>>();
    config.repositories.retain(|repo| {
        !repo.source_id.as_deref().is_some_and(managed)
            || !incoming.contains(&repository_address_key(
                &repo.provider,
                &repo.username,
                &repo.repository,
                None,
            ))
    });
}

#[cfg(test)]
mod tests;
