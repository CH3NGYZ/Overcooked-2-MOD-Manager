use crate::archive::release_download;
use crate::models::{MapInfo, MapRepositoryConfig, ReleaseInfo, RequiredFramework};

pub(crate) fn map_history_to_info(map: &MapRepositoryConfig) -> MapInfo {
    let mut info = map_to_info(map);
    info.release_history_only = true;
    info.cached_at = None;
    info
}

fn package_upload_time(map: &MapRepositoryConfig, release: &ReleaseInfo) -> Option<i64> {
    let primary = super::releases::select_map_stage_asset(map, release, None)?;
    if !primary.name.to_ascii_lowercase().ends_with(".zip") {
        return None;
    }
    release_download::asset_set(primary, &release.assets)
        .ok()?
        .iter()
        .map(|asset| {
            chrono::DateTime::parse_from_rfc3339(asset.created_at.as_deref()?)
                .ok()
                .map(|date| date.timestamp_millis())
        })
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .max()
}

/// 把内部地图配置转成 IPC 模型。
///
/// ## 为什么这里不做依赖判定
///
/// 判定「哪个框架版本没满足」需要本地已装插件的 GUID → 版本，而拿到它必须
/// 全量扫描 `BepInEx/plugins`（每个 DLL 读 BepInEx 元数据 + 安装清单）。地图页
/// 打开时再扫一遍纯属重复劳动：Dashboard 早就扫好了同一份数据，前端拿它就能
/// 用同一份关系判定实现算出结论。
///
/// 因此 `required_frameworks` 只给出**声明**（`installed_version` 恒为 `None`），
/// `unmet_frameworks` 恒为空。字段保留是为了兼容尚未迁移的旧前端代码 ——
/// 删字段会让它在 `map.unmet_frameworks ?? []` 之外的访问路径上崩掉。
pub(crate) fn map_to_info(map: &MapRepositoryConfig) -> MapInfo {
    let latest = map.cached_releases.first();
    let release_version = latest.map(|release| release.tag_name.as_str()).or_else(|| {
        map.asset_versions
            .last()
            .map(|entry| entry.mapset_version.trim())
            .filter(|version| !version.is_empty())
    });
    let declared: Vec<RequiredFramework> =
        crate::mods::effective_map_relations(map, release_version)
            .iter()
            .map(|relation| RequiredFramework {
                guid: relation.guid.clone(),
                version: relation.version.clone(),
                installed_version: None,
            })
            .collect();
    MapInfo {
        release_history_only: false,
        release_history_binding: super::state::history_binding(map),
        pending_catalog_commit: false,
        preview_installable_tags: Vec::new(),
        region_alternative: false,
        release_derived: map.release_derived,
        shared_release_notes: super::identity::map_tag(map).is_some(),
        id: map.id.clone(),
        map_identity: super::identity::map_identity(map),
        mapid: map.mapid.clone(),
        name: map.name.clone(),
        name_i18n: map.name_i18n.clone(),
        group: map.group.clone(),
        group_i18n: map.group_i18n.clone(),
        provider: map.provider.clone(),
        username: map.username.clone(),
        repository: map.repository.clone(),
        level_set_name: map.level_set_name.clone(),
        level_set_name_zh: map.level_set_name_zh.clone(),
        level_names: if map.level_names.is_empty() {
            map.cached_level_names.clone()
        } else {
            map.level_names.clone()
        },
        author: map.author.clone(),
        // 详情面板要标出「安装时会选哪个资产」，与后端自动匹配共用同一份规则
        asset_rules: map.asset_rules.clone(),
        note: map.note.clone(),
        note_i18n: map.note_i18n.clone(),
        enabled: map.enabled,
        builtin: map.builtin,
        // 源归属与源名：界面据此排「源 → 分类 → 地图」三层，
        // 后端不持久化源树，这两样只存在于条目上（见 `map_sources`）
        source_id: map.source_id.clone(),
        source_name: map.source_name.clone(),
        source_name_i18n: map.source_name_i18n.clone(),
        source_note_i18n: map.source_note_i18n.clone(),
        // Scalars remain for legacy consumers. The frontend compares complete
        // author-ordered histories or same-identity info, never package inequality.
        asset_versions: map.asset_versions.clone(),
        latest_tag: latest.map(|release| release.tag_name.clone()),
        latest_release: latest.cloned(),
        latest_package_uploaded_at: latest.and_then(|release| package_upload_time(map, release)),
        // 详情抽屉要列出可安装的版本（含回滚到旧版），只给最新一条不够
        cached_releases: map.cached_releases.clone(),
        cached_release_count: map.cached_releases.len(),
        cached_at: map.releases_cached_at,
        last_error: map.last_error.clone(),
        relations: map.relations.clone(),
        file_conflicts: map.file_conflicts.clone(),
        release_relations: map.release_relations.clone(),
        required_frameworks: declared,
        unmet_frameworks: Vec::new(),
    }
}
