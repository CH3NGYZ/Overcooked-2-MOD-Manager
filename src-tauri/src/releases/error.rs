use reqwest::StatusCode;

#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    #[error("Release operation failed: {0}")]
    InvalidUrl(String),
    #[error("Release operation failed: {0}")]
    Http(String),
    #[error("Release operation failed: {0}")]
    Status(StatusCode),
    #[error("Release operation failed: {0}")]
    Json(String),
}

impl ReleaseError {
    pub(super) fn should_advance_network_path(&self) -> bool {
        matches!(self, Self::Status(status) if crate::api_scheduler::unavailable_status(*status))
    }
}

impl From<reqwest::Error> for ReleaseError {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error.without_url().to_string())
    }
}

pub(super) fn release_error_kind(error: &ReleaseError) -> &'static str {
    match error {
        ReleaseError::InvalidUrl(_) => "invalid_url",
        ReleaseError::Http(_) => "http",
        ReleaseError::Status(status) if *status == StatusCode::FORBIDDEN => "http_403",
        ReleaseError::Status(status) if *status == StatusCode::TOO_MANY_REQUESTS => "http_429",
        ReleaseError::Status(_) => "http_status",
        ReleaseError::Json(_) => "json",
    }
}
