use super::super::test_support::{ApiTestServer, api_test_client, api_test_repository};
use super::*;

#[test]
fn tags_use_only_exact_raw_names_and_tagger_dates() {
    let (tags, received) = parse_tag_json(&serde_json::json!([
        {
            "name": "maps",
            "tagger": { "date": "2026-12-01T12:00:00Z" },
            "commit": { "date": "2026-12-02T12:00:00Z" }
        },
        { "name": "lightweight", "commit": { "date": "2026-12-03T12:00:00Z" } },
        { "name": "" }
    ]))
    .unwrap();
    assert_eq!(received, 3);
    assert_eq!(
        tags,
        [
            ("maps".to_string(), Some("2026-12-01T12:00:00Z".to_string())),
            ("lightweight".to_string(), None),
        ]
    );

    let mut releases = super::super::projection::parse_release_json(
        &serde_json::json!([
            { "tag_name": "maps" },
            { "tag_name": "1.0.0" }
        ]),
        &Provider::Gitee,
    )
    .unwrap();
    merge_tag_created_at(
        &mut releases,
        &std::collections::BTreeMap::from([(
            "maps".to_string(),
            Some("2026-12-01T12:00:00Z".to_string()),
        )]),
    );
    assert_eq!(
        releases[0].tag_created_at.as_deref(),
        Some("2026-12-01T12:00:00Z")
    );
    assert_eq!(
        releases[1].tag_created_at, None,
        "never match a synthetic version to a raw tag"
    );
}

#[test]
fn release_route_preserves_repository_spelling_on_direct_and_proxy_pages() {
    let mut repo = api_test_repository();
    repo.provider = Provider::Github;
    repo.username = " MixedOwner ".into();
    repo.repository = "Mixed-Repository".into();
    repo.network_plan = toml::from_str("mainland = 'github-mainland'").unwrap();

    let resolved = resolve_release_route(&repo, "cn", None, 30).unwrap();
    assert_eq!(resolved.route.release_perpage, 30);
    assert_ne!(
        resolved.key,
        resolve_release_route(&repo, "cn", None, 10).unwrap().key
    );
    let (first, targets) = resolved.first;
    let second = release_page_url(&repo, 2, 30).unwrap();
    for (page, official, targets) in [
        ("1", first, targets),
        (
            "2",
            second.clone(),
            resolved.route.targets(&second, None).unwrap(),
        ),
    ] {
        let official = Url::parse(&official).unwrap();
        assert_eq!(official.host_str(), Some("api.github.com"));
        assert_eq!(
            official.path(),
            "/repos/MixedOwner/Mixed-Repository/releases"
        );
        assert!(targets.len() > 1, "fixture needs proxy targets");
        for (target, _, _) in targets {
            let target = Url::parse(&target).unwrap();
            assert!(
                target
                    .as_str()
                    .contains("/repos/MixedOwner/Mixed-Repository/releases")
            );
            assert!(
                target
                    .query_pairs()
                    .any(|(name, value)| name == "per_page" && value == "30")
            );
            assert!(
                target
                    .query_pairs()
                    .any(|(name, value)| name == "page" && value == page)
            );
        }
    }
}

