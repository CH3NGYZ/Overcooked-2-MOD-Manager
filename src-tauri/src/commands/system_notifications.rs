use crate::native_notifications::Submission;
use tauri::{Manager, WebviewWindow};

fn is_main_window(label: &str) -> bool {
    label == "main"
}

#[tauri::command]
pub(crate) async fn show_system_notification(window: WebviewWindow, body: String) -> Submission {
    if !is_main_window(window.label()) || body.trim().is_empty() {
        return Submission::Unavailable;
    }
    #[cfg(target_os = "macos")]
    let foreground = window.is_focused().unwrap_or(false);
    #[cfg(not(target_os = "macos"))]
    let foreground = false;
    crate::native_notifications::submit(window.app_handle().clone(), body, foreground).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_main_window_is_allowed_to_submit_notifications() {
        assert!(super::is_main_window("main"));
        assert!(!super::is_main_window("settings"));
    }

}
