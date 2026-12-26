//! Expose the same filtered catalog that the download and dependency code sees.
//! Never serialize AppConfig. Only the redacted public projection crosses the pipe.
use crate::{
    app_state::AppState,
    community,
    config::{explicit_repository, mod_repository_is_available, repository_source_is_available},
    models::{
        AppConfig, ModDownloadMode, ModRepositoryConfig, PublicConfig, RepositorySource,
        is_developer_source,
    },
    repository_sources::apply::import_repository_source_into_config,
};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet, VecDeque};
use tauri::{State, ipc::Channel};

#[derive(Serialize)]
pub(super) struct Catalog {
    #[serde(flatten)]
    config: PublicConfig,
    available_sources: Vec<String>,
    alternatives: BTreeMap<String, Vec<String>>,
    regional_repositories: Vec<ModRepositoryConfig>,
    community_enabled: bool,
}

fn applicable(config: &AppConfig, source: &RepositorySource) -> bool {
    !community::is_source(&source.id)
        && repository_source_is_available(config, source, &config.region)
        && (!is_developer_source(Some(&source.id)) || config.developer.active(&source.id).is_some())
}

fn project(state: &AppState, config: &AppConfig) -> Catalog {
    let mut public = state.config.public_config(config);
    let mut alternatives = BTreeMap::new();
    let mut regional_repositories = vec![];
    public.repositories.retain(|repo| {
        if !mod_repository_is_available(config, repo, &config.region) {
            if explicit_repository::selectable(config, repo) {
                regional_repositories.push(repo.clone());
            }
            return false;
        }
        if repo.repository_group.is_some() {
            let peers = config
                .repositories
                .iter()
                .filter(|other| {
                    explicit_repository::same_members(repo, other)
                        && explicit_repository::selectable(config, other)
                })
                .map(|other| other.id.clone())
                .collect::<Vec<_>>();
            if !peers.is_empty() {
                alternatives.insert(repo.id.clone(), peers);
            }
        }
        true
    });
    let available_sources = config
        .repository_sources
        .iter()
        .filter(|source| applicable(config, source))
        .map(|source| source.id.clone())
        .collect();
    Catalog {
        config: public,
        available_sources,
        alternatives,
        regional_repositories,
        community_enabled: community::DISCOVERY_ENABLED,
    }
}

pub(super) fn native_catalog(state: State<'_, AppState>) -> Result<Catalog, String> {
    let _guard = state.operation.lock().map_err(|_| "lock.poisoned")?;
    let config = state.config.load().map_err(|error| error.to_string())?;
    Ok(project(&state, &config))
}

#[derive(Serialize)]
pub(super) struct SourcePass {
    catalog: Catalog,
    targets: Vec<String>,
    errors: BTreeMap<String, String>,
}

fn children(config: &AppConfig, parent: Option<&str>) -> Vec<String> {
    config
        .repository_sources
        .iter()
        .filter(|source| source.parent_id.as_deref() == parent && applicable(config, source))
        .map(|source| source.id.clone())
        .collect()
}

// A document can add, remove or move children. Read its committed snapshot
// before enumerating them, and never schedule descendants of a failed parent.
pub(super) async fn native_refresh_sources(
    state: State<'_, AppState>,
    source_id: Option<String>,
    force: bool,
    progress: Channel<String>,
) -> Result<SourcePass, String> {
    let mut config = state.config.load().map_err(|e| e.to_string())?;
    let roots = match &source_id {
        Some(id) => vec![id.clone()],
        None => children(&config, None),
    };
    let mut queue = VecDeque::from(roots.clone());
    let mut visited = HashSet::new();
    let mut successful = HashSet::new();
    let mut errors = BTreeMap::new();
    while let Some(id) = queue.pop_front() {
        if !visited.insert(id.clone()) {
            continue;
        }
        state.app_updates.ensure_current()?;
        let Some(source) = config
            .repository_sources
            .iter()
            .find(|source| source.id == id && applicable(&config, source))
        else {
            errors.insert(id, "source.sourceMissing".into());
            continue;
        };
        let _ = progress.send(id.clone());
        let result = import_repository_source_into_config(
            &state,
            id.clone(),
            source.url.clone(),
            false,
            force && roots.contains(&id),
        )
        .await;
        let error = match result {
            Err(error) => Some(error),
            Ok(report) => report.access_error.or_else(|| {
                report
                    .preview
                    .and_then(|preview| (!preview.valid).then(|| preview.errors.join("\n")))
            }),
        };
        if let Some(error) = error {
            errors.insert(id, error);
            continue;
        }
        config = state.config.load().map_err(|e| e.to_string())?;
        queue.extend(children(&config, Some(&id)));
        successful.insert(id);
    }
    let catalog = native_catalog(state)?;
    let unsourced =
        source_id.is_none() && (roots.is_empty() || roots.iter().any(|id| successful.contains(id)));
    let targets = catalog
        .config
        .repositories
        .iter()
        .filter(|repo| {
            repo.download_mode == ModDownloadMode::Release
                && repo
                    .source_id
                    .as_deref()
                    .map_or(unsourced, |id| successful.contains(id))
        })
        .map(|repo| repo.id.clone())
        .collect();
    Ok(SourcePass {
        catalog,
        targets,
        errors,
    })
}
