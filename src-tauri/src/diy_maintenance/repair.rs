use super::progress::{
    BACKUP, DOWNLOAD, FINALIZE, INSTALL, LEVELS, PREPARE, REMOVE, Reporter, SAVES, Unit,
};
use super::*;
use crate::{
    bepinex, framework,
    mod_changes::{
        application_progress::{ItemKey, Recorder, Stage},
        diy_repair::staging::{self, StagedInstall},
        session::SessionLease,
        transaction::{
            Mutation, RecordProgress, RootKind, StagedTree, TransactionPath, TreeChange,
        },
    },
};
use std::time::{Duration, Instant};

pub(crate) async fn repair(
    state: AppState,
    request: RepairRequest,
    report: impl Fn(RepairProgress) + Send + Sync + 'static,
) -> RepairResult {
    let progress = Reporter::new(report);
    let operation = uuid::Uuid::new_v4().to_string();
    let _total = transaction::time_phase(&operation, "diy_repair");
    let mut backup_path = None;
    let result = run(state, request, &progress, &mut backup_path, &operation).await;
    let ok = result.is_ok();
    RepairResult {
        ok,
        message: result.err().unwrap_or_else(|| "tools.diyRepairDone".into()),
        backup_path,
        progress: progress.finish(ok),
    }
}