#[test]
fn private_qingyu_api_route_uses_configured_anonymous_proxy_targets() {
    use crate::models::RepositoryKind;
    let mut repo = api_test_repository();
    repo.provider = Provider::Github;
    repo.username = "QingyuQingxue".into();
    repo.repository = "OC2-Map-Bundle".into();
    repo.kind = RepositoryKind::Map;
    repo.network_plan = toml::from_str("mainland = 'qingyuqingxue-map-private-cn'").unwrap();

    let route = RepositoryApiRoute::resolve(&repo, "cn").unwrap();
    assert!(route.is_private());
    assert_eq!(route.max_parallelism, 5);
    assert_eq!(route.release_perpage, 30);
    let official = release_page_url(&repo, 1, route.release_perpage).unwrap();
    let targets = route
        .targets(&official, Some("client-token-must-not-be-forwarded"))
        .unwrap();
    let expected = [
        (
            "eo-cf-vercel-custom",
            "https://qingxue-private-map-bundle-api-vercel.ch3ng.top/https/ghapi.ch3ng.top",
        ),
        (
            "eo-cf-vercel",
            "https://vercel-api-proxy-ox7a.vercel.app/https/ghapi.ch3ng.top",
        ),
        ("eo-cf-remon", "https://x1.remon.cyou"),
        ("eo-cf", "https://ghapi.ch3ng.top"),
        ("eo", "https://ghapi.5882778.xyz"),
        ("cf", "https://qingxue-private-map-bundle-api.ch3ng.top"),
    ];
    assert_eq!(targets.len(), expected.len());
    for ((url, token, proxy_id), (suffix, base)) in targets.into_iter().zip(expected) {
        let id = format!("gh-api-qingyu-private-{suffix}");
        assert_eq!(token, None);
        assert_eq!(proxy_id.as_deref(), Some(id.as_str()));
        let prefix = if suffix == "eo-cf-remon" {
            let policy = NetworkPolicy::active().unwrap();
            let template = &policy.proxies[&id].template;
            assert!(template.starts_with(base));
            template.strip_suffix("/{url_path}").unwrap().to_string()
        } else {
            base.to_owned()
        };
        let expected = format!(
            "{prefix}/repos/QingyuQingxue/OC2-Map-Bundle/releases?per_page=30&page=1&direction=desc&sort=created"
        );
        assert!(url == expected, "wrong route endpoint or query: {suffix}");
    }
}

#[tokio::test]
async fn release_cache_shares_equivalent_routes_and_separates_distinct_routes() {
    use crate::models::{PlanStep, RepositoryKind};
    use crate::network_policy::{Access, Intent, NetworkPolicy, Proxy, TokenTransport};
    let cache = RepoReleaseCache::default();
    let mut policy = NetworkPolicy::shared().unwrap().clone();
    let proxy = Proxy {
        id: "fixture-api".into(),
        name: "Fixture API".into(),
        provider: Provider::Github,
        intent: Intent::Api,
        access: Access::Public,
        template: "https://release-cache.example/{url_path}".into(),
        token_transport: TokenTransport::MatchingPlatformToken,
        use_cloudflare_preferred_ip: false,
        preferred_domains: None,
        description: String::new(),
        enabled: true,
        regions: vec![],
    };
    let proxy_step = PlanStep::Proxy {
        id: proxy.id.clone(),
    };
    policy.proxies.insert(proxy.id.clone(), proxy);
    let ordinary_plan = policy
        .plan("github-public", &Provider::Github)
        .unwrap()
        .id
        .clone();
    for (plan_id, route) in [
        (
            ordinary_plan.as_str(),
            vec![PlanStep::Official, proxy_step.clone()],
        ),
        ("github-cn", vec![proxy_step]),
    ] {
        policy.plans.get_mut(plan_id).unwrap().api.route = route;
    }
    let mut changed_policy = policy.clone();
    changed_policy
        .proxies
        .get_mut("fixture-api")
        .unwrap()
        .template = "https://alternate.example/{url_path}".into();

    NetworkPolicy::in_snapshot(Arc::new(policy), async {
        let mut mod_repo = api_test_repository();
        mod_repo.provider = Provider::Github;
        mod_repo.username = " Owner ".into();
        mod_repo.repository = "Repo".into();
        mod_repo.kind = RepositoryKind::Mod;
        mod_repo.network_plan = toml::from_str("mainland = 'github-public'").unwrap();
        let mut map_repo = mod_repo.clone();
        map_repo.username = "owner".into();
        map_repo.repository = "repo".into();
        map_repo.kind = RepositoryKind::Map;
        for repo in [&mod_repo, &map_repo] {
            assert_eq!(
                RepositoryApiRoute::resolve(repo, "cn")
                    .unwrap()
                    .release_perpage,
                30
            );
        }
        let authenticated = release_cache_key_for_test(&mod_repo, "cn", Some("fixture-a"));
        let mut different_page = map_repo.clone();
        different_page.network_plan =
            toml::from_str("mainland = { id = 'github-public', api = { release_perpage = 10 } }")
                .unwrap();
        assert_ne!(
            authenticated,
            release_cache_key_for_test(&different_page, "cn", Some("fixture-a"))
        );
        assert_eq!(
            authenticated,
            release_cache_key_for_test(&map_repo, "cn", Some("fixture-a"))
        );
        assert_ne!(
            authenticated,
            release_cache_key_for_test(&map_repo, "cn", None)
        );
        assert_ne!(
            authenticated,
            release_cache_key_for_test(&mod_repo, "cn", Some("fixture-b"))
        );
        let client = api_test_client();
        let ordinary = seed_test_snapshot(&cache, authenticated.clone(), "v1.0.0").await;
        let (shared, _) = cached_releases_with_expiry(
            &cache,
            &client,
            &map_repo,
            "cn",
            Some("fixture-a"),
            Some("same-pass"),
            false,
            Some(&std::collections::BTreeMap::new()),
        )
        .await
        .unwrap();
        assert!(Arc::ptr_eq(&ordinary, &shared));

        map_repo.network_plan = toml::from_str("mainland = 'github-cn'").unwrap();
        let proxy_only = release_cache_key_for_test(&map_repo, "cn", Some("fixture-a"));
        assert_ne!(authenticated, proxy_only);
        assert_eq!(
            proxy_only,
            release_cache_key_for_test(&map_repo, "cn", None)
        );
        let changed_proxy = NetworkPolicy::with_snapshot(Arc::new(changed_policy), || {
            release_cache_key_for_test(&map_repo, "cn", None)
        });
        assert_ne!(proxy_only, changed_proxy);
        let proxy_snapshot = seed_test_snapshot(&cache, proxy_only, "v2.0.0").await;
        let (shared, _) = cached_releases_with_expiry(
            &cache,
            &client,
            &map_repo,
            "cn",
            None,
            Some("same-pass"),
            false,
            Some(&std::collections::BTreeMap::new()),
        )
        .await
        .unwrap();
        assert!(Arc::ptr_eq(&proxy_snapshot, &shared));
        assert_eq!(ordinary[0].tag_name, "v1.0.0");
        assert_eq!(proxy_snapshot[0].tag_name, "v2.0.0");
    })
    .await;
}

