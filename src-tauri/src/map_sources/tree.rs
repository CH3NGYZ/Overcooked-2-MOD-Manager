use super::context::MapSourceContext;
use super::document::MapSourceMode;
use super::document::build_declaration_map;
use super::document::parse_document;
use super::identity::map_repository_id;
use super::progress::{SourceNode, SourceObserver, SourceTarget};
use super::release_tags::{ReleaseTagPreview, load_release_tag_maps_with_preview};
use super::state::SourceLabel;
use super::transport::load_document;
use crate::config::ConfigError;
use crate::models::MapRepositoryConfig;
use crate::repository_sources::SourceLocation;
use futures_util::{StreamExt, future::join_all, stream};
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use tokio::sync::mpsc;

/// 内置地图索引的资源名。
pub const BUILTIN_MAP_INDEX: &str = "maps.toml";

/// 官方地图索引的源 ID（与仓库索引的 `official-repository-index` 对称）。
pub const DEFAULT_MAP_INDEX_ID: &str = "official-map-index";

fn root_source_label() -> SourceLabel {
    SourceLabel {
        id: DEFAULT_MAP_INDEX_ID.into(),
        name: "地图源".into(),
        name_i18n: [
            ("zh-CN".into(), "地图源".into()),
            ("zh-TW".into(), "地圖來源".into()),
            ("en".into(), "Map sources".into()),
            ("ko".into(), "지도 소스".into()),
            ("ja".into(), "マップソース".into()),
        ]
        .into(),
        ..SourceLabel::default()
    }
}

/// 仅供离线回归测试，同步加载内置地图源树（索引 → 子源 → 地图）。
///
/// 只走编译期嵌入的资源，读取/解析失败跳过，不向调用方返回错误。内置索引只声明
/// `release-tags` 源时结果必然为空（`collect_bundled_maps` 会跳过联网型源）：
/// 正常配置初始化等待所选源码包，不提前预填另一份内置树。
#[cfg(test)]
pub(crate) fn bundled_map_tree() -> Vec<MapRepositoryConfig> {
    bundled_map_snapshot().0
}

fn bundled_map_snapshot() -> (
    Vec<MapRepositoryConfig>,
    std::collections::HashMap<String, SourceLabel>,
) {
    let mut collected = Vec::new();
    let mut labels = std::collections::HashMap::new();
    let Ok(index) = SourceLocation::parse(BUILTIN_MAP_INDEX) else {
        return (collected, labels);
    };
    let root = root_source_label();
    labels.insert(root.id.clone(), root.clone());
    collect_bundled_maps(&index, &root, 0, &mut collected, &mut labels);
    (collected, labels)
}

fn collect_bundled_maps(
    location: &SourceLocation,
    label: &SourceLabel,
    depth: usize,
    collected: &mut Vec<MapRepositoryConfig>,
    labels: &mut std::collections::HashMap<String, SourceLabel>,
) {
    let Ok(text) = location.bundled_text() else {
        return;
    };
    let Ok(document) = parse_document(text, location, &label.network_plan) else {
        return;
    };
    for mut map in document.maps {
        label.attach(&mut map);
        map.builtin = true;
        map.id = map_repository_id(&label.id, &map);
        collected.push(map);
    }
    if depth + 1 > MAX_MAP_SOURCE_DEPTH {
        return;
    }
    for child in document.map_sources {
        // Retain labels for release-tags sources too, without fetching their APIs.
        let child_label = label.child(&child);
        labels.insert(child_label.id.clone(), child_label.clone());
        match child.mode {
            /*
             * 单仓库地图的条目就写在这份索引里，不需要网络：内置树照样能
             * 立刻把它变成一张可用地图（首次启动、离线都有内容）。
             */
            MapSourceMode::Repository => {
                match build_declaration_map(&child, &child_label, true, location) {
                    Ok(map) => collected.push(map),
                    Err(error) => log::warn!(
                        "内置地图源里的单仓库条目无效，跳过：源={}，原因={}",
                        child_label.id,
                        error
                    ),
                }
                continue;
            }
            /*
             * release-tags 必须联网把整个仓库的 Release 读下来才知道有哪些
             * 地图；内置树的约定是「不联网也能读到东西」，所以这里只能跳过，
             * 等第一次刷新源树后条目才出现。
             */
            MapSourceMode::ReleaseTags => {
                log::debug!("内置地图源树跳过联网型源：源={}", child_label.id);
                continue;
            }
            MapSourceMode::Document => {}
        }
        let Ok(child_location) = SourceLocation::resolve(&child.url, Some(location)) else {
            continue;
        };
        collect_bundled_maps(&child_location, &child_label, depth + 1, collected, labels);
    }
}

