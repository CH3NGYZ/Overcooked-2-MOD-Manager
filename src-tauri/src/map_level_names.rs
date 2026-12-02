use crate::asset_bundle::LevelMetadata;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LevelName {
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name_zh: Option<String>,
}

pub(crate) fn from_levels(levels: &[LevelMetadata]) -> Vec<LevelName> {
    levels
        .iter()
        .filter_map(|level| {
            let name = level.name.trim();
            let name_zh = level
                .name_zh
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty());
            (!name.is_empty() || name_zh.is_some()).then(|| LevelName {
                name: name.into(),
                name_zh: name_zh.map(str::to_owned),
            })
        })
        .collect()
}

pub(crate) fn render(level_names: &[LevelName]) -> Option<String> {
    fn quoted(name: &str) -> String {
        serde_json::to_string(name)
            .expect("strings serialize as quoted text")
            .replace('\u{7f}', "\\u007F")
            .replace("-->", "--\\u003E")
    }

    let rows = level_names
        .iter()
        .map(|level| {
            let name = quoted(&level.name);
            match &level.name_zh {
                Some(name_zh) => format!("{{ name = {name}, name_zh = {} }}", quoted(name_zh)),
                None => format!("{{ name = {name} }}"),
            }
        })
        .collect::<Vec<_>>();
    (!rows.is_empty()).then(|| format!("[{}]", rows.join(", ")))
}
