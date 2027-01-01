//! 配置共享状态与领域入口；读写、源同步、仓库定义和密钥各归其模块。

use crate::models::AppConfig;
use std::path::{Path, PathBuf};

pub(crate) use crate::repository_sources::regional_mirrors::{
    official_regional_mirror_pair, official_regional_mirror_target, regional_mirror_binding,
    regional_mirror_digests,
};

mod availability;
mod bundle;
mod defaults;
pub(crate) mod explicit_repository;
mod identity;
mod metadata;
mod migrations;
mod public;
mod secrets;
mod selection;
mod sources;
mod storage;
mod validation;

pub(crate) use storage::existing_config_path;

pub use availability::REGION_CHINESE_MAINLAND;
pub use availability::REGION_INTERNATIONAL;
pub(crate) use availability::current_platform;
pub(crate) use availability::mod_repository_is_available;
pub(crate) use availability::normalize_repository_platform;
pub(crate) use availability::normalize_repository_region;
pub(crate) use availability::normalize_repository_region_for_storage;
pub(crate) use availability::platform_matches;
pub(crate) use availability::region_matches;
#[cfg(test)]
pub(crate) use availability::repository_matches_channel;
pub(crate) use availability::repository_source_is_available;
pub(crate) use availability::validate_repository_platform;
pub use availability::validate_repository_region;
pub use availability::validate_repository_source_region;
#[cfg(any(test, windows))]
pub(crate) use defaults::default_config;
pub(crate) use defaults::default_ui_zoom;
pub(crate) use identity::export_key;
pub(crate) use identity::repo_key;
pub(crate) use identity::repository_address_key;
pub(crate) use identity::repository_id_is_configured;
pub(crate) use identity::same_repository_group;
pub(crate) use identity::source_repository_key;
pub(crate) use identity::unique_mod_repository_by_id;
pub(crate) use metadata::localized_map_name;
pub(crate) use metadata::localized_mod_repository_name;
pub(crate) use metadata::normalize_repository_i18n;
pub(crate) use sources::{sync_developer_mod_sources, synchronize_builtin_repository_sources};
pub(crate) use validation::check_version_spec;
pub(crate) use validation::validate_bundled_plugin_guids;
pub(crate) use validation::{
    validate_map_relation, validate_map_relations, validate_mod_repository,
    validate_relation_groups, validate_release_asset_digests,
};

/// 配置读写失败。
///
/// 与其它 IPC 错误共用 locale_tag 协议；系统原因或嵌套 tag 作为 reason
/// 编码，不能拼成 `tag: 原因`，否则前端会把整串误认成普通文本。
#[derive(Debug, Clone)]
pub enum ConfigError {
    Directory(String),
    Read(String),
    Parse(String),
    Write(String),
    Invalid(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (tag, reason) = match self {
            Self::Directory(reason) => ("config.directoryUnavailableReason", reason),
            Self::Read(reason) => ("config.readFailedReason", reason),
            Self::Parse(reason) => ("config.parseFailedReason", reason),
            Self::Write(reason) => ("config.writeFailedReason", reason),
            Self::Invalid(reason) => ("config.invalidFormatReason", reason),
        };
        formatter.write_str(&crate::locale_tag::with_params(tag, &[("reason", reason)]))
    }
}

impl std::error::Error for ConfigError {}

impl ConfigError {
    pub(crate) fn diagnostic_code(&self) -> &str {
        match self {
            Self::Directory(_) => "config.directoryUnavailableReason",
            Self::Read(_) => "config.readFailedReason",
            Self::Parse(_) => "config.parseFailedReason",
            Self::Write(_) => "config.writeFailedReason",
            Self::Invalid(reason) => {
                let reason = reason
                    .strip_prefix("Release operation failed: ")
                    .unwrap_or(reason);
                let code = reason.split(['?', ':']).next().unwrap_or_default();
                if ["config.", "proxy.", "source.", "release.", "releases."]
                    .iter()
                    .any(|prefix| code.starts_with(prefix))
                    && code.len() <= 80
                    && code
                        .chars()
                        .all(|value| value.is_ascii_alphanumeric() || value == '.')
                {
                    code
                } else {
                    "config.invalidFormatReason"
                }
            }
        }
    }
}

pub(crate) fn diagnostic_game_path(value: &str) -> String {
    let path = Path::new(value);
    if value.trim().is_empty() {
        "自动探测".into()
    } else if path.is_absolute() {
        format!(
            "{:?}",
            crate::file_check::log_field(&crate::display_path::display_path(path))
        )
    } else {
        "不是绝对路径".into()
    }
}

#[derive(Clone)]
pub struct ConfigService {
    root: PathBuf,
    /// Clone 共用读写事务；外层 operation → storage_lock → cache，不跨 await。
    storage_lock: std::sync::Arc<std::sync::Mutex<()>>,
    /// 上次读取的配置快照 + 文件指纹（Arc 让 Clone 共享同一份缓存）。
    ///
    /// 一次启动里同一份配置会被读上百次（每个仓库刷新、每次 Dashboard 读取都要读一次），
    /// 每次都重新读盘并解析 TOML 完全是浪费。文件 mtime/大小没变时直接复用。
    /// 保存时同步更新缓存，所以自己的写入不会读到旧值；
    /// 外部改动（用户手改 config.toml）会改变 mtime，缓存自动失效。
    cache: std::sync::Arc<std::sync::Mutex<Option<CachedConfig>>>,
    isolated_mod_install: Option<std::sync::Arc<IsolatedModInstall>>,
    proxies: std::sync::Arc<crate::github_proxy_runtime::ProxyRuntime>,
}

struct IsolatedModInstall {
    config: AppConfig,
    release_cache_dir: PathBuf,
}

struct CachedConfig {
    modified: Option<std::time::SystemTime>,
    size: u64,
    config: AppConfig,
}

impl std::fmt::Debug for ConfigService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigService")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod dependency_validation_tests;
#[cfg(test)]
mod localized_name_tests;
#[cfg(test)]
mod proxy_tests;
#[cfg(test)]
mod relations_syntax;
#[cfg(test)]
mod tests;
