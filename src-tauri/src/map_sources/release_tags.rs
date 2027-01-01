use super::context::MapSourceContext;
use super::document::MapSourceDeclaration;
use super::document::validate_map_entry;
use super::identity::map_identity;
use super::identity::map_repository_id;
use super::progress::SourceObserver;
use super::state::SourceLabel;
use crate::config::ConfigError;
use crate::models::MapRepositoryConfig;
use crate::models::{Provider, ReleaseRefreshError};
use crate::repository_sources::SourceLocation;
use std::collections::BTreeMap;
use std::collections::HashSet;

/// A source declaration supplies repository request data, never a fake MOD.
pub(super) fn declaration_request(
    declaration: &MapSourceDeclaration,
) -> crate::releases::RepositoryRequest {
    crate::releases::RepositoryRequest {
        id: declaration.id.trim().to_string(),
        provider: declaration.provider.clone().unwrap_or(Provider::Github),
        username: declaration.username.trim().to_string(),
        repository: declaration.repository.trim().to_string(),
        kind: crate::models::RepositoryKind::Map,
        network_plan: declaration.network_plan.clone(),
        source_id: None,
    }
}

/// 读一个「单仓多 Release」源，把每个 Release note 里的元数据块变成一张地图。
///
/// 一个 tag 只描述一张地图：note 里的块缺 `level_set_name` 或读不出来就跳过
/// 那一条（记 warn），绝不猜。整份结果共用同一个 `label`，前端因此把它们
/// 归在同一个源下面。
pub(super) async fn load_release_tag_maps(
    declaration: &MapSourceDeclaration,
    label: &SourceLabel,
    builtin: bool,
    origin: &SourceLocation,
    ctx: &MapSourceContext<'_>,
) -> Result<Vec<MapRepositoryConfig>, String> {
    load_release_tag_maps_with_preview(declaration, label, builtin, origin, ctx, None)
        .await
        .map_err(ReleaseRefreshError::into_message)
}

pub(super) type ReleaseTagPreview<'a> =
    dyn Fn(Vec<MapRepositoryConfig>, Vec<MapRepositoryConfig>) + Sync + 'a;