/// 老配置里的地图条目缺源昵称时，从内置源树补一次。
///
/// 昵称只在加载源树时写进条目，升级本身不会重新加载源树；不补的话地图页
/// 的源标题会退化成源 ID（`maps-rw`）。内置树来自编译期嵌入的资源，没有
/// 网络，读取失败跳过；只有缺名字时才查内置条目。调用方负责保存，后续
/// 配置缓存命中不再执行同步。仅内置来源调用；远端来源等待自身包的索引刷新。
pub(crate) fn fill_missing_source_names(maps: &mut [MapRepositoryConfig]) -> bool {
    let needs_metadata = |map: &MapRepositoryConfig| {
        map.source_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
            && (map.source_name.trim().is_empty() || map.source_regions.is_none())
    };
    if !maps.iter().any(needs_metadata) {
        return false;
    }
    let (_, labels) = bundled_map_snapshot();
    let mut changed = false;
    for map in maps.iter_mut() {
        if !needs_metadata(map) {
            continue;
        }
        let Some(label) = map.source_id.as_ref().and_then(|id| labels.get(id)) else {
            continue;
        };
        if map.source_name.trim().is_empty() {
            map.source_name = label.name.clone();
            map.source_name_i18n = label.name_i18n.clone();
            changed = true;
        }
        // None identifies old unknown metadata. Some([]) preserves an explicitly
        // unrestricted source and its intentionally absent note across restarts.
        if map.source_regions.is_none() {
            map.source_note_i18n = label.note_i18n.clone();
            map.source_regions = Some(label.regions.clone());
            changed = true;
        }
    }
    changed
}

/// 地图源树的最大递归深度。
///
/// 与仓库源一样按「索引 → 作者源 → （理论上还能再分）」设计，但不设上限
/// 会让一份互相引用的远程文档把加载拖死。3 层足够，超出的层级静默丢弃
/// 并记 warn —— 宁可少显示作者源，也不要卡住整页。
const MAX_MAP_SOURCE_DEPTH: usize = 3;

/// 加载整棵地图源树，返回其中声明的全部地图。
///
/// 每份文档先发布自身地图及下级标题，再按声明顺序读取子源。
/// 源状态通过观察器增量发布，进程内声明表供局部分支重试；地图声明仍跟随条目落盘。
/// 已声明的 Release 派生源与后续文档独立推进，失败源只保留浏览历史与错误。
/// 官方与内置 TOML 都从本次包读取；release-tags 仍沿原 API 链联网。
pub async fn load_map_tree(
    region: &str,
    provider: crate::models::DataProvider,
    ctx: &MapSourceContext<'_>,
) -> Result<Vec<MapRepositoryConfig>, ConfigError> {
    load_regional_tree(region, provider, ctx, false).await
}

