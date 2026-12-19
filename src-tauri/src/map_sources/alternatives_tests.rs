use super::alternatives::{
    check_selection, discovery_anchor, installed_id_matches, map_is_selectable,
    preserve_other_region,
};
use super::discovery::Discovery;
use super::{available_maps, map_is_available, same_release_binding};
use crate::models::{AppConfig, MapRepositoryConfig as Map};

fn map(id: &str, region: &str, mapid: Option<&str>) -> Map {
    serde_json::from_value(serde_json::json!({
        "id": id, "source_id": format!("source-{id}"), "source_regions": [region],
        "level_set_name":"Winter", "level_set_name_zh":"冬天", "author":"Author",
        "username":"u", "repository":id, "mapid":mapid,
        "asset_rules":[{"type":"exact", "value":"winter.zip"}]
    }))
    .unwrap()
}

fn config(maps: Vec<Map>) -> AppConfig {
    let mut config = crate::config::default_config();
    config.region = "cn".into();
    config.map_repositories = maps;
    config
}

fn visible(config: &AppConfig) -> Vec<String> {
    available_maps(config, &config.region)
        .into_iter()
        .map(|map| map.id)
        .collect()
}

fn directory(maps: Vec<Map>) -> Discovery {
    Discovery {
        loaded: maps
            .iter()
            .filter_map(|map| map.source_id.clone())
            .collect(),
        maps,
        error: None,
    }
}

#[test]
fn regional_candidates_resolve_in_both_directions_without_changing_automatic_selection() {
    let local = map("home", "cn", Some("Winter.01"));
    let mut mirror = map("mirror", "global", Some("winter.01"));
    mirror.mapid = Some("  wINter.01  ".into());
    mirror.author = "  AUTHOR  ".into();
    let mut cfg = config(vec![local.clone(), mirror.clone()]);
    assert_eq!(visible(&cfg), ["home", "mirror"]);
    assert!(map_is_selectable(&cfg, &mirror));
    assert!(!map_is_available(&mirror, &cfg.region));
    assert_eq!(discovery_anchor(&cfg, "mirror").unwrap().id, "home");
    assert_eq!(discovery_anchor(&cfg, "home").unwrap().id, "home");
    assert_eq!(
        crate::level_sets::source_relations::matching_maps(&cfg, "winter", Some("冬天"), "author")
            .count(),
        1
    );
    assert!(installed_id_matches(&cfg, &mirror, Some(" Winter.01 ")));
    assert!(!installed_id_matches(&cfg, &mirror, Some("winter.02")));
    assert!(!super::alternatives::same_mapid(Some("Ä"), Some("ä")));
    cfg.region = "global".into();
    assert_eq!(discovery_anchor(&cfg, "home").unwrap().id, "mirror");
    let mut changed = mirror.clone();
    changed.mapid = Some("Winter.01".into());
    assert!(same_release_binding(&mirror, &changed));
    changed.mapid = Some("Winter.02".into());
    assert!(!same_release_binding(&mirror, &changed));
}

#[test]
fn disabled_ambiguous_unusable_and_nonofficial_sources_are_not_alternatives() {
    let home = map("home", "cn", Some("winter.01"));
    let mirror = map("mirror", "global", Some("winter.01"));
    for invalid in [
        |m: &mut Map| m.enabled = false,
        |m: &mut Map| m.source_id = Some("dev-test".into()),
        |m: &mut Map| m.source_id = Some(crate::community::SOURCE_ID.into()),
        |m: &mut Map| m.region = Some("cn".into()),
        |m: &mut Map| m.mapid = Some("other".into()),
        |m: &mut Map| m.author = "Someone else".into(),
        |m: &mut Map| m.level_set_name = "Another".into(),
        |m: &mut Map| m.level_set_name_zh = "另一个".into(),
        |m: &mut Map| m.release_derived = true,
        |m: &mut Map| m.releases_cached_at = Some(1),
        |m: &mut Map| m.last_error = Some("failed".into()),
        |m: &mut Map| m.username.clear(),
        |m: &mut Map| m.asset_rules.clear(),
    ] {
        let mut bad = mirror.clone();
        invalid(&mut bad);
        let cfg = config(vec![home.clone(), bad.clone()]);
        assert_eq!(visible(&cfg), ["home"], "{bad:?}");
        assert!(!map_is_selectable(&cfg, &bad));
        assert!(discovery_anchor(&cfg, "mirror").is_err());
    }
    let duplicate = config(vec![home.clone(), mirror.clone(), mirror.clone()]);
    assert_eq!(visible(&duplicate), ["home"]);
    let mut gone = config(vec![home, mirror]);
    gone.map_repositories[0].enabled = false;
    assert!(visible(&gone).is_empty());
    assert!(discovery_anchor(&gone, "mirror").is_err());
}

