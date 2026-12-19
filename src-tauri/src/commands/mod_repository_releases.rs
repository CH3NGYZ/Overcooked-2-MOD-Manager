use crate::app_state::AppState;
use crate::models::{ModRepositoryReleaseSnapshot, ReleaseInfo};
use crate::mods::repository_releases;
use tauri::State;

/// 普通 MOD 使用完整分页历史；只有整批刷新跳过尚未到期的缓存。
#[tauri::command]
pub async fn refresh_mod_repository(
    state: State<'_, AppState>,
    repository_id: String,
    force: Option<bool>,
) -> Result<ModRepositoryReleaseSnapshot, String> {
    repository_releases::refresh(state.inner(), repository_id, force.unwrap_or(false)).await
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
