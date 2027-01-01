//! Refresh and persist the Release snapshot of one explicitly named MOD repository.
use crate::app_state::AppState;
use crate::config::{explicit_repository::selectable, unique_mod_repository_by_id};
use crate::models::{
    ModDownloadMode, ModRepositoryReleaseProgress, ModRepositoryReleaseSnapshot,
    ReleaseRefreshError,
};
use crate::release_cache::freshness::{RELEASE_CACHE_TTL_MS, cache_is_fresh_until, now_millis};
use crate::releases;
use futures_util::FutureExt;
use tauri::ipc::Channel;

pub(crate) async fn refresh(
    state: &AppState,
    repository_id: String,
    force: bool,
    on_update: Option<Channel<ModRepositoryReleaseProgress>>,
) -> Result<ModRepositoryReleaseSnapshot, ReleaseRefreshError> {
    let selection = state.config.data_selection();
    let snapshot = state.config.load_or_default();
    let policy = snapshot
        .network_policy
        .clone()
        .map(Ok)
        .unwrap_or_else(|| crate::network_policy::NetworkPolicy::active())?;
    let work = crate::network_policy::NetworkPolicy::in_snapshot(policy, async {
        log::info!(
            "开始刷新仓库 Release：仓库={}，跳过缓存={}",
            repository_id,
            force
        );
        // Keep region, credentials and network policy from the same entry snapshot.
        let config = snapshot;
        let progress_channel = on_update.clone();
        let repo = unique_mod_repository_by_id(&config, &repository_id)
            .ok_or("source.repositoryMissing")?;
        // 这里只刷新指定 ID；默认调度仍只枚举当前地区的可用仓库。
        if !selectable(&config, repo) {
            return Err("source.repositoryUnavailableInRegion".into());
        }
        if repo.download_mode == ModDownloadMode::RepositoryFile {
            log::debug!("跳过仓库文件模式的 Release 刷新：仓库={}", repo.name);
            return Err(crate::locale_tag::with_params(
                "source.fileModeNoVersion",
                &[("repo", &repo.name.to_string())],
            )
            .into());
        }

        // Failures keep the previous snapshot but make the next read retry the API.
        if !force
            && repo.last_error.is_none()
            && cache_is_fresh_until(
                repo.releases_cached_at,
                repo.releases_cache_expires_at,
                now_millis(),
                RELEASE_CACHE_TTL_MS,
            )
        {
            log::info!(
                "仓库 Release 命中缓存：仓库={}，数量={}，缓存时间={:?}",
                repo.name,
                repo.cached_releases.len(),
                repo.releases_cached_at
            );
            if let Some(channel) = &progress_channel {
                let _ = channel.send(ModRepositoryReleaseProgress {
                    repository_id: repository_id.clone(),
                    page: 0,
                    per_page: None,
                    releases: repo.cached_releases.clone(),
                    history: None,
                    complete: true,
                    error: None,
                });
            }
            return Ok(ModRepositoryReleaseSnapshot {
                cached_releases: repo.cached_releases.clone(),
                cached_releases_complete: repo.cached_releases_complete,
                release_prerelease_metadata: repo.release_prerelease_metadata.clone(),
            });
        }

        let client =
            releases::build_client(config.network.api_timeout()).map_err(|e| e.to_string())?;
        let token = state.config.mod_repository_api_token(&config, repo);
        log::debug!(
            "请求仓库完整 Release 历史：仓库={}，平台={:?}",
            repo.name,
            repo.provider
        );
        let previous_tag_times = releases::tag_times_from_releases(&repo.cached_releases, None);
        let publish_page = |page: &crate::release_cache::ReleasePageUpdate| {
            if let Some(channel) = &progress_channel {
                let _ = channel.send(ModRepositoryReleaseProgress {
                    repository_id: repository_id.clone(),
                    page: page.number,
                    per_page: (page.size != 0).then_some(page.size),
                    releases: releases::filter_channel(
                        page.releases.as_ref().clone(),
                        &repo.channel,
                    ),
                    history: Some(releases::filter_channel(
                        page.history.as_ref().clone(),
                        &repo.channel,
                    )),
                    complete: false,
                    error: None,
                });
            }
        };
        let page_observer = progress_channel
            .as_ref()
            .map(|_| &publish_page as &crate::release_cache::ReleasePageReader<'_>);
        let fetched = releases::cached_releases_with_pages_limit(
            &state.release_cache,
            &client,
            &releases::RepositoryRequest::from(repo),
            &config.region,
            token.as_deref(),
            None,
            force,
            Some(&previous_tag_times),
            Some(repo.max_release_count.max(1)),
            Some(config.data_provider),
            page_observer,
        )
        .await
        .map(|(snapshot, expires_at)| {
            (
                releases::project_mod_releases(snapshot.as_ref().clone(), &repo.channel),
                expires_at,
            )
        });

        let _cache_guard = state.repository_cache.lock().await;
        let _operation_guard = state
            .operation
            .lock()
            .map_err(|_| "lock.poisoned".to_string())?;
        let mut latest_config = state.config.load_or_default();
        let latest_repo = unique_mod_repository_by_id(&latest_config, &repository_id)
            .ok_or("source.repositoryRemoved")?;
        if state.config.data_selection() != selection
            || latest_config.region != config.region
            || latest_config.data_provider != config.data_provider
            || !selectable(&latest_config, latest_repo)
            || latest_repo.source_id != repo.source_id
            || latest_repo.repository_group != repo.repository_group
            || latest_repo.plugin_guid != repo.plugin_guid
            || latest_repo.username != repo.username
            || latest_repo.repository != repo.repository
            || latest_repo.provider != repo.provider
            || latest_repo.channel != repo.channel
            || latest_repo.download_mode != repo.download_mode
            || latest_repo.max_release_count != repo.max_release_count
            || latest_repo.network_plan != repo.network_plan
        {
            return Err("source.repositoryConfigChanged".into());
        }

        let latest_repo = latest_config
            .repositories
            .iter_mut()
            .find(|item| item.id == repository_id)
            .ok_or("source.repositoryRemoved")?;
        latest_repo.etag = None;
        match fetched {
            Ok((snapshot, expires_at)) => {
                latest_repo.cached_releases = snapshot.cached_releases.clone();
                latest_repo.cached_releases_complete = snapshot.cached_releases_complete;
                latest_repo.release_prerelease_metadata =
                    snapshot.release_prerelease_metadata.clone();
                // 只有真正拿到结果才刷新时间戳，失败的刷新不能延长有效期。
                latest_repo.releases_cached_at = Some(now_millis());
                latest_repo.releases_cache_expires_at = Some(expires_at);
                latest_repo.last_error = None;
                latest_config.staged_release_cache.remove(&repository_id);
                state
                    .config
                    .save(&latest_config)
                    .map_err(|error| error.to_string())?;
                if let Some(channel) = &progress_channel {
                    let _ = channel.send(ModRepositoryReleaseProgress {
                        repository_id: repository_id.clone(),
                        page: 0,
                        per_page: None,
                        history: None,
                        releases: snapshot.cached_releases.clone(),
                        complete: true,
                        error: None,
                    });
                }
                log::info!(
                    "仓库 Release 刷新完成：仓库={}，数量={}",
                    repo.name,
                    snapshot.cached_releases.len()
                );
                Ok(snapshot)
            }
            Err(error) => {
                log::error!("仓库 Release 刷新失败：仓库={}，原因={}", repo.name, error);
                let message = error.to_string();
                latest_repo.last_error = Some(message.clone());
                state
                    .config
                    .save(&latest_config)
                    .map_err(|save_error| save_error.to_string())?;
                if let Some(channel) = &progress_channel {
                    let _ = channel.send(ModRepositoryReleaseProgress {
                        repository_id: repository_id.clone(),
                        page: 0,
                        per_page: None,
                        history: None,
                        releases: Vec::new(),
                        complete: true,
                        error: Some(message),
                    });
                }
                Err(error)
            }
        }
    });
    state
        .config
        .in_data_selection(selection, work.map(Ok))
        .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use tauri::ipc::InvokeError;

    #[tokio::test]
    async fn mod_refresh_marks_only_the_rejection_for_an_unavailable_listing_route() {
        let root = tempfile::tempdir().unwrap();
        let state =
            AppState::with_config(crate::config::ConfigService::for_test(root.path().into()));
        let mut config = state.config.load().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let repo = serde_json::from_value(json!({
            "id": id, "name": "Fixture", "provider": "gitee",
            "username": "fixture", "repository": "mod", "install_target": "BepInEx/plugins",
            "enabled": true, "builtin": false, "releases_cached_at": 123,
            "network_plan": {
                "mainland": "missing-fixture-plan", "international": "missing-fixture-plan"
            }
        }))
        .unwrap();
        config.repositories = vec![repo];
        state.config.save(&config).unwrap();

        let pages = Arc::new(Mutex::new(Vec::new()));
        let received = pages.clone();
        let on_update = Channel::new(move |body| {
            received
                .lock()
                .unwrap()
                .push(body.deserialize::<ModRepositoryReleaseProgress>().unwrap());
            Ok(())
        });
        let error = refresh(&state, id, true, Some(on_update))
            .await
            .unwrap_err();
        let message = "Release operation failed: proxy.validationFailed";
        assert_eq!(
            InvokeError::from(error).0,
            json!({"message": message, "release_source_failed": true})
        );
        let stored = state.config.load().unwrap().repositories.remove(0);
        assert_eq!(stored.last_error.as_deref(), Some(message));
        assert_eq!(stored.releases_cached_at, Some(123));
        let pages = pages.lock().unwrap();
        assert_eq!(pages.len(), 1);
        assert!(pages[0].complete);
        assert_eq!(pages[0].error.as_deref(), Some(message));
    }
}
