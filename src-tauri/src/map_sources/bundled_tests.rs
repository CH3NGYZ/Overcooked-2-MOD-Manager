use super::document::MapSourceDeclaration;
use super::document::parse_document;
use super::document::{MapSourceDocument, MapSourceMode};
use super::tree::{BUILTIN_MAP_INDEX, bundled_map_tree};
use crate::repository_sources::SourceLocation;

fn index_location() -> SourceLocation {
    SourceLocation::parse(BUILTIN_MAP_INDEX).expect("内置索引应该可解析")
}

fn index_document() -> MapSourceDocument {
    let location = index_location();
    parse_document(
        location.bundled_text().unwrap(),
        &location,
        &Default::default(),
    )
    .expect("内置 maps.toml 应能解析")
}

fn declaration(id: &str) -> MapSourceDeclaration {
    fn find(location: &SourceLocation, id: &str, depth: usize) -> Option<MapSourceDeclaration> {
        if depth > 3 {
            return None;
        }
        let doc =
            parse_document(location.bundled_text().ok()?, location, &Default::default()).ok()?;
        for source in doc.map_sources {
            if source.id == id {
                return Some(source);
            }
            if source.mode == MapSourceMode::Document {
                let child = SourceLocation::resolve(&source.url, Some(location)).ok()?;
                if let Some(found) = find(&child, id, depth + 1) {
                    return Some(found);
                }
            }
        }
        None
    }
    find(&index_location(), id, 0).unwrap_or_else(|| panic!("内置树里应有源 {id}"))
}

#[test]
fn bundled_map_example_resolves_and_parses_its_child_document() {
    let location = SourceLocation::parse("examples/maps-example.toml").unwrap();
    let index = parse_document(
        location.bundled_text().unwrap(),
        &location,
        &Default::default(),
    )
    .unwrap();
    let source = index
        .map_sources
        .iter()
        .find(|source| source.mode == MapSourceMode::Document)
        .unwrap();
    let child = SourceLocation::resolve(&source.url, Some(&location)).unwrap();
    assert_eq!(child.address(), "examples/maps-document.toml");
    let document =
        parse_document(child.bundled_text().unwrap(), &child, &Default::default()).unwrap();
    let [map] = document.maps.as_slice() else {
        panic!("地图子源示例应有一张地图");
    };
    assert_eq!(map.tag.as_deref(), Some("example-breakfast"));
    assert_eq!(map.repository, "OC2-Document-Maps");
    assert_eq!(map.level_names.len(), 2);
    assert_eq!(map.relations.len(), 2);
    assert_eq!(map.file_conflicts.len(), 1);
}

#[test]
fn builtin_map_index_declares_only_sources() {
    let doc = index_document();
    assert!(doc.maps.is_empty(), "索引只声明源，条目在各自源里");
    assert!(
        doc.map_sources
            .iter()
            .any(|source| source.id == "community-maps")
    );
    for id in [
        "maps-yeru773-winter",
        "waitwind-maps",
        "dandan-maps",
        "community-maps",
    ] {
        let source = declaration(id);
        assert!(crate::config::normalize_repository_region(source.region.as_deref()).is_empty());
    }
    let kx = declaration("maps-zhang-kx23-kx");
    assert_eq!(kx.mode, MapSourceMode::Document);
    assert_eq!(kx.url, "maps/maps-zhang-kx23.toml");

    let keyboard = declaration("keyi-chai-blame-the-keyboard");
    assert_eq!(keyboard.mode, MapSourceMode::ReleaseTags);
    assert_eq!(keyboard.provider, Some(crate::models::Provider::Github));
    assert_eq!(keyboard.username, format!("{}-{}", "keyi", "chai"));
    assert_eq!(keyboard.repository, "OC2-Blame-the-Keyboard");
    assert_eq!(
        keyboard.nickname_i18n.get("zh-CN").map(String::as_str),
        Some("sry的地图源")
    );
    assert!(
        keyboard.map.is_none(),
        "release-tags 从每个 tag 的 OC2 map 块读取"
    );

    let keyboard_position = doc
        .map_sources
        .iter()
        .position(|source| source.id == keyboard.id)
        .expect("自制地图源应在索引中");
    let community_position = doc
        .map_sources
        .iter()
        .position(|source| source.id == "community-maps")
        .unwrap();
    assert_eq!(keyboard_position + 1, community_position);
    assert!(
        doc.map_sources
            .iter()
            .filter(|source| source.id != kx.id)
            .all(|source| source.mode == MapSourceMode::ReleaseTags)
    );
    assert_eq!(
        declaration("waitwind-maps").provider,
        Some(crate::models::Provider::Github)
    );
    assert_eq!(
        declaration("waitwind-maps-gitcode").provider,
        Some(crate::models::Provider::Gitcode)
    );
}

