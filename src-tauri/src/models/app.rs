use super::config::PublicConfig;
use super::game::GameInfo;
use super::repositories::Provider;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogFileEntry {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RustLog {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateReleaseNotes {
    pub version: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateInfo {
    pub version: String,
    pub current_version: String,
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changelog: Option<Vec<AppUpdateReleaseNotes>>,
    pub date: Option<String>,
    pub download_size: Option<u64>,
    #[serde(default)]
    pub manifest_url: String,
    #[serde(default)]
    pub installer_url: Option<String>,
    #[serde(default)]
    pub installer_signature: String,
    #[serde(default)]
    pub installer_name: String,
    #[serde(default)]
    pub installer_type: String,
    #[serde(default)]
    pub provider: Option<Provider>,
    #[serde(default)]
    pub source_channel: Option<String>,
    pub install_mode: AppUpdateInstallMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppUpdateInstallMode {
    Deferred,
    Administrator,
    Unavailable,
}

impl AppUpdateInstallMode {
    pub(crate) fn stages_installer(self) -> bool {
        matches!(self, Self::Deferred | Self::Administrator)
    }
}

impl AppUpdateInfo {
    pub(crate) fn has_signed_package(&self) -> bool {
        self.installer_url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty())
            && !self.installer_signature.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateChannelStatus {
    pub id: String,
    pub provider: Provider,
    pub mode: String,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppUpdateManifestAttempt {
    pub source: &'static str,
    pub url: String,
    pub index: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateChannelEvent {
    pub region: String,
    pub channel: AppUpdateChannelStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdatePhaseEvent {
    pub region: String,
    pub phase: String,
    pub message: Option<String>,
    pub update: Option<AppUpdateInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateCheckResult {
    pub update: Option<AppUpdateInfo>,
    pub channels: Vec<AppUpdateChannelStatus>,
    pub all_failed: bool,
    pub region: String,
    #[serde(default)]
    pub distribution: AppDistribution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_status: Option<AppUpdateInstallationStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart_path: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppUpdateInstallationStatus {
    Applying,
    RebootRequired,
    RestartFailed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppDistribution {
    #[default]
    Standalone,
    MicrosoftStore,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardData {
    pub config: PublicConfig,
    pub game: GameInfo,
}
