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

    let resolved = resolve_release_route(&repo, "cn", None).unwrap();
    let (first, targets) = resolved.first;
    let second = release_page_url(&repo, 2).unwrap();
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
        for (target, _) in targets {
            let target = Url::parse(&target).unwrap();
            assert_eq!(target.path(), "/repos/MixedOwner/Mixed-Repository/releases");
            assert!(
                target
                    .query_pairs()
                    .any(|(name, value)| name == "page" && value == page)
            );
        }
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
        description: String::new(),
        enabled: true,
        regions: vec![],
    };
    let proxy_step = PlanStep::Proxy {
        id: proxy.id.clone(),
    };
    policy.proxies.insert(proxy.id.clone(), proxy);
    for (plan_id, route) in [
        (
            "github-public",
            vec![PlanStep::Official, proxy_step.clone()],
        ),
        ("qingyuqingxue-map-proxy-only", vec![proxy_step]),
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
        let authenticated = release_cache_key_for_test(&mod_repo, "cn", Some("fixture-a"));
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

        map_repo.network_plan =
            toml::from_str("mainland = 'qingyuqingxue-map-proxy-only'").unwrap();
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
            .map(|url| (url, None))
            .collect();
        let client = &client;
        let repo = &repo;
        async move {
            let result =
                fetch_releases_from_targets(client, repo, &official, targets, global_gate())
                    .await?;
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
        (official.url.clone(), None),
        (official.url.clone(), Some("test-token")),
        (proxy.url.clone(), None),
    ];
    assert!(
        fetch_releases_from_targets(
            &api_test_client(),
            &api_test_repository(),
            &official.url,
            targets,
            &ApiRateGate::default(),
        )
        .await
        .is_ok()
    );
    assert_eq!(official.requests().len(), 1);
    assert!(proxy.requests().is_empty());
}

#[tokio::test]
async fn release_api_fallback_gets_a_fresh_timeout_and_keeps_token_on_official_request() {
    use std::time::{Duration, Instant};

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
        (official.url.clone(), Some("local-test-credential")),
        (proxy.url.clone(), None),
    ];
    let client = crate::releases::build_client(timeout).unwrap();
    let mut repo = api_test_repository();
    repo.provider = Provider::Github;
    let started = Instant::now();
    let (releases, received) = fetch_releases_from_targets(
        &client,
        &repo,
        &official.url,
        targets,
        &ApiRateGate::default(),
    )
    .await
    .unwrap();
    assert!(started.elapsed() >= timeout);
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
async fn rate_limited_official_403_locks_the_channel_and_falls_back_to_proxy() {
    let official = ApiTestServer::new(vec![("403 Forbidden", "Rate Limit Exceeded")]);
    let proxy = ApiTestServer::new(vec![("200 OK", "[]")]);
    let gate = ApiRateGate::default();
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitee;
    let (releases, received) = fetch_releases_from_targets(
        &api_test_client(),
        &repo,
        &official.url,
        vec![(official.url.clone(), None), (proxy.url.clone(), None)],
        &gate,
    )
    .await
    .unwrap();

    assert!(releases.is_empty());
    assert_eq!(received, 0);
    assert_eq!(official.requests().len(), 1);
    assert_eq!(proxy.requests().len(), 1);
    assert!(
        gate.check(&Provider::Gitee, crate::api_rate_gate::GateKind::Anonymous)
            .is_err()
    );
}

