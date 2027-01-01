use super::assets::synthesize_releases;
use super::context::MapSourceContext;
use super::identity::map_tag;
use crate::map_level_names::LevelName;
use crate::models::MapRepositoryConfig;
use crate::models::ReleaseAsset;
use crate::models::ReleaseInfo;
use crate::models::ReleaseRefreshError;

/// 刷新一个地图仓库的 Release 列表（tag 模式下返回合成的版本列表）。
///
/// 与 MOD 共用缓存，缓存按仓库和 API 路线收敛。tag 模式下把该 tag 的资产逐个拆成版本。
pub(crate) async fn fetch_map_release_data(
    ctx: &MapSourceContext<'_>,
    map: &MapRepositoryConfig,
) -> Result<MapRepositoryConfig, String> {
    fetch_map_release_pages(ctx, map, None)
        .await
        .map_err(ReleaseRefreshError::into_message)
}

pub(crate) type MapReleasePageObserver<'a> =
    dyn Fn(Option<MapRepositoryConfig>, Option<MapRepositoryConfig>) + Sync + 'a;

pub(crate) async fn fetch_map_release_pages(
    ctx: &MapSourceContext<'_>,
    map: &MapRepositoryConfig,
    observer: Option<&MapReleasePageObserver<'_>>,
) -> Result<MapRepositoryConfig, ReleaseRefreshError> {
    let probe = crate::releases::RepositoryRequest::from(map);
    let previous_tag_times =
        crate::releases::tag_times_from_releases(&map.cached_releases, map_tag(map));
    let publish = |page: &crate::release_cache::ReleasePageUpdate| {
        if let Some(observer) = observer {
            let project = |releases: &[ReleaseInfo]| {
                project_map_snapshot(map, releases, None)
                    .ok()
                    .filter(|map| !map.cached_releases.is_empty())
            };
            observer(project(&page.releases), project(&page.history));
        }
    };
    let (releases, expires_at) = crate::releases::cached_releases_with_pages(
        ctx.cache,
        ctx.client,
        &probe,
        &ctx.config.region,
        ctx.token(&probe.provider),
        ctx.pass_id,
        ctx.force,
        Some(&previous_tag_times),
        ctx.config.data_provider,
        observer.map(|_| &publish as &crate::release_cache::ReleasePageReader<'_>),
    )
    .await?;
    project_map_snapshot(map, &releases, Some(expires_at)).map_err(ReleaseRefreshError::from)
}

fn project_map_snapshot(
    map: &MapRepositoryConfig,
    releases: &[ReleaseInfo],
    expires_at: Option<i64>,
) -> Result<MapRepositoryConfig, String> {
    if map.release_derived {
        let declaration = serde_json::from_value(serde_json::json!({
            "id": map.source_id.as_deref().unwrap_or_default(),
            "mode": "release-tags",
            "provider": map.provider,
            "username": map.username,
            "repository": map.repository,
            "network_plan": map.network_plan,
        }))
        .map_err(|error| error.to_string())?;
        let label = super::state::SourceLabel {
            note_i18n: map.source_note_i18n.clone(),
            regions: map.source_regions.clone().unwrap_or_default(),
            id: map.source_id.clone().unwrap_or_default(),
            name: map.source_name.clone(),
            name_i18n: map.source_name_i18n.clone(),
            network_plan: map.network_plan.clone(),
        };
        // This location is only a diagnostic/validation base; no TOML is read.
        let origin =
            crate::repository_sources::SourceLocation::parse(super::tree::BUILTIN_MAP_INDEX)
                .map_err(|error| error.to_string())?;
        let release = releases
            .iter()
            .find(|release| Some(release.tag_name.trim()) == map_tag(map))
            .ok_or_else(|| "mapSource.mapMissing".to_string())?;
        let refreshed = super::release_tags::project_maps(
            &declaration,
            &label,
            map.builtin,
            &origin,
            std::slice::from_ref(release),
            expires_at,
            None,
        )
        .into_iter()
        .find(|entry| entry.id == map.id)
        .ok_or_else(|| "mapSource.mapMissing".to_string())?;
        if let Some(error) = &refreshed.last_error {
            return Err(error.clone());
        }
        return Ok(refreshed);
    }
    let mut result = project_static_map_snapshot(map, releases, expires_at.unwrap_or_default())?;
    if expires_at.is_none() {
        result.releases_cached_at = None;
        result.releases_cache_expires_at = None;
    }
    Ok(result)
}

pub(super) fn project_static_map_snapshot(
    map: &MapRepositoryConfig,
    releases: &[ReleaseInfo],
    expires_at: i64,
) -> Result<MapRepositoryConfig, String> {
    let mut refreshed = map.clone();
    refreshed.cached_releases = project_map_releases(map, releases)?;
    let note_release = match map_tag(map) {
        Some(tag) => releases
            .iter()
            .find(|release| release.tag_name.trim() == tag),
        None => refreshed.cached_releases.first(),
    };
    refreshed.cached_level_names = note_release
        .map(|release| matching_level_names(map, &release.body))
        .unwrap_or_default();
    refreshed.releases_cached_at = Some(crate::release_cache::freshness::now_millis());
    refreshed.releases_cache_expires_at = Some(expires_at);
    refreshed.last_error = None;
    Ok(refreshed)
}

fn matching_level_names(map: &MapRepositoryConfig, body: &str) -> Vec<LevelName> {
    let Ok(Some(note)) = crate::map_note::parse_release_note(body) else {
        return Vec::new();
    };
    let metadata = note.metadata;
    if crate::level_sets::installed_map_identity_matches(
        &map.level_set_name,
        Some(&map.level_set_name_zh),
        &map.author,
        &metadata.level_set_name,
        Some(&metadata.level_set_name_zh),
        &metadata.author,
    ) {
        metadata.level_names
    } else {
        Vec::new()
    }
}

fn independent_releases(map: &MapRepositoryConfig) -> bool {
    !map.release_derived && map_tag(map).is_none() && map.asset_versions.is_empty()
}

fn publication(release: &ReleaseInfo) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    let date = release.release_published_at.as_deref()?;
    chrono::DateTime::parse_from_rfc3339(date).ok()
}

