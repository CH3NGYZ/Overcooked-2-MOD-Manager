use crate::app_state::AppState;
use crate::map_sources::{self, MapSourceContext, view::map_to_info};
use crate::models::{
    AppConfig, DeveloperSource, MapInfo, MapRepositoryConfig, Provider, PublicConfig,
    is_developer_source,
};
use tauri::State;

pub(super) fn sync_sources(config: &mut AppConfig) {
    crate::config::sync_developer_mod_sources(config);
    config.map_repositories.retain(|map| {
        !is_developer_source(map.source_id.as_deref())
            || map
                .source_id
                .as_deref()
                .and_then(|id| config.developer.active(id))
                .is_some_and(|source| source.kind != "mod")
    });
}

fn normalize(config: &AppConfig, mut source: DeveloperSource) -> Result<DeveloperSource, String> {
    if !config.developer.enabled {
        return Err("source.sourceMissing".into());
    }
    source.name = source.name.trim().to_string();
    source.url = source.url.trim().to_string();
    source.asset_base = source.asset_base.trim().to_string();
    source.watch_directory = source.watch_directory.trim().to_string();
    if source.kind != "local" {
        source.asset_base.clear();
        source.watch_directory.clear();
    } else if source.enabled && !source.watch_directory.is_empty() {
        map_sources::local::watch::validate_directory(&source.watch_directory)?;
    }
    if source.id.is_empty() {
        source.id = format!("dev-{}-{}", source.kind, uuid::Uuid::new_v4());
    } else if !config
        .developer
        .sources
        .iter()
        .any(|old| old.id == source.id && old.kind == source.kind)
    {
        return Err("source.sourceMissing".into());
    }
    let url = url::Url::parse(&source.url).map_err(|_| "direct.invalidUrl")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err("direct.invalidUrl".into());
    }
    match source.kind.as_str() {
        "local" => map_sources::local::validate(&source)?,
        "repository" | "document" => map_sources::remote::validate(&source)?,
        "mod" => {
            crate::repository_sources::developer::validate(&source)?;
            if config
                .repository_sources
                .iter()
                .any(|other| other.id != source.id && other.url == source.url)
            {
                return Err("source.addressExists".into());
            }
        }
        _ => return Err("direct.invalidUrl".into()),
    }
    source.url = url.to_string();
    if config.developer.sources.iter().any(|old| {
        old.id != source.id
            && old.kind == source.kind
            && if source.kind == "repository" {
                old.url
                    .trim_end_matches('/')
                    .trim_end_matches(".git")
                    .eq_ignore_ascii_case(source.url.trim_end_matches('/').trim_end_matches(".git"))
            } else {
                old.url == source.url
            }
    }) {
        return Err("source.addressExists".into());
    }
    Ok(source)
}

fn change(
    config: &mut AppConfig,
    source: Option<DeveloperSource>,
    remove_id: Option<String>,
) -> Result<(), String> {
    if !config.developer.enabled {
        return Err("source.sourceMissing".into());
    }
    let id = match (source, remove_id) {
        (Some(source), None) => {
            let source = normalize(config, source)?;
            let id = source.id.clone();
            if let Some(old) = config.developer.sources.iter_mut().find(|old| old.id == id) {
                *old = source;
            } else {
                config.developer.sources.push(source);
            }
            id
        }
        (None, Some(id)) => {
            let index = config
                .developer
                .sources
                .iter()
                .position(|old| old.id == id)
                .ok_or("source.sourceMissing")?;
            config.developer.sources.remove(index);
            id
        }
        _ => return Err("source.sourceMissing".into()),
    };
    config
        .map_repositories
        .retain(|map| map.source_id.as_deref() != Some(&id));
    sync_sources(config);
    Ok(())
}

#[tauri::command]
pub fn change_developer_source(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    source: Option<DeveloperSource>,
    remove_id: Option<String>,
) -> Result<PublicConfig, String> {
    let _guard = state.operation.lock().map_err(|_| "lock.poisoned")?;
    crate::mod_changes::guard::ensure_recovered(&state)?;
    let mut config = state.config.load().map_err(|e| e.to_string())?;
    change(&mut config, source, remove_id)?;
    state.config.save(&config).map_err(|e| e.to_string())?;
    state.asset_watch.sync(&app, &config.developer);
    Ok(state.config.public_config(&config))
}

