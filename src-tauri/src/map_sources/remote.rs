//! 单个开发者地图源。复用地图文档树和 Release 投影，不注册到官方源树。
use super::community::community_map_declaration;
use super::release_tags::{declaration_request, load_release_tag_maps};
use super::state::SourceLabel;
use super::{MapSourceContext, map_is_available, tree};
use crate::models::{
    CommunityMapRepository, DeveloperSource, MapRepositoryConfig, is_developer_source,
};
use crate::providers::{provider_for_host, repository_cache_key, repository_coordinates};
use crate::repository_sources::{SourceLocation, source_address_key};
use std::collections::HashSet;

const INVALID: &str = "direct.invalidUrl";

// SourceLocation 已排除用户信息。根和相对路径解析后的子文档都只接受公开 HTTPS 域名。
pub(super) fn public_document(location: &SourceLocation) -> bool {
    let SourceLocation::Remote(url) = location else {
        return false;
    };
    url.scheme() == "https"
        && url.fragment().is_none()
        && url.query().is_none()
        && url.domain().is_some_and(|domain| {
            let domain = domain.trim_end_matches('.');
            domain.contains('.')
                && !domain.ends_with(".localhost")
                && !domain.ends_with(".local")
                && !domain.ends_with(".internal")
                && !domain.ends_with(".home.arpa")
        })
}

fn parse(
    source: &DeveloperSource,
) -> Result<(SourceLocation, Option<CommunityMapRepository>), String> {
    if !is_developer_source(Some(&source.id)) || source.id == "dev-" {
        return Err("source.sourceMissing".into());
    }
    let location = SourceLocation::parse(&source.url).map_err(|_| INVALID)?;
    if !public_document(&location) {
        return Err(INVALID.into());
    }
    if source.kind == "document" {
        if crate::repository_sources::package_document_path(&location).is_none() {
            crate::repository_sources::developer::public_document_url(&source.url)
                .map_err(|_| INVALID)?;
        }
        return Ok((location, None));
    }
    let SourceLocation::Remote(url) = &location else {
        return Err(INVALID.into());
    };
    if source.kind != "repository" || url.port().is_some() || url.path().contains('%') {
        return Err(INVALID.into());
    }
    let host = url.host_str().ok_or(INVALID)?;
    let provider = provider_for_host(host).ok_or(INVALID)?;
    // 平台还登记了 raw 主机，它们不是仓库主页。
    if host.starts_with("raw.") {
        return Err(INVALID.into());
    }
    let path = url.path().strip_prefix('/').ok_or(INVALID)?;
    let path = path.strip_suffix('/').unwrap_or(path);
    let (owner, repo) = path.split_once('/').ok_or(INVALID)?;
    let (username, repository) =
        repository_coordinates(owner, repo.strip_suffix(".git").unwrap_or(repo))
            .map_err(|_| INVALID)?;
    Ok((
        location,
        Some(CommunityMapRepository {
            provider,
            username,
            repository,
        }),
    ))
}

pub(crate) fn validate(source: &DeveloperSource) -> Result<(), String> {
    parse(source).map(|_| ())
}

fn key(map: &MapRepositoryConfig) -> String {
    repository_cache_key(map.provider.clone(), &map.username, &map.repository)
}

