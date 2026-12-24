use crate::app_state::AppState;
use crate::map_sources::alternatives::{
    check_selection, discovery_anchor, map_is_selectable, preserve_other_region,
};
use crate::map_sources::progress::MapTreeProgress;
use crate::map_sources::view::map_to_info;
use crate::models::{AppConfig, MapInfo, MapRepositoryConfig, Provider};
use crate::release_cache::freshness::RELEASE_CACHE_TTL_MS;
use crate::release_cache::freshness::now_millis;
use crate::releases;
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
                let observer = crate::map_sources::progress::SourceObserver::with_registry(
                    move |progress| {
                        let _ = on_update.send(progress);
                    },
                    state.map_source_registry.clone(),
                    format!("{region}/{provider:?}"),
                    &region,
                )
                .with_catalog_downloads(selection);
                let loaded = {
                    let ctx = crate::map_sources::MapSourceContext {
                        observer: Some(&observer),
                        cache: &state.release_cache,
                        client: &client,
                        config: &config,
                        github_token: github_token.as_deref(),
                        gitee_token: gitee_token.as_deref(),
                        gitcode_token: gitcode_token.as_deref(),
                        pass_id: pass_id.as_deref(),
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
                drop(_guard);
                Ok(observer.finish(catalog_info(config)))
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
) -> Result<MapInfo, String> {
    let selection = state.config.data_selection();
    let snapshot = state.config.load().map_err(|error| error.to_string())?;
    let policy = snapshot
        .network_policy
        .clone()
        .map(Ok)
        .unwrap_or_else(|| crate::network_policy::NetworkPolicy::active())?;
    crate::network_policy::NetworkPolicy::in_snapshot(policy, async {
        let force = force.unwrap_or(false);
        // Keep region, credentials and network policy from the same entry snapshot.
        let config = snapshot;
        let map = crate::level_sets::map_repository_by_id(&config.map_repositories, &map_id)
            .ok_or("mapSource.mapMissing")?;
        if crate::models::is_developer_source(map.source_id.as_deref()) {
            return Err("source.repositoryConfigChanged".into());
        }
        if !map_is_selectable(&config, map) {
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
            return Ok(regional_info(map, &config.region));
        }

        let client = releases::build_client(config.network.api_timeout())
            .map_err(|error| error.to_string())?;
        let github_token = state.config.api_token(&config, &Provider::Github);
        let gitee_token = state.config.api_token(&config, &Provider::Gitee);
        let gitcode_token = state.config.api_token(&config, &Provider::Gitcode);
        let fetched = {
            let ctx = crate::map_sources::MapSourceContext {
                observer: None,
                cache: &state.release_cache,
                client: &client,
                config: &config,
                github_token: github_token.as_deref(),
                gitee_token: gitee_token.as_deref(),
                gitcode_token: gitcode_token.as_deref(),
                pass_id: pass_id.as_deref(),
                force,
                // 保留未刷分支，并给 Release 派生源提供已安装优先级。
                previous: &config.map_repositories,
            };
            crate::map_sources::fetch_map_release_data(&ctx, map).await
        };

        let _guard = state
            .operation
            .lock()
            .map_err(|_| "lock.poisoned".to_string())?;
        if state.config.data_selection() != selection {
            return Err("source.addressMismatch".into());
        }
        let mut latest = state.config.load().map_err(|error| error.to_string())?;
        check_selection(&config, &latest, &map_id)?;
        let Some(target) = latest
            .map_repositories
            .iter_mut()
            .find(|entry| entry.id == map_id)
        else {
            return Err("mapSource.mapMissing".into());
        };
        match fetched {
            Ok(refreshed) => {
                if !crate::map_sources::alternatives::same_mapid(
                    refreshed.mapid.as_deref(),
                    target.mapid.as_deref(),
                ) || !refreshed.enabled
                {
                    return Err("source.repositoryConfigChanged".into());
                }
                // release-tags declarations (version table, dependencies, labels)
                // belong to the same API snapshot as the asset projection.
                crate::level_sets::preserve_installed_publications(
                    &state.config.manifests_dir(),
                    std::slice::from_ref(target),
                )?;
                if target.release_derived {
                    *target = refreshed;
                } else {
                    target.cached_releases = refreshed.cached_releases;
                    target.cached_level_names = refreshed.cached_level_names;
                    target.releases_cached_at = refreshed.releases_cached_at;
                    target.releases_cache_expires_at = refreshed.releases_cache_expires_at;
                    target.last_error = refreshed.last_error;
                }
                let info = regional_info(target, &latest.region);
                state
                    .config
                    .save(&latest)
                    .map_err(|error| error.to_string())?;
                Ok(info)
            }
            Err(error) => {
                log::error!("地图 Release 刷新失败：地图={}，原因={}", map.name, error);
                target.last_error = Some(error.clone());
                state
                    .config
                    .save(&latest)
                    .map_err(|save| save.to_string())?;
                Err(error)
            }
        }
    })
    .await
}
