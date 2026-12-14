use serde::{Deserialize, Serialize};

/// Developer features are opt-in. Enabling the section alone grants no install overrides.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeveloperSettings {
    pub enabled: bool,
    pub sources: Vec<DeveloperSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeveloperSource {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub url: String,
    pub asset_base: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub watch_directory: String,
    pub enabled: bool,
}

pub fn is_developer_source(id: Option<&str>) -> bool {
    id.is_some_and(|id| id.starts_with("dev-"))
}

impl DeveloperSettings {
    pub fn active(&self, id: &str) -> Option<&DeveloperSource> {
        self.sources
            .iter()
            .find(|source| self.enabled && source.enabled && source.id == id)
    }
}