#[tokio::test]
async fn gitee_official_403_skips_token_and_proxy_success_stops_fallback() {
    let official = ApiTestServer::new(vec![("403 Forbidden", "")]);
    let proxy = ApiTestServer::new(vec![("500 Internal Server Error", ""), ("200 OK", "[]")]);
    let remaining = ApiTestServer::new(vec![("200 OK", "[]")]);
    let targets = vec![
        (official.url.clone(), None),
        (official.url.clone(), Some("test-token")),
        (proxy.url.clone(), None),
        (remaining.url.clone(), None),
    ];
    assert!(
        fetch_releases_from_targets(
            &api_test_client(),
            &api_test_repository(),
            &official.url,
            targets,
            &ApiRateGate::default(),
        )
        .await
        .is_ok()
    );
    assert_eq!(official.requests().len(), 1);
    assert_eq!(proxy.requests().len(), 2);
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
        (official.url.clone(), None),
        (proxy.url.clone(), None),
        (remaining.url.clone(), None),
    ];
    let (releases, received) = fetch_releases_from_targets(
        &api_test_client(),
        &api_test_repository(),
        &official.url,
        targets,
        &ApiRateGate::default(),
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
    let targets = vec![(official.url.clone(), None), (proxy.url.clone(), None)];
    assert!(
        fetch_releases_from_targets(
            &api_test_client(),
            &api_test_repository(),
            &official.url,
            targets,
            &ApiRateGate::default(),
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
                vec![(server.url.clone(), None)], &ApiRateGate::default()).await.unwrap().0;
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
        let gate = &ApiRateGate::default();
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
                    vec![(target.clone(), None)],
                    gate,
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
                    (official.url.clone(), None),
                    (official.url.clone(), Some("test-token")),
                    (first_proxy.url.clone(), None),
                    (next_proxy.url.clone(), None),
                ];
                let client = api_test_client();
                let gate = ApiRateGate::default();
                let result = match api {
                    "releases" => {
                        fetch_releases_from_targets(&client, &repo, &official.url, targets, &gate)
                            .await
                            .map(|_| ())
                    }
                    "tags" => fetch_tags_from_targets_with_expiry(
                        &client,
                        &repo,
                        &official.url,
                        targets,
                        &gate,
                        300,
                    )
                    .await
                    .map(|_| ()),
                    "default-branch" => fetch_default_branch_from_targets(
                        &client,
                        &repo,
                        &official.url,
                        targets,
                        &gate,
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
async fn official_429_falls_back_to_next_network_path_for_gitcode_map_sources() {
    let official = ApiTestServer::new(vec![("429 Too Many Requests", ""), ("200 OK", "[]")]);
    let proxy = ApiTestServer::new(vec![("200 OK", "[{\"tag_name\":\"v1.0.0\"}]")]);
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitcode;
    repo.kind = crate::models::RepositoryKind::Map;
    let gate = ApiRateGate::default();
    let (releases, received) = fetch_releases_from_targets(
        &api_test_client(),
        &repo,
        &official.url,
        vec![(official.url.clone(), None), (proxy.url.clone(), None)],
        &gate,
    )
    .await
    .unwrap();

    assert_eq!(received, 1);
    assert_eq!(releases[0].tag_name, "v1.0.0");
    assert_eq!(official.requests().len(), 1);
    assert_eq!(proxy.requests().len(), 1);
    assert!(
        gate.check(
            &Provider::Gitcode,
            crate::api_rate_gate::GateKind::Anonymous
        )
        .is_err()
    );
}

#[tokio::test]
async fn gitcode_429_routes_around_a_cooling_official_across_repositories_and_default_branch() {
    let official = ApiTestServer::new(vec![("429 Too Many Requests", ""), ("200 OK", "[]")]);
    let limited_proxy = ApiTestServer::new(vec![("429 Too Many Requests\r\nRetry-After: 120", "")]);
    let working_proxy = ApiTestServer::new(vec![
        ("200 OK", r#"[{"tag_name":"v1.0.0"}]"#),
        ("200 OK", r#"[{"tag_name":"v2.0.0"}]"#),
        ("200 OK", r#"{"default_branch":"main"}"#),
    ]);
    let gate = ApiRateGate::default();
    let client = api_test_client();
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitcode;
    let targets = |official_url: &str, page: u32| {
        vec![
            (official_url.to_owned(), None),
            (format!("{}?page={page}", limited_proxy.url), None),
            (format!("{}?page={page}", working_proxy.url), None),
        ]
    };
    let (releases, _) = fetch_releases_from_targets(
        &client,
        &repo,
        &official.url,
        targets(&official.url, 1),
        &gate,
    )
    .await
    .unwrap();
    assert_eq!(releases[0].tag_name, "v1.0.0");
    assert_eq!(official.requests().len(), 1);
    assert_eq!(limited_proxy.requests().len(), 1);
    let address = format!("{}?page=2", official.url);
    repo.id = "another-gitcode-repo".into();
    repo.repository = "AnotherRepo".into();
    let (releases, _) =
        fetch_releases_from_targets(&client, &repo, &address, targets(&address, 2), &gate)
            .await
            .unwrap();
    assert_eq!(releases[0].tag_name, "v2.0.0");
    let branch = fetch_default_branch_from_targets(
        &client,
        &repo,
        &address,
        targets(&address, 2),
        &gate,
        300,
    )
    .await
    .unwrap();
    assert_eq!(branch, "main");
    assert_eq!(official.requests().len(), 1);
    assert_eq!(limited_proxy.requests().len(), 1);
    assert_eq!(working_proxy.requests().len(), 3);

    let error = fetch_releases_from_targets(
        &client,
        &repo,
        &address,
        vec![(address.clone(), None)],
        &gate,
    )
    .await
    .unwrap_err();
    assert_eq!(error.to_string(), "source.apiRateLimited");
    assert_eq!(official.requests().len(), 1);
    assert!(
        fetch_releases_from_targets(
            &client,
            &repo,
            &address,
            vec![(address.clone(), Some("fixture-token"))],
            &gate
        )
        .await
        .is_ok()
    );
    assert_eq!(official.requests().len(), 2);
}

#[tokio::test]
async fn gitcode_proxy_429_does_not_cool_official_and_plain_official_403_does_not_cool() {
    let official = ApiTestServer::new(vec![
        ("403 Forbidden", "Permission denied"),
        ("200 OK", "[]"),
    ]);
    let proxy = ApiTestServer::new(vec![("429 Too Many Requests", "")]);
    let gate = ApiRateGate::default();
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitcode;
    let targets = vec![(proxy.url.clone(), None), (official.url.clone(), None)];
    let client = api_test_client();
    assert_eq!(
        fetch_releases_from_targets(&client, &repo, &official.url, targets, &gate)
            .await
            .unwrap_err()
            .to_string(),
        "source.apiRateLimited"
    );
    assert!(
        fetch_releases_from_targets(
            &client,
            &repo,
            &official.url,
            vec![(official.url.clone(), None)],
            &gate
        )
        .await
        .is_ok()
    );
    assert_eq!(proxy.requests().len(), 1);
    assert_eq!(official.requests().len(), 2);
}