pub(super) async fn load_release_tag_maps_with_preview(
    declaration: &MapSourceDeclaration,
    label: &SourceLabel,
    builtin: bool,
    origin: &SourceLocation,
    ctx: &MapSourceContext<'_>,
    preview: Option<&ReleaseTagPreview<'_>>,
) -> Result<Vec<MapRepositoryConfig>, ReleaseRefreshError> {
    let probe = declaration_request(declaration);
    let mut previous_tag_times = BTreeMap::new();
    for previous in ctx.previous.iter().filter(|map| {
        map.provider == probe.provider
            && map.username.eq_ignore_ascii_case(&probe.username)
            && map.repository.eq_ignore_ascii_case(&probe.repository)
    }) {
        for (tag, time) in crate::releases::tag_times_from_releases(
            &previous.cached_releases,
            super::identity::map_tag(previous),
        ) {
            previous_tag_times
                .entry(tag)
                .and_modify(|existing: &mut Option<String>| {
                    if existing.is_none() {
                        *existing = time.clone();
                    }
                })
                .or_insert(time);
        }
    }
    let publish_page = |page: &crate::release_cache::ReleasePageUpdate| {
        if let Some(preview) = preview {
            let project = |releases: &[crate::models::ReleaseInfo]| {
                project_maps(declaration, label, builtin, origin, releases, None, None)
            };
            preview(project(&page.releases), project(&page.history));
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
        preview.map(|_| &publish_page as &crate::release_cache::ReleasePageReader<'_>),
    )
    .await
    .inspect_err(|error| {
        log::warn!(
            "按 Release note 生成地图失败：源={}，原因={}",
            label.id,
            error
        );
    })?;

    Ok(project_release_tag_maps(
        declaration,
        label,
        builtin,
        origin,
        &releases,
        expires_at,
        ctx.observer,
    ))
}

/// Source expansion and standalone card refresh consume exactly the same note parser.
pub(super) fn project_release_tag_maps(
    declaration: &MapSourceDeclaration,
    label: &SourceLabel,
    builtin: bool,
    origin: &SourceLocation,
    releases: &[crate::models::ReleaseInfo],
    expires_at: i64,
    observer: Option<&SourceObserver>,
) -> Vec<MapRepositoryConfig> {
    project_maps(
        declaration,
        label,
        builtin,
        origin,
        releases,
        Some(expires_at),
        observer,
    )
}

pub(super) fn project_maps(
    declaration: &MapSourceDeclaration,
    label: &SourceLabel,
    builtin: bool,
    origin: &SourceLocation,
    releases: &[crate::models::ReleaseInfo],
    expires_at: Option<i64>,
    observer: Option<&SourceObserver>,
) -> Vec<MapRepositoryConfig> {
    let mut maps = Vec::new();
    let mut seen = HashSet::new();
    for release in releases.iter() {
        let tag = release.tag_name.trim();
        if tag.is_empty() {
            continue;
        }
        let note = match crate::map_note::parse_release_note(&release.body) {
            Ok(Some(note)) => note,
            Ok(None) => {
                // 没有块就是这个 Release 不是地图（例如只是普通更新说明）
                log::debug!(
                    "Release note 没有 oc2-map 块，跳过：源={}，tag={}",
                    label.id,
                    tag
                );
                continue;
            }
            Err(reason) => {
                log::warn!(
                    "Release note 的 oc2-map 块无效，跳过：源={}，tag={}，原因={}",
                    label.id,
                    tag,
                    reason
                );
                continue;
            }
        };
        let Some(rule) = crate::map_note::versioned_asset_rule(note.metadata.asset.as_deref(), tag)
        else {
            record_unprojected_note(observer, label, &note.metadata);
            log::warn!(
                "Release 里没有能提取版本号的地图包，跳过：源={}，tag={}",
                label.id,
                tag
            );
            continue;
        };
        match note_block_map(declaration, label, &note, tag, rule, builtin, origin) {
            Ok(mut map) => {
                if !seen.insert(map_identity(&map)) {
                    log::warn!(
                        "同一个源里有两张身份相同的地图，跳过后者：源={}，tag={}",
                        label.id,
                        tag
                    );
                    continue;
                }
                // This map's own Release already has its note and all version assets.
                // Only the complete source can stamp the projection as cached.
                match super::releases::project_map_releases(&map, std::slice::from_ref(release)) {
                    Ok(projected) => {
                        map.cached_releases = projected;
                        map.releases_cached_at =
                            expires_at.map(|_| crate::release_cache::freshness::now_millis());
                        map.releases_cache_expires_at = expires_at;
                    }
                    Err(error) => map.last_error = Some(error),
                }
                maps.push(map);
            }
            Err(error) => {
                record_unprojected_note(observer, label, &note.metadata);
                log::warn!(
                    "Release note 生成的条目无效，跳过：源={}，tag={}，原因={}",
                    label.id,
                    tag,
                    error
                );
            }
        }
    }
    log::info!(
        "按 Release note 生成地图完成：源={}，Release={}，地图={}",
        label.id,
        releases.len(),
        maps.len()
    );
    maps
}

fn record_unprojected_note(
    observer: Option<&SourceObserver>,
    label: &SourceLabel,
    metadata: &crate::map_note::MapNoteMetadata,
) {
    if let Some(observer) = observer {
        observer.record_excluded_identity(
            &label.id,
            &metadata.level_set_name,
            &metadata.level_set_name_zh,
            &metadata.author,
        );
    }
}

/// 把一个 Release 的 note 元数据拼成地图条目。
///
/// 走 JSON 而不是手写结构体：`MapRepositoryConfig` 字段很多、多数有默认值，
/// 只写这次真正来自 note 的字段，其余交给 serde 默认值 —— 与
/// 地图配置的 serde 默认值保持兼容。
#[allow(clippy::too_many_arguments)]
pub(super) fn note_block_map(
    declaration: &MapSourceDeclaration,
    label: &SourceLabel,
    note: &crate::map_note::NoteBlock,
    tag: &str,
    rule: crate::models::AssetRule,
    builtin: bool,
    origin: &SourceLocation,
) -> Result<MapRepositoryConfig, ConfigError> {
    let metadata = &note.metadata;
    /*
     * 显示名逐语言兜底：缺 `zh-CN` 用 `level_set_name_zh`，缺 `en` 用
     * `level_set_name` —— 这两个名字 info 里本来就有，作者只是没另写一份
     * 多语言表。不兜的话卡片会退化成 `username/repository`，同一个仓库里
     * 所有地图都长一个样。
     */
    let mut name_i18n = metadata.name_i18n.clone();
    if name_i18n
        .get("zh-CN")
        .is_none_or(|value| value.trim().is_empty())
    {
        let zh = metadata.level_set_name_zh.trim();
        if !zh.is_empty() {
            name_i18n.insert("zh-CN".to_string(), zh.to_string());
        }
    }
    if name_i18n
        .get("en")
        .is_none_or(|value| value.trim().is_empty())
    {
        let en = metadata.level_set_name.trim();
        if !en.is_empty() {
            name_i18n.insert("en".to_string(), en.to_string());
        }
    }
    /*
     * 分类默认回填**作者名**：地图的分组语义就是作者，同一个仓库里同一作者的
     * 几张图应该并排；作者没写（官方导出常为空）才退回显示名，至少不让卡片
     * 掉进「无分类」。
     */
    let group_i18n = if !metadata.group_i18n.is_empty() {
        metadata.group_i18n.clone()
    } else {
        let author = metadata.author.trim();
        if author.is_empty() {
            name_i18n.clone()
        } else {
            BTreeMap::from([("zh-CN".to_string(), author.to_string())])
        }
    };
    /*
     * 单语言镜像必须在这里折出来：`get_maps` 只透传 `name`/`group`，前端拿
     * 到空串时会退回 `username/repository`，一个仓库多张图就全长一个样。
     */
    // 单语镜像与多语言表同一优先级：没有中文名就用英文名，两者都是 info 里的名字
    let name = name_i18n
        .get("zh-CN")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            name_i18n
                .get("en")
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_default();
    let group = group_i18n
        .get("zh-CN")
        .map(|value| value.trim().to_string())
        .unwrap_or_else(|| name.clone());
    /*
     * 卡片短语优先级：块里的 `note_i18n`（五语）→ 块里的单语 `note` → 块外正文。
     * 很多作者只发「正文写介绍 + 一个 oc2-map 声明块」，正文本来就是这张图的
     * 说明，丢掉它卡片上只剩「暂无说明」。正文同时是版本详情的提交日志，两处
     * 展示同一次 API 的数据，没有第三处要喂；块标记已由 `parse_release_note` 剥掉。
     */
    let mut note_i18n = metadata.note_i18n.clone();
    if note_i18n.is_empty() {
        let fallback = if metadata.note.trim().is_empty() {
            note.body.trim()
        } else {
            metadata.note.trim()
        };
        if !fallback.is_empty() {
            note_i18n.insert("zh-CN".to_string(), fallback.to_string());
        }
    }
    let note_text = note_i18n
        .get("zh-CN")
        .map(|value| value.trim().to_string())
        .unwrap_or_default();
    let value = serde_json::json!({
        "provider": declaration.provider.clone().unwrap_or(Provider::Github),
        "username": declaration.username.trim(),
        "repository": declaration.repository.trim(),
        // tag 是这张地图在仓库里的唯一标识：一个 Release = 一张地图，
        // 版本列表从这个 tag 的资产里按 asset 规则拆
        "tag": tag,
        "level_set_name": metadata.level_set_name.trim(),
        "level_set_name_zh": metadata.level_set_name_zh.trim(),
        "level_names": metadata.level_names,
        "author": metadata.author.trim(),
        "name": name,
        "group": group,
        "name_i18n": name_i18n,
        "group_i18n": group_i18n,
        "note": note_text,
        "note_i18n": note_i18n,
        "asset_rules": [rule],
        // 表非空时它才是最新版：块里的标量是旧块的历史残留
        "asset_versions": metadata.asset_versions,
        "mapid": metadata.mapid,
        "relations": metadata.relations(),
        "relations_declared": metadata.relations_declared,
        "file_conflicts": metadata.file_conflicts(),
        "release_relations": metadata.release_relation_overrides(),
        "enabled": true,
    });
    let mut map: MapRepositoryConfig =
        serde_json::from_value(value).expect("note 块的字段形状与 MapRepositoryConfig 一致");
    map.release_derived = true;
    label.attach(&mut map);
    map.builtin = builtin;
    map.id = map_repository_id(&label.id, &map);
    validate_map_entry(&map, origin)?;
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ReleaseInfo;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn channel_previews_allow_exact_download_before_the_catalog_is_saved() {
        let origin = SourceLocation::parse("maps.toml").unwrap();
        let document = super::super::document::parse_document(
            "[[map_sources]]\nid='bundle'\nmode='release-tags'\nprovider='github'\nusername='fixture'\nrepository='maps'",
            &origin,
            &Default::default(),
        ).unwrap();
        let declaration = &document.map_sources[0];
        let label = SourceLabel::default().child(declaration);
        let releases: [ReleaseInfo; 2] = ["first", "second"].map(|tag| {
            let assets = ["1.0", "9.9"].map(|version| serde_json::json!({
                "name": format!("{tag}_v{version}.zip"), "size": 1,
                "download_url": "https://example.invalid/fixture.zip",
            }));
            serde_json::from_value(serde_json::json!({
                "tag_name": tag, "name": tag, "prerelease": false, "draft": false,
                "body": format!("Updates for {tag}\n<!-- oc2-map\nlevel_set_name = '{tag}'\nasset = '{tag}_v${{version}}.zip'\nasset_versions = [{{mapset_version='9.9',info_version='9.9'}},{{mapset_version='1.0',info_version='1.0'}},{{mapset_version='8.8',info_version='8.8'}}]\n-->"),
                "assets": assets,
            })).unwrap()
        });
        let events = Arc::new(Mutex::new(Vec::new()));
        let capture = events.clone();
        let registry = Arc::new(super::super::progress::SourceRegistry::default());
        let selection = (crate::models::DataProvider::default(), 3);
        let lookup = registry.clone();
        let observer = SourceObserver::with_registry(
            move |progress| {
                for map in &progress.maps {
                    let (download, saved) = lookup
                        .catalog_download(selection, "global", &map.id)
                        .unwrap();
                    assert!(
                        !*saved.borrow(),
                        "the snapshot is usable before catalog save"
                    );
                    assert_eq!(
                        download.cached_releases[0].assets[0].name,
                        map.latest_release.as_ref().unwrap().assets[0].name
                    );
                    assert!(
                        lookup
                            .catalog_download((selection.0, 4), "global", &map.id)
                            .is_none()
                    );
                }
                capture.lock().unwrap().push(progress)
            },
            registry.clone(),
            "fixture".into(),
            "global",
        )
        .with_catalog_downloads(selection);
        let mut first_download = None;
        for count in 1..=2 {
            let maps = project_maps(
                declaration,
                &label,
                false,
                &origin,
                &releases[..count],
                None,
                None,
            );
            assert!(
                maps.iter()
                    .all(|map| map.releases_cache_expires_at.is_none())
            );
            observer.publish(&label.id, "loading", None, &maps);
            if count == 1 {
                first_download = registry.catalog_download(selection, "global", &maps[0].id);
            }
        }
        let (first, mut saved) = first_download.unwrap();
        let release = &first.cached_releases[0];
        let asset = &release.assets[0];
        let mut config = crate::config::default_config();
        config.region = "global".into();
        config.map_repositories =
            project_release_tag_maps(declaration, &label, false, &origin, &releases, 123, None);
        let check = super::super::progress::check_catalog_download;
        assert!(check(&config, &first, release, asset).is_ok());
        config.map_repositories[0].cached_releases[0].assets[0].download_count = Some(100);
        assert!(check(&config, &first, release, asset).is_ok());
        config.map_repositories[0].cached_releases[0].assets[0]
            .download_url
            .push_str(".changed");
        assert_eq!(
            check(&config, &first, release, asset).err().as_deref(),
            Some("source.repositoryConfigChanged")
        );
        config.map_repositories.clear();
        assert!(check(&config, &first, release, asset).is_err());
        observer.finish(Vec::new());
        drop(observer);
        saved.changed().await.unwrap();
        assert!(*saved.borrow());
        assert!(
            registry
                .catalog_download(selection, "global", &first.id)
                .is_none()
        );

        let events = events.lock().unwrap();
        assert_eq!(events.len(), 2);
        for (index, event) in events.iter().enumerate() {
            assert_eq!(event.maps.len(), index + 1);
            for (map, tag) in event.maps.iter().zip(["first", "second"]) {
                assert!(map.pending_catalog_commit);
                assert!(map.cached_at.is_none());
                assert_eq!(map.latest_tag.as_deref(), Some("1.0"));
                assert_eq!(
                    map.cached_releases
                        .iter()
                        .map(|r| r.tag_name.as_str())
                        .collect::<Vec<_>>(),
                    ["1.0", "9.9"]
                );
                let latest = map.latest_release.as_ref().unwrap();
                assert_eq!(latest.body, format!("Updates for {tag}"));
                assert_eq!(latest.assets[0].name, format!("{tag}_v1.0.zip"));
            }
        }
    }
}
