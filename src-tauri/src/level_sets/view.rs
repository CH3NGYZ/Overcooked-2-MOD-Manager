use crate::display_path::display_path;
use crate::models::{AppConfig, LevelSetInfo, MapRelationSnapshot, MapRelationSnapshots};
use std::collections::BTreeMap;

/// 把内部扫描结果转成 IPC 模型。
pub(crate) fn level_set_to_info(set: crate::level_sets::LevelSetOnDisk) -> LevelSetInfo {
    let metadata = set.metadata;
    /*
     * `requires.txt` 是本地安装包自带的外部 runtime 要求（纯版本号）。
     * 先在这里填成兜底依赖：`bind_map_relation_snapshot` 拿到线上声明时会覆盖它
     * —— 线上优先，只有线上一条都没有时才用这份。没有 `requires.txt` 就保持
     * 为空，界面也就不会显示关系卡片。
     */
    let fallback_relations: Vec<_> = set
        .required_runtime
        .as_deref()
        .and_then(crate::level_sets::runtime_relation)
        .into_iter()
        .collect();
    LevelSetInfo {
        dir_name: set.dir_name,
        enabled: set.enabled,
        path: display_path(&set.path),
        name: metadata
            .as_ref()
            .map(|meta| meta.name.clone())
            .unwrap_or_default(),
        name_zh: metadata.as_ref().and_then(|meta| meta.name_zh.clone()),
        author: metadata
            .as_ref()
            .map(|meta| meta.author.clone())
            .unwrap_or_default(),
        version: metadata
            .as_ref()
            .map(|meta| meta.version.clone())
            .unwrap_or_default(),
        uid: metadata
            .as_ref()
            .map(|meta| meta.uid.clone())
            .unwrap_or_default(),
        base_uid: metadata.as_ref().and_then(|meta| meta.base_uid.clone()),
        level_count: metadata.as_ref().map(|meta| meta.levels.len()).unwrap_or(0),
        levels: metadata.map(|meta| meta.levels).unwrap_or_default(),
        error: set.error,
        // 绑定、依赖快照与资产版本都由 `bind_map_relation_snapshot` 补：它需要
        // 配置与快照，这里只负责把磁盘扫描结果转成模型
        map_id: None,
        mapid: None,
        installed_repository_id: None,
        has_map_source_snapshot: false,
        local_import: false,
        installed_mapset_version: String::new(),
        installed_release_published_at: None,
        // 分组与依赖一样由 `bind_map_relation_snapshot` 补：它需要配置与快照，
        // 这里只负责把磁盘扫描结果转成模型；都查不到时前端回退 info 的 author
        map_group_i18n: BTreeMap::new(),
        map_group: None,
        relations: fallback_relations,
        file_conflicts: Vec::new(),
        // 随包插件就是集目录里的 DLL（扫描时读回），与绑定/依赖无关
        plugins: set.plugins,
    }
}

