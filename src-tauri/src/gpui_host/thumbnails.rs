//! Render thumbnails under the same cache epoch, session and resource limits as
//! the interactive preview. No filenames are accepted from the renderer.
use crate::{
    app_state::AppState,
    diychef::{preview, thumbnail_cache},
};
use tauri::{State, ipc::Response};

pub(super) async fn native_chef_thumbnail(
    state: State<'_, AppState>,
    session_id: String,
    chef_id: String,
    hat_id: String,
) -> Result<Response, String> {
    let state = state.inner().clone();
    let epoch = preview::cache_epoch();
    preview::require_epoch(epoch)?;
    preview::configure_concurrency(state.config.load_or_default().diychef_preview_concurrency);
    let permit = preview::scene_permit().await?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        preview::require_epoch(epoch)?;
        let fingerprint = || preview::fingerprint(&state, &session_id, &chef_id, &hat_id);
        let source = fingerprint()?;
        let key = format!("gpui-v1:{source}");
        if let Ok(cached) = thumbnail_cache::access(&key, None, false, epoch)
            && let Some((_, png)) = cached.split_first()
        {
            preview::require_epoch(epoch)?;
            return Ok(Response::new(png.to_vec()));
        }
        let scene = preview::get(&state, &session_id, &chef_id, &hat_id, epoch)?;
        if scene.status == "unavailable" || scene.fingerprint != source {
            return Err("diychef.previewUnavailable".into());
        }
        let metadata = serde_json::to_value(&scene).map_err(|_| "diychef.previewInvalid")?;
        let png = oc2_native::render_thumbnail(&metadata, |id| {
            preview::read_asset(&state, &session_id, id).ok()
        })
        .ok_or("diychef.previewUnavailable")?;
        preview::require_epoch(epoch)?;
        if fingerprint()? != source {
            return Err("diychef.staleScan".into());
        }
        // An unavailable or read-only cache must not take away a valid preview.
        if scene.status == "complete" {
            let _ = thumbnail_cache::access(&key, Some(&png), false, epoch);
        }
        preview::require_epoch(epoch)?;
        Ok(Response::new(png))
    })
    .await
    .map_err(|_| "diychef.previewUnavailable".to_owned())?
}
