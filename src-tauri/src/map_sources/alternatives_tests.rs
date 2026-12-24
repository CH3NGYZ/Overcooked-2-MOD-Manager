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

#[tokio::test]
async fn manual_bundle_discovery_exposes_matching_siblings_from_the_complete_cached_list() {
    use crate::models::{DataProvider, Provider};
    use crate::release_cache::freshness::now_millis;
    use crate::repository_sources::{SourceLocation, SourcePackage};
    use serde_json::json;

    const CURRENT_REGION: &str = "global";
    const OTHER_REGION: &str = "cn";
    const MIRROR_SOURCE_ID: &str = "waitwind-maps-gitcode";

    fn release(name: &str) -> serde_json::Value {
        let asset = format!("{name}_v1.0.zip");
        json!({
            "tag_name": name,
            "body": format!("<!-- oc2-map\nlevel_set_name = '{name}'\nlevel_set_name_zh = '中文 {name}'\nauthor = 'Author'\nmapid = 'fixture.{name}'\ngroup_i18n = {{ zh-CN = 'Mirror {name}' }}\n-->"),
            "assets": [{"name":asset, "size":1,
                "browser_download_url":format!("https://github.com/example/maps/releases/download/{name}/{asset}")}]
        })
    }

    let names = [
        "winter",
        "spring",
        "other-group",
        "other-source",
        "other-repo",
        "ordinary",
        "only-here",
    ];
    let local_releases =
        crate::releases::parse_release_json(&json!(names.map(release)), &Provider::Github).unwrap();
    let mut homes = Vec::new();
    for (name, release) in names.into_iter().zip(local_releases) {
        let mut home = map(name, CURRENT_REGION, Some(&format!("fixture.{name}")));
        home.source_id = Some(
            if name == "other-source" {
                "other"
            } else {
                "home-bundle"
            }
            .into(),
        );
        home.repository = if name == "other-repo" {
            "different"
        } else {
            "home"
        }
        .into();
        home.group = if name == "other-group" {
            "Another display group"
        } else {
            "Selected display group"
        }
        .into();
        home.level_set_name = name.into();
        home.level_set_name_zh = format!("中文 {name}");
        home.release_derived = name != "ordinary";
        home.tag = Some(format!("cn-{name}"));
        home.cached_releases = vec![release];
        homes.push(home);
    }
    let mut cfg = config(homes);
    cfg.region = CURRENT_REGION.into();
    cfg.data_provider = DataProvider::Builtin;
    let before = cfg.clone();
    let cache = crate::release_cache::RepoReleaseCache::default();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let origin = SourceLocation::parse("maps.toml").unwrap();
    let document =
        super::parse_document(origin.bundled_text().unwrap(), &origin, &Default::default())
            .unwrap();
    let expires_at = now_millis() + 60_000;
    let mut supported_pages = Vec::new();
    for declaration in document.map_sources.iter().filter(|source| {
        source.mode == super::document::MapSourceMode::ReleaseTags
            && crate::config::normalize_repository_region(source.region.as_deref()) == OTHER_REGION
    }) {
        let probe = super::release_tags::declaration_request(declaration);
        // Discovery filters the other region's catalog but uses the configured region's API route.
        let key = crate::releases::release_cache_key_for_test(&probe, &before.region, None);
        cache
            .list_with_expiry(key, Some("directory"), false, || async {
                let releases = if declaration.id == MIRROR_SOURCE_ID {
                    assert_eq!(probe.provider, Provider::Gitcode);
                    crate::releases::pagination::collect_release_pages(|page| {
                        supported_pages.push(page);
                        let raw = if page == 1 {
                            let mut raw = vec![serde_json::Value::Null; 99];
                            raw.push(release("winter"));
                            raw
                        } else {
                            [
                                "spring",
                                "other-group",
                                "other-source",
                                "other-repo",
                                "ordinary",
                                "unrelated",
                            ]
                            .map(release)
                            .to_vec()
                        };
                        let count = raw.len();
                        let parsed =
                            crate::releases::parse_release_json(&json!(raw), &probe.provider)
                                .map_err(|error| error.to_string());
                        std::future::ready(parsed.map(|parsed| (parsed, count)))
                    })
                    .await?
                } else {
                    Vec::new()
                };
                Ok((releases, expires_at))
            })
            .await
            .unwrap();
    }
    assert_eq!(supported_pages, [1, 2]);

    let ctx = super::MapSourceContext {
        observer: None,
        cache: &cache,
        client: &client,
        config: &before,
        github_token: None,
        gitee_token: None,
        gitcode_token: None,
        pass_id: Some("manual-card-click"),
        force: false,
        previous: &before.map_repositories,
    };
    for clicked in ["only-here", "winter"] {
        cfg = before.clone();
        let discovery =
            SourcePackage::in_snapshot(SourcePackage::bundled(), super::discovery::load(&ctx))
                .await
                .unwrap();
        assert!(
            discovery.apply(&before, &mut cfg, clicked).unwrap(),
            "{clicked}"
        );
        let mut alternatives = available_maps(&cfg, CURRENT_REGION)
            .into_iter()
            .filter(|map| !map_is_available(map, CURRENT_REGION))
            .collect::<Vec<_>>();
        alternatives.sort_by(|a, b| a.level_set_name.cmp(&b.level_set_name));
        assert_eq!(
            alternatives
                .iter()
                .map(|map| map.level_set_name.as_str())
                .collect::<Vec<_>>(),
            ["other-group", "spring", "winter"]
        );
        assert_eq!(alternatives[0].group, "Mirror other-group");
        assert!(
            alternatives
                .iter()
                .all(|map| map.source_id.as_deref() == Some(MIRROR_SOURCE_ID)
                    && map.releases_cache_expires_at == Some(expires_at)
                    && !map_is_available(map, &cfg.region))
        );
        assert_eq!(cfg.region, before.region);
        assert_eq!(
            cfg.map_repositories.len(),
            before.map_repositories.len() + 3
        );
        assert_eq!(
            serde_json::to_value(&cfg.map_repositories[..names.len()]).unwrap(),
            serde_json::to_value(&before.map_repositories).unwrap()
        );
    }

    // Discovering the bundle fills missing choices; it is not a sibling refresh.
    let spring = cfg
        .map_repositories
        .iter_mut()
        .find(|map| map.level_set_name == "spring" && !map_is_available(map, CURRENT_REGION))
        .unwrap();
    spring.name = "Previously discovered spring".into();
    spring.releases_cache_expires_at = Some(expires_at - 1);
    let reserved_id = spring.id.clone();
    let reserved = serde_json::to_value(spring).unwrap();
    let repeat = cfg.clone();
    let repeat_ctx = super::MapSourceContext {
        config: &repeat,
        pass_id: Some("manual-repeat-click"),
        previous: &repeat.map_repositories,
        ..ctx
    };
    SourcePackage::in_snapshot(
        SourcePackage::bundled(),
        super::discovery::load(&repeat_ctx),
    )
    .await
    .unwrap()
    .apply(&repeat, &mut cfg, "winter")
    .unwrap();
    let spring =
        crate::level_sets::map_repository_by_id(&cfg.map_repositories, &reserved_id).unwrap();
    assert_eq!(serde_json::to_value(spring).unwrap(), reserved);
    assert_eq!(cfg.map_repositories.len(), repeat.map_repositories.len());

    let mut single = before.clone();
    let ctx = super::MapSourceContext {
        pass_id: Some("manual-fixed-tag-click"),
        ..ctx
    };
    let discovery =
        SourcePackage::in_snapshot(SourcePackage::bundled(), super::discovery::load(&ctx))
            .await
            .unwrap();
    assert!(discovery.apply(&before, &mut single, "ordinary").unwrap());
    let [alternative] = &single.map_repositories[names.len()..] else {
        panic!("ordinary fixed-tag discovery must add only its own mirror");
    };
    assert_eq!(alternative.level_set_name, "ordinary");
    assert_eq!(alternative.releases_cache_expires_at, Some(expires_at));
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
