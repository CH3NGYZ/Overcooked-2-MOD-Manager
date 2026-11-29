use crate::app_state::AppState;
use crate::macos_controllers::{self, Layout, Status};
use crate::models::GameRuntime;
use std::path::{Path, PathBuf};
use tauri::State;

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ControllerChange {
    Install,
    Uninstall,
    SetLayout { layout: Layout },
}

fn native_game(state: &AppState) -> Result<PathBuf, String> {
    let config = state.config.load_or_default();
    if !cfg!(target_os = "macos") || config.game.runtime != GameRuntime::Native {
        return Err("game.unsupportedPlatform".into());
    }
    let info = crate::game::detect_game(&config);
    info.path.map(PathBuf::from).ok_or("game.notFound".into())
}

#[tauri::command]
pub fn macos_controller_status(state: State<'_, AppState>) -> Result<Status, String> {
    macos_controllers::status(&native_game(&state)?)
}

#[tauri::command]
pub fn update_macos_controllers(
    state: State<'_, AppState>,
    change: ControllerChange,
) -> Result<Status, String> {
    let _guard = state
        .operation
        .lock()
        .map_err(|_| "lock.poisoned".to_string())?;
    crate::mod_changes::guard::ensure_recovered(&state)?;
    let game = native_game(&state)?;
    crate::game::ensure_game_stopped(Path::new(&game))?;

    let result = match change {
        ControllerChange::Install => macos_controllers::install(&game),
        ControllerChange::Uninstall => macos_controllers::uninstall(&game),
        ControllerChange::SetLayout { layout } => {
            return macos_controllers::set_layout(&game, layout);
        }
    }?;
    state.invalidate_local_mod_snapshot()?;
    Ok(result)
}