#[test]
fn legacy_matches_require_a_complete_unique_triple_and_do_not_bridge_ids() {
    let a = map("a", "cn", Some("a"));
    let b = map("b", "cn", Some("b"));
    let legacy = map("legacy", "global", None);
    assert_eq!(
        visible(&config(vec![a.clone(), legacy.clone()])),
        ["a", "legacy"]
    );
    let cfg = config(vec![a.clone(), b.clone(), legacy.clone()]);
    assert_eq!(visible(&cfg), ["a", "b"]);
    assert!(!installed_id_matches(&cfg, &legacy, Some("a")));
    let mut missing = legacy.clone();
    missing.level_set_name_zh.clear();
    assert_eq!(visible(&config(vec![a, missing])), ["a"]);
    let local = map("home", "cn", None);
    let mut cfg = config(vec![local.clone()]);
    let snapshot = cfg.clone();
    let found = directory(vec![
        map("a", "global", Some("a")),
        map("b", "global", Some("b")),
        legacy.clone(),
    ]);
    assert!(!found.apply(&snapshot, &mut cfg, "home").unwrap());
    assert_eq!(visible(&cfg), ["home"]);
    assert!(
        directory(vec![legacy])
            .apply(&snapshot, &mut cfg, "home")
            .unwrap()
    );
    assert_eq!(visible(&cfg), ["home", "legacy"]);
}

#[test]
fn selected_directory_only_updates_its_group_and_keeps_other_caches_and_disables() {
    let local = map("home", "cn", Some("a"));
    let mirror = map("mirror", "global", Some("a"));
    let mut disabled = map("off", "global", Some("a"));
    disabled.enabled = false;
    let mut cfg = config(vec![local.clone(), disabled.clone()]);
    let before = cfg.clone();
    let mut unrelated = map("unrelated", "global", Some("b"));
    unrelated.level_set_name = "Unrelated".into();
    let found = directory(vec![
        mirror.clone(),
        unrelated,
        map("off", "global", Some("a")),
    ]);
    assert!(found.apply(&before, &mut cfg, "home").unwrap());
    assert_eq!(visible(&cfg), ["home", "mirror"]);
    assert_eq!(cfg.map_repositories.len(), 3);
    assert!(!cfg.map_repositories[1].enabled);
    let mut fresh = vec![local];
    preserve_other_region(&cfg, &mut fresh);
    assert_eq!(fresh.len(), 3);
    let before = cfg.clone();
    let failed = Discovery {
        maps: vec![],
        loaded: Default::default(),
        error: Some("com.example.network.failed".into()),
    };
    assert_eq!(
        failed.apply(&before, &mut cfg, "mirror").unwrap_err(),
        "com.example.network.failed"
    );
    assert_eq!(visible(&cfg), ["home", "mirror"]);
    let mut refreshed = mirror;
    refreshed.name = "Current name".into();
    assert!(
        directory(vec![refreshed])
            .apply(&before, &mut cfg, "mirror")
            .unwrap()
    );
    assert_eq!(cfg.map_repositories.last().unwrap().name, "Current name");
    let previous = cfg.clone();
    let removed = Discovery {
        maps: vec![],
        loaded: ["source-mirror".into()].into(),
        error: None,
    };
    assert!(removed.apply(&previous, &mut cfg, "home").unwrap());
    assert_eq!(visible(&cfg), ["home"]);
}

