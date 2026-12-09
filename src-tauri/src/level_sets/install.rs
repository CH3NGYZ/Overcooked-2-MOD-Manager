//! 已识别地图的落盘、冲突保护与布局分流。

use super::bepinex_layer::install_bepinex_layer_sets;
use super::identity::allocate_dir_name;
use super::identity::same_level_set;
use super::info_cache::read_info_metadata;
use super::installed_versions::record_installed_mapset_versions;
use super::paths::LevelSetRoots;
use super::paths::collect_dir_names;
use super::paths::disabled_root;
use super::paths::is_safe_relative;
use super::paths::levels_root;
use super::scan::locate_info_file;
use super::zip_info::is_info_file;
use super::zip_inspect::ImportedLevelSet;
use crate::asset_bundle::LevelSetMetadata;
use crate::models::LevelSetLayout;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use zip::{ZipArchive, read::ZipFile};

/// 找到与 `dir_name` 同名的已装关卡集并读出它的身份（先 `levels/` 再 `BepInEx/cache/modmanager_disabled_maps/`）。
///
/// 两个根都要看：同名目录只在 `BepInEx/cache/modmanager_disabled_maps/` 时，只读 `levels/` 会得到「读不出
/// 身份」，于是「不同身份可以并存」的换名规则永远不会生效 —— 用户的另一张
/// 同名地图会被一句 `levelSet.targetExists` 挡在门外（且没有任何旧副本可卸）。
pub(super) fn existing_level_set_metadata(
    levels_dir: &Path,
    disabled_dir: &Path,
    dir_name: &str,
) -> Option<LevelSetMetadata> {
    for root in [levels_dir, disabled_dir] {
        let path = root.join(dir_name);
        if !path.is_dir() {
            continue;
        }
        // 这里只需要身份（集名/中文名/作者），随包插件与 requires 都不必读
        return locate_info_file(&path).and_then(|info| read_info_metadata(&info).ok());
    }
    None
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
pub use test_support::install_from_zip;

/// 只向整链计划的私有根解包已解析的关卡集。不接触真实游戏目录，也不检查游戏进程；
/// 暂存得出的实际文件由整链确认、验证并提交。
pub(crate) fn install_parsed_sets(
    sets: &[ImportedLevelSet],
    zip_path: &Path,
    roots: &LevelSetRoots,
    manifests_dir: &Path,
    selected: &[String],
    origin: Option<&crate::models::MapInstallOrigin>,
) -> Result<Vec<String>, String> {
    let game_root = roots.game_root();
    let targets: Vec<&ImportedLevelSet> = sets
        .iter()
        .filter(|set| selected.iter().any(|name| name == &set.dir_name))
        .collect();
    if targets.is_empty() {
        return Err("levelSet.nothingSelected".into());
    }
    let levels_dir = levels_root(roots)?;
    let disabled_dir = roots.safe_path(&disabled_root(game_root))?;
    /*
     * 表层包与历史形态是两条完全不同的落盘路径：前者按 ZIP 内路径原样解压
     * 并登记插件归属，后者拍平成 `levels/<集名>/`。混选不该出现（同一个 ZIP
     * 只有一种形态），真出现时按表层包处理会漏掉拍平语义，直接拒绝更诚实。
     */
    let bepinex_layer = targets
        .iter()
        .any(|set| set.layout == LevelSetLayout::Bepinex);
    if bepinex_layer {
        if targets
            .iter()
            .any(|set| set.layout != LevelSetLayout::Bepinex)
        {
            return Err("levelSet.nothingSelected".into());
        }
        return install_bepinex_layer_sets(sets, &targets, zip_path, roots, manifests_dir, origin);
    }

    /*
     * 目标目录名下已经有东西时：
     *
     * - **身份相同** → 拒绝（`levelSet.targetExists`）。安装前必须先卸载旧副本：
     *   `find_install_conflicts` 已经把它报给前端确认过，走到这里说明调用方
     *   跳过了那一步（或并发装了同一张图），不能悄悄覆盖用户的地图。
     * - **身份不同** → 换一个目录名并存。两个不同地图共用同一个英文集名与
     *   作者是真实存在的（实测「胡闹糕中」与「胡闹达学」都是 GAODA/GAODA），
     *   整批拒绝只会让用户既装不上新的、也不知道该删谁。
     * - `BepInEx/cache/modmanager_disabled_maps/` 下有同名目录也算占用：那是用户停用的数据，直接覆盖会丢。
     *   所以命中 `taken` 时要**两个根都去读**，只看 `levels/` 会把「只在停用
     *   根里同名」误判成「读不出身份」，不同身份的地图也会被拒绝。
     */
    let mut resolved: Vec<(String, &ImportedLevelSet)> = Vec::new();
    let mut taken = collect_dir_names(&levels_dir);
    taken.extend(collect_dir_names(&disabled_dir));
    for set in &targets {
        let mut dir_name = set.dir_name.clone();
        if taken.contains(&dir_name.to_lowercase()) {
            let existing = existing_level_set_metadata(&levels_dir, &disabled_dir, &dir_name);
            /*
             * 读不出 info 的目录（空目录、损坏、手动塞进来的东西）不算「另一张
             * 地图」，而是「无法判断」—— 这种情况不替用户换名绕过，按原规则
             * 拒绝，让他先处理掉那个目录。换名只用于**确证身份不同**的并存。
             */
            let Some(existing_meta) = existing.as_ref() else {
                return Err(crate::locale_tag::with_params(
                    "levelSet.targetExists",
                    &[("name", &dir_name)],
                ));
            };
            if same_level_set(existing_meta, &set.metadata) {
                return Err(crate::locale_tag::with_params(
                    "levelSet.targetExists",
                    &[("name", &dir_name)],
                ));
            }
            dir_name = allocate_dir_name(&dir_name, &set.metadata, &mut taken, false);
            log::info!(
                "导入的关卡集与已有目录不同身份，改用新目录名：原目录={}，新目录={}",
                set.dir_name,
                dir_name
            );
        } else {
            taken.insert(dir_name.to_lowercase());
        }
        resolved.push((dir_name, *set));
    }

    let mut archive = open_install_zip(zip_path)?;
    let index_of: HashMap<_, _> = archive
        .file_names()
        .enumerate()
        .filter_map(|(index, name)| name.ok().map(|name| (name.replace('\\', "/"), index)))
        .collect();
    let selected_indices: HashSet<_> = resolved
        .iter()
        .flat_map(|(_, set)| &set.files)
        .filter_map(|(entry_name, _)| index_of.get(entry_name).copied())
        .collect();
    let mut buffer = [0; 64 * 1024];
    // Selected files check their CRC during extraction. Read every other file
    // through EOF too, including entries ignored during map inspection.
    for index in 0..archive.len() {
        if !selected_indices.contains(&index) {
            let mut entry = read_install_entry(&mut archive, index)?;
            if !entry.is_dir() {
                crate::archive::copy_zip_entry(&mut entry, io::sink(), &mut buffer, &|| Ok(()))?;
            }
        }
    }

    fs::create_dir_all(&levels_dir).map_err(|error| error.to_string())?;
    let mut created = Vec::with_capacity(resolved.len());
    let result = resolved.iter().try_for_each(|(dir_name, set)| {
        let destination = roots.safe_path(&levels_dir.join(dir_name))?;
        fs::create_dir(&destination).map_err(|error| error.to_string())?;
        created.push(destination.clone());
        write_level_set(
            &mut archive,
            &index_of,
            roots,
            &destination,
            set,
            &mut buffer,
        )
    });
    if let Err(error) = result {
        for directory in created.iter().rev() {
            let _ = fs::remove_dir_all(directory);
        }
        return Err(error);
    }
    let installed_sets: Vec<&ImportedLevelSet> = resolved.iter().map(|(_, set)| *set).collect();
    record_installed_mapset_versions(manifests_dir, &installed_sets, origin);
    Ok(resolved.into_iter().map(|(dir_name, _)| dir_name).collect())
}

/// 把单个关卡集从 ZIP 写入 `levels/`。
fn write_level_set(
    archive: &mut ZipArchive<fs::File>,
    index_of: &HashMap<String, usize>,
    roots: &LevelSetRoots,
    destination: &Path,
    set: &ImportedLevelSet,
    buffer: &mut [u8],
) -> Result<(), String> {
    for (entry_name, relative) in &set.files {
        if !is_safe_relative(relative) {
            log::warn!(
                "拒绝不安全的 ZIP 条目：条目={}，相对路径={}",
                entry_name,
                relative
            );
            return Err("archive.pathEscape".into());
        }
        /*
         * `info_<集名>` 落盘成固定名 `info`：DLL 只认这个。`s_*` 原样保留 ——
         * 游戏按 `sceneName` 找场景，改名就找不到。
         */
        let disk_name = if !relative.contains('/') && is_info_file(relative) {
            "info".to_string()
        } else {
            relative.clone()
        };
        let target = roots.safe_path(&destination.join(&disk_name))?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let Some(index) = index_of.get(entry_name) else {
            return Err(crate::locale_tag::with_params(
                "levelSet.zipEntryMissing",
                &[("entry", entry_name)],
            ));
        };
        let mut entry = read_install_entry(archive, *index)?;
        write_zip_resource(&mut entry, &target, buffer)?;
    }
    Ok(())
}

pub(super) fn open_install_zip(path: &Path) -> Result<ZipArchive<fs::File>, String> {
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    ZipArchive::new(file).map_err(|error| {
        crate::locale_tag::with_params("archive.zipReadFailed", &[("reason", &error.to_string())])
    })
}

pub(super) fn read_install_entry(
    archive: &mut ZipArchive<fs::File>,
    index: usize,
) -> Result<ZipFile<'_, fs::File>, String> {
    archive.by_index(index).map_err(|error| {
        crate::locale_tag::with_params(
            "archive.zipEntryReadFailed",
            &[("reason", &error.to_string())],
        )
    })
}

pub(super) fn write_zip_resource(
    entry: &mut impl Read,
    target: &Path,
    buffer: &mut [u8],
) -> Result<(), String> {
    let write_error = |error: std::io::Error| {
        crate::locale_tag::with_params("levelSet.writeFailed", &[("reason", &error.to_string())])
    };
    let mut output = fs::File::create(target).map_err(write_error)?;
    crate::archive::copy_zip_entry(entry, &mut output, buffer, &|| Ok(()))
}