async fn seed_test_snapshot(
    cache: &RepoReleaseCache,
    key: String,
    tag: &str,
) -> Arc<Vec<ReleaseInfo>> {
    cache
        .list_with_expiry(key, Some("seed"), false, || async {
            super::super::projection::parse_release_json(
                &serde_json::json!([{ "tag_name": tag }]),
                &Provider::Github,
            )
            .map(|releases| {
                (
                    releases,
                    crate::release_cache::freshness::now_millis() + 60_000,
                )
            })
            .map_err(|error| error.to_string())
        })
        .await
        .unwrap()
        .0
}

#[tokio::test]
#[ignore = "requires public GitCode API proxy network access"]
async fn real_gitcode_proxy_reads_complete_release_pages() {
    let client = crate::releases::build_client(std::time::Duration::from_secs(30)).unwrap();
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitcode;
    repo.username = "CH3NGY2".into();
    repo.repository = "OC2-Map-Bundle".into();
    let config = crate::config::default_config();
    let proxies = crate::providers::api_proxies(&config, &repo.provider);
    let started = std::time::Instant::now();
    let releases = crate::releases::pagination::collect_release_pages(|page| {
        let official = crate::providers::repository_release_api_url_page(
            &repo.provider,
            &repo.username,
            &repo.repository,
            Some(page),
        )
        .unwrap();
        let targets = crate::github_proxies::proxy_urls(proxies, &official, false, None)
            .into_iter()
            .map(|url| (url, None, None))
            .collect();
        let client = &client;
        let repo = &repo;
        async move {
            let result = fetch_releases_from_targets(client, repo, &official, targets).await?;
            println!(
                "GitCode proxy page={page} raw_count={} projected_count={}",
                result.1,
                result.0.len()
            );
            Ok::<_, ReleaseError>(result)
        }
    })
    .await
    .unwrap();
    assert!(
        !releases.is_empty(),
        "the public bundle must contain release declarations"
    );
    assert!(
        releases
            .iter()
            .any(|release| release.body.contains("<!-- oc2-map"))
    );
    println!(
        "GitCode proxy total={} elapsed_ms={}",
        releases.len(),
        started.elapsed().as_millis()
    );
}

