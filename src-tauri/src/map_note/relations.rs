use super::metadata::MapNoteMetadata;
use crate::models::{MapFileConflict, ReleaseRelationOverride, RepositoryRelation};
use serde::{Deserialize, Serialize};

/// 发布表单的 IPC 值。Release note 的规则只从 `rules` 数组表读取。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum RelationSpec {
    Range(String),
    File {
        filepath: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hash: Option<String>,
    },
    Detailed {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        version: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        min_version: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        max_version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prerelease: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_optional_locations"
        )]
        location: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        optional: bool,
    },
}

impl RelationSpec {
    /// 上传页校验和写回使用同一个区间，错误输入留给校验器报告。
    pub(crate) fn display_range(&self) -> String {
        let raw = match self {
            Self::Range(raw) => raw.trim().to_string(),
            Self::File { .. } => return String::new(),
            Self::Detailed {
                version,
                min_version,
                max_version,
                ..
            } => {
                if version.trim().is_empty() {
                    crate::version_range::fold_bounds(min_version.trim(), max_version.trim())
                } else {
                    version.trim().to_string()
                }
            }
        };
        crate::version_range::VersionRange::parse(&raw)
            .map(|range| range.canonical())
            .unwrap_or(raw)
    }

    pub(crate) fn normalized_location(&self) -> Option<Vec<String>> {
        let Self::Detailed {
            location: Some(locations),
            ..
        } = self
        else {
            return None;
        };
        locations
            .iter()
            .map(|path| crate::models::normalize_conflict_location(path))
            .collect()
    }

    pub(crate) fn file_conflict(&self, filename: &str) -> Option<MapFileConflict> {
        let Self::File { filepath, hash } = self else {
            return None;
        };
        Some(MapFileConflict {
            filename: filename.trim().to_owned(),
            filepath: filepath.trim().to_owned(),
            hash: hash.clone(),
        })
    }
}

/// `[[relations.by_version]]` 的解包结果，命中时整组替换默认规则。
#[derive(Debug, Clone, Deserialize)]
pub struct NoteReleaseRelations {
    pub version: String,
    #[serde(default, deserialize_with = "deserialize_relation_rows")]
    pub relations: Vec<RepositoryRelation>,
    #[serde(default)]
    pub file_conflicts: Vec<MapFileConflict>,
}

pub(super) fn deserialize_relation_rows<'de, D>(
    deserializer: D,
) -> Result<Vec<RepositoryRelation>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;

    let validate_row = |relation: &RepositoryRelation| {
        crate::config::validate_map_relation(relation, "oc2-map").map_err(|error| error.to_string())
    };
    let rows = Vec::<toml::Value>::deserialize(deserializer)?;
    let mut relations = Vec::with_capacity(rows.len());
    for row in rows {
        // Dropping one invalid alternative can turn an OR group into a different requirement.
        let grouped = row.as_table().is_some_and(|table| {
            table.contains_key("group") || table.contains_key("install_by_default")
        });
        let parsed = crate::models::deserialize_relations(toml::Value::Array(vec![row]))
            .map_err(|error| error.to_string())
            .and_then(|mut rules| rules.pop().ok_or_else(|| "未知关系类型".to_owned()))
            .and_then(|relation| validate_row(&relation).map(|()| relation));
        let mut relation = match parsed {
            Ok(relation) => relation,
            Err(error) if grouped => return Err(D::Error::custom(error)),
            Err(_) => {
                log::warn!("Release note 的 relations 含有无效条目，已跳过");
                continue;
            }
        };
        relation.guid = relation.guid.trim().to_owned();
        relation.filename = relation.filename.map(|name| name.trim().to_owned());
        relation.location = relation
            .location
            .as_deref()
            .and_then(crate::models::normalize_conflict_locations);
        relation.version = crate::version_range::VersionRange::parse(&relation.version)
            .expect("validated version range")
            .canonical();
        relations.push(relation);
    }
    crate::config::validate_relation_groups(&relations, "oc2-map").map_err(D::Error::custom)?;
    Ok(relations)
}

impl MapNoteMetadata {
    pub(crate) fn file_conflicts(&self) -> Vec<MapFileConflict> {
        self.file_conflicts.clone()
    }

    pub fn relations(&self) -> Vec<RepositoryRelation> {
        self.relations.clone()
    }

    pub fn release_relation_overrides(&self) -> Vec<ReleaseRelationOverride> {
        let mut overrides = Vec::new();
        for entry in &self.release_relations {
            let raw = entry.version.trim();
            let range = match crate::version_range::VersionRange::parse(raw) {
                Ok(range) => range,
                Err(error) => {
                    log::warn!(
                        "Release note 里的覆盖表区间无法解析，已忽略：区间={raw}，原因={error}"
                    );
                    continue;
                }
            };
            if range.is_any() {
                log::warn!("Release note 里的覆盖表没有写版本区间，已忽略");
                continue;
            }
            if entry.relations.is_empty() && entry.file_conflicts.is_empty() {
                log::warn!("Release note 里的覆盖表没有任何关系，已忽略");
                continue;
            }
            overrides.push(ReleaseRelationOverride {
                version: range.canonical(),
                relations: entry.relations.clone(),
                file_conflicts: entry.file_conflicts.clone(),
            });
        }
        overrides
    }
}

fn deserialize_optional_locations<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Single(String),
        Multiple(Vec<String>),
    }
    Option::<Wire>::deserialize(deserializer).map(|value| {
        value.map(|wire| match wire {
            Wire::Single(location) => vec![location],
            Wire::Multiple(locations) => locations,
        })
    })
}

#[cfg(test)]
mod tests;