async fn load_maps(
    state: &AppState,
    config: &AppConfig,
    source: &DeveloperSource,
) -> Result<Vec<MapRepositoryConfig>, String> {
    let policy = config
        .network_policy
        .clone()
        .map(Ok)
        .unwrap_or_else(crate::network_policy::NetworkPolicy::active)?;
    crate::network_policy::NetworkPolicy::in_snapshot(policy, async {
        if source.kind == "local" {
            return map_sources::local::load(source).await;
        }
        let client = crate::releases::build_client(config.network.api_timeout())
            .map_err(|e| e.to_string())?;
        let github = state.config.api_token(config, &Provider::Github);
        let gitee = state.config.api_token(config, &Provider::Gitee);
        let gitcode = state.config.api_token(config, &Provider::Gitcode);
        let pass_id = uuid::Uuid::new_v4().to_string();
        let ctx = MapSourceContext {
            observer: None,
            cache: &state.release_cache,
            config,
            client: &client,
            github_token: github.as_deref(),
            gitee_token: gitee.as_deref(),
            gitcode_token: gitcode.as_deref(),
            pass_id: Some(&pass_id),
            force: true,
            previous: &config.map_repositories,
        };
        let mut maps = map_sources::remote::load(source, &ctx, &config.region).await?;
        for map in &mut maps {
            if !map.release_derived && map_sources::map_is_available(map, &config.region) {
                match map_sources::fetch_map_release_data(&ctx, map).await {
                    Ok(fresh) => *map = fresh,
                    Err(error) => map.last_error = Some(error),
                }
            }
        }
        Ok(maps)
    })
    .await
}

#[derive(serde::Serialize)]
pub struct Probe {
    count: usize,
    name: String,
    latest: String,
}

#[tauri::command]
pub async fn probe_developer_source(
    state: State<'_, AppState>,
    source: DeveloperSource,
) -> Result<Probe, String> {
    let config = state.config.developer_probe_snapshot()?;
    let source = normalize(&config, source)?;
    if source.kind == "mod" {
        let count = crate::repository_sources::developer::probe(&state, &source).await?;
        return Ok(Probe {
            count,
            name: source.name,
            latest: String::new(),
        });
    }
    let maps = load_maps(&state, &config, &source).await?;
    let map = maps.first().ok_or("mapSource.mapMissing")?;
    if maps.len() == 1
        && let Some(error) = &map.last_error
    {
        return Err(error.clone());
    }
    Ok(Probe {
        count: if source.kind == "local" {
            map.cached_releases.len()
        } else {
            maps.len()
        },
        name: if maps.len() == 1 {
            map.name.clone()
        } else {
            map.source_name.clone()
        },
        latest: if maps.len() == 1 {
            map.cached_releases
                .first()
                .map(|r| r.tag_name.clone())
                .unwrap_or_default()
        } else {
            String::new()
        },
    })
}

#[tauri::command]
pub async fn refresh_developer_source(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<MapInfo>, String> {
    let snapshot = state.config.load().map_err(|e| e.to_string())?;
    let source = snapshot
        .developer
        .active(&id)
        .filter(|s| s.kind != "mod")
        .ok_or("source.sourceMissing")?;
    let maps = load_maps(&state, &snapshot, source).await?;
    let _guard = state.operation.lock().map_err(|_| "lock.poisoned")?;
    let mut config = state.config.load().map_err(|e| e.to_string())?;
    if config.developer.active(&id) != Some(source)
        || config.region != snapshot.region
        || config.data_provider != snapshot.data_provider
    {
        return Err("source.repositoryConfigChanged".into());
    }
    config
        .map_repositories
        .retain(|map| map.source_id.as_deref() != Some(&id));
    let mut result = Vec::new();
    for map in maps {
        if map.source_id.as_deref() != Some(&id)
            || config
                .map_repositories
                .iter()
                .any(|other| other.id == map.id)
        {
            return Err("source.addressExists".into());
        }
        if map_sources::map_is_available(&map, &config.region) {
            result.push(map_to_info(&map));
        }
        config.map_repositories.push(map);
    }
    state.config.save(&config).map_err(|e| e.to_string())?;
    Ok(result)
}

#[cfg(test)]
mod tests;
