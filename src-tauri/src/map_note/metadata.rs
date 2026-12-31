use super::relations::{NoteReleaseRelations, deserialize_relation_rows};
use crate::map_level_names::LevelName;
use crate::models::AssetVersionEntry;
use serde::Deserialize;
use std::collections::BTreeMap;

/// 一条 Release note 里的地图元数据。
///
/// 未知字段一律忽略：新版本的 `oc2-info` 可能写进旧管理器不认识的键，
/// 那不该让整张地图从列表里消失。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct MapNoteMetadata {
    /// 本地关卡集的 `levelSetName`。必填 —— 没有它就无法与本地绑定。
    #[serde(default)]
    pub level_set_name: String,
    #[serde(default)]
    pub level_set_name_zh: String,
    #[serde(default)]
    pub(crate) level_names: Vec<LevelName>,
    /// 本地关卡集的 `author`（官方导出常为空串，此时绑定按空串比对）。
    #[serde(default)]
    pub author: String,
    /// Explicit stable relationship ID for this map; never inferred from its names.
    #[serde(default, deserialize_with = "crate::models::deserialize_map_id")]
    pub mapid: Option<String>,
    /// 地图卡片的显示名。块里只需要写多语言表，单语言镜像由解析方折出来。
    #[serde(default)]
    pub name_i18n: BTreeMap<String, String>,
    #[serde(default)]
    pub group_i18n: BTreeMap<String, String>,
    /// 卡片上的**简短**说明（五语）。卡片放不下长文，长文在块外面。
    #[serde(default)]
    pub note_i18n: BTreeMap<String, String>,
    /// `note_i18n` 的单语言写法，折出镜像时用它兜底。
    #[serde(default)]
    pub note: String,
    /// 安装包名模板，`${version}` 由资产名里的实际版本号替换。
    #[serde(default)]
    pub asset: Option<String>,
    /// 版本表（`asset_versions`）：数组顺序就是新旧顺序，末项最新。
    ///
    /// 版本号从文件名抽时排不出 `3.4.1-fix`，数字段比较也排不出「0.7 比 0.69
    /// 新」。作者排一次序，读侧就按这个顺序当成版本列表，不再猜。
    #[serde(default)]
    pub asset_versions: Vec<AssetVersionEntry>,
    /// `relations.by_version` 命中时整体替换 `relations.default`。
    #[serde(default)]
    pub release_relations: Vec<NoteReleaseRelations>,
    #[serde(default, deserialize_with = "deserialize_relation_rows")]
    pub relations: Vec<crate::models::RepositoryRelation>,
    #[serde(skip)]
    pub(crate) relations_declared: bool,
    #[serde(default)]
    pub file_conflicts: Vec<crate::models::MapFileConflict>,
}

#[cfg(test)]
mod tests;
