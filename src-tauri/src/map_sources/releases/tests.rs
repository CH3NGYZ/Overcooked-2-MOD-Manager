use super::project_static_map_snapshot;
use crate::map_level_names::LevelName;
use crate::map_sources::state::merge_maps_keeping_runtime_state;
use crate::map_sources::view::map_to_info;
use crate::models::{MapRepositoryConfig, ReleaseAsset, ReleaseInfo};

fn map() -> MapRepositoryConfig {
    serde_json::from_value(serde_json::json!({
        "id": "breakfast",
        "username": "fixtures",
        "repository": "maps",
        "channel": "stable",
        "level_set_name": "Breakfast",
        "level_set_name_zh": "早餐铺",
        "author": "Cook",
        "asset_rules": [{ "type": "regex", "value": r"^rw_v(?P<version>[0-9.]+)\.zip$" }]
    }))
    .unwrap()
}

fn release(tag: &str, prerelease: bool, body: String) -> ReleaseInfo {
    ReleaseInfo {
        release_id: None,
        tag_name: tag.into(),
        version: None,
        name: tag.into(),
        body,
        published_at: None,
        tag_created_at: None,
        release_published_at: None,
        release_created_at: None,
        shared_release_tag: None,
        api_prerelease: Some(prerelease),
        prerelease,
        draft: false,
        assets: vec![ReleaseAsset {
            name: "rw_v2.0.0.zip".into(),
            created_at: None,
            size: 1024,
            download_count: None,
            download_url: format!(
                "https://github.com/fixtures/maps/releases/download/{tag}/rw_v2.0.0.zip"
            ),
            digest: None,
        }],
    }
}

fn note(name: &str, name_zh: &str, author: &str, level: &str) -> String {
    format!(
        r#"<!-- oc2-map
level_set_name = "{name}"
level_set_name_zh = "{name_zh}"
author = "{author}"
level_names = [{{ name = "{level}", name_zh = "请选择你的主食" }}]
-->
Changes"#
    )
}

#[test]
fn ordinary_map_indexes_the_latest_release_in_its_channel() {
    let releases = [
        release("v1.0.0", false, note("Breakfast", "早餐铺", "Cook", "old")),
        release(
            "v3.0.0",
            true,
            note("Breakfast", "早餐铺", "Cook", "preview"),
        ),
        release(
            "v2.0.0",
            false,
            note(" BREAKFAST ", " 早餐铺 ", " COOK ", "main"),
        ),
    ];
    let refreshed = project_static_map_snapshot(&map(), &releases, i64::MAX).unwrap();
    assert_eq!(refreshed.releases_cache_expires_at, Some(i64::MAX));
    assert!(refreshed.releases_cached_at.is_some());
    let info = map_to_info(&refreshed);

    assert_eq!(info.latest_tag.as_deref(), Some("v2.0.0"));
    assert_eq!(info.level_names[0].name, "main");
    assert_eq!(
        info.level_names[0].name_zh.as_deref(),
        Some("请选择你的主食")
    );
}

#[test]
fn pinned_map_indexes_only_its_exact_raw_tag_before_removing_the_note_block() {
    let mut map = map();
    map.tag = Some(" breakfast ".into());
    let releases = [
        release(
            "newer",
            false,
            note("Breakfast", "早餐铺", "Cook", "unrelated"),
        ),
        release(
            "breakfast",
            true,
            note("Breakfast", "早餐铺", "Cook", "pinned"),
        ),
    ];
    let refreshed = project_static_map_snapshot(&map, &releases, i64::MAX).unwrap();
    let info = map_to_info(&refreshed);

    assert_eq!(info.latest_tag.as_deref(), Some("2.0.0"));
    assert_eq!(info.cached_releases[0].body, "Changes");
    assert_eq!(info.level_names[0].name, "pinned");
}

#[test]
fn current_release_without_matching_names_clears_the_old_index() {
    let older = release("v1.0.0", false, note("Breakfast", "早餐铺", "Cook", "old"));
    let indexed =
        project_static_map_snapshot(&map(), std::slice::from_ref(&older), i64::MAX).unwrap();
    assert_eq!(indexed.cached_level_names.len(), 1);

    for body in [
        "Only release notes".into(),
        "<!-- oc2-map malformed -->".into(),
        note("Another set", "早餐铺", "Cook", "wrong set"),
        note("Breakfast", "晚餐馆", "Cook", "wrong Chinese name"),
        note("Breakfast", "", "Cook", "missing Chinese name"),
        note("Breakfast", "早餐铺", "Another Cook", "wrong author"),
    ] {
        let refreshed = project_static_map_snapshot(
            &indexed,
            &[older.clone(), release("v2.0.0", false, body)],
            i64::MAX,
        )
        .unwrap();
        assert_eq!(refreshed.cached_releases.len(), 2);
        assert!(refreshed.cached_level_names.is_empty());
        assert!(map_to_info(&refreshed).level_names.is_empty());
    }

    let refreshed = project_static_map_snapshot(&indexed, &[], i64::MAX).unwrap();
    assert!(refreshed.cached_level_names.is_empty());
}

#[test]
fn source_reload_preserves_same_binding_cache_with_explicit_names_taking_precedence() {
    let map = map();
    let indexed = project_static_map_snapshot(
        &map,
        &[release(
            "v2.0.0",
            false,
            note("Breakfast", "早餐铺", "Cook", "release"),
        )],
        i64::MAX,
    )
    .unwrap();
    let persisted = serde_json::to_string(&indexed).unwrap();
    let old: MapRepositoryConfig = serde_json::from_str(&persisted).unwrap();
    let mut fresh = map.clone();
    fresh.level_names = vec![LevelName {
        name: "declared".into(),
        name_zh: None,
    }];

    let (merged, changed) = merge_maps_keeping_runtime_state(vec![old], vec![fresh]);
    assert!(changed);
    assert_eq!(merged[0].cached_level_names[0].name, "release");
    assert_eq!(map_to_info(&merged[0]).level_names[0].name, "declared");

    let (merged, changed) = merge_maps_keeping_runtime_state(merged, vec![map.clone()]);
    assert!(changed);
    assert_eq!(map_to_info(&merged[0]).level_names[0].name, "release");

    let mut another_map = map;
    another_map.level_set_name_zh = "晚餐馆".into();
    let (merged, changed) = merge_maps_keeping_runtime_state(merged, vec![another_map]);
    assert!(changed);
    assert!(merged[0].cached_releases.is_empty());
    assert!(map_to_info(&merged[0]).level_names.is_empty());
}

#[test]
fn independent_map_publication_order_survives_renumbering_and_excludes_previews() {
    let mut source = map();
    let mut old = release("v5.2", false, String::new());
    old.release_published_at = Some("2026-12-18T04:10:48Z".into());
    let mut new = release("v1.7.0", false, String::new());
    new.release_published_at = Some("2026-12-19T00:44:58+08:00".into());
    let mut beta = release("v6.0-beta.1", true, String::new());
    beta.release_published_at = Some("2026-12-20T00:00:00Z".into());
    let history = [old, beta, new];
    source.cached_releases = super::project_map_releases(&source, &history).unwrap();
    assert_eq!(source.cached_releases.len(), 2);
    assert_eq!(map_to_info(&source).latest_tag.as_deref(), Some("v1.7.0"));
    assert!(super::independent_published_at(&source, "v5.2").is_some());
    assert!(super::independent_published_at(&source, "v5.20").is_none());
    source.tag = Some("all-maps".into());
    assert!(super::independent_published_at(&source, "v5.2").is_none());
}