#[tokio::test]
async fn release_api_success_stops_retries_and_remaining_targets() {
    let official = ApiTestServer::new(vec![("200 OK", "[]")]);
    let proxy = ApiTestServer::new(vec![("200 OK", "[]")]);
    let targets = vec![
        (official.url.clone(), None, None),
        (official.url.clone(), Some("test-token"), None),
        (proxy.url.clone(), None, Some("fixture-proxy".into())),
    ];
    assert!(
        fetch_releases_from_targets(
            &api_test_client(),
            &api_test_repository(),
            &official.url,
            targets,
        )
        .await
        .is_ok()
    );
    assert_eq!(official.requests().len(), 1);
    assert!(proxy.requests().is_empty());
}

#[tokio::test]
async fn release_api_fallback_keeps_token_on_official_request_even_with_a_slow_error_body() {
    use std::time::Duration;

    let timeout = Duration::from_millis(700);
    let official = ApiTestServer::with_body_delay(
        vec![("403 Forbidden", "ordinary denial")],
        timeout + Duration::from_millis(350),
    );
    let proxy = ApiTestServer::with_body_delay(
        vec![("200 OK", r#"[{"tag_name":"v1.4.0"}]"#)],
        Duration::from_millis(100),
    );
    let targets = vec![
        (official.url.clone(), Some("local-test-credential"), None),
        (proxy.url.clone(), None, Some("fixture-proxy".into())),
    ];
    let client = crate::releases::build_client(timeout).unwrap();
    let mut repo = api_test_repository();
    repo.provider = Provider::Github;
    let (releases, received) = fetch_releases_from_targets(&client, &repo, &official.url, targets)
        .await
        .unwrap();
    assert_eq!(received, 1);
    assert_eq!(releases[0].tag_name, "v1.4.0");
    let requests = official.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .to_ascii_lowercase()
            .contains("authorization: bearer local-test-credential"),
        "unexpected official request: {}",
        requests[0]
    );
    let requests = proxy.requests();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].to_ascii_lowercase().contains("authorization:"));
    assert!(!requests[0].contains("local-test-credential"));
}