// Explicit discovery walks a separate directory. Its observer must never replace
// the current region's source registry, progress or ordering.
pub(super) async fn load_regional_tree(
    region: &str,
    provider: crate::models::DataProvider,
    ctx: &MapSourceContext<'_>,
    alternatives_only: bool,
) -> Result<Vec<MapRepositoryConfig>, ConfigError> {
    let index = SourceLocation::parse(&provider.document(BUILTIN_MAP_INDEX))?;
    let root_builtin = matches!(index, SourceLocation::Bundled(_));
    log::info!(
        "从{}读取地图索引：包内路径={BUILTIN_MAP_INDEX}",
        if root_builtin {
            "内置源码包"
        } else {
            "已选官方源码包"
        }
    );

    let mut collected = Vec::new();
    let mut visited = HashSet::new();
    visited.insert(crate::repository_sources::source_address_key(
        &index.address(),
        None,
    ));
    let root = root_source_label();
    /*
     * `index` 留一份给社区仓库使用：它们的条目也用索引位置做「来源文档」
     * 校验基底（`release-tags` 的条目校验只看条目自身字段）。
     */
    if let Some(observer) = ctx.observer {
        let node = SourceNode {
            note_i18n: root.note_i18n.clone(),
            id: root.id.clone(),
            parent_id: None,
            label: root.name.clone(),
            label_i18n: root.name_i18n.clone(),
            url: index.address(),
            status: "pending".into(),
            error: None,
        };
        observer.register(SourceTarget {
            sequence: 0,
            node: node.clone(),
            origin: index.clone(),
            label: root.clone(),
            builtin: root_builtin,
            depth: 0,
            declaration: None,
        });
        observer.declare(node);
    }
    load_document_and_releases(
        index.clone(),
        &root,
        None,
        root_builtin,
        region,
        0,
        &mut visited,
        &mut collected,
        ctx,
        alternatives_only,
    )
    .await?;
    /*
     * 社区发现的地图源排在官方源之后：官方索引是人工维护的权威条目，
     * 身份撞车时保留官方那份（见 `append_community_map_maps` 的去重）。
     */
    if !alternatives_only && crate::community::DISCOVERY_ENABLED {
        super::community::append_community_map_maps(&mut collected, &index, ctx).await;
    }
    if let Some(observer) = ctx.observer {
        observer.sort_by_source(&mut collected, |map| map.source_id.as_deref());
    }
    log::info!("地图源树加载完成：地图={}", collected.len());
    Ok(collected)
}