pub(crate) async fn load(
    source: &DeveloperSource,
    ctx: &MapSourceContext<'_>,
    region: &str,
) -> Result<Vec<MapRepositoryConfig>, String> {
    let (origin, repository) = parse(source)?;
    let label = SourceLabel {
        id: source.id.clone(),
        name: if source.name.trim().is_empty() {
            source.url.clone()
        } else {
            source.name.trim().into()
        },
        ..Default::default()
    };
    // 官方远端包中的条目也可能 builtin=false。只认当前地区已展开、可用的非开发者地图。
    let official: HashSet<_> = ctx
        .config
        .map_repositories
        .iter()
        .filter(|map| {
            !is_developer_source(map.source_id.as_deref()) && map_is_available(map, region)
        })
        .map(key)
        .collect();
    let previous = ctx.previous_for(&source.id);
    let ctx = MapSourceContext {
        observer: None,
        previous: &previous,
        ..*ctx
    };
    if let Some(repository) = repository {
        let mut declaration = community_map_declaration(&repository);
        declaration.id.clone_from(&source.id);
        if official.contains(&repository_cache_key(
            repository.provider,
            &repository.username,
            &repository.repository,
        )) {
            return Ok(Vec::new());
        }
        return load_release_tag_maps(&declaration, &label, false, &origin, &ctx).await;
    }

    let mut maps = Vec::new();
    let mut deferred = Vec::new();
    let mut visited = HashSet::from([source_address_key(&origin.address(), None)]);
    tree::load_map_document(
        origin,
        &label,
        None,
        false,
        region,
        0,
        &mut visited,
        &mut maps,
        &mut deferred,
        &ctx,
    )
    .await
    .map_err(|error| error.to_string())?;
    deferred.retain(|target| {
        let Some(declaration) = &target.declaration else {
            return false;
        };
        let repo = declaration_request(declaration);
        !official.contains(&repository_cache_key(
            repo.provider,
            &repo.username,
            &repo.repository,
        ))
    });
    // 远端声明的运行态不可信。随后由 release-tags 生成的真实 API 快照原样保留。
    maps.retain(|map| !official.contains(&key(map)));
    for map in &mut maps {
        map.cached_releases.clear();
        map.cached_level_names.clear();
        map.releases_cached_at = None;
        map.releases_cache_expires_at = None;
        map.last_error = None;
    }
    tree::load_deferred(deferred, &mut maps, &ctx, region).await;
    let mut seen = HashSet::new();
    maps.retain(|map| seen.insert(map.id.clone()));
    Ok(maps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_sources::{
        fetch_map_release_data, identity::map_repository_id, progress::SourceObserver,
    };
    use crate::models::{DataProvider, Provider};
    use crate::repository_sources::SourcePackage;

    fn source(kind: &str, url: &str) -> DeveloperSource {
        DeveloperSource {
            id: format!("dev-{kind}-fixture"),
            kind: kind.into(),
            name: "Test maps".into(),
            url: url.into(),
            asset_base: String::new(),
            watch_directory: String::new(),
            enabled: true,
        }
    }

    #[test]
    fn repository_homepages_and_public_documents_have_distinct_rules() {
        for (host, provider) in [
            ("github.com", Provider::Github),
            ("gitee.com", Provider::Gitee),
            ("gitcode.com", Provider::Gitcode),
        ] {
            let draft = source("repository", &format!("https://{host}/Owner/Maps.git/"));
            let repo = parse(&draft).unwrap().1.unwrap();
            assert_eq!(repo.provider, provider);
            assert_eq!(
                (repo.username.as_str(), repo.repository.as_str()),
                ("Owner", "Maps")
            );
        }
        for url in [
            "https://example.com/a/b",
            "https://github.com/a/b/releases",
            "https://raw.githubusercontent.com/a/b",
            "https://github.com/a/",
            "https://github.com/a/b%2Fc",
        ] {
            assert!(validate(&source("repository", url)).is_err(), "{url}");
        }
        assert!(validate(&source("document", "https://maps.example.org/maps.toml")).is_ok());
        for url in [
            "maps.toml",
            "http://example.org/maps.toml",
            "https://localhost/maps.toml",
            "https://127.0.0.1/maps.toml",
            "https://[::1]/maps.toml",
            "https://user@example.org/maps.toml",
            "https://example.org/maps.toml?q=1",
        ] {
            assert!(validate(&source("document", url)).is_err(), "{url}");
        }
        let mut spoof = source("document", "https://example.org/maps.toml");
        spoof.id = tree::DEFAULT_MAP_INDEX_ID.into();
        assert!(validate(&spoof).is_err());
    }

    #[test]
    fn developer_ids_survive_renames_and_distinguish_non_ascii_names_and_repositories() {
        let mut map: MapRepositoryConfig = serde_json::from_value(serde_json::json!({
            "level_set_name":"厨房甲", "username":"Owner", "repository":"Maps"
        }))
        .unwrap();
        let id = map_repository_id("dev-one", &map);
        map.name = "Display name".into();
        map.username = "owner".into();
        assert_eq!(map_repository_id("dev-one", &map), id);
        assert_ne!(map_repository_id("dev-two", &map), id);
        map.level_set_name = "厨房乙".into();
        assert_ne!(map_repository_id("dev-one", &map), id);
        map.level_set_name = "厨房甲".into();
        map.repository = "Other".into();
        assert_ne!(map_repository_id("dev-one", &map), id);
    }

    #[tokio::test]
    async fn document_and_repository_share_projection_without_registering_official_nodes() {
        let document = source(
            "document",
            &DataProvider::Github.document("examples/maps-example.toml"),
        );
        let repository = source(
            "repository",
            "https://github.com/example/OC2-Community-Maps",
        );
        let mut config = crate::config::default_config();
        let mut official: MapRepositoryConfig = serde_json::from_value(serde_json::json!({
            "source_id":"official-map-index", "source_regions":["cn"],
            "username":"EXAMPLE", "repository":"oc2-community-maps"
        }))
        .unwrap();
        config.map_repositories.push(official.clone());
        official.source_id = Some("dev-other".into());
        official.source_regions = None;
        official.username = "example".into();
        official.repository = "OC2-Community-Maps".into();
        config.map_repositories.push(official.clone());
        let cache = crate::release_cache::RepoReleaseCache::default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let observer = SourceObserver::new("global", |_| panic!("unexpected official progress"));
        let ctx = MapSourceContext {
            observer: Some(&observer),
            cache: &cache,
            client: &client,
            config: &config,
            github_token: None,
            gitee_token: None,
            gitcode_token: None,
            pass_id: None,
            force: false,
            previous: &config.map_repositories,
        };
        let json = serde_json::json!([{
            "tag_name":"garden", "body":"<!-- oc2-map\nlevel_set_name = 'Garden'\nauthor = 'A'\n-->",
            "assets":[{"name":"garden_v1.0.zip", "size":1, "browser_download_url":"https://github.com/example/OC2-Community-Maps/releases/download/garden/garden_v1.0.zip"}]
        }]);
        cache
            .list(
                crate::releases::release_cache_key_for_test(
                    &crate::releases::RepositoryRequest::from(&official),
                    &config.region,
                    None,
                ),
                None,
                false,
                || async {
                    crate::releases::parse_release_json(&json, &Provider::Github)
                        .map_err(|error| error.to_string())
                },
            )
            .await
            .unwrap();
        assert!(load(&repository, &ctx, "cn").await.unwrap().is_empty());
        let direct = load(&repository, &ctx, "global").await.unwrap();
        assert_eq!(direct.len(), 1);
        let maps =
            SourcePackage::in_snapshot(SourcePackage::bundled(), load(&document, &ctx, "global"))
                .await
                .unwrap();
        assert_eq!(maps.len(), 3);
        assert!(maps.iter().all(|map| !map.builtin
            && map.source_id.as_ref() == Some(&document.id)
            && map.source_name == document.name));
        let derived = maps.iter().find(|map| map.release_derived).unwrap();
        assert_ne!(derived.id, direct[0].id);
        assert_eq!(
            fetch_map_release_data(&ctx, derived).await.unwrap().id,
            derived.id
        );
        let maps =
            SourcePackage::in_snapshot(SourcePackage::bundled(), load(&document, &ctx, "cn"))
                .await
                .unwrap();
        assert_eq!(maps.len(), 2);
        assert!(maps.iter().all(|map| !map.release_derived));
    }
}
