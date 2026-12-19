//! 关卡集领域入口；子模块分别拥有扫描、识别、安装和文件事务。
//! 停用地图移出 plugins 树，避免作者随包 DLL 仍被 BepInEx 加载。

mod bepinex_layer;
mod flatten;
mod identity;
mod info_cache;
mod install;
mod installed_versions;
pub(crate) mod map_resources;
mod operations;
mod paths;
mod plugin_assignment;
mod plugin_registry;
pub(crate) mod recompress;
mod requirements;
mod scan;
pub(crate) mod source_relations;
mod zip_info;
mod zip_inspect;
mod zip_plugins;

pub(crate) mod staging;
pub(crate) mod view;

pub use flatten::flatten_level_sets;
pub use identity::level_set_identity_matches;
pub(crate) use identity::map_identity;
pub(crate) use identity::{allocate_dir_name, map_repository_by_id};
pub(crate) use identity::{installed_map_identity_matches, same_level_set};
pub use info_cache::clear_info_cache;
pub(crate) use info_cache::read_info_metadata;
#[cfg(test)]
pub(crate) use info_cache::seed_info_metadata;
pub(crate) use install::install_parsed_sets;
pub use installed_versions::installed_mapset_version;
pub(crate) use installed_versions::{INSTALLED_PREFIX, LOCAL_IMPORT_PREFIX, is_local_import};
pub(crate) use installed_versions::{installed_repository_id, preserve_installed_publications};
pub use operations::locate_level_set_directory;
pub use operations::remove_level_set;
#[cfg(test)]
pub use operations::set_level_set_enabled;
pub use paths::LevelSetRoots;
pub use paths::disabled_root;
pub(crate) use paths::levels_root;
pub(crate) use paths::migrate_legacy_disabled_root;
pub(crate) use paths::watch_roots;
pub(crate) use plugin_registry::LEVEL_SET_PLUGIN_REGISTRY;
pub(crate) use plugin_registry::LevelSetPluginOwner;
pub(crate) use plugin_registry::RegisteredLevelSetPlugin;
pub(crate) use plugin_registry::checked_registered_plugins;
pub(crate) use plugin_registry::normalize_registered_dll;
pub(crate) use plugin_registry::read_registered_plugins;
pub use plugin_registry::registered_plugin_paths;
pub(crate) use plugin_registry::write_registered_plugins;
pub use requirements::runtime_relation;
pub use scan::LevelSetOnDisk;
pub(crate) use scan::locate_info_file;
#[cfg(test)]
pub use scan::scan_level_sets;
pub use scan::scan_level_sets_with_progress;
pub(crate) use zip_inspect::ImportedLevelSet;
pub use zip_inspect::classify_zip;
#[cfg(test)]
pub use zip_inspect::inspect_zip;
pub use zip_inspect::inspect_zip_with_progress;
pub(crate) use zip_inspect::require_map_only_zip;

#[cfg(test)]
mod cache_and_scan_tests;
#[cfg(test)]
mod conflict_tests;
#[cfg(test)]
mod identity_tests;
#[cfg(test)]
mod map_management_tests;
#[cfg(test)]
mod mapset_version_tests;
#[cfg(test)]
mod plugin_tests;
#[cfg(test)]
mod requires_tests;
#[cfg(test)]
mod root_context_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod zip_tests;

pub(crate) mod preview;
pub(crate) mod preview_reader;
