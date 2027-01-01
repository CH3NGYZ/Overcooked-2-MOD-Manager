use crate::app_state::AppState;
use crate::map_sources::alternatives::{
    check_selection, discovery_anchor, map_is_selectable, preserve_other_region,
    same_refresh_identity,
};
use crate::map_sources::progress::{
    MapTreeProgress, first_page_failed, mark_install_preview, same_declaration,
};
use crate::map_sources::view::{map_history_to_info, map_to_info};
use crate::models::{
    AppConfig, MapInfo, MapReleaseProgress, MapRepositoryConfig, Provider, ReleaseRefreshError,
};
use crate::release_cache::freshness::RELEASE_CACHE_TTL_MS;
use crate::release_cache::freshness::now_millis;
use crate::releases;
use futures_util::FutureExt;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::State;

#[cfg(test)]
mod task_tests;

/// 列出当前地区可用的地图（含 Release 缓存）。
///
/// 只读：不发起网络请求。缓存为空时界面显示「待检查」，用户点刷新才抓。
///
/// 这里**不再扫描 BepInEx/plugins**：以前为了算 `unmet_frameworks` 会调用
/// `installed_plugin_versions`，而它内部是全量 MOD 扫描（读所有 DLL 的
/// BepInEx 元数据 + 安装清单）。地图页因此要等一次与地图无关的扫描。
/// 依赖判定改由前端用 Dashboard 已扫好的 MOD 列表计算，两边共用同一份
/// 关系判定实现，结论不会分叉。
#[tauri::command]
pub fn get_maps(state: State<'_, AppState>) -> Result<Vec<MapInfo>, String> {
    // A failed cache read must not masquerade as a successfully read empty list.
    let config = state.config.load().map_err(|error| error.to_string())?;
    Ok(catalog_info(config))
}

fn regional_info(map: &MapRepositoryConfig, region: &str) -> MapInfo {
    let mut info = map_to_info(map);
    info.region_alternative = !crate::map_sources::map_is_available(map, region);
    info
}

fn regional_history_info(map: &MapRepositoryConfig, region: &str) -> MapInfo {
    let mut info = map_history_to_info(map);
    info.region_alternative = !crate::map_sources::map_is_available(map, region);
    info
}

fn catalog_info(config: AppConfig) -> Vec<MapInfo> {
    let maps = crate::map_sources::available_maps(&config, &config.region);
    log::debug!("地图列表读取完成：数量={}", maps.len());
    maps.iter()
        .map(|map| regional_info(map, &config.region))
        .collect()
}

/// 用户主动查找其他地区来源；发行地图包可一并补齐同源同仓地图，不切换地区或安装绑定。
#[tauri::command]
pub async fn discover_map_sources(
    state: State<'_, AppState>,
    map_id: String,
    pass_id: Option<String>,
    force: Option<bool>,
) -> Result<Vec<MapInfo>, String> {
    let snapshot = state.config.load().map_err(|error| error.to_string())?;
    discovery_anchor(&snapshot, &map_id)?;
    let selection = state.config.official_root(false).await?.selection;
    if selection.0 != snapshot.data_provider {
        return Err("source.addressMismatch".into());
    }
    let policy = snapshot
        .network_policy
        .clone()
        .map(Ok)
        .unwrap_or_else(crate::network_policy::NetworkPolicy::active)?;
    state
        .config
        .in_data_selection(
            selection,
            crate::network_policy::NetworkPolicy::in_snapshot(policy, async {
                let client = releases::build_client(snapshot.network.api_timeout())
                    .map_err(|error| error.to_string())?;
                let github = state.config.api_token(&snapshot, &Provider::Github);
                let gitee = state.config.api_token(&snapshot, &Provider::Gitee);
                let gitcode = state.config.api_token(&snapshot, &Provider::Gitcode);
                let discovery =
                    crate::map_sources::discovery::load(&crate::map_sources::MapSourceContext {
                        observer: None,
                        cache: &state.release_cache,
                        client: &client,
                        config: &snapshot,
                        github_token: github.as_deref(),
                        gitee_token: gitee.as_deref(),
                        gitcode_token: gitcode.as_deref(),
                        pass_id: pass_id.as_deref(),
                        force: force.unwrap_or(false),
                        previous: &snapshot.map_repositories,
                    })
                    .await?;
                let _guard = state
                    .operation
                    .lock()
                    .map_err(|_| "lock.poisoned".to_string())?;
                if state.config.data_selection() != selection {
                    return Err("source.addressMismatch".into());
                }
                let mut latest = state.config.load().map_err(|error| error.to_string())?;
                if discovery.apply(&snapshot, &mut latest, &map_id)? {
                    crate::level_sets::preserve_installed_publications(
                        &state.config.manifests_dir(),
                        &snapshot.map_repositories,
                    )?;
                    state
                        .config
                        .save(&latest)
                        .map_err(|error| error.to_string())?;
                }
                drop(_guard);
                Ok(catalog_info(latest))
            }),
        )
        .await
}

