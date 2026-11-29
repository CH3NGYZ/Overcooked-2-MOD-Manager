use crate::{
    app_state::AppState,
    display_path::display_path,
    file_check, game,
    mod_changes::{
        guard, inventory,
        transaction::{self, Fingerprint, TransactionRoots},
    },
    mods::{self, plugin_target},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod manifests;
mod progress;
mod registry;
mod repair;
mod storage;

pub(crate) use progress::RepairProgress;
pub(crate) use repair::repair;

const TARGET_CHANGED: &str = "modChanges.targetChanged";
const SAVE_REQUIRED: &str = "tools.diyMissingSavefiles";
const LEVELS_REQUIRED: &str = "tools.diyMissingLevels";

#[derive(Serialize)]
pub(crate) struct Preview {
    game_directory: String,
    plugins_directory: String,
    diy_level: Option<DiyLevel>,
    game_running: bool,
    revision: String,
    repair_packages: Option<Vec<crate::mod_changes::progress::PreparationItem>>,
}

#[derive(Serialize)]
struct DiyLevel {
    dll_path: String,
    version: Option<String>,
    savefiles_path: Option<String>,
    levels_path: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RepairRequest {
    revision: String,
    skip_missing_savefiles: bool,
    skip_missing_levels: bool,
}

#[derive(Serialize)]
pub(crate) struct RepairResult {
    pub ok: bool,
    message: String,
    backup_path: Option<String>,
    progress: RepairProgress,
}

#[derive(Serialize)]
pub(crate) struct SaveBackupResult {
    backup_path: String,
}

struct Scene {
    roots: TransactionRoots,
    trees: storage::RepairTrees,
    level: Option<DiyLevel>,
    revision: String,
    scope: String,
    config: crate::models::AppConfig,
}

fn current_game(config: &crate::models::AppConfig) -> Result<PathBuf, String> {
    let detected = game::detect_game_root(&config.game).ok_or("game.notFound")?;
    game::resolve_existing_ancestor(&detected)
}

fn scene(state: &AppState) -> Result<Scene, String> {
    let config = state.config.load().map_err(|error| error.to_string())?;
    let game_root = current_game(&config)?;
    let data_root = state
        .config
        .config_path()
        .parent()
        .ok_or(TARGET_CHANGED)?
        .to_path_buf();
    transaction::validate_path(&data_root)?;
    let revision = inventory::revision(state, &game_root, &config)?;
    storage::inspect(&game_root, None)?;
    let installed =
        mods::scan_mods_with_manifests(&game_root, &config, Some(&state.config.manifests_dir()));
    let candidates = plugin_target::eligible(&installed, plugin_target::DIYLEVEL_GUID);
    let target = match candidates.as_slice() {
        [] => None,
        [item] => Some(*item),
        _ => {
            return Err(crate::mod_changes::evidence::framework_ambiguity(
                &candidates,
            ));
        }
    };
    let package = target
        .map(|item| plugin_target::directory(&game_root, &item.dll_file, item.enabled))
        .transpose()?;
    let trees = storage::inspect(&game_root, package.as_deref())?;
    if target.is_none()
        && let Some(path) = storage::orphaned_data(&trees.plugins)?
    {
        return Err(crate::locale_tag::with_params(
            "tools.diyUnlocatedData",
            &[("path", &display_path(&path))],
        ));
    }
    let level = target.map(|item| {
        let relative = if item.enabled {
            item.dll_file.clone()
        } else {
            mods::disabled_dll_file(&item.dll_file)
        };
        DiyLevel {
            dll_path: display_path(&game_root.join(relative)),
            version: item.version.clone(),
            savefiles_path: trees.save_files.as_deref().map(display_path),
            levels_path: trees.levels.as_deref().map(display_path),
        }
    });
    if inventory::revision(state, &game_root, &config)? != revision {
        return Err(TARGET_CHANGED.into());
    }
    let scope = inventory::replan_scope(state, &game_root, &config)?;
    Ok(Scene {
        roots: TransactionRoots {
            game_root,
            data_root,
        },
        trees,
        level,
        revision,
        scope,
        config,
    })
}

pub(crate) fn inspect(state: &AppState, repair: bool) -> Result<Preview, String> {
    let scene = {
        let _operation = state.operation.lock().map_err(|_| "lock.poisoned")?;
        scene(state)?
    };
    let game_running = game::is_game_running(&scene.roots.game_root);
    let repair_packages = if repair && !game_running {
        let workspace = repair::workspace()?;
        let path = game::resolve_existing_ancestor(workspace.path())?;
        Some(crate::mod_changes::diy_repair::staging::preview(
            state,
            &path,
            scene.config,
        )?)
    } else {
        None
    };
    Ok(Preview {
        game_directory: display_path(&scene.roots.game_root),
        plugins_directory: display_path(&scene.trees.plugins),
        diy_level: scene.level,
        game_running,
        revision: scene.revision,
        repair_packages,
    })
}

fn check_live_game(state: &AppState, root: &Path) -> Result<(), String> {
    guard::ensure_game_stopped(state, root)?;
    if crate::level_sets::recompress::has_pending_recovery(root) {
        return Err("levelSet.recoveryRequired".into());
    }
    Ok(())
}

pub(crate) fn backup_saves(state: &AppState, revision: &str) -> Result<SaveBackupResult, String> {
    let _operation = state.operation.lock().map_err(|_| "lock.poisoned")?;
    let current = scene(state)?;
    if current.revision != revision {
        return Err(TARGET_CHANGED.into());
    }
    guard::check_unscoped_write(state)?;
    check_live_game(state, &current.roots.game_root)?;
    let source = current.trees.save_files.ok_or(SAVE_REQUIRED)?;
    let backups = state.config.backups_dir();
    crate::framework::ensure_copy_paths_disjoint(&current.trees.plugins, &backups)?;
    let expected = Fingerprint::capture(&source)?;
    let backup = storage::backup_directory(&backups, "diy-saves")?;
    let result = storage::copy_tree(&source, &backup.join(storage::SAVE_FILES), &expected)
        .and_then(|_| check_live_game(state, &current.roots.game_root));
    if let Err(error) = result {
        if let Err(cleanup) = transaction::remove_private_tree(&backup) {
            log::warn!(
                "清理未完成的自制图存档备份失败：目录={:?}，原因={cleanup}",
                file_check::log_path(&backup)
            );
        }
        return Err(error);
    }
    Ok(SaveBackupResult {
        backup_path: display_path(&backup),
    })
}

#[cfg(test)]
mod tests;
