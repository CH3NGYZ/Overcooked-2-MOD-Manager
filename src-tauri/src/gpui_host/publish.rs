//! Reuse the installer's range precedence when seeding an asset-specific edit.
use crate::models::{MapPublishMetadata, ReleaseRelationOverride};

pub(super) fn native_publish_rules(
    metadata: MapPublishMetadata,
    version: String,
) -> Result<ReleaseRelationOverride, String> {
    crate::map_publish::releases::validate_publish_relations(&metadata)?;
    if version.trim().is_empty() {
        return Err("mapPublish.missingVersion".into());
    }
    let exact = format!("=={}", version.trim());
    if let Some(entry) = crate::mods::select_release_relation_override(
        &metadata.release_relations,
        Some(version.trim()),
    ) {
        return Ok(ReleaseRelationOverride {
            version: exact,
            ..entry.clone()
        });
    }
    Ok(ReleaseRelationOverride {
        version: exact,
        relations: metadata.relations,
        file_conflicts: metadata
            .conflicts
            .iter()
            .filter_map(|(name, rule)| rule.file_conflict(name))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn draft_uses_the_most_specific_existing_range_and_keeps_flags() {
        let metadata = serde_json::from_value(json!({
            "level_set_name":"Kitchen",
            "release_relations":[
                {"version":">=1.0","relations":[{"kind":"requires","guid":"base"}]},
                {"version":">=2.0","relations":[{"kind":"requires","guid":"new","optional":true}]}
            ]
        }))
        .unwrap();
        let draft = native_publish_rules(metadata, "3.0".into()).unwrap();
        assert_eq!(draft.version, "==3.0");
        assert_eq!(draft.relations[0].guid, "new");
        assert!(draft.relations[0].optional);
    }
}