/// 读取一个地图源文档，并把它的地图与子源递归收进 `collected`。
#[allow(clippy::too_many_arguments)]
pub(super) async fn load_map_document(
    location: SourceLocation,
    label: &SourceLabel,
    parent_id: Option<&str>,
    builtin: bool,
    region: &str,
    depth: usize,
    visited: &mut HashSet<(String, String)>,
    collected: &mut Vec<MapRepositoryConfig>,
    deferred: &mut Vec<SourceTarget>,
    ctx: &MapSourceContext<'_>,
) -> Result<(), ConfigError> {
    let maps = TreeMaps::new(std::mem::take(collected));
    let addresses = Mutex::new(std::mem::take(visited));
    let pending_releases = Mutex::new(std::mem::take(deferred));
    let result = walk_map_document(
        location,
        label,
        parent_id,
        builtin,
        region,
        depth,
        &addresses,
        &maps,
        &pending_releases,
        ctx,
        None,
    )
    .await;
    *visited = addresses.into_inner().unwrap();
    *deferred = pending_releases.into_inner().unwrap();
    *collected = maps.finish();
    if let Some(observer) = ctx.observer {
        observer.sort_by_source(collected, |map| map.source_id.as_deref());
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn walk_map_document(
    location: SourceLocation,
    label: &SourceLabel,
    parent_id: Option<&str>,
    builtin: bool,
    region: &str,
    depth: usize,
    visited: &Mutex<HashSet<(String, String)>>,
    maps: &TreeMaps,
    deferred: &Mutex<Vec<SourceTarget>>,
    ctx: &MapSourceContext<'_>,
    queue: Option<&ReleaseQueue<'_>>,
) -> Result<(), ConfigError> {
    if !label.matches_region(region) {
        return Ok(());
    }
    if let Some(observer) = ctx.observer {
        maps.publish(observer, &label.id, "loading", None);
    }
    let loaded = if crate::models::is_developer_source(Some(&label.id))
        && crate::repository_sources::package_document_path(&location).is_none()
    {
        crate::repository_sources::developer::load_public_document(
            &location,
            &ctx.config.network,
            |text, origin| super::document::parse_document(text, origin, &label.network_plan),
        )
        .await
    } else {
        load_document(&location, ctx, &label.network_plan).await
    };
    let document = match loaded {
        Ok(document) => document,
        Err(error) => {
            if let Some(observer) = ctx.observer {
                maps.publish(observer, &label.id, "error", Some(error.to_string()));
            }
            return Err(error);
        }
    };
    // Publish all child titles before fetching any child document.
    if let Some(observer) = ctx.observer {
        if parent_id.is_none() && depth == 0 {
            observer.commit_root(&label.id);
        }
        for child in &document.map_sources {
            if !crate::config::region_matches(child.region.as_deref(), region) {
                continue;
            }
            let node = SourceNode {
                note_i18n: child.note_i18n.clone(),
                id: child.id.trim().into(),
                parent_id: Some(label.id.clone()),
                label: child.nickname.clone(),
                label_i18n: child.nickname_i18n.clone(),
                url: child.url.clone(),
                status: "pending".into(),
                error: None,
            };
            observer.register(SourceTarget {
                sequence: 0,
                node: node.clone(),
                origin: location.clone(),
                label: label.child(&child),
                builtin: builtin && child.builtin.unwrap_or(true),
                depth: depth + 1,
                declaration: Some(child.clone()),
            });
            observer.declare(node);
        }
    }
    for mut map in document.maps {
        // 把源标签附到条目，持久化配置时不需要另存一棵源树。
        label.attach(&mut map);
        map.builtin = builtin;
        // ID 必须跨刷新稳定，否则重建条目会丢失缓存与关系快照的关联。
        // 用「源 ID + 身份」派生，重建出来的地图能接回上一次的缓存。
        map.id = map_repository_id(&label.id, &map);
        collect_available_map(
            &mut maps.0.lock().unwrap().committed,
            map,
            region,
            ctx.observer,
        );
    }

    if let Some(observer) = ctx.observer {
        maps.publish(observer, &label.id, "ready", None);
    }

    let mut children = document.map_sources;
    if queue.is_some() {
        // A parsed document already contains all inline maps and Release declarations.
        children.sort_by_key(|child| child.mode == MapSourceMode::Document);
    }
    let mut releases = Vec::new();
    let mut pending = Vec::new();
    for mut child in children {
        if child.mode == MapSourceMode::Document
            && !releases.is_empty()
            && let Some(queue) = queue
        {
            queue.submit(std::mem::take(&mut releases), ctx);
        }
        // 地区不匹配的子源整个跳过：它的地址对当前用户没有意义，
        // 请求它只会换来一次 404 和一条无从处理的错误
        if !crate::config::region_matches(child.region.as_deref(), region) {
            // An inlined map was already parsed and validated with this document.
            // Its excluded node is absent from the tree; the parent owns the evidence.
            if let (MapSourceMode::Repository, Some(map), Some(observer)) =
                (child.mode, child.map.as_ref(), ctx.observer)
            {
                observer.record_excluded_identity(
                    &label.id,
                    &map.level_set_name,
                    &map.level_set_name_zh,
                    &map.author,
                );
            }
            log::debug!("跳过地区不匹配的地图子源：源={}", child.id);
            continue;
        }
        // 远程文档不能自行提权：省略时继承父源
        let child_builtin = builtin && child.builtin.unwrap_or(true);
        let developer = crate::models::is_developer_source(Some(&label.id));
        if developer {
            // 只继承开发者源归属，地区和网络计划仍由 child() 逐层合并。
            child.id.clone_from(&label.id);
            child.nickname.clone_from(&label.name);
            child.nickname_i18n.clone_from(&label.name_i18n);
            child.note_i18n.clone_from(&label.note_i18n);
        }
        let child_label = label.child(&child);
        match child.mode {
            /*
             * 单仓库地图：整仓 = 一张图，条目本体写在声明里，这里只是补齐
             * 源归属与 ID。不递归，因此不受层级上限约束。
             */
            MapSourceMode::Repository => {
                match build_declaration_map(&child, &child_label, child_builtin, &location) {
                    Ok(map) => {
                        collect_available_map(
                            &mut maps.0.lock().unwrap().committed,
                            map,
                            region,
                            ctx.observer,
                        );
                        if let Some(observer) = ctx.observer {
                            maps.publish(observer, &child_label.id, "ready", None);
                        }
                    }
                    Err(error) => {
                        if let Some(observer) = ctx.observer {
                            maps.publish(
                                observer,
                                &child_label.id,
                                "error",
                                Some(error.to_string()),
                            );
                        }
                    }
                }
                continue;
            }
            /*
             * 单仓多 Release：一个 tag 一张图，元数据来自各自的 Release note。
             * 一次读完整仓的 Release（共享分页器按原始响应计数翻页），把条目拼出来；
             * 同一份地图源的全部条目共用 child_label，前端因此把它们归到
             * 同一个源下面。
             */
            MapSourceMode::ReleaseTags => {
                releases.push(SourceTarget {
                    sequence: 0,
                    node: SourceNode {
                        note_i18n: child.note_i18n.clone(),
                        id: child_label.id.clone(),
                        parent_id: Some(label.id.clone()),
                        label: child.nickname.clone(),
                        label_i18n: child.nickname_i18n.clone(),
                        url: child.url.clone(),
                        status: "pending".into(),
                        error: None,
                    },
                    origin: location.clone(),
                    label: child_label.clone(),
                    builtin: child_builtin,
                    depth: depth + 1,
                    declaration: Some(child.clone()),
                });
                if queue.is_none() {
                    deferred.lock().unwrap().append(&mut releases);
                }
                continue;
            }
            MapSourceMode::Document => {}
        }
        /*
         * 子源失败仍然继续加载其余子源 —— 一个作者的 TOML 404 不该让
         * 其他作者的地图从页面上消失。失败只记日志，索引层不因此报错。
         */
        if depth + 1 > MAX_MAP_SOURCE_DEPTH {
            if let Some(observer) = ctx.observer {
                maps.publish(
                    observer,
                    &child_label.id,
                    "error",
                    Some("source.tomlInvalid".into()),
                );
            }
            log::warn!(
                "地图源层级超过上限，丢弃更深层的子源：源={}，上限={}",
                child_label.id,
                MAX_MAP_SOURCE_DEPTH
            );
            continue;
        }
        let child_location = match SourceLocation::resolve(&child.url, Some(&location)) {
            Ok(location) => location,
            Err(error) => {
                if let Some(observer) = ctx.observer {
                    maps.publish(observer, &child_label.id, "error", Some(error.to_string()));
                }
                // 单个子源地址写错不该让整棵树失败：其余作者的地图仍然可用
                log::warn!(
                    "地图子源地址无效，跳过：源={}，地址={}，原因={}",
                    child.id,
                    crate::repository_sources::safe_log_address(&child.url),
                    error
                );
                continue;
            }
        };
        if developer && !super::remote::public_document(&child_location) {
            log::warn!("跳过非公开 HTTPS 的开发者地图子源：源={}", label.id);
            continue;
        }
        let key = crate::repository_sources::source_address_key(&child_location.address(), None);
        if !visited.lock().unwrap().insert(key) {
            if let Some(observer) = ctx.observer {
                maps.publish(
                    observer,
                    &child_label.id,
                    "error",
                    Some("source.tomlInvalid".into()),
                );
            }
            log::warn!("检测到地图源循环引用，跳过：源={}", child.id);
            continue;
        }
        pending.push((child_location, child_label, child_builtin));
    }
    if let Some(queue) = queue {
        queue.submit(releases, ctx);
    }
    // The document walk advances independently; progress still uses source declaration order.
    join_all(
        pending
            .into_iter()
            .map(|(child_location, child_label, child_builtin)| {
                Box::pin(async move {
                    if let Err(error) = walk_map_document(
                        child_location,
                        &child_label,
                        Some(&label.id),
                        child_builtin,
                        region,
                        depth + 1,
                        visited,
                        maps,
                        deferred,
                        ctx,
                        queue,
                    )
                    .await
                    {
                        log::warn!(
                            "地图子源加载失败，跳过：源={}，原因={}",
                            child_label.id,
                            error
                        );
                    }
                })
            }),
    )
    .await;
    Ok(())
}

fn collect_available_map(
    collected: &mut Vec<MapRepositoryConfig>,
    map: MapRepositoryConfig,
    region: &str,
    observer: Option<&SourceObserver>,
) {
    if super::state::map_is_available(&map, region) {
        collected.push(map);
    } else if let (Some(observer), Some(source_id)) = (observer, map.source_id.as_deref()) {
        observer.record_excluded_identity(
            source_id,
            &map.level_set_name,
            &map.level_set_name_zh,
            &map.author,
        );
    }
}

// Every progress event is a full snapshot, including other sources' current pages.
struct TreeMaps(Mutex<TreeSnapshot>);

struct TreeSnapshot {
    committed: Vec<MapRepositoryConfig>,
    releases: BTreeMap<usize, Vec<MapRepositoryConfig>>,
}

impl TreeMaps {
    fn new(committed: Vec<MapRepositoryConfig>) -> Self {
        Self(Mutex::new(TreeSnapshot {
            committed,
            releases: BTreeMap::new(),
        }))
    }

    fn publish(&self, observer: &SourceObserver, id: &str, status: &str, error: Option<String>) {
        self.update_and_publish(observer, id, status, error, |_| {});
    }

    fn update_and_publish(
        &self,
        observer: &SourceObserver,
        id: &str,
        status: &str,
        error: Option<String>,
        update: impl FnOnce(&mut TreeSnapshot),
    ) {
        let mut maps = self.0.lock().unwrap();
        update(&mut maps);
        let snapshot = maps
            .committed
            .iter()
            .chain(maps.releases.values().flatten())
            .cloned()
            .collect::<Vec<_>>();
        observer.publish(id, status, error, &snapshot);
    }

    fn finish(self) -> Vec<MapRepositoryConfig> {
        let TreeSnapshot {
            mut committed,
            releases,
        } = self.0.into_inner().unwrap();
        committed.extend(releases.into_values().flatten());
        committed
    }
}

// Pending declarations don't use a worker slot. Bounded lanes allow each
// provider to progress independently while all HTTP reads use the existing gate.
type ReleaseJob = (usize, SourceTarget);

struct ReleaseQueue<'a> {
    lanes: [mpsc::UnboundedSender<ReleaseJob>; 3],
    next: std::sync::atomic::AtomicUsize,
    region: &'a str,
    alternatives_only: bool,
}

impl ReleaseQueue<'_> {
    fn submit(&self, mut targets: Vec<SourceTarget>, ctx: &MapSourceContext<'_>) {
        targets.sort_by_key(|target| {
            !ctx.previous.iter().any(|map| {
                map.source_id.as_deref() == Some(&target.label.id)
                    && crate::api_scheduler::is_installed(
                        &map.provider,
                        &map.username,
                        &map.repository,
                    )
            })
        });
        for target in targets {
            if !target.label.matches_region(self.region)
                || self.alternatives_only
                    && (target.label.matches_region(&ctx.config.region)
                        || crate::models::is_developer_source(Some(&target.label.id))
                        || crate::community::is_source(&target.label.id))
            {
                continue;
            }
            let Some(declaration) = &target.declaration else {
                continue;
            };
            let lane = match declaration
                .provider
                .as_ref()
                .unwrap_or(&crate::models::Provider::Github)
            {
                crate::models::Provider::Github => 0,
                crate::models::Provider::Gitee => 1,
                crate::models::Provider::Gitcode => 2,
            };
            let index = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.lanes[lane]
                .send((index, target))
                .expect("release lane lives until declaration is done");
        }
    }
}

