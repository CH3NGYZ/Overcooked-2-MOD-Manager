//! MOD configuration, plugin binding and source import/export. Generic hosting
//! coordinates, release requests and map definitions do not depend on this model.
use super::config::default_true;
use super::relations::{ReleaseRelationOverride, RepositoryRelation, deserialize_relations};
use super::releases::ReleaseInfo;
use super::repositories::{
    AssetRule, Channel, Provider, RepositorySource, default_download_threads,
    default_max_release_count,
};
use super::{NetworkPlanSelection, RepositoryKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModDownloadMode {
    #[default]
    Release,
    RepositoryFile,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModRepositoryBinding {
    pub provider: Provider,
    pub owner: String,
    pub repository: String,
    pub tag: String,
    #[serde(default)]
    pub channel: Channel,
}

impl ModRepositoryBinding {
    pub fn from_release(repo: &ModRepositoryConfig, tag: &str) -> Option<Self> {
        if repo.download_mode != ModDownloadMode::Release || tag.trim().is_empty() {
            return None;
        }
        let binding = Self {
            provider: repo.provider.clone(),
            owner: repo.username.clone(),
            repository: repo.repository.clone(),
            tag: tag.into(),
            channel: repo.channel,
        };
        binding.is_valid().then_some(binding)
    }

    pub fn is_valid(&self) -> bool {
        !self.tag.trim().is_empty()
            && !self.tag.chars().any(char::is_control)
            && crate::releases::repository_coordinates(&self.owner, &self.repository).is_ok()
    }

    pub fn matches_identity(&self, repo: &ModRepositoryConfig) -> bool {
        self.provider == repo.provider
            && self.owner.eq_ignore_ascii_case(&repo.username)
            && self.repository.eq_ignore_ascii_case(&repo.repository)
    }

    pub fn matches_repository(&self, repo: &ModRepositoryConfig) -> bool {
        self.matches_identity(repo)
            && repo.download_mode == ModDownloadMode::Release
            && (repo.channel == self.channel || repo.channel == Channel::All)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReplacedModRepository {
    pub provider: Provider,
    pub username: String,
    pub repository: String,
    pub channel: Channel,
}

impl ReplacedModRepository {
    pub(crate) fn matches_binding(&self, binding: &ModRepositoryBinding) -> bool {
        self.channel == binding.channel
            && self.matches_identity(&binding.provider, &binding.owner, &binding.repository)
    }

    pub(crate) fn matches_identity(
        &self,
        provider: &Provider,
        owner: &str,
        repository: &str,
    ) -> bool {
        self.provider == *provider
            && self.username.eq_ignore_ascii_case(owner)
            && self.repository.eq_ignore_ascii_case(repository)
    }
}

pub(crate) type ReleaseAssetDigests = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModRepositoryConfig {
    /// One explicit [[mods]] declaration, independent of display group and repository ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_group: Option<String>,
    /// User region allowed to choose out-of-region members; omitted allows both regions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cross_region_for: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) release_asset_digests: ReleaseAssetDigests,
    #[serde(rename = "type", default)]
    pub kind: RepositoryKind,
    #[serde(default, skip_serializing_if = "NetworkPlanSelection::is_empty")]
    pub network_plan: NetworkPlanSelection,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub name_i18n: BTreeMap<String, String>,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub group_i18n: BTreeMap<String, String>,
    pub provider: Provider,
    pub username: String,
    pub repository: String,
    #[serde(default)]
    pub download_mode: ModDownloadMode,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// 这个 MOD 支持的桌面平台；`None` / 缺失表示全平台可用。
    ///
    /// 与 `region` 同一语义层：不适用就等于**不存在**（不展示、不刷新、
    /// 不参与绑定与更新统计），而不是「存在但不显示」——否则前端会替一个
    /// 用户看不见的仓库发请求，失败时弹出一条无从处理的错误。
    ///
    /// 为什么需要它：有些 MOD 只对特定平台有意义（例如 macOS 手柄修复），
    /// 在别的平台上装上也毫无作用，却会占满列表并参与更新检测。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default)]
    pub channel: Channel,
    #[serde(skip)]
    pub(crate) replaces: Vec<ReplacedModRepository>,
    #[serde(skip)]
    pub(crate) replaces_revision: Option<u64>,
    #[serde(default)]
    pub asset_rules: Vec<AssetRule>,
    pub install_target: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub note_i18n: BTreeMap<String, String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub plugin_guid: String,
    /// BepInEx GUIDs of optional package members; this does not grant file ownership.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bundled_plugin_guids: Vec<String>,
    #[serde(default)]
    pub local_product_name: String,
    #[serde(default)]
    pub local_original_filename: String,
    /// 这个 MOD 与其它插件的关系（依赖 / 排斥 / 兼容，按 GUID 声明）。
    ///
    /// 缺失依赖或出现冲突时，MOD 安装页与 MOD 管理页都会在卡片上提示；
    /// 能匹配到线上仓库且版本满足时给出快捷安装入口。
    ///
    /// `requires` 别名用于本地配置和备份。数据源由 `relation_tables` 先校验并展开。
    #[serde(
        default,
        alias = "requires",
        deserialize_with = "deserialize_relations",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub relations: Vec<RepositoryRelation>,
    /// 按 Release 版本区间覆盖 `relations`（见 `ReleaseRelationOverride`）。
    #[serde(
        default,
        alias = "release_requires",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub release_relations: Vec<ReleaseRelationOverride>,
    /// Optional regular expression applied to the installed MOD version when
    /// binding a local plugin to this repository.
    #[serde(default)]
    pub version_regex: String,
    #[serde(default = "default_max_release_count", alias = "max_release")]
    pub max_release_count: u32,
    #[serde(default = "default_download_threads", skip_serializing)]
    pub download_threads: u32,
    #[serde(default)]
    pub github_token: String,
    #[serde(default)]
    pub gitee_token: String,
    #[serde(default = "default_true")]
    pub official_api_only: bool,
    /// 是否在这个仓库源下展示并刷新这个仓库。
    ///
    /// `false` = 完全不参与：不在 MOD 安装页显示卡片，也不发起 Release 刷新，
    /// 不参与 MOD 绑定与更新统计。除了用户主动关闭，被官方仓库源覆盖的社区
    /// 副本也会被置成 `false`。
    ///
    /// 地区不适用（例如中国大陆下的 international 仓库）是另一条独立判定，
    /// 但语义相同：整个仓库视作不存在。统一判定见
    /// `config::mod_repository_is_available`。
    pub enabled: bool,
    pub builtin: bool,
    #[serde(default)]
    pub pinned_version: Option<String>,
    #[serde(default)]
    pub ignored_version: Option<String>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub cached_releases: Vec<ReleaseInfo>,
    /// Only a successful complete pagination proves that cached channel history is exhaustive.
    /// Legacy snapshots remain unknown even when their timestamp is recent.
    #[serde(default)]
    pub cached_releases_complete: bool,
    /// Complete successful API tag verdicts, captured before channel filtering.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub release_prerelease_metadata: BTreeMap<String, bool>,
    /// `cached_releases` 的获取时间（Unix 毫秒）。
    ///
    /// 用于判断缓存有效期；旧配置没有 `releases_cache_expires_at` 时按获取时间
    /// 加默认 5 分钟兼容。
    #[serde(default)]
    pub releases_cached_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub releases_cache_expires_at: Option<i64>,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl ModRepositoryConfig {
    pub(crate) fn in_repository_group(&self, source: Option<&str>, group: Option<&str>) -> bool {
        self.source_id.as_deref() == source
            && group.is_some_and(|id| !id.trim().is_empty())
            && self.repository_group.as_deref() == group
    }

    pub(crate) fn clear_replacements(&mut self) {
        self.replaces.clear();
        self.replaces_revision = None;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModRepositoryExport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_group: Option<String>,
    /// User region allowed to choose out-of-region members; omitted allows both regions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cross_region_for: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) release_asset_digests: ReleaseAssetDigests,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub release_prerelease_metadata: BTreeMap<String, bool>,
    #[serde(rename = "type", default)]
    pub kind: RepositoryKind,
    #[serde(default, skip_serializing_if = "NetworkPlanSelection::is_empty")]
    pub network_plan: NetworkPlanSelection,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub name_i18n: BTreeMap<String, String>,
    pub provider: Provider,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub group_i18n: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// 支持的桌面平台（`windows` / `macos`）；`None` 表示全平台可用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub username: String,
    pub repository: String,
    pub enabled: bool,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub download_mode: ModDownloadMode,
    #[serde(default)]
    pub channel: Channel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaces: Vec<ReplacedModRepository>,
    #[serde(default = "default_max_release_count", alias = "max_release")]
    pub max_release_count: u32,
    #[serde(default = "default_download_threads", skip_serializing)]
    pub download_threads: u32,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub plugin_guid: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bundled_plugin_guids: Vec<String>,
    #[serde(default)]
    pub local_product_name: String,
    #[serde(default)]
    pub local_original_filename: String,
    /// 与其它插件的关系（依赖 / 排斥 / 兼容）；与 `ModRepositoryConfig` 同名字段对应。
    ///
    /// `requires` 别名用于本地配置和备份。数据源由 `relation_tables` 先校验并展开。
    #[serde(
        default,
        alias = "requires",
        deserialize_with = "deserialize_relations",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub relations: Vec<RepositoryRelation>,
    /// 按 Release 版本覆盖关系表的规则（与 `ModRepositoryConfig` 同名字段对应）。
    #[serde(
        default,
        alias = "release_requires",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub release_relations: Vec<ReleaseRelationOverride>,
    #[serde(default)]
    pub version_regex: String,
    #[serde(default)]
    pub asset_rules: Vec<AssetRule>,
    pub install_target: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub note_i18n: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModRepositoryBundle {
    pub format: String,
    pub schema_version: u32,
    pub exported_at: String,
    pub repositories: Vec<ModRepositoryExport>,
    #[serde(default)]
    pub repository_sources: Vec<RepositorySource>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModRepositoryPatch {
    #[serde(default)]
    pub network_plan: Option<NetworkPlanSelection>,
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub name_i18n: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub group_i18n: Option<BTreeMap<String, String>>,
    pub provider: Provider,
    pub username: String,
    pub repository: String,
    #[serde(default)]
    pub download_mode: ModDownloadMode,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub region: Option<String>,
    /// 支持的桌面平台（`windows` / `macos`）；`None` 表示全平台可用。
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub channel: Channel,
    pub asset_rules: Vec<AssetRule>,
    pub install_target: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub note_i18n: Option<BTreeMap<String, String>>,
    pub plugin_guid: String,
    /// Omission preserves the existing declaration; an explicit empty list clears it.
    #[serde(default)]
    pub bundled_plugin_guids: Option<Vec<String>>,
    #[serde(default)]
    pub local_product_name: String,
    #[serde(default)]
    pub local_original_filename: String,
    /// 与其它插件的关系；`None` 表示本次编辑不修改关系表。
    #[serde(default)]
    pub relations: Option<Vec<RepositoryRelation>>,
    /// 按 Release 覆盖关系表的规则；`None` 表示本次编辑不修改。
    #[serde(default)]
    pub release_relations: Option<Vec<ReleaseRelationOverride>>,
    #[serde(default)]
    pub version_regex: String,
    #[serde(default = "default_max_release_count", alias = "max_release")]
    pub max_release_count: u32,
    #[serde(default = "default_download_threads", skip_serializing)]
    pub download_threads: u32,
    #[serde(default)]
    pub github_token: String,
    #[serde(default)]
    pub gitee_token: String,
    #[serde(default = "default_true")]
    pub official_api_only: bool,
    /// 是否展示并刷新这个仓库（语义同 ModRepositoryConfig::enabled）。
    pub enabled: bool,
}
