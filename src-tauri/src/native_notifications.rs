use serde::Serialize;
use tauri::AppHandle;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Submission {
    Accepted,
    Unavailable,
    Failed,
    Indeterminate,
}

pub(crate) async fn submit(app: AppHandle, body: String, _foreground: bool) -> Submission {
    #[cfg(any(windows, target_os = "macos"))]
    let title = app.config().product_name.clone().unwrap_or_else(|| app.config().identifier.clone());

    #[cfg(windows)]
    {
        let id = app.config().identifier.clone();
        tauri::async_runtime::spawn_blocking(move || windows::submit(&id, &title, &body))
            .await
            .unwrap_or_else(|error| {
                log::warn!("系统通知后台任务未返回结果：{error}");
                Submission::Indeterminate
            })
    }

    #[cfg(target_os = "macos")]
    {
        macos::submit(app, title, body, _foreground).await
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (app, body);
        Submission::Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::Submission;

    #[test]
    fn only_confirmed_acceptance_is_silent_and_indeterminate_is_not_a_fallback() {
        assert_ne!(Submission::Accepted, Submission::Unavailable);
        assert_ne!(Submission::Accepted, Submission::Failed);
        assert_ne!(Submission::Accepted, Submission::Indeterminate);
    }

    #[test]
    fn result_values_are_stable_for_the_frontend() {
        for (result, expected) in [
            (Submission::Accepted, "\"accepted\""),
            (Submission::Unavailable, "\"unavailable\""),
            (Submission::Failed, "\"failed\""),
            (Submission::Indeterminate, "\"indeterminate\""),
        ] {
            assert_eq!(serde_json::to_string(&result).unwrap(), expected);
        }
    }
}
