use super::*;
use crate::{
    bepinex, framework,
    mod_changes::{
        diy_repair::staging::{self, StagedInstall},
        transaction::{Mutation, RootKind, StagedTree, TransactionPath, TreeChange},
    },
};

pub(crate) async fn repair(
    state: AppState,
    request: RepairRequest,
    report: impl FnMut(Stage) + Send + 'static,
) -> Result<RepairResult, String> {
    let cache = state.repository_cache.clone().lock_owned().await;
    let state_for_check = state.clone();
    let (initial, workspace) = tauri::async_runtime::spawn_blocking(move || {
        let _cache = cache;
        let _operation = state_for_check
            .operation
            .lock()
            .map_err(|_| "lock.poisoned")?;
        let current = preflight(&state_for_check, &request)?;
        let workspace = tempfile::Builder::new()
            .prefix("oc2-diy-")
            .tempdir()
            .map_err(|error| error.to_string())?;
        Ok::<_, String>((current, workspace))
    })
    .await
    .map_err(|error| error.to_string())??;
    let mut report = report;
    report(Stage::Preparing);
    let workspace_path = game::resolve_existing_ancestor(workspace.path())?;
    let staged = staging::install(&state, &workspace_path).await?;
    let cache = state.repository_cache.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _workspace = workspace;
        let _cache = cache;
        let _operation = state.operation.lock().map_err(|_| "lock.poisoned")?;
        verify_target(&state, &initial)?;
        guard::check_unscoped_write(&state)?;
        write_repair(&state, &initial, &staged, report)
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(super) fn preflight(state: &AppState, request: &RepairRequest) -> Result<Scene, String> {
    let current = scene(state)?;
    if current.revision != request.revision {
        return Err(TARGET_CHANGED.into());
    }
    guard::check_unscoped_write(state)?;
    check_target_game(state, &current.roots.game_root)?;
    if current.trees.save_files.is_none() && !request.skip_missing_savefiles {
        return Err(SAVE_REQUIRED.into());
    }
    if current.trees.levels.is_none() && !request.skip_missing_levels {
        return Err(LEVELS_REQUIRED.into());
    }
    framework::ensure_copy_paths_disjoint(&current.trees.plugins, &state.config.backups_dir())?;
    storage::ensure_repairable_plugins(&current.trees.plugins)?;
    Ok(current)
}

fn check_target_game(state: &AppState, root: &Path) -> Result<(), String> {
    check_live_game(state, root)?;
    if bepinex::detect_bepinex(root, None).version.is_none() {
        return Err("framework.bepinexMissing".into());
    }
    Ok(())
}

pub(super) fn verify_target(state: &AppState, initial: &Scene) -> Result<(), String> {
    let config = state.config.load().map_err(|_| TARGET_CHANGED)?;
    let root = current_game(&config)?;
    if root != initial.roots.game_root
        || inventory::revision(state, &root, &config)? != initial.revision
    {
        return Err(TARGET_CHANGED.into());
    }
    check_target_game(state, &root)
}

pub(super) fn write_repair(
    state: &AppState,
    initial: &Scene,
    staged: &StagedInstall,
    mut report: impl FnMut(Stage),
) -> Result<RepairResult, String> {
    let op = uuid::Uuid::new_v4().to_string();
    let roots = &initial.roots;
    let old = &initial.trees;
    let new_plugins = staged.game_root.join(mods::file_state::PLUGINS_DIR);
    let staged_data = staged.manifests_dir.parent().ok_or("archive.pathEscape")?;
    let backups = state.config.backups_dir();
    framework::ensure_copy_paths_disjoint(&old.plugins, &backups)?;
    framework::ensure_copy_paths_disjoint(&old.plugins, &new_plugins)?;
    storage::ensure_repairable_plugins(&old.plugins)?;
    storage::omit_disabled_samples(&new_plugins, &staged.package_root, &roots.game_root)?;
    let before = Fingerprint::capture(&old.plugins)?;
    report(Stage::BackingUp);
    let backup = storage::backup_directory(&backups, "diy-repair")?;
    let mut retained = false;
    let result: Result<(), String> = (|| {
        let snapshot = old.in_backup(&backup)?;
        if before != Fingerprint::Missing {
            storage::copy_tree(&old.plugins, &snapshot.plugins, &before)?;
        }
        let mut manifest_changes = manifests::mutations(roots, staged_data, &backup, &op)?;
        retained = true;
        let consumed = [&snapshot.save_files, &snapshot.levels]
            .into_iter()
            .filter_map(Option::as_deref)
            .map(|path| -> Result<Mutation, String> {
                let relative = path
                    .strip_prefix(&roots.data_root)
                    .map_err(|_| "archive.pathEscape")?;
                Ok(Mutation::Tree(TreeChange {
                    target: TransactionPath {
                        root: RootKind::Data,
                        relative: relative
                            .to_str()
                            .ok_or("archive.pathEscape")?
                            .replace('\\', "/"),
                    },
                    source: None,
                    expected: Fingerprint::capture(path)?,
                }))
            })
            .collect::<Result<Vec<_>, _>>()?;
        storage::restore_data(&snapshot, &new_plugins, &staged.package_root)?;
        manifest_changes.extend(registry::mutation(
            roots,
            old.levels.as_deref(),
            staged,
            &backup,
        )?);
        let installs_count = 1 + manifest_changes.len();
        verify_target(state, initial)?;
        let mut mutations = vec![Mutation::Tree(TreeChange {
            target: TransactionPath {
                root: RootKind::Game,
                relative: mods::file_state::PLUGINS_DIR.into(),
            },
            source: Some(StagedTree {
                fingerprint: Fingerprint::capture(&new_plugins)?,
                path: new_plugins,
            }),
            expected: before,
        })];
        mutations.extend(manifest_changes);
        mutations.extend(consumed);
        state.invalidate_local_mod_snapshot()?;
        state.committed_watch_paths.publish(Default::default());
        report(Stage::Installing);
        let applied = transaction::prepare_for_operation(&state.config.mod_change_transactions_dir(), roots, mutations, Some(&op), Vec::new())
            .and_then(|transaction| transaction.apply_checked(
                || false,
                || {
                    verify_target(state, initial)?;
                    storage::ensure_repairable_plugins(&old.plugins)
                },
                || {
                    let config = state.config.load().map_err(|_| TARGET_CHANGED)?;
                    if current_game(&config)? != roots.game_root
                        || inventory::replan_scope(state, &roots.game_root, &config)? != initial.scope
                    {
                        return Err(TARGET_CHANGED.into());
                    }
                    check_target_game(state, &roots.game_root)
                },
                |progress| {
                    if matches!(progress, transaction::RecordProgress::Applying(index) if index == installs_count) {
                        report(Stage::Restoring);
                    }
                },
            ));
        guard::notify(state, applied.is_ok());
        state.committed_watch_paths.publish(applied?);
        Ok(())
    })();
    if !retained {
        if let Err(error) = transaction::remove_private_tree(&backup) {
            log::warn!(
                "清理未完成的自制图修复备份失败：目录={:?}，原因={error}",
                file_check::log_path(&backup)
            );
        }
    }
    let backup_path = retained.then(|| display_path(&backup));
    match result {
        Ok(()) => {
            log::info!(
                "自制图修复已提交 op={op} 备份={:?}",
                file_check::log_path(&backup)
            );
            Ok(RepairResult {
                ok: true,
                message: "tools.diyRepairDone".into(),
                backup_path,
            })
        }
        Err(message) => {
            log::warn!(
                "自制图修复未完成 op={op} 备份保留={retained} 原因={}",
                crate::locale_tag::diagnostic_tag(&message)
            );
            Ok(RepairResult {
                ok: false,
                message,
                backup_path,
            })
        }
    }
}
