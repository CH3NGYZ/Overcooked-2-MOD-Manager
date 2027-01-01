use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseInfo {
    #[serde(default)]
    pub release_id: Option<u64>,
    pub tag_name: String,
    pub version: Option<String>,
    pub name: String,
    pub body: String,
    pub published_at: Option<String>,
    /// Raw tagger date from the provider's tag list; never inferred from commit time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_created_at: Option<String>,
    /// Provider `published_at`, kept separate from the compatibility `published_at` field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_published_at: Option<String>,
    /// Provider Release root `created_at`; not necessarily the release publication time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_created_at: Option<String>,
    /// Raw tag shared by multiple synthesized map versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_release_tag: Option<String>,
    /// Raw platform verdict; missing in legacy caches. Explicit false is authoritative.
    #[serde(
        default,
        rename = "apiPrerelease",
        alias = "api_prerelease",
        skip_serializing_if = "Option::is_none"
    )]
    pub api_prerelease: Option<bool>,
    pub prerelease: bool,
    pub draft: bool,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModRepositoryReleaseSnapshot {
    pub cached_releases: Vec<ReleaseInfo>,
    #[serde(default)]
    pub cached_releases_complete: bool,
    pub release_prerelease_metadata: std::collections::BTreeMap<String, bool>,
}

/// Per-page MOD refresh notification. `complete` is only true after the
/// complete snapshot has been persisted; an error event is never a success.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModRepositoryReleaseProgress {
    pub repository_id: String,
    pub page: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
    pub releases: Vec<ReleaseInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<ReleaseInfo>>,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub download_count: Option<u64>,
    pub download_url: String,
    pub digest: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateStatus {
    pub repository_id: String,
    pub local_version: Option<String>,
    pub remote_version: Option<String>,
    pub state: String,
}