/// 第三方源：一个 tag 一张图，元数据跟着各自 Release note 走。
///
/// 单测不联网，所以这里只锁「声明写得对」；真正解析 note 块的逻辑在
/// `map_note` 的单测里（纯函数、离线可跑）。
#[test]
fn builtin_waitwind_source_declares_release_tags_mode() {
    let source = declaration("waitwind-maps-gitcode");
    assert_eq!(source.id, "waitwind-maps-gitcode");
    assert_eq!(source.mode, MapSourceMode::ReleaseTags);
    assert_eq!(source.provider, Some(crate::models::Provider::Gitcode));
    assert_eq!(source.username, "YunJianFengYin");
    assert_eq!(source.repository, "OC2-Waitwind-Maps");
    assert!(source.map.is_none(), "release-tags 不需要内联条目");
}

/// 离线只加载内置 TOML 已声明的 kx，不能为 `release-tags` 源伪造条目。
#[test]
fn bundled_tree_loads_only_the_declared_kx_map_offline() {
    let maps = bundled_map_tree();
    let [map] = maps.as_slice() else {
        panic!("内置树应只有一张离线地图，实际有 {} 张", maps.len());
    };
    assert_eq!(map.source_id.as_deref(), Some("maps-zhang-kx23-kx"));
    assert_eq!(map.provider, crate::models::Provider::Github);
    assert_eq!(map.username, "zhang-kx23");
    assert_eq!(map.repository, "OC2-kx");
    assert!(map.tag.is_none());
    assert!(map.asset_versions.is_empty());
    let [rule] = map.asset_rules.as_slice() else {
        panic!("kx 应保留一条独立发布的 ZIP 规则");
    };
    assert_eq!(rule.rule_type, crate::models::AssetRuleType::Glob);
    assert_eq!(rule.value, "kx-v*.zip");
}

/// Explicit opt-in: loads the public WaitWind GitCode source.
#[tokio::test]
#[ignore = "requires network access to the public WaitWind GitCode repository"]
async fn real_gitcode_waitwind_loads_release_declarations() {
    use crate::models::Provider;

    let source = declaration("waitwind-maps-gitcode");
    assert_eq!(source.provider, Some(Provider::Gitcode));
    assert_eq!(source.username, "YunJianFengYin");
    assert_eq!(source.repository, "OC2-Waitwind-Maps");
    let label = super::state::SourceLabel::default().child(&source);
    let mut config = crate::config::default_config();
    config.region = crate::config::REGION_CHINESE_MAINLAND.into();
    assert!(label.matches_region(&config.region));
    let client = crate::releases::build_client(std::time::Duration::from_secs(30)).unwrap();
    let probe = super::release_tags::declaration_request(&source);
    let releases = crate::releases::fetch_releases(&client, &probe, &config.region, None)
        .await
        .unwrap_or_else(|error| panic!("public WaitWind Release API failed: {error}"));
    println!("public API returned {} releases", releases.len());
    let cache = crate::release_cache::RepoReleaseCache::default();
    let context = super::context::MapSourceContext {
        observer: None,
        cache: &cache,
        client: &client,
        config: &config,
        github_token: None,
        gitee_token: None,
        gitcode_token: None,
        pass_id: Some("gitcode-public-acceptance"),
        force: false,
        previous: &[],
    };
    let maps = super::release_tags::load_release_tag_maps(
        &source,
        &label,
        true,
        &index_location(),
        &context,
    )
    .await
    .unwrap_or_else(|error| panic!("public WaitWind source failed: {error}"));
    assert!(!maps.is_empty(), "expected uploaded maps, got none");
    assert!(maps.iter().all(|map| {
        map.source_id.as_deref() == Some(source.id.as_str())
            && map.provider == Provider::Gitcode
            && map.username == source.username
            && map.repository == source.repository
    }));
    if let Some(path) = std::env::var_os("OC2_MAP_ACCEPTANCE_JSON") {
        let info = maps
            .iter()
            .map(super::view::map_to_info)
            .collect::<Vec<_>>();
        std::fs::write(path, serde_json::to_vec_pretty(&info).unwrap()).unwrap();
    }
    println!(
        "public GitCode WaitWind source: {} maps parsed by the real source loader",
        maps.len()
    );
}
