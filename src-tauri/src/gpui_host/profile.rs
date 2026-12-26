//! One-time import from the compatibility UI. Use the same local origin in
//! WebView2 and WKWebView instead of inspecting browser-specific databases.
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

fn import(app: &AppHandle) -> Option<Value> {
    if tauri::is_dev() || app.try_state::<PreviousInstall>().is_none() {
        return None;
    }
    let mut config = app
        .config()
        .app
        .windows
        .iter()
        .find(|entry| entry.label == "main")?
        .clone();
    let local = crate::main_webview::app_url(app.config(), false);
    if !matches!(local.host_str(), Some("localhost" | "tauri.localhost")) {
        return None;
    }
    let expected = local.join(PAGE).ok()?;
    let target = expected.clone();
    config.label = "native-profile".into();
    config.url = WebviewUrl::App(PAGE.into());
    let (send, receive) = mpsc::channel();
    // This runs on the dispatch worker. Neither platform event loop waits on
    // local storage. The page contains no scripts, network requests or UI.
    let window = WebviewWindowBuilder::from_config(app, &config)
        .ok()?
        .visible(false)
        .focused(false)
        .skip_taskbar(true)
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
