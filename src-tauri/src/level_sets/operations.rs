//! 关卡集启停、定位与回收；地图操作不按游戏运行状态门控。

use super::info_cache::read_info_metadata;
use super::map_resources::MapResources;
use super::paths::collect_files;
use super::paths::disabled_root;
use super::paths::is_safe_dir_name;
use super::paths::levels_root;
use super::paths::remove_empty_parents;
use super::paths::{LEVELS_DIR, LevelSetRoots};
use super::plugin_registry::{
    LEVEL_SET_PLUGIN_REGISTRY, checked_registered_plugins, write_registered_plugins,
};
use super::scan::locate_info_file;
#[cfg(test)]
use super::scan::scan_level_sets;
use crate::mod_changes::{
    inventory::relative,
    mutations::{InstallBlock, InstallRecords},
    transaction::{
        self, FileChange, Fingerprint, Mutation, RootKind, StagedFile, StagedTree, TransactionPath,
        TransactionRoots, TreeChange,
    },
};
use std::fs;
use std::path::Path;
use std::path::PathBuf;

/// 启用或停用一个关卡集：在 `levels/` 与 `BepInEx/cache/modmanager_disabled_maps/` 之间移动整个目录。
///
/// 返回值是移动后的新路径。目标位置已有同名目录时**拒绝**并返回错误 ——
/// 覆盖会静默丢掉用户已有的那个关卡集，而这两个目录都是用户数据。
#[cfg(test)]
pub fn set_level_set_enabled(
    roots: &LevelSetRoots,
    dir_name: &str,
    enabled: bool,
) -> Result<PathBuf, String> {
    // 目录名必须是单一路径片段：允许 `..` 或分隔符就能把任意目录搬进游戏目录
    if !is_safe_dir_name(dir_name) {
        log::warn!("拒绝不安全的关卡集目录名：{}", dir_name);
        return Err("levelSet.invalidName".into());
    }
    let game_root = roots.game_root();
    let levels_dir = levels_root(roots)?;
    let disabled_dir = roots.safe_path(&disabled_root(game_root))?;
    let (from_root, to_root) = if enabled {
        (disabled_dir, levels_dir)
    } else {
        (levels_dir, disabled_dir)
    };
    let source = roots.safe_path(&from_root.join(dir_name))?;
    let destination = roots.safe_path(&to_root.join(dir_name))?;
    if !source.starts_with(&from_root) || !destination.starts_with(&to_root) {
        return Err("archive.pathEscape".into());
    }
    if !source.is_dir() {
        log::warn!(
            "关卡集不在预期位置：目录={}，期望={}",
            dir_name,
            source.display()
        );
        return Err("levelSet.notFound".into());
    }
    if destination.exists() {
        log::warn!(
            "目标位置已有同名关卡集，拒绝覆盖：目录={}，目标={}",
            dir_name,
            destination.display()
        );
        return Err(crate::locale_tag::with_params(
            "levelSet.targetExists",
            &[("name", dir_name)],
        ));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    fs::rename(&source, &destination).map_err(|error| {
        log::error!(
            "移动关卡集失败：目录={}，从={}，到={}，原因={}",
            dir_name,
            source.display(),
            destination.display(),
            error
        );
        crate::locale_tag::with_params("levelSet.moveFailed", &[("reason", &error.to_string())])
    })?;
    log::info!(
        "关卡集已{}：目录={}，新路径={}",
        if enabled { "启用" } else { "停用" },
        dir_name,
        destination.display()
    );
    Ok(destination)
}

/// 批量启用 / 停用全部关卡集，返回**实际**移动过的目录名。
///
/// 逐条调用 `set_level_set_enabled` 时每次都重新读目录，地图一多就是重复
/// 遍历；这里先扫一次盘、只处理需要变的目录。中途失败按**逆序回滚**已经
/// 移动的目录，保证列表不会停在半开半关的状态（与 MOD 的批量开关同语义）。
///
/// 空列表表示「本来就已经是目标状态」，调用方据此给出「无需切换」提示。
#[cfg(test)]
pub fn set_all_level_sets_enabled(
    roots: &LevelSetRoots,
    enabled: bool,
) -> Result<Vec<String>, String> {
    let targets: Vec<String> = scan_level_sets(roots)
        .into_iter()
        .filter(|set| set.enabled != enabled)
        .map(|set| set.dir_name)
        .collect();
    let mut changed: Vec<String> = Vec::new();
    for dir_name in &targets {
        match set_level_set_enabled(roots, dir_name, enabled) {
            Ok(_) => changed.push(dir_name.clone()),
            Err(error) => {
                log::error!(
                    "批量切换关卡集失败，开始回滚：目录={}，原因={}",
                    dir_name,
                    error
                );
                for previous in changed.iter().rev() {
                    if let Err(rollback) = set_level_set_enabled(roots, previous, !enabled) {
                        log::error!("批量切换回滚失败：目录={}，原因={}", previous, rollback);
                    }
                }
                return Err(error);
            }
        }
    }
    Ok(changed)
}

/// 定位一个关卡集目录，并确认它属于选中的 DIYLevel 根或停用根。
///
/// `enabled` 决定去 `levels/` 还是停用根找：同名目录可能只存在于其中一边，
/// 猜错就会操作到另一个关卡集（打开错目录、删错文件）。
///
/// 「打开目录」与「删除」都先走这里，路径校验只写一遍 —— 两个入口不会出现
/// 一个严一个松，也不会因为某个入口将来漏改而让前端参数变成任意路径。
pub fn locate_level_set_directory(
    roots: &LevelSetRoots,
    dir_name: &str,
    enabled: bool,
) -> Result<PathBuf, String> {
    if !is_safe_dir_name(dir_name) {
        log::warn!("拒绝不安全的关卡集目录名：{}", dir_name);
        return Err("levelSet.invalidName".into());
    }
    /*
     * 先确认这一侧的根目录本身在游戏内，再拼关卡集目录：`safe_game_path` 会
     * 解析最近的已存在祖先，目录联接因此不能把目标指到游戏目录之外。
     * 两侧各有自己的根（启用侧在 plugins 里、停用侧在 cache 里），归属检查
     * 必须对着各自的根做 —— 拿 DIYLevel 的根去校验停用侧会永远不通过。
     */
    let base = if enabled {
        levels_root(roots)?
    } else {
        roots.safe_path(&disabled_root(roots.game_root()))?
    };
    let path = roots.safe_path(&base.join(dir_name))?;
    if !path.starts_with(&base) || !path.is_dir() {
        log::warn!(
            "关卡集目录不存在或不在 DIYLevel 下：目录={}，期望={}",
            dir_name,
            path.display()
        );
        return Err("levelSet.notFound".into());
    }
    Ok(path)
}

pub fn remove_level_set(
    recycle_root: &Path,
    manifests_dir: &Path,
    roots: &LevelSetRoots,
    dir_name: &str,
    enabled: bool,
    recycle: bool,
) -> Result<(), String> {
    let located = locate_level_set_directory(roots, dir_name, enabled)?;
    let txn_roots = TransactionRoots {
        game_root: roots
            .game_root()
            .canonicalize()
            .map_err(|error| error.to_string())?,
        data_root: manifests_dir
            .parent()
            .ok_or("archive.pathEscape")?
            .to_path_buf(),
    };
    let game_root = &txn_roots.game_root;
    let requested = if enabled {
        roots
            .package_root()
            .ok_or("framework.diyLevelMissing")?
            .join(LEVELS_DIR)
    } else {
        disabled_root(roots.game_root())
    }
    .join(dir_name);
    let set_target = TransactionPath {
        root: RootKind::Game,
        relative: relative(roots.game_root(), &requested)
            .or_else(|_| relative(game_root, &requested))?,
    };
    let set_dir = set_target.resolve(&txn_roots)?;
    if set_dir.canonicalize().map_err(|error| error.to_string())? != located {
        return Err(InstallBlock::VerificationChanged.report("map-uninstall", &set_target.relative));
    }
    let expected = Fingerprint::capture(&set_dir)?;
    let metadata = locate_info_file(&set_dir).and_then(|info| read_info_metadata(&info).ok());
    let mut resources = MapResources::read(&txn_roots)?;
    let resources_before = resources.entries.len();
    let plugin_registry = TransactionPath {
        root: RootKind::Data,
        relative: format!("manifests/{LEVEL_SET_PLUGIN_REGISTRY}"),
    };
    let plugin_registry_before = Fingerprint::capture(&plugin_registry.resolve(&txn_roots)?)?;
    let mut plugins = checked_registered_plugins(manifests_dir, true)?;
    let plugins_before = plugins.len();
    let mut recycled_resources = Vec::new();
    let mut recycled_plugins = Vec::new();
    let mut external_files = Vec::new();
    if let Some(info) = &metadata {
        let owns = |owner: &super::LevelSetPluginOwner| owner.matches_install(info);
        let has_claims = resources.entries.iter().any(|entry| owns(&entry.owner))
            || plugins.iter().any(|entry| owns(&entry.owner));
        if has_claims && !has_other_copy(roots, &located, info)? {
            let records = InstallRecords::read_with_owner(&txn_roots, "map-uninstall", |record| {
                record.repository_id.clone()
            })?;
            for entry in resources.entries.iter().filter(|entry| owns(&entry.owner)) {
                if entry.check_available(&records).is_ok()
                    && let Some(file) = entry.current(&txn_roots)?
                {
                    external_files.push(file);
                    recycled_resources.push(entry.clone());
                } else {
                    log::info!("地图卸载保留无法确认独占的外置资源：路径={:?}", entry.path);
                }
            }
            for plugin in plugins.iter().filter(|entry| owns(&entry.owner)) {
                if records.portable_claims(&plugin.dll).next().is_some() {
                    log::info!(
                        "地图卸载保留被其他安装清单认领的 DLL：路径={:?}",
                        plugin.dll
                    );
                } else if let Some(file) = installed_plugin(&txn_roots, &plugin.dll)? {
                    external_files.push(file);
                    recycled_plugins.push(plugin.clone());
                }
            }
            resources.entries.retain(|entry| !owns(&entry.owner));
            plugins.retain(|entry| !owns(&entry.owner));
        }
    }

    let map_files = collect_files(game_root, &set_dir)?;
    let requires_closed_game = !external_files.is_empty()
        || map_files
            .iter()
            .any(|file| crate::mods::file_state::is_mod_file(Path::new(file)));
    let check_game = || {
        if requires_closed_game {
            crate::game::ensure_game_stopped(game_root)?;
        }
        Ok(())
    };
    check_game()?;

    let staging = tempfile::tempdir_in(&txn_roots.data_root).map_err(|error| error.to_string())?;
    let mut changes = Vec::new();
    if recycle && (!map_files.is_empty() || !external_files.is_empty()) {
        let recycle_relative = relative(&txn_roots.data_root, recycle_root)?;
        let name = metadata
            .as_ref()
            .map(|info| &info.name)
            .filter(|name| !name.trim().is_empty());
        let (id, snapshot) = crate::recycle_bin::stage_directory_snapshot(
            staging.path(),
            game_root,
            &set_target.relative,
            name.map_or(dir_name, String::as_str).to_owned(),
            &expected,
            &external_files,
            &recycled_resources,
            &recycled_plugins,
        )?;
        changes.push(Mutation::Tree(TreeChange {
            target: TransactionPath {
                root: RootKind::Data,
                relative: format!("{recycle_relative}/{id}"),
            },
            source: Some(StagedTree::capture(snapshot)?),
            expected: Fingerprint::Missing,
        }));
    }
    changes.push(Mutation::Tree(TreeChange {
        target: set_target,
        source: None,
        expected,
    }));
    for file in &external_files {
        changes.push(Mutation::File(FileChange {
            target: TransactionPath {
                root: RootKind::Game,
                relative: relative(game_root, &file.path)?,
            },
            source: None,
            expected: file.fingerprint.clone(),
            require_single_link: true,
        }));
    }
    if resources_before != resources.entries.len() {
        changes.push(resources.mutation(staging.path())?);
    }
    if plugins_before != plugins.len() {
        write_registered_plugins(staging.path(), &plugins)?;
        changes.push(Mutation::File(FileChange {
            target: plugin_registry,
            source: Some(StagedFile::capture(
                staging.path().join(LEVEL_SET_PLUGIN_REGISTRY),
            )?),
            expected: plugin_registry_before,
            require_single_link: true,
        }));
    }
    transaction::prepare_for_operation(
        &txn_roots.data_root.join(transaction::DIRECTORY_NAME),
        &txn_roots,
        changes,
        Some("map-uninstall"),
        Vec::new(),
    )?
    .apply_checked(|| false, check_game, check_game, |_| {})?;
    let plugins_root = game_root.join(crate::mods::file_state::PLUGINS_DIR);
    for file in external_files
        .iter()
        .filter(|file| crate::mods::file_state::is_mod_file(&file.path))
    {
        remove_empty_parents(&file.path, &plugins_root);
    }
    log::info!(
        "关卡集卸载完成：目录={dir_name:?}，回收={recycle}，外置文件数={}",
        external_files.len()
    );
    Ok(())
}

fn installed_plugin(roots: &TransactionRoots, dll: &str) -> Result<Option<StagedFile>, String> {
    let mut files = Vec::new();
    for relative in [dll.to_owned(), crate::mods::disabled_dll_file(dll)] {
        let target = TransactionPath {
            root: RootKind::Game,
            relative,
        };
        let path = target.resolve(roots)?;
        let fingerprint = Fingerprint::capture(&path)?;
        match fingerprint {
            Fingerprint::Missing => (),
            Fingerprint::File { .. } => files.push(StagedFile { path, fingerprint }),
            Fingerprint::Directory { .. } => {
                return Err(InstallBlock::Directory.report("map-uninstall", &target.relative));
            }
        }
    }
    if files.len() > 1 {
        return Err(InstallBlock::report_both_states(
            "map-uninstall",
            dll,
            &crate::mods::disabled_dll_file(dll),
        ));
    }
    Ok(files.pop())
}

fn has_other_copy(
    roots: &LevelSetRoots,
    set_dir: &Path,
    metadata: &crate::asset_bundle::LevelSetMetadata,
) -> Result<bool, String> {
    let mut bases = vec![roots.safe_path(&disabled_root(roots.game_root()))?];
    if roots.package_root().is_some() {
        bases.push(levels_root(roots)?);
    }
    for base in bases {
        let entries = match fs::read_dir(base) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            if entry.path() != set_dir
                && entry
                    .file_type()
                    .map_err(|error| error.to_string())?
                    .is_dir()
                && locate_info_file(&entry.path())
                    .and_then(|info| read_info_metadata(&info).ok())
                    .is_some_and(|other| super::same_level_set(metadata, &other))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