async fn run(
    state: AppState,
    request: RepairRequest,
    progress: &Reporter,
    backup_path: &mut Option<String>,
    operation: &str,
) -> Result<(), String> {
    progress.step(BACKUP, Stage::Applying);
    let backup_time = transaction::time_phase(operation, "diy_backup");
    let cache = state.repository_cache.clone().lock_owned().await;
    let state_for_check = state.clone();
    let backup_progress = progress.clone();
    let (initial, workspace, backup, lease) = tauri::async_runtime::spawn_blocking(move || {
        let _cache = cache;
        let lease = SessionLease::creating(&state_for_check)?;
        let _operation = state_for_check
            .operation
            .lock()
            .map_err(|_| "lock.poisoned")?;
        let current = preflight(&state_for_check, &request)?;
        let workspace = workspace()?;
        let backup = backup_plugins(&state_for_check, &current, &backup_progress)?;
        Ok::<_, String>((current, workspace, backup, lease))
    })
    .await
    .map_err(|error| error.to_string())??;
    *backup_path = Some(display_path(&backup.path));
    progress.step(BACKUP, Stage::Applied);
    drop(backup_time);
    progress.step(DOWNLOAD, Stage::Applying);
    let workspace_path = game::resolve_existing_ancestor(workspace.path())?;
    let download = progress.clone();
    let preparation_time = transaction::time_phase(operation, "diy_prepare_packages");
    let staged = staging::install(
        &state,
        &workspace_path,
        initial.config.clone(),
        move |value| {
            download.preparation(value);
        },
        || {
            progress.step(DOWNLOAD, Stage::Applied);
            progress.phase(PREPARE, "stage_packages");
        },
    )
    .await?;
    drop(preparation_time);
    let cache = state.repository_cache.clone().lock_owned().await;
    let progress = progress.clone();
    let operation = operation.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        let _cache = cache;
        let _operation = state.operation.lock().map_err(|_| "lock.poisoned")?;
        let result = write_repair(&state, &initial, &staged, &backup, &progress, &operation);
        {
            let _cleanup_time = transaction::time_phase(&operation, "diy_workspace_cleanup");
            if let Err(error) = workspace.close() {
                log::warn!(
                    "自制图暂存清理失败 op={operation} kind={:?} os={:?}",
                    error.kind(),
                    error.raw_os_error()
                );
            }
        }
        if result.is_ok() {
            progress.step(FINALIZE, Stage::Applied);
        }
        result
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(super) fn workspace() -> Result<tempfile::TempDir, String> {
    tempfile::Builder::new()
        .prefix("oc2-diy-")
        .tempdir()
        .map_err(|error| error.to_string())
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

pub(super) struct VerifiedBackup {
    pub(super) path: PathBuf,
    trees: storage::RepairTrees,
    fingerprint: Fingerprint,
}

pub(super) fn backup_plugins(
    state: &AppState,
    initial: &Scene,
    progress: &Reporter,
) -> Result<VerifiedBackup, String> {
    let old = &initial.trees;
    let backups = state.config.backups_dir();
    framework::ensure_copy_paths_disjoint(&old.plugins, &backups)?;
    let mut total = 0_u64;
    let fingerprint = Fingerprint::capture_with_files(&old.plugins, &mut |_, fingerprint| {
        if let Fingerprint::File { size, .. } = fingerprint {
            total = total.saturating_add(*size);
        }
        Ok(())
    })?;
    progress.amount(BACKUP, 0, total, Unit::Bytes);
    let path = storage::backup_directory(&backups, "diy-repair")?;
    let result = (|| {
        let trees = old.in_backup(&path)?;
        if fingerprint != Fingerprint::Missing {
            let mut completed = 0_u64;
            let mut last_report = Instant::now();
            framework::ensure_copy_paths_disjoint(&old.plugins, &trees.plugins)?;
            transaction::stage_tree_with_bytes(
                &old.plugins,
                &trees.plugins,
                &fingerprint,
                Some(&mut |bytes| {
                    completed = completed.saturating_add(bytes);
                    if last_report.elapsed() >= Duration::from_millis(125) {
                        progress.amount(BACKUP, completed.min(total), total, Unit::Bytes);
                        last_report = Instant::now();
                    }
                }),
            )?;
            progress.amount(BACKUP, completed, total, Unit::Bytes);
        }
        verify_target(state, initial)?;
        storage::mark_repair_backup(&path, &initial.roots.game_root)?;
        Ok(trees)
    })();
    match result {
        Ok(trees) => Ok(VerifiedBackup {
            path,
            trees,
            fingerprint,
        }),
        Err(error) => {
            if let Err(cleanup) = transaction::remove_private_tree(&path) {
                log::warn!(
                    "清理未完成的自制图修复备份失败：目录={:?}，原因={cleanup}",
                    file_check::log_path(&path)
                );
            }
            Err(error)
        }
    }
}

pub(super) fn write_repair(
    state: &AppState,
    initial: &Scene,
    staged: &StagedInstall,
    backup: &VerifiedBackup,
    progress: &Reporter,
    op: &str,
) -> Result<(), String> {
    progress.phase(PREPARE, "restore_data");
    let preparation_time = transaction::time_phase(op, "diy_prepare_data");
    verify_target(state, initial)?;
    guard::ensure_recovered(state)?;
    let roots = &initial.roots;
    let old = &initial.trees;
    let new_plugins = staged.game_root.join(mods::file_state::PLUGINS_DIR);
    let staged_data = staged.manifests_dir.parent().ok_or("archive.pathEscape")?;
    framework::ensure_copy_paths_disjoint(&old.plugins, &new_plugins)?;
    storage::omit_disabled_samples(&new_plugins, &staged.package_root, &roots.game_root)?;
    let snapshot = &backup.trees;
    let verify_backup = || {
        if Fingerprint::capture(&snapshot.plugins)? != backup.fingerprint {
            return Err::<(), String>(TARGET_CHANGED.into());
        }
        Ok(())
    };
    verify_backup()?;
    {
        let _prune_time = transaction::time_phase(op, "diy_prune_old_backups");
        storage::prune_repair_backups(state, &backup.path, &roots.game_root)?;
    }
    let mut manifest_changes = manifests::mutations(roots, staged_data, &backup.path, op)?;
    let mut consumed = Vec::new();
    let restores = [(SAVES, &snapshot.save_files), (LEVELS, &snapshot.levels)];
    let data_total = restores
        .iter()
        .filter(|(_, source)| source.is_some())
        .count() as u64;
    if data_total > 0 {
        progress.amount(PREPARE, 0, data_total, Unit::Items);
    }
    for (key, source) in restores {
        let Some(source) = source else {
            progress.step(key, Stage::NotApplied);
            continue;
        };
        if key == SAVES {
            storage::restore_saves(source, &staged.package_root.join(storage::SAVE_FILES))?;
        } else {
            storage::restore_levels(source, &staged.package_root.join(storage::LEVELS))?;
        }
        consumed.push((
            key,
            Mutation::Tree(TreeChange {
                target: TransactionPath {
                    root: RootKind::Data,
                    relative: inventory::relative(&roots.data_root, source)?,
                },
                source: None,
                expected: Fingerprint::capture(source)?,
            }),
        ));
        progress.amount(PREPARE, consumed.len() as u64, data_total, Unit::Items);
    }
    manifest_changes.extend(registry::mutation(
        roots,
        old.levels.as_deref(),
        staged,
        &backup.path,
    )?);
    let mut mutations = vec![Mutation::Tree(TreeChange {
        target: TransactionPath {
            root: RootKind::Game,
            relative: mods::file_state::PLUGINS_DIR.into(),
        },
        source: Some(StagedTree {
            fingerprint: Fingerprint::capture(&new_plugins)?,
            path: new_plugins,
        }),
        expected: backup.fingerprint.clone(),
    })];
    let key = |step| ItemKey::new(step, None);
    let mut changed = vec![key(INSTALL)];
    if backup.fingerprint != Fingerprint::Missing {
        changed.push(key(REMOVE));
    } else {
        progress.step(REMOVE, Stage::NotApplied);
    }
    let mut owners = vec![changed.iter().cloned().collect()];
    for mutation in manifest_changes {
        owners.push([key(INSTALL)].into_iter().collect());
        mutations.push(mutation);
    }
    for (step, mutation) in consumed {
        changed.push(key(step));
        owners.push([key(step)].into_iter().collect());
        mutations.push(mutation);
    }
    state.invalidate_local_mod_snapshot()?;
    state.committed_watch_paths.publish(Default::default());
    progress.record_totals(&owners);
    let mut recorder = Recorder::new(op, changed, owners.clone(), |event| {
        progress.application(event)
    });
    let mut applying = false;
    drop(preparation_time);
    progress.phase(PREPARE, "prepare_transaction");
    let applied = {
        let _prepare_time = transaction::time_phase(op, "diy_prepare_transaction");
        transaction::prepare_for_operation(
            &state.config.mod_change_transactions_dir(),
            roots,
            mutations,
            Some(op),
            Vec::new(),
        )
    }
    .and_then(|transaction| {
        transaction.apply_checked(
            || false,
            || {
                verify_target(state, initial)?;
                verify_backup()?;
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
            |event| {
                if !applying {
                    if !matches!(event, RecordProgress::Applying(_)) {
                        return;
                    }
                    applying = true;
                    progress.step(PREPARE, Stage::Applied);
                }
                if let RecordProgress::Processed(index) = event {
                    progress.processed_record(&owners[index]);
                }
                match event {
                    RecordProgress::Finalizing => progress.phase(FINALIZE, "commit"),
                    RecordProgress::Committed => progress.phase(FINALIZE, "cleanup"),
                    _ => (),
                }
                recorder.observe(event);
            },
        )
    });
    guard::notify(state, applied.is_ok());
    match applied {
        Ok(committed) => {
            state.committed_watch_paths.publish(committed);
            log::info!(
                "自制图修复已提交 op={op} 备份={:?}",
                file_check::log_path(&backup.path)
            );
            Ok(())
        }
        Err(error) => {
            progress.failed(
                &mut recorder,
                applying && !transaction::needs_recovery(&error),
            );
            log::warn!(
                "自制图修复未完成 op={op} 原因={}",
                crate::locale_tag::diagnostic_tag(&error)
            );
            Err(error)
        }
    }
}
