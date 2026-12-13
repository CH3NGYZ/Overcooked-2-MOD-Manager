use super::super::block::parse_release_note;
use super::super::publish::{publish_metadata_from_note, render_release_body};
use super::super::test_support::body;
use super::*;

#[test]
fn legacy_version_fields_are_rejected_even_with_asset_versions() {
    for key in [
        "latest_version",
        "latest_mapset_version",
        "latest_info_version",
    ] {
        let text = format!(
            r#"level_set_name = "GAODA"
asset_versions = [{{ mapset_version = "0.7", info_version = "0.69" }}]
{key} = "0.42""#
        );
        assert!(parse_release_note(&body(&text, "")).is_err(), "{key}");
    }
}

#[test]
fn publish_projection_keeps_the_author_order_and_the_last_info_version() {
    let text = body(
        r#"level_set_name = "GAODA"
asset_versions = [
  { mapset_version = "0.69", info_version = "0.69" },
  { mapset_version = "0.7", info_version = "0.69-fix" },
]
"#,
        "",
    );
    let note = parse_release_note(&text).unwrap().unwrap();
    let metadata = publish_metadata_from_note(&note.metadata);
    assert!(!render_release_body(&metadata, "").contains("latest_"));
    assert!(
        !serde_json::to_string(&metadata)
            .unwrap()
            .contains("latest_")
    );
    assert_eq!(metadata.asset_versions, note.metadata.asset_versions);
    assert_eq!(metadata.asset_versions[0].mapset_version, "0.69");
    assert_eq!(metadata.asset_versions[1].mapset_version, "0.7");
    assert_eq!(metadata.asset_versions[1].info_version, "0.69-fix");
}

#[test]
fn an_empty_table_tail_means_unknown_instead_of_borrowing_older_versions() {
    let metadata = MapNoteMetadata {
        asset_versions: vec![
            AssetVersionEntry {
                mapset_version: "0.7".to_string(),
                info_version: "0.7".to_string(),
            },
            AssetVersionEntry::default(),
        ],
        ..MapNoteMetadata::default()
    };
    let projected = publish_metadata_from_note(&metadata);
    assert_eq!(
        projected.asset_versions.last(),
        Some(&AssetVersionEntry::default())
    );
}