async fn load_release_lane(
    receiver: mpsc::UnboundedReceiver<ReleaseJob>,
    maps: &TreeMaps,
    ctx: &MapSourceContext<'_>,
) {
    stream::unfold(receiver, |mut rx| async {
        rx.recv().await.map(|job| (job, rx))
    })
    .map(|(index, target)| async move {
        let id = &target.label.id;
        if let Some(observer) = ctx.observer {
            maps.publish(observer, id, "loading", None);
        }
        let preview = |live, history: Vec<MapRepositoryConfig>| {
            if let Some(observer) = ctx.observer {
                maps.update_and_publish(observer, id, "loading", None, |snapshot| {
                    snapshot.releases.insert(index, live);
                    observer.update_history(id, &history);
                });
            }
        };
        let result = load_release_tag_maps_with_preview(
            target.declaration.as_ref().unwrap(),
            &target.label,
            target.builtin,
            &target.origin,
            ctx,
            ctx.observer.map(|_| &preview as &ReleaseTagPreview<'_>),
        )
        .await;
        let (loaded, status, error) = match result {
            Ok(loaded) => (Some(loaded), "ready", None),
            Err(error) => {
                if super::progress::first_page_failed(&error)
                    && let Some(observer) = ctx.observer
                {
                    observer.remember_failed_bundle(&target, ctx.config);
                }
                (None, "error", Some(error.into_message()))
            }
        };
        let settle = |snapshot: &mut TreeSnapshot| {
            if let Some(loaded) = loaded {
                if let Some(observer) = ctx.observer {
                    observer.update_history(id, &[]);
                }
                snapshot.releases.insert(index, loaded);
            } else {
                snapshot.releases.remove(&index);
            }
        };
        if let Some(observer) = ctx.observer {
            maps.update_and_publish(observer, id, status, error, settle);
        } else {
            settle(&mut maps.0.lock().unwrap());
        }
    })
    .buffer_unordered(4)
    .for_each(|()| async {})
    .await;
}

async fn schedule_releases<'a, F>(
    region: &'a str,
    alternatives_only: bool,
    maps: &TreeMaps,
    ctx: &MapSourceContext<'_>,
    produce: impl FnOnce(ReleaseQueue<'a>) -> F,
) -> F::Output
where
    F: Future,
{
    let [(a, ar), (b, br), (c, cr)] = std::array::from_fn(|_| mpsc::unbounded_channel());
    let queue = ReleaseQueue {
        lanes: [a, b, c],
        next: Default::default(),
        region,
        alternatives_only,
    };
    let (result, (), (), ()) = tokio::join!(
        produce(queue),
        load_release_lane(ar, maps, ctx),
        load_release_lane(br, maps, ctx),
        load_release_lane(cr, maps, ctx)
    );
    result
}

#[allow(clippy::too_many_arguments)]
async fn load_document_and_releases(
    location: SourceLocation,
    label: &SourceLabel,
    parent_id: Option<&str>,
    builtin: bool,
    region: &str,
    depth: usize,
    visited: &mut HashSet<(String, String)>,
    collected: &mut Vec<MapRepositoryConfig>,
    ctx: &MapSourceContext<'_>,
    alternatives_only: bool,
) -> Result<(), ConfigError> {
    let maps = TreeMaps::new(std::mem::take(collected));
    let addresses = Mutex::new(std::mem::take(visited));
    let deferred = Mutex::new(Vec::new());
    let result = schedule_releases(region, alternatives_only, &maps, ctx, async |queue| {
        walk_map_document(
            location,
            label,
            parent_id,
            builtin,
            region,
            depth,
            &addresses,
            &maps,
            &deferred,
            ctx,
            Some(&queue),
        )
        .await
    })
    .await;
    *visited = addresses.into_inner().unwrap();
    *collected = maps.finish();
    if let Some(observer) = ctx.observer {
        observer.sort_by_source(collected, |map| map.source_id.as_deref());
    }
    result
}

pub(super) async fn load_deferred(
    targets: Vec<SourceTarget>,
    collected: &mut Vec<MapRepositoryConfig>,
    ctx: &MapSourceContext<'_>,
    region: &str,
) {
    let maps = TreeMaps::new(std::mem::take(collected));
    schedule_releases(region, false, &maps, ctx, async |queue| {
        queue.submit(targets, ctx)
    })
    .await;
    *collected = maps.finish();
    if let Some(observer) = ctx.observer {
        observer.sort_by_source(collected, |map| map.source_id.as_deref());
    }
}

/// Reuse the same document loader for a cached declaration, leaving unrelated sources intact.
pub(crate) async fn load_map_branch(
    id: &str,
    ctx: &MapSourceContext<'_>,
    region: &str,
) -> Result<Vec<MapRepositoryConfig>, ConfigError> {
    let Some(observer) = ctx.observer else {
        return load_map_tree(region, ctx.config.data_provider, ctx).await;
    };
    let Some((target, ids)) = observer.begin(id) else {
        return Err(ConfigError::Invalid("mapSource.mapMissing".into()));
    };
    let mut collected: Vec<_> = ctx
        .previous
        .iter()
        .filter(|map| !crate::models::is_developer_source(map.source_id.as_deref()))
        .filter(|map| !map.source_id.as_ref().is_some_and(|id| ids.contains(id)))
        .cloned()
        .collect();
    if !target.label.matches_region(region) {
        observer.remove(&ids);
        observer.sort_by_source(&mut collected, |map| map.source_id.as_deref());
        observer.publish(id, "ready", None, &collected);
        return Ok(collected);
    }
    observer.publish(id, "loading", None, &collected);
    match target
        .declaration
        .as_ref()
        .map(|d| d.mode)
        .unwrap_or_default()
    {
        MapSourceMode::Document => {
            let location = if let Some(declaration) = &target.declaration {
                match SourceLocation::resolve(&declaration.url, Some(&target.origin)) {
                    Ok(location) => location,
                    Err(error) => {
                        observer.sort_by_source(&mut collected, |map| map.source_id.as_deref());
                        observer.publish(id, "error", Some(error.to_string()), &collected);
                        return Ok(collected);
                    }
                }
            } else {
                target.origin.clone()
            };
            let mut visited = HashSet::from([crate::repository_sources::source_address_key(
                &location.address(),
                None,
            )]);
            // The observer retains the failed node; its old cards stay removed.
            let _ = load_document_and_releases(
                location,
                &target.label,
                target.node.parent_id.as_deref(),
                target.builtin,
                region,
                target.depth,
                &mut visited,
                &mut collected,
                ctx,
                false,
            )
            .await;
        }
        MapSourceMode::ReleaseTags => {
            load_deferred(vec![target], &mut collected, ctx, region).await
        }
        MapSourceMode::Repository => {
            if let Some(declaration) = &target.declaration {
                match build_declaration_map(
                    declaration,
                    &target.label,
                    target.builtin,
                    &target.origin,
                ) {
                    Ok(map) => {
                        collect_available_map(&mut collected, map, region, ctx.observer);
                        observer.publish(id, "ready", None, &collected);
                    }
                    Err(error) => {
                        observer.publish(id, "error", Some(error.to_string()), &collected)
                    }
                }
            }
        }
    }
    observer.sort_by_source(&mut collected, |map| map.source_id.as_deref());
    Ok(collected)
}

#[cfg(test)]
#[path = "order_tests.rs"]
mod order_tests;
#[cfg(test)]
#[path = "region_tests.rs"]
mod region_tests;
#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "scheduling_tests.rs"]
mod scheduling_tests;