/// 给关卡集补上「绑定的地图仓库 id」、分组与依赖快照。
///
/// 身份匹配走 `level_sets::level_set_identity_matches`（`levelSetName +
/// levelSetNameZH + author`，忽略大小写与首尾空白，空名不匹配；地图源没写
/// 中文名时退回前两段）；分组取「绑定地图的当前声明 → 快照」，都查不到就留空
/// 交给前端回退 info 里的作者名；关系优先用地图依赖快照（安装时/上次
/// 同步固化的），没有快照才退回仓库当前声明 —— 地图源被删之后依赖表仍在，
/// 源还在时以线上声明为准。
pub(crate) fn bind_map_relation_snapshot(
    info: &mut LevelSetInfo,
    config: &AppConfig,
    snapshots: &MapRelationSnapshots,
) {
    let name = info.name.as_str();
    let name_zh = info.name_zh.as_deref();
    let author = info.author.as_str();
    info.mapid = None;
    info.local_import =
        super::installed_versions::is_local_import(snapshots, name, name_zh, author);
    if info.local_import {
        let resolution = super::source_relations::resolve(
            super::source_relations::matching_maps(config, name, name_zh, author),
            &info.version,
            &info.relations,
        );
        info.relations = resolution.relations;
        info.file_conflicts = resolution.file_conflicts;
        return;
    }
    let matches = |map: &crate::models::MapRepositoryConfig| {
        super::source_relations::matches_map(name, name_zh, author, map)
    };
    let installed_repository_id = super::installed_versions::installed_repository_id(
        snapshots,
        &info.name,
        info.name_zh.as_deref(),
        &info.author,
    );
    let bound = installed_repository_id
        .and_then(|id| super::map_repository_by_id(&config.map_repositories, id))
        .filter(|map| matches(map))
        .or_else(|| {
            if installed_repository_id.is_some() {
                return None;
            }
            let mut sources = super::source_relations::matching_maps(config, name, name_zh, author);
            sources.next().filter(|_| sources.next().is_none())
        });
    /*
     * 分组来源：绑定地图的当前声明 → 快照（先按地图 id，再按身份找）。
     *
     * 地图源被删掉之后配置里已经没有这条，但快照还记着「这张图归到哪个
     * 作者」—— 管理页的折叠分组与详情里的作者中英两名都靠它。两处都没有
     * 就留空，前端回退 info 里的本地 `author`。
     */
    let snapshot_matches = |entry: &MapRelationSnapshot| {
        super::level_set_identity_matches(
            &info.name,
            info.name_zh.as_deref(),
            &info.author,
            &entry.level_set_name,
            Some(entry.level_set_name_zh.as_str()),
            &entry.author,
        )
    };
    let has_source = |entry: &MapRelationSnapshot| {
        !entry.repository_id.trim().is_empty() || !entry.installed_mapset_version.trim().is_empty()
    };
    let (snapshot, snapshot_has_source) = match bound.and_then(|map| snapshots.entries.get(&map.id))
    {
        Some(entry) => (Some(entry), snapshot_matches(entry) && has_source(entry)),
        None => {
            let mut matching = snapshots
                .entries
                .values()
                .filter(|entry| snapshot_matches(entry));
            let first = matching.next();
            // Keep the existing group choice; a cleared local-install row must not hide
            // another snapshot for the same map that still records its source.
            let has_source = first.into_iter().chain(matching).any(has_source);
            (first, has_source)
        }
    };
    // Only an explicitly bound source can supply the public dependency ID. A
    // snapshot found by display identity alone may belong to another source.
    info.mapid = match bound {
        Some(map) => map.mapid.clone(),
        None => installed_repository_id
            .filter(|id| !config.map_repositories.iter().any(|map| map.id == *id))
            .and_then(|id| {
                snapshots.entries.iter().find(|(key, entry)| {
                    key.starts_with(super::installed_versions::INSTALLED_PREFIX)
                        && entry.repository_id == id
                        && snapshot_matches(entry)
                })
            })
            .and_then(|(_, entry)| entry.mapid.clone()),
    };
    let mut group_i18n = bound.map(|map| map.group_i18n.clone()).unwrap_or_default();
    let mut group = bound
        .map(|map| map.group.trim().to_string())
        .unwrap_or_default();
    if let Some(entry) = snapshot
        && group_i18n.is_empty()
        && group.is_empty()
    {
        group_i18n = entry.group_i18n.clone();
        group = entry.group.trim().to_string();
    }
    if !group_i18n.is_empty() {
        info.map_group_i18n = group_i18n;
    }
    if !group.is_empty() {
        info.map_group = Some(group);
    }
    /*
     * 资产版本只有快照里有（安装时记的），未绑定的地图也要填：地图源被删之后
     * 界面仍要靠它判「装的是不是最新资产」，留空就只能退回比 info 版本。
     */
    info.installed_mapset_version = crate::level_sets::installed_mapset_version(
        snapshots,
        bound.map(|map| map.id.as_str()),
        &info.name,
        info.name_zh.as_deref(),
        &info.author,
    )
    .to_string();
    info.installed_release_published_at = installed_repository_id
        .and_then(|id| super::installed_versions::installed_publication(snapshots, id, info));
    info.has_map_source_snapshot = snapshot_has_source
        || installed_repository_id.is_some_and(|id| !id.trim().is_empty())
        || !info.installed_mapset_version.is_empty();
    info.map_id = bound.map(|map| map.id.clone());
    info.installed_repository_id = installed_repository_id.map(str::to_owned);
    if installed_repository_id.is_none() {
        let resolution = super::source_relations::resolve(
            super::source_relations::matching_maps(config, name, name_zh, author),
            &info.version,
            &info.relations,
        );
        if !resolution.source_labels.is_empty() {
            info.relations = resolution.relations;
            info.file_conflicts = resolution.file_conflicts;
            return;
        }
    }
    /*
     * 声明表与按版本覆盖表都优先取快照（安装/上次同步固化的那份），没有快照
     * 才用仓库当前声明。在线安装用快照记录的资产版本选覆盖表，
     * 没有资产版本的安装用包内 info 版本。
     */
    let historical = || {
        let mut matching = snapshots.entries.values().filter(|entry| {
            snapshot_matches(entry)
                && (!entry.relations.is_empty()
                    || !entry.release_relations.is_empty()
                    || !entry.file_conflicts.is_empty())
        });
        if let Some(id) = installed_repository_id {
            return matching.find(|entry| entry.repository_id == id);
        }
        matching.next().filter(|_| matching.next().is_none())
    };
    let snapshot = bound
        .and_then(|map| snapshots.entries.get(&map.id))
        .filter(|entry| snapshot_matches(entry))
        .or_else(|| bound.is_none().then(historical).flatten());
    let (declared, files, overrides) = if let Some(entry) = snapshot {
        (
            &entry.relations,
            &entry.file_conflicts,
            &entry.release_relations,
        )
    } else if let Some(map) = bound {
        (&map.relations, &map.file_conflicts, &map.release_relations)
    } else {
        return;
    };
    let installed_version = [
        info.installed_mapset_version.as_str(),
        info.version.as_str(),
    ]
    .into_iter()
    .find(|version| !version.trim().is_empty());
    let (relations, file_conflicts) =
        match crate::mods::select_release_relation_override(overrides, installed_version) {
            Some(selected) => (&selected.relations, &selected.file_conflicts),
            None => (declared, files),
        };
    info.file_conflicts.clone_from(file_conflicts);
    /*
     * 线上一条声明都没有时，保留 `level_set_to_info` 用 `requires.txt` 填的兜底：
     * 本地包自带的外部 runtime 要求，不该因为「绑定了地图源、但那个源没写
     * relations」而消失。线上写了就一律以线上为准。
     */
    if !relations.is_empty() {
        info.relations.clone_from(relations);
    }
}