/// 刷新地图源树，并保留同 ID 条目的 Release 缓存与失败状态，声明字段取新值。
///
/// 每份 TOML 解析后经 Channel 发布目录快照；失败节点保留标题、错误与重试入口。
/// 提交配置后将地图、终态节点与已读但不可下载的地图身份在同一次回包返回。
/// 官方入口由本次运行的 DataProvider 决定；主文档失败保留旧快照，成功后逐源重建。
#[tauri::command]
pub async fn refresh_map_sources(
    state: State<'_, AppState>,
    pass_id: Option<String>,
    force: Option<bool>,
    source_id: Option<String>,
    on_update: tauri::ipc::Channel<MapTreeProgress>,
) -> Result<MapTreeProgress, String> {
    let refresh_package = force.unwrap_or(false)
        && source_id
            .as_deref()
            .is_none_or(|id| id == "official-map-index");
    let root = state.config.official_root(refresh_package).await?;
    let selection = root.selection;
    let snapshot = state.config.load_or_default();
    let policy = snapshot
        .network_policy
        .clone()
        .map(Ok)
        .unwrap_or_else(|| crate::network_policy::NetworkPolicy::active())?;
    state
        .config
        .in_data_selection(
            selection,
            crate::network_policy::NetworkPolicy::in_snapshot(policy, async {
                // The tree, region and network policy belong to this selection snapshot.
                let config = snapshot;
                let provider = config.data_provider;
                let region = config.region.clone();
                log::info!("开始刷新地图源：来源={:?}，地区={}", provider, region);
                /*
                 * 源文档可以放在 Release 资产里，那时要先向同一个仓库的 API 取 size/sha256
                 * 才能校验。客户端与令牌在这里建一次、整棵源树共用；`pass_id` 是这次用户
                 * 动作的批次身份，让同一批里同一个仓库只请求一次列表 —— 索引里挂十几个
                 * 第三方源、其中几个指着同一个仓库时，这个去重就是匿名限流（60 次/小时）
                 * 下的生死线。
                 */
                let client = releases::build_client(config.network.api_timeout())
                    .map_err(|error| error.to_string())?;
                let github_token = state.config.api_token(&config, &Provider::Github);
                let gitee_token = state.config.api_token(&config, &Provider::Gitee);
                let gitcode_token = state.config.api_token(&config, &Provider::Gitcode);
                let observer = {
                    // A new catalog cannot revoke a fallback between its final check and save.
                    let _guard = state.operation.lock().map_err(|_| "lock.poisoned")?;
                    crate::map_sources::progress::SourceObserver::with_registry(
                        move |progress| {
                            let _ = on_update.send(progress);
                        },
                        state.map_source_registry.clone(),
                        format!("{region}/{provider:?}"),
                        &region,
                    )
                    .with_catalog_downloads(selection)
                    .with_catalog_releases(selection, pass_id.as_deref(), source_id.as_deref())
                    .with_release_fallbacks(selection, pass_id.as_deref())
                };
                let cache_pass = pass_id
                    .as_deref()
                    .map(crate::release_cache::map_action_pass);
                let loaded = {
                    let ctx = crate::map_sources::MapSourceContext {
                        observer: Some(&observer),
                        cache: &state.release_cache,
                        client: &client,
                        config: &config,
                        github_token: github_token.as_deref(),
                        gitee_token: gitee_token.as_deref(),
                        gitcode_token: gitcode_token.as_deref(),
                        pass_id: cache_pass.as_deref(),
                        force: force.unwrap_or(false),
                        // 保留未刷分支，并给 Release 派生源提供已安装优先级。
                        previous: &config.map_repositories,
                    };
                    if let Some(id) = source_id
                        .as_deref()
                        .filter(|id| *id != "official-map-index")
                    {
                        crate::map_sources::load_map_branch(id, &ctx, &region).await
                    } else {
                        crate::map_sources::load_map_tree(&region, provider, &ctx).await
                    }
                };
                // A failed root is not a valid empty tree: preserve its stored maps.
                let mut maps = loaded.map_err(|error| error.to_string())?;
                // Paused discovery data remains stored, but cannot participate in the tree or APIs.
                maps.extend(
                    config
                        .map_repositories
                        .iter()
                        .filter(|map| {
                            map.source_id
                                .as_deref()
                                .is_some_and(crate::community::is_source)
                        })
                        .cloned(),
                );
                let source = format!("{provider:?}");

                let _guard = state
                    .operation
                    .lock()
                    .map_err(|_| "lock.poisoned".to_string())?;
                let mut config = state.config.load().map_err(|error| error.to_string())?;
                if state.config.data_selection() != selection
                    || config.region != region
                    || config.data_provider != provider
                {
                    return Err("source.addressMismatch".into());
                }
                preserve_other_region(&config, &mut maps);
                // An official refresh must never replace a concurrent developer refresh or undo removal.
                maps.retain(|map| !crate::models::is_developer_source(map.source_id.as_deref()));
                maps.extend(
                    config
                        .map_repositories
                        .iter()
                        .filter(|map| {
                            map.source_id.as_deref().is_some_and(|id| {
                                crate::models::is_developer_source(Some(id))
                                    && config.developer.active(id).is_some()
                            })
                        })
                        .cloned(),
                );
                crate::level_sets::preserve_installed_publications(
                    &state.config.manifests_dir(),
                    &config.map_repositories,
                )?;
                observer.merge_catalog_releases(&mut maps);
                let changed =
                    crate::map_sources::replace_maps_keeping_runtime_state(&mut config, maps);
                if changed {
                    state
                        .config
                        .save(&config)
                        .map_err(|error| error.to_string())?;
                }
                log::info!(
                    "地图源刷新完成：来源={}，地图={}，配置已更新={}",
                    source,
                    config.map_repositories.len(),
                    changed
                );
                let release_fallbacks = observer.commit_release_fallbacks(&config);
                let mut progress = observer.finish(catalog_info(config));
                progress.release_fallbacks = release_fallbacks;
                Ok(progress)
            }),
        )
        .await
}

