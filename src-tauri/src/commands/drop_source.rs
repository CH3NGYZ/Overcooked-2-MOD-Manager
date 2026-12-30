use std::path::PathBuf;
use uuid::Uuid;

/// 拖放分类结果：一个本地文件到底该走地图链路还是 MOD 链路。
#[derive(Debug, Clone, serde::Serialize)]
pub struct DropSourceKind {
    /// `map` / `mod`（包括含默认地图的 DIYLevel 包）/ `unknown`。
    pub kind: &'static str,
    /// ZIP 里含 `info` 的目录数。
    pub map_sets: usize,
    /// ZIP 里的 DLL 条目数（`.dll` 输入按 1 计）。
    pub plugins: usize,
    /// 仅给受支持的本地拖入 ZIP 发放；裸 DLL 与未知类型不得用于覆盖授权。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drop_id: Option<String>,
}

/// 判断拖进来的文件是地图包、MOD 包还是都不像。
///
#[tauri::command]
pub async fn classify_drop_source(
    state: tauri::State<'_, crate::app_state::AppState>,
    path: String,
) -> Result<DropSourceKind, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || classify(&state, &path))
        .await
        .map_err(|error| error.to_string())?
}

pub(crate) fn classify(
    state: &crate::app_state::AppState,
    path: &str,
) -> Result<DropSourceKind, String> {
    use crate::mod_changes::{downloaded_source::Source, transaction::Fingerprint};
    let target = PathBuf::from(path.trim());
    if !target.is_file() {
        return Err("mods.fileMissing".to_string());
    }
    let extension = target
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "dll" {
        return Ok(DropSourceKind {
            kind: "mod",
            map_sets: 0,
            plugins: 1,
            drop_id: None,
        });
    }
    if extension != "zip" {
        return Ok(DropSourceKind {
            kind: "unknown",
            map_sets: 0,
            plugins: 0,
            drop_id: None,
        });
    }
    let fingerprint = Fingerprint::capture(&target)?;
    let contents = crate::level_sets::classify_zip(&target)?;
    let (kind, source) = if contents.map_sets > 0 && !contents.mod_bundled_maps {
        ("map", Some(Source::DroppedMap))
    } else if contents.plugins > 0 {
        ("mod", Some(Source::DroppedMod))
    } else {
        ("unknown", None)
    };
    let drop_id = if let Some(source) = source {
        if Fingerprint::capture(&target)? != fingerprint {
            return Err("modChanges.targetChanged".into());
        }
        let id = Uuid::new_v4();
        state
            .downloaded_sources
            .record(id, &target, fingerprint, source, "")?;
        Some(id.to_string())
    } else {
        None
    };
    Ok(DropSourceKind {
        kind,
        map_sets: contents.map_sets,
        plugins: contents.plugins,
        drop_id,
    })
}
