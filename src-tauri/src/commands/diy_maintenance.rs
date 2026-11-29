use crate::{
    app_state::AppState,
    diy_maintenance::{
        self, Preview, RepairProgress, RepairRequest, RepairResult, SaveBackupResult,
    },
};
use tauri::{AppHandle, Emitter, State, ipc::Channel};

#[tauri::command]
pub(crate) async fn inspect_diy_maintenance(
    state: State<'_, AppState>,
    repair: bool,
) -> Result<Preview, String> {
    let state = state.inner().clone();
    let cache = state.repository_cache.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _cache = cache;
        diy_maintenance::inspect(&state, repair)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn repair_diy_levels(
    app: AppHandle,
    state: State<'_, AppState>,
    request: RepairRequest,
    on_update: Channel<RepairProgress>,
) -> Result<RepairResult, String> {
    let result = diy_maintenance::repair(state.inner().clone(), request, move |progress| {
        let _ = on_update.send(progress);
    })
    .await;
    if result.ok {
        let _ = app.emit(
            "mod-changes-applied",
            serde_json::json!({ "map_toggle_only": false }),
        );
    }
    Ok(result)
}

#[tauri::command]
pub(crate) async fn backup_diy_savefiles(
    state: State<'_, AppState>,
    revision: String,
) -> Result<SaveBackupResult, String> {
    let state = state.inner().clone();
    let cache = state.repository_cache.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _cache = cache;
        diy_maintenance::backup_saves(&state, &revision)
    })
    .await
    .map_err(|error| error.to_string())?
}