pub(crate) fn independent_published_at(map: &MapRepositoryConfig, tag: &str) -> Option<String> {
    if !independent_releases(map) || tag.is_empty() {
        return None;
    }
    let release = map
        .cached_releases
        .iter()
        .find(|r| !r.draft && r.tag_name == tag)?;
    publication(release).map(|date| date.to_rfc3339())
}

/// One projection for fresh source declarations and individual map refreshes.
pub(super) fn project_map_releases(
    map: &MapRepositoryConfig,
    releases: &[ReleaseInfo],
) -> Result<Vec<ReleaseInfo>, String> {
    match map_tag(map) {
        /*
         * tag 模式不走 `filter_channel`：渠道过滤的是 **Release**（稳定/预览），
         * 而这里一个 Release 被拆成了「每个资产一个版本」—— 版本稳不稳定由
         * 作者在条目里声明，不再由 Release 的 prerelease 标记决定。
         * 硬过滤只会让写了 tag 的条目在 stable 渠道下整条消失。
         */
        Some(tag) => synthesize_releases(map, tag, releases),
        None => {
            let mut eligible = crate::releases::filter_channel(releases.to_vec(), &map.channel);
            if independent_releases(map)
                && eligible
                    .iter()
                    .all(|release| publication(release).is_some())
            {
                eligible.sort_by_cached_key(|release| std::cmp::Reverse(publication(release)));
            }
            Ok(eligible)
        }
    }
}

/// 暂存地图 Release 时挑出要下载的那个资产。
///
/// 指定资产名时精确匹配（详情抽屉把选中的文件传下来）；未指定时分两种形态：
/// - tag 模式：`cached_releases` 是 `synthesize_releases` 拆出来的合成版本，
///   每条只带一个已经按版本表或版本规则选中的资产，直接用它。
/// - 普通模式：与 MOD 安装共用 `select_install_asset` 的 `asset_rules` 匹配。
///
/// 版本表接受 `3.4.1-fix` 这类自由文本版本，而 `asset_rules` 的版本正则通常
/// 只写 `[0-9.]+`。tag 模式下再按规则过一遍会把唯一资产筛掉，卡片一键安装
/// 报 `source.noMatchingAsset`，而抽屉因为传了资产名不受影响。
pub(crate) fn select_map_stage_asset<'a>(
    map: &MapRepositoryConfig,
    release: &'a ReleaseInfo,
    asset_name: Option<&str>,
) -> Option<&'a ReleaseAsset> {
    if asset_name.is_none() && map_tag(map).is_some() {
        return release.assets.first();
    }
    let probe = crate::releases::RepositoryRequest::from(map);
    crate::releases::select_install_asset(&probe, &map.asset_rules, release, asset_name)
}

#[cfg(test)]
mod tests;