/// 刷新一个地图仓库的 Release，按 API 响应缓存期限复用。
#[tauri::command]
pub async fn refresh_map_releases(
    state: State<'_, AppState>,
    map_id: String,
    force: Option<bool>,
    pass_id: Option<String>,
    fallback_from: Option<String>,
    on_update: tauri::ipc::Channel<MapReleaseProgress>,
) -> Result<MapInfo, ReleaseRefreshError> {
    let send = |page| {
        let _ = on_update.send(page);
    };
    refresh_map_releases_progress(&state, map_id, force, pass_id, fallback_from, Some(&send)).await
}

#[cfg(test)]
async fn refresh_map_releases_inner(
    state: &AppState,
    map_id: String,
    force: Option<bool>,
    pass_id: Option<String>,
) -> Result<MapInfo, ReleaseRefreshError> {
    refresh_map_releases_progress(state, map_id, force, pass_id, None, None).await
}

async fn refresh_map_releases_progress(
    state: &AppState,
    map_id: String,
    force: Option<bool>,
    pass_id: Option<String>,
    fallback_from: Option<String>,
    on_page: Option<&(dyn Fn(MapReleaseProgress) + Sync)>,
) -> Result<MapInfo, ReleaseRefreshError> {
    let snapshot_info = |config: &AppConfig, map: &MapRepositoryConfig| {
        if fallback_from.is_some() && !map_is_selectable(config, map) {
            regional_history_info(map, &config.region)
        } else {
            regional_info(map, &config.region)
        }
    };
    let (selection, mut config, pending, fallback_scope) = {
        // Read persisted entries and catalog commit status under the same lock as the save.
        let _guard = state.operation.lock().map_err(|_| "lock.poisoned")?;
        let selection = state.config.data_selection();
        let config = state.config.load().map_err(|error| error.to_string())?;
        let catalog = match pass_id.as_deref() {
            Some(pass) => {
                state
                    .map_source_registry
                    .catalog_releases(selection, &config.region, Some(pass))
            }
            None => state
                .map_source_registry
                .active_catalog_releases(selection, &config.region),
        };
        let pending = catalog
            .filter(|_| fallback_from.is_none())
            .and_then(|catalog| match catalog.map(&map_id) {
                Some((map, false)) => Some((catalog, map)),
                _ => None,
            });
        let fallback_scope = state.map_source_registry.release_fallbacks(
            selection,
            &config.region,
            pass_id.as_deref(),
            false,
            fallback_from.is_none(),
        );
        (selection, config, pending, fallback_scope)
    };
    let policy = config
        .network_policy
        .clone()
        .map(Ok)
        .unwrap_or_else(|| crate::network_policy::NetworkPolicy::active())?;
    state
        .config
        .in_data_selection(
            selection,
            crate::network_policy::NetworkPolicy::in_snapshot(policy, async {
                let force = force.unwrap_or(false);
                if let Some((_, declaration)) = &pending {
                    let mut map = declaration.clone();
                    if let Some(old) =
                        crate::level_sets::map_repository_by_id(&config.map_repositories, &map_id)
                    {
                        crate::map_sources::inherit_runtime_state(&mut map, old);
                    }
                    config.map_repositories.retain(|old| old.id != map_id);
                    config.map_repositories.push(map);
                }
                let map =
                    crate::level_sets::map_repository_by_id(&config.map_repositories, &map_id)
                        .cloned()
                        .ok_or("mapSource.mapMissing")?;
                let map = &map;
                if crate::models::is_developer_source(map.source_id.as_deref()) {
                    return Err("source.repositoryConfigChanged".into());
                }
                let current_fallback_scope = || {
                    fallback_scope
                        .as_ref()
                        .filter(|scope| state.map_source_registry.current_release_fallbacks(scope))
                };
                let check_fallback = |latest: &AppConfig,
                                      anchor: &str|
                 -> Result<(), ReleaseRefreshError> {
                    if state.config.data_selection() != selection
                        || latest.region != config.region
                        || latest.data_provider != config.data_provider
                    {
                        return Err("source.addressMismatch".into());
                    }
                    let scope = current_fallback_scope().ok_or("source.repositoryConfigChanged")?;
                    let current =
                        crate::level_sets::map_repository_by_id(&latest.map_repositories, &map_id)
                            .ok_or("source.repositoryConfigChanged")?;
                    scope.check(latest, anchor, current)?;
                    if !same_declaration(map, current)
                        || map.releases_cached_at != current.releases_cached_at
                        || map.releases_cache_expires_at != current.releases_cache_expires_at
                        || map.last_error != current.last_error
                    {
                        return Err("source.repositoryConfigChanged".into());
                    }
                    Ok(())
                };
                if let Some(anchor) = fallback_from.as_deref() {
                    check_fallback(&config, anchor)?;
                } else if !map_is_selectable(&config, map) {
                    return Err("source.repositoryUnavailableInRegion".into());
                }

                // 缓存命中直接返回，一个请求都不发（与 MOD 仓库同一条规则）
                let now = now_millis();
                if !map.release_derived
                    && map.last_error.is_none()
                    && !force
                    && crate::release_cache::freshness::cache_is_fresh_until(
                        map.releases_cached_at,
                        map.releases_cache_expires_at,
                        now,
                        RELEASE_CACHE_TTL_MS,
                    )
                {
                    log::info!(
                        "地图 Release 命中缓存：地图={}，数量={}",
                        map.name,
                        map.cached_releases.len()
                    );
                    let mut info = snapshot_info(&config, map);
                    if pending.is_some() {
                        mark_install_preview(&mut info, map);
                    }
                    return Ok(info);
                }

                let client = releases::build_client(config.network.api_timeout())
                    .map_err(|error| error.to_string())?;
                let github_token = state.config.api_token(&config, &Provider::Github);
                let gitee_token = state.config.api_token(&config, &Provider::Gitee);
                let gitcode_token = state.config.api_token(&config, &Provider::Gitcode);
                let cache_pass = pass_id
                    .as_deref()
                    .map(crate::release_cache::map_action_pass);
                let preview = on_page.filter(|_| fallback_from.is_none()).map(|_| {
                    state
                        .map_source_registry
                        .begin_map_pages(selection, &config.region, &map_id)
                });
                let fallback_page_sent = AtomicBool::new(false);
                let publish = |live: Option<MapRepositoryConfig>,
                               history: Option<MapRepositoryConfig>| {
                    if state.config.data_selection() != selection {
                        return;
                    }
                    if let Some(anchor) = fallback_from.as_deref() {
                        // Replay history is never a winning page, and fallback pages never stage.
                        if let (Some(send), Some(page)) = (on_page, live.as_ref())
                            && !fallback_page_sent.load(Ordering::Relaxed)
                            && page.enabled
                            && same_refresh_identity(map, page)
                            && page.cached_releases.iter().any(|release| {
                                !release.draft
                                    && crate::map_sources::select_map_stage_asset(
                                        page, release, None,
                                    )
                                    .is_some_and(|asset| !asset.download_url.trim().is_empty())
                            })
                            && let Ok(_guard) = state.operation.lock()
                            && let Ok(latest) = state.config.load()
                            && check_fallback(&latest, anchor).is_ok()
                            && !fallback_page_sent.swap(true, Ordering::Relaxed)
                        {
                            send(MapReleaseProgress {
                                map: Some(regional_history_info(page, &latest.region)),
                                history: None,
                            });
                        }
                        return;
                    }
                    let map = live.as_ref().map(|page| {
                        let mut info = regional_info(page, &config.region);
                        mark_install_preview(&mut info, page);
                        info
                    });
                    if let Some(preview) = &preview {
                        preview.publish(live.filter(|_| {
                            map.as_ref()
                                .is_some_and(|info| !info.preview_installable_tags.is_empty())
                        }));
                    }
                    if let Some(send) = on_page {
                        let history = history
                            .as_ref()
                            .map(|page| regional_history_info(page, &config.region));
                        send(MapReleaseProgress { map, history });
                    }
                };
                let fetched = {
                    let ctx = crate::map_sources::MapSourceContext {
                        observer: None,
                        cache: &state.release_cache,
                        client: &client,
                        config: &config,
                        github_token: github_token.as_deref(),
                        gitee_token: gitee_token.as_deref(),
                        gitcode_token: gitcode_token.as_deref(),
                        pass_id: cache_pass.as_deref(),
                        force,
                        // 保留未刷分支，并给 Release 派生源提供已安装优先级。
                        previous: &config.map_repositories,
                    };
                    crate::map_sources::fetch_map_release_pages(
                        &ctx,
                        map,
                        on_page
                            .map(|_| &publish as &crate::map_sources::MapReleasePageObserver<'_>),
                    )
                    .await
                };

                let _guard = state
                    .operation
                    .lock()
                    .map_err(|_| "lock.poisoned".to_string())?;
                if state.config.data_selection() != selection {
                    return Err("source.addressMismatch".into());
                }
                let mut latest = state.config.load().map_err(|error| error.to_string())?;
                if let Some((catalog, _)) = &pending {
                    if latest.region != config.region
                        || latest.data_provider != config.data_provider
                    {
                        return Err("source.addressMismatch".into());
                    }
                    let Some((current, now_committed)) = catalog.map(&map_id) else {
                        return Err("source.repositoryConfigChanged".into());
                    };
                    if !same_declaration(map, &current) {
                        return Err("source.repositoryConfigChanged".into());
                    }
                    if !now_committed {
                        let refreshed = match &fetched {
                            Ok(refreshed) => refreshed.clone(),
                            Err(error) => {
                                let mut failed = map.clone();
                                failed.cached_releases.clear();
                                failed.cached_level_names.clear();
                                failed.last_error = Some(error.to_string());
                                failed
                            }
                        };
                        catalog.store(map, refreshed.clone())?;
                        if fetched.as_ref().err().is_some_and(first_page_failed)
                            && let Some(scope) = current_fallback_scope()
                        {
                            scope.remember_pending(&refreshed);
                        }
                        return fetched.map(|_| {
                            if let Some(preview) = &preview {
                                preview.commit();
                            }
                            let mut info = regional_info(&refreshed, &config.region);
                            mark_install_preview(&mut info, &refreshed);
                            info
                        });
                    }
                    let target = latest
                        .map_repositories
                        .iter()
                        .find(|entry| entry.id == map_id)
                        .ok_or("mapSource.mapMissing")?;
                    if !same_declaration(map, target) {
                        return Err("source.repositoryConfigChanged".into());
                    }
                    config.map_repositories.retain(|entry| entry.id != map_id);
                    config.map_repositories.push(target.clone());
                }
                if let Some(anchor) = fallback_from.as_deref() {
                    check_fallback(&latest, anchor)?;
                } else {
                    check_selection(&config, &latest, &map_id)?;
                }
                let Some(target_index) = latest
                    .map_repositories
                    .iter()
                    .position(|entry| entry.id == map_id)
                else {
                    return Err("mapSource.mapMissing".into());
                };
                let target = &mut latest.map_repositories[target_index];
                match fetched {
                    Ok(refreshed) => {
                        if !crate::map_sources::alternatives::same_mapid(
                            refreshed.mapid.as_deref(),
                            target.mapid.as_deref(),
                        ) || !refreshed.enabled
                            || (fallback_from.is_some()
                                && !same_refresh_identity(target, &refreshed))
                        {
                            return Err("source.repositoryConfigChanged".into());
                        }
                        // release-tags declarations (version table, dependencies, labels)
                        // belong to the same API snapshot as the asset projection.
                        if fallback_from.is_none() {
                            crate::level_sets::preserve_installed_publications(
                                &state.config.manifests_dir(),
                                std::slice::from_ref(target),
                            )?;
                        }
                        if target.release_derived {
                            *target = refreshed;
                        } else {
                            target.cached_releases = refreshed.cached_releases;
                            target.cached_level_names = refreshed.cached_level_names;
                            target.releases_cached_at = refreshed.releases_cached_at;
                            target.releases_cache_expires_at = refreshed.releases_cache_expires_at;
                            target.last_error = refreshed.last_error;
                        }
                        let info = snapshot_info(&latest, &latest.map_repositories[target_index]);
                        state
                            .config
                            .save(&latest)
                            .map_err(|error| error.to_string())?;
                        if let Some(preview) = &preview {
                            preview.commit();
                        }
                        Ok(info)
                    }
                    Err(mut error) => {
                        let message = error.to_string();
                        log::error!("地图 Release 刷新失败：地图={}，原因={}", map.name, message);
                        target.cached_releases.clear();
                        target.cached_level_names.clear();
                        target.last_error = Some(message);
                        state
                            .config
                            .save(&latest)
                            .map_err(|save| save.to_string())?;
                        if fallback_from.is_none()
                            && let ReleaseRefreshError::Listing {
                                release_source_failed: true,
                                map_candidates,
                                ..
                            } = &mut error
                            && let Some(scope) = current_fallback_scope()
                        {
                            // A pending request that outlived the catalog uses its saved peers.
                            let before = if pending.is_some() { &latest } else { &config };
                            *map_candidates = scope.remember_card(
                                before,
                                &latest,
                                &latest.map_repositories[target_index],
                            );
                        }
                        Err(error)
                    }
                }
            })
            .map(Ok),
        )
        .await?
}
