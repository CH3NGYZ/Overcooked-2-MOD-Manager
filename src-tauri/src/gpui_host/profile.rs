//! One-time import of allowlisted historic preferences, never a manager window.
//! Use the installed application's old local origin instead of inspecting
//! browser-specific storage databases.
use serde_json::Value;
use std::{
    io,
    path::Path,
    sync::{Mutex, mpsc},
    time::Duration,
};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, webview::PageLoadEvent};

const FILE: &str = "native-ui.json";
const PAGE: &str = "native-profile.html";
static LOCK: Mutex<()> = Mutex::new(());

pub(crate) struct PreviousInstall;

fn legacy_profile_url() -> Option<url::Url> {
    // Use the shipped manager's default scheme and storage partition, not a
    // development URL, user input, or a retired main-window configuration.
    let origin = if cfg!(windows) {
        "http://tauri.localhost/"
    } else {
        "tauri://localhost/"
    };
    url::Url::parse(origin).ok()?.join(PAGE).ok()
}

fn import(app: &AppHandle) -> Option<Value> {
    if tauri::is_dev() || app.try_state::<PreviousInstall>().is_none() {
        return None;
    }
    let expected = legacy_profile_url()?;
    let target = expected.clone();
    let (send, receive) = mpsc::channel();
    // This runs on the dispatch worker. Neither platform event loop waits on
    // local storage. The page contains no scripts, network requests or UI.
    let window = WebviewWindowBuilder::new(app, "native-profile", WebviewUrl::App(PAGE.into()))
        .visible(false)
        .focused(false)
        .skip_taskbar(true)
        .devtools(false)
        .on_download(|_, _| false)
        .on_permission_request(|_, _| tauri::webview::PermissionResponse::Deny)
        .on_navigation(move |url| *url == target)
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_page_load(move |window, page| {
            if page.event() != PageLoadEvent::Finished || page.url() != &expected {
                return;
            }
            let reply = send.clone();
            let _ = window.eval_with_callback(include_str!("./profile.js"), move |json| {
                let _ = reply.send(json);
            });
        })
        .build()
        .ok()?;
    let result = receive.recv_timeout(Duration::from_secs(4));
    let _ = window.destroy();
    let json = result.ok()?;
    if json.len() > 512 * 1024 {
        return None;
    }
    oc2_native::migrate_profile(serde_json::from_str(&json).ok()?)
}

fn save(root: &Path, value: &Value) -> Result<(), String> {
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut file, value).map_err(|e| e.to_string())?;
    file.persist(root.join(FILE)).map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn preferences(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let _guard = LOCK.lock().map_err(|_| "lock.poisoned")?;
    let root = crate::user_paths::root()?;
    if let Some(value) = args.get("save") {
        save(&root, value)?;
        return Ok(Value::Null);
    }
    let preferences = match std::fs::read(root.join(FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(profile) = import(app) {
                if save(&root, &profile).is_err() {
                    log::warn!("无法持久化旧界面的偏好设置");
                }
                profile
            } else {
                Value::Null
            }
        }
        Err(e) => return Err(e.to_string()),
    };
    Ok(serde_json::json!({
        "preferences":preferences,
        "version":env!("CARGO_PKG_VERSION"),
        "development":tauri::is_dev(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_updates_are_atomic_and_do_not_replace_backend_config() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("config.toml"), "config").unwrap();
        for mode in ["dark", "light"] {
            let value = serde_json::json!({"mode":mode});
            save(root.path(), &value).unwrap();
            let bytes = std::fs::read(root.path().join(FILE)).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), value);
        }
        assert_eq!(
            std::fs::read(root.path().join("config.toml")).unwrap(),
            b"config"
        );
    }
}
