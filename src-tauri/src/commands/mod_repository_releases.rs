use crate::app_state::AppState;
use crate::models::{
    ModRepositoryReleaseProgress, ModRepositoryReleaseSnapshot, ReleaseInfo, ReleaseRefreshError,
};
use crate::mods::repository_releases;
use tauri::State;

/// 普通 MOD 逐页加载配置范围内的最新 Release。
#[tauri::command]
pub async fn refresh_mod_repository(
    state: State<'_, AppState>,
    repository_id: String,
    force: Option<bool>,
    on_update: tauri::ipc::Channel<ModRepositoryReleaseProgress>,
) -> Result<ModRepositoryReleaseSnapshot, ReleaseRefreshError> {
    repository_releases::refresh(
        state.inner(),
        repository_id,
        force.unwrap_or(false),
        Some(on_update),
    )
    .await
}

#[tauri::command]
pub fn get_repository_releases(
    state: State<'_, AppState>,
    repository_id: String,
) -> Result<Vec<ReleaseInfo>, String> {
    let config = state.config.load_or_default();
    Ok(config
        .repositories
        .iter()
        .find(|repo| repo.id == repository_id)
        .ok_or("source.repositoryMissing")?
        .cached_releases
        .clone())
}