#[test]
fn offline_release_tag_discovery_keeps_the_selected_version_table_and_mapid_dependencies() {
    let origin = crate::repository_sources::SourceLocation::parse("maps.toml").unwrap();
    let document = super::parse_document(
        "[[map_sources]]\nid='global-bundle'\nregion='global'\nmode='release-tags'\nprovider='github'\nusername='u'\nrepository='bundle'\n",
        &origin, &Default::default(),
    ).unwrap();
    let declaration = &document.map_sources[0];
    let label = super::state::SourceLabel::default().child(declaration);
    let body = r#"Release notes
<!-- oc2-map
level_set_name = 'Winter'
level_set_name_zh = '冬天'
author = 'Author'
mapid = 'WINTER.01'
asset = 'winter_v${version}.zip'
asset_versions = [{mapset_version='8.0', info_version='8.0'}, {mapset_version='2.1', info_version='2.0'}]
[[relations.by_version]]
version = '==2.1'
[[relations.by_version.rules]]
kind = 'requires'
mapid = 'com.example.fixture.child'
version = '>=1.0'
-->"#;
    let release = serde_json::from_value(serde_json::json!({
        "tag_name": "winter-assets", "name": "Winter", "body": body,
        "draft": false, "prerelease": false, "published_at": "2026-01-02T00:00:00Z",
        "assets": [
            {"name":"winter_v8.0.zip", "size":1, "download_url":"https://example.invalid/8"},
            {"name":"winter_v2.1.zip", "size":1, "download_url":"https://example.invalid/2"}
        ]
    }))
    .unwrap();
    let maps = super::release_tags::project_release_tag_maps(
        declaration,
        &label,
        true,
        &origin,
        &[release],
        999,
        None,
    );
    assert_eq!(maps.len(), 1);
    let home = map("home", "cn", Some("winter.01"));
    let mut cfg = config(vec![home]);
    let before = cfg.clone();
    assert!(directory(maps).apply(&before, &mut cfg, "home").unwrap());
    let selected = cfg.map_repositories.last().unwrap();
    assert!(selected.release_derived && map_is_selectable(&cfg, selected));
    assert_eq!(selected.tag.as_deref(), Some("winter-assets"));
    assert_eq!(
        selected
            .cached_releases
            .iter()
            .map(|r| r.tag_name.as_str())
            .collect::<Vec<_>>(),
        ["2.1", "8.0"]
    );
    assert_eq!(
        selected.cached_releases[0].shared_release_tag.as_deref(),
        Some("winter-assets")
    );
    assert!(super::independent_published_at(selected, "2.1").is_none());
    assert_eq!(
        crate::mods::effective_map_relations(selected, Some("2.1"))[0]
            .map_id
            .as_deref(),
        Some("com.example.fixture.child")
    );
    assert!(crate::mods::effective_map_relations(selected, Some("8.0")).is_empty());
}

#[test]
fn stale_requests_recheck_selection_anchor_and_other_candidate_state_before_writing() {
    let home = map("home", "cn", Some("a"));
    let mirror = map("mirror", "global", Some("a"));
    let before = config(vec![home, mirror.clone()]);
    for change in [
        |cfg: &mut AppConfig| cfg.region = "global".into(),
        |cfg: &mut AppConfig| cfg.map_repositories[0].enabled = false,
        |cfg: &mut AppConfig| cfg.map_repositories[0].repository = "new-host".into(),
        |cfg: &mut AppConfig| cfg.map_repositories[1].enabled = false,
        |cfg: &mut AppConfig| cfg.map_repositories[1].mapid = Some("b".into()),
        |cfg: &mut AppConfig| cfg.map_repositories[1].releases_cached_at = Some(2),
        |cfg: &mut AppConfig| {
            cfg.map_repositories.pop();
        },
    ] {
        let mut latest = before.clone();
        change(&mut latest);
        let expected = serde_json::to_value(&latest.map_repositories).unwrap();
        assert!(check_selection(&before, &latest, "mirror").is_err());
        assert!(
            directory(vec![mirror.clone()])
                .apply(&before, &mut latest, "home")
                .is_err()
        );
        assert_eq!(
            serde_json::to_value(&latest.map_repositories).unwrap(),
            expected
        );
    }
}