#[tokio::test]
async fn gitee_listing_deduplicates_official_url_and_proxy_success_stops_fallback() {
    let official = ApiTestServer::new(vec![("403 Forbidden", ""), ("200 OK", "[]")]);
    let proxy = ApiTestServer::new(vec![("200 OK", r#"[{"tag_name":"proxy-winner"}]"#)]);
    let remaining = ApiTestServer::new(vec![("200 OK", "[]")]);
    let targets = vec![
        (official.url.clone(), None, None),
        (official.url.clone(), Some("test-token"), None),
        (proxy.url.clone(), None, Some("fixture-proxy".into())),
        (
            remaining.url.clone(),
            None,
            Some("fixture-remaining".into()),
        ),
    ];
    let (releases, received, _) = fetch_releases_from_targets_with_expiry(
        &api_test_client(),
        &api_test_repository(),
        &official.url,
        targets,
        60,
        false,
        Some(30),
        1,
    )
    .await
    .unwrap();
    assert_eq!(received, 1);
    assert_eq!(releases[0].tag_name, "proxy-winner");
    let official_requests = official.requests();
    assert_eq!(official_requests.len(), 1);
    assert!(!official_requests[0].contains("test-token"));
    assert_eq!(proxy.requests().len(), 1);
    assert!(remaining.requests().is_empty());
    assert!(proxy.requests().iter().all(|request| {
        !request.to_ascii_lowercase().contains("authorization:") && !request.contains("test-token")
    }));
}

#[tokio::test]
async fn gitee_proxy_403_skips_that_proxy_and_tries_the_next_one() {
    let official = ApiTestServer::new(vec![("403 Forbidden", "")]);
    let proxy = ApiTestServer::new(vec![("403 Forbidden", "")]);
    let remaining = ApiTestServer::new(vec![("200 OK", r#"[{"tag_name":"v1.0.0"}]"#)]);
    let targets = vec![
        (official.url.clone(), None, None),
        (proxy.url.clone(), None, Some("fixture-proxy".into())),
        (
            remaining.url.clone(),
            None,
            Some("fixture-remaining".into()),
        ),
    ];
    let (releases, received) = fetch_releases_from_targets(
        &api_test_client(),
        &api_test_repository(),
        &official.url,
        targets,
    )
    .await
    .unwrap();
    assert_eq!(received, 1);
    assert_eq!(releases[0].tag_name, "v1.0.0");
    assert_eq!(official.requests().len(), 1);
    assert_eq!(proxy.requests().len(), 1);
    assert_eq!(remaining.requests().len(), 1);
    for request in proxy.requests().into_iter().chain(remaining.requests()) {
        assert!(!request.to_ascii_lowercase().contains("authorization:"));
        assert!(request.contains(crate::http_user_agent::app_user_agent()));
    }
}

#[tokio::test]
async fn gitee_official_and_proxy_other_errors_exhaust_three_attempts_each() {
    let official = ApiTestServer::new(vec![("500 Internal Server Error", ""); 3]);
    let proxy = ApiTestServer::new(vec![("502 Bad Gateway", ""); 3]);
    let targets = vec![
        (official.url.clone(), None, None),
        (proxy.url.clone(), None, Some("fixture-proxy".into())),
    ];
    assert!(
        fetch_releases_from_targets(
            &api_test_client(),
            &api_test_repository(),
            &official.url,
            targets,
        )
        .await
        .is_err()
    );
    assert_eq!(official.requests().len(), 3);
    assert_eq!(proxy.requests().len(), 3);
}

#[test]
fn gitee_community_source_tag_zip_is_removed_after_real_api_parsing() {
    let repo =
        crate::community::repository_from_coordinates(&Provider::Gitee, "Owner", "Mod", "", "")
            .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
            let server = ApiTestServer::new(vec![("200 OK", r#"[{"tag_name":"v1.8.7.15","assets":[
                {"name":"v1.8.7.15.zip","browser_download_url":"https://gitee.com/Owner/Mod/archive/v1.8.7.15.zip"},
                {"name":"Mod.zip","browser_download_url":"https://gitee.com/Owner/Mod/releases/download/v1.8.7.15/Mod.zip"},
                {"name":"Mod.dll","browser_download_url":"https://gitee.com/Owner/Mod/releases/download/v1.8.7.15/Mod.dll"}
            ]}]"#)]);
            let releases = fetch_releases_from_targets(&api_test_client(), &RepositoryRequest::from(&repo), &server.url,
                vec![(server.url.clone(), None, None)]).await.unwrap().0;
            assert_eq!(releases[0].assets.iter().map(|asset| asset.name.as_str()).collect::<Vec<_>>(), ["Mod.zip", "Mod.dll"]);
            assert_eq!(server.requests().len(), 1);
        });
}

#[tokio::test]
async fn all_providers_paginate_using_raw_response_counts_and_explicit_page_one() {
    let first = serde_json::to_string(
        &(0..100)
            .map(|index| {
                if index == 0 {
                    serde_json::json!({"assets": []})
                } else {
                    serde_json::json!({"tag_name": format!("v1.0.{index}"), "assets": []})
                }
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let last = r#"[{"tag_name":"v2.0.0","assets":[]}]"#;
    for provider in [Provider::Github, Provider::Gitee, Provider::Gitcode] {
        let server = ApiTestServer::new(vec![
            ("200 OK", Box::leak(first.clone().into_boxed_str())),
            ("200 OK", last),
        ]);
        let client = api_test_client();
        let mut repo = api_test_repository();
        repo.provider = provider.clone();
        let releases = crate::releases::pagination::collect_release_pages(|page| {
            let official = crate::providers::repository_release_api_url_page(
                &provider,
                "owner",
                "repo",
                Some(page),
            )
            .unwrap();
            let query = url::Url::parse(&official)
                .unwrap()
                .query()
                .unwrap()
                .to_string();
            let target = format!("{}?{}", server.url, query);
            let client = &client;
            let repo = &repo;
            async move {
                fetch_releases_from_targets(
                    client,
                    repo,
                    &target,
                    vec![(target.clone(), None, None)],
                )
                .await
            }
        })
        .await
        .unwrap();
        assert_eq!(
            releases.len(),
            100,
            "{provider:?}: 99 valid entries on the first page plus one on the second"
        );
        assert_eq!(releases.last().unwrap().tag_name, "v2.0.0");
        let requests = server.requests();
        assert_eq!(requests.len(), 2, "{provider:?}");
        assert!(
            requests[0].starts_with("GET /releases?per_page=100&page=1&"),
            "{}",
            requests[0]
        );
        assert!(
            requests[1].starts_with("GET /releases?per_page=100&page=2&"),
            "{}",
            requests[1]
        );
    }
}

#[tokio::test]
async fn all_providers_advance_api_paths_after_403_or_429() {
    for provider in [Provider::Github, Provider::Gitee, Provider::Gitcode] {
        for status in ["403 Forbidden", "429 Too Many Requests"] {
            for api in ["releases", "tags", "default-branch"] {
                let official_response = match api {
                    "default-branch" => r#"{"default_branch":"main"}"#,
                    _ => "[]",
                };
                let failure_body = if status.starts_with("403") {
                    "Permission denied"
                } else {
                    ""
                };
                let official =
                    ApiTestServer::new(vec![(status, failure_body), ("200 OK", official_response)]);
                let proxy_body = match api {
                    "default-branch" => r#"{"default_branch":"main"}"#,
                    _ => "[]",
                };
                let first_proxy = ApiTestServer::new(vec![(status, failure_body)]);
                let next_proxy = ApiTestServer::new(vec![("200 OK", proxy_body)]);
                let repo = RepositoryRequest {
                    provider: provider.clone(),
                    ..api_test_repository()
                };
                let targets = vec![
                    (official.url.clone(), None, None),
                    (official.url.clone(), Some("test-token"), None),
                    (first_proxy.url.clone(), None, Some("fixture-first".into())),
                    (next_proxy.url.clone(), None, Some("fixture-next".into())),
                ];
                let client = api_test_client();
                let result = match api {
                    "releases" => fetch_releases_from_targets_with_expiry(
                        &client,
                        &repo,
                        &official.url,
                        targets,
                        60,
                        false,
                        Some(30),
                        1,
                    )
                    .await
                    .map(|_| ()),
                    "tags" => fetch_tags_from_targets_with_expiry(
                        &client,
                        &repo,
                        &official.url,
                        targets,
                        300,
                    )
                    .await
                    .map(|_| ()),
                    "default-branch" => fetch_default_branch_from_targets(
                        &client,
                        &repo,
                        &official.url,
                        targets,
                        300,
                    )
                    .await
                    .map(|_| ()),
                    _ => unreachable!(),
                };

                assert!(result.is_ok(), "{provider:?} {status} {api}");
                assert_eq!(official.requests().len(), 1, "{provider:?} {status} {api}");
                assert_eq!(
                    first_proxy.requests().len(),
                    1,
                    "{provider:?} {status} {api}"
                );
                assert_eq!(
                    next_proxy.requests().len(),
                    1,
                    "{provider:?} {status} {api}"
                );
                assert!(
                    first_proxy.requests()[0]
                        .to_ascii_lowercase()
                        .find("authorization:")
                        .is_none()
                );
                assert!(
                    next_proxy.requests()[0]
                        .to_ascii_lowercase()
                        .find("authorization:")
                        .is_none()
                );
            }
        }
    }
}

#[tokio::test]
async fn official_and_proxy_remain_eligible_on_the_next_read_after_403_or_429() {
    for provider in [Provider::Github, Provider::Gitee, Provider::Gitcode] {
        for (status, expected) in [("403 Forbidden", 403), ("429 Too Many Requests", 429)] {
            let headers = "Retry-After: 120\r\nX-RateLimit-Remaining: 0\r\n";
            let official = ApiTestServer::with_headers(
                vec![(status, "Rate Limit Exceeded"); 2],
                std::time::Duration::ZERO,
                headers,
            );
            let proxy = ApiTestServer::with_headers(
                vec![(status, "Rate Limit Exceeded"), ("200 OK", "[]")],
                std::time::Duration::ZERO,
                headers,
            );
            let repo = RepositoryRequest {
                provider: provider.clone(),
                ..api_test_repository()
            };
            let client = api_test_client();
            let targets = vec![
                (official.url.clone(), None, None),
                (proxy.url.clone(), None, Some("fixture-proxy".into())),
            ];
            let error = fetch_releases_from_targets(&client, &repo, &official.url, targets.clone())
                .await
                .unwrap_err();
            assert!(matches!(error, ReleaseError::Status(code) if code.as_u16() == expected));
            assert_eq!(official.requests().len(), 1);
            assert_eq!(proxy.requests().len(), 1);

            fetch_releases_from_targets(&client, &repo, &official.url, targets)
                .await
                .unwrap();
            assert_eq!(official.requests().len(), 2);
            assert_eq!(proxy.requests().len(), 2);
        }
    }
}
