use super::super::test_support::{ApiTestServer, api_test_client, api_test_repository};
use super::*;

const WEB_ONE: &str = r#"{
    "page_num":1,"page_size":100,"page_count":1,"total":1,
    "content":[{
        "tag_name":"v1.0.0","name":"Version 1","description":"Notes",
        "release_status":2,"created_at":"2026-12-01T00:00:00Z","assets":{"links":[]}
    }]
}"#;
const WEB_EMPTY: &str = r#"{"page_num":1,"page_size":100,"page_count":0,"total":0,"content":[]}"#;
const WEB_FIRST_OF_TWO: &str = r#"{
    "page_num":1,"page_size":1,"page_count":2,"total":2,
    "content":[{
        "tag_name":"v1.0.0","name":"Version 1","description":"Notes",
        "release_status":0,"created_at":"2026-12-01T00:00:00Z","assets":{"links":[]}
    }]
}"#;
const WEB_SECOND_OF_TWO: &str = r#"{
    "page_num":2,"page_size":1,"page_count":2,"total":2,
    "content":[{
        "tag_name":"v2.0.0","name":"Version 2","description":"Notes",
        "release_status":2,"created_at":"2026-12-02T00:00:00Z","assets":{"links":[]}
    }]
}"#;

fn gitcode_repository() -> RepositoryRequest {
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitcode;
    repo
}

async fn read_fixture(
    web: &ApiTestServer,
    v5: &ApiTestServer,
    token: Option<&str>,
) -> Vec<ReleaseInfo> {
    let repo = gitcode_repository();
    let route = RepositoryApiRoute::resolve(&repo, "global").unwrap();
    let mut url = Url::parse(&v5.url).unwrap();
    url.query_pairs_mut().append_pair("page", "1");
    let url = url.to_string();
    let base = web.url.replace("/releases", "/api/v2/projects");
    let web_api = GitcodeWebApi::for_test(&base, api_test_client());
    let (releases, _) = fetch_release_snapshot(
        &api_test_client(),
        &repo,
        &route,
        (url.clone(), vec![(url, token, None)]),
        token,
        route.prefers_web(true).then_some(&web_api),
        None,
    )
    .await
    .unwrap();
    releases
}

#[tokio::test]
async fn gitcode_web_single_page_and_real_empty_need_no_v5_or_tags() {
    for (body, count) in [(WEB_ONE, 1), (WEB_EMPTY, 0)] {
        let web = ApiTestServer::new(vec![("200 OK", body)]);
        let v5 = ApiTestServer::new(vec![]);
        assert_eq!(read_fixture(&web, &v5, None).await.len(), count);
        let requests = web.requests();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0]
                .starts_with("GET /api/v2/projects/owner%2Frepo/releases?page=1&per_page=100 ")
        );
        let request = requests[0].to_ascii_lowercase();
        assert!(
            !request.contains("authorization:")
                && !request.contains("cookie:")
                && !request.contains("access_token=")
        );
        assert!(v5.requests().is_empty());
    }
}

#[tokio::test]
async fn gitcode_web_consumes_every_advertised_page_without_v5() {
    let web = ApiTestServer::new(vec![
        ("200 OK", WEB_FIRST_OF_TWO),
        ("200 OK", WEB_SECOND_OF_TWO),
    ]);
    let v5 = ApiTestServer::new(vec![]);
    let releases = read_fixture(&web, &v5, None).await;
    assert_eq!(
        releases
            .iter()
            .map(|r| r.tag_name.as_str())
            .collect::<Vec<_>>(),
        ["v1.0.0", "v2.0.0"]
    );
    assert_eq!(web.requests().len(), 2);
    assert!(web.requests()[1].contains("?page=2&per_page=100 "));
    assert!(v5.requests().is_empty());
}

#[tokio::test]
async fn gitcode_web_second_page_errors_restart_at_v5_page_one() {
    for (status, body) in [
        ("403 Forbidden", "Permission denied"),
        ("429 Too Many Requests", "Retry later"),
        ("503 Service Unavailable", ""),
        ("200 OK", "<html>verify</html>"),
        (
            "200 OK",
            r#"{"page_num":0,"page_size":0,"page_count":0,"total":0,"content":[]}"#,
        ),
        ("200 OK", WEB_FIRST_OF_TWO),
    ] {
        let web = ApiTestServer::new(vec![("200 OK", WEB_FIRST_OF_TWO), (status, body)]);
        let v5 = ApiTestServer::new(vec![(
            "200 OK",
            r#"[{"tag_name":"v3.0.0","prerelease":true}]"#,
        )]);
        let releases = read_fixture(&web, &v5, None).await;
        assert_eq!(
            releases.len(),
            1,
            "no partial web page can survive fallback"
        );
        assert_eq!(releases[0].tag_name, "v3.0.0");
        assert!(releases[0].prerelease);
        let web_requests = web.requests();
        assert_eq!(web_requests.len(), 2, "no retry on a failed web page");
        assert!(web_requests[1].contains("?page=2&per_page=100 "));
        let v5_requests = v5.requests();
        assert_eq!(v5_requests.len(), 1);
        assert!(v5_requests[0].starts_with("GET /releases?page=1 "));
    }
}

#[tokio::test]
async fn failed_progressive_route_clears_preview_and_only_caches_completed_fallback() {
    let mut first: Value = serde_json::from_str(WEB_FIRST_OF_TWO).unwrap();
    first["page_size"] = 10.into();
    first["total"] = 11.into();
    let item = first["content"][0].clone();
    first["content"] = Value::Array(
        (0..10)
            .map(|index| {
                let mut release = item.clone();
                release["tag_name"] = format!("web-{index}").into();
                release
            })
            .collect(),
    );
    let first: &'static str = first.to_string().leak();
    for fail in [true, false] {
        let web = ApiTestServer::new(vec![("200 OK", first), ("429 Too Many Requests", "")]);
        let v5 = ApiTestServer::new(if fail {
            vec![("403 Forbidden", "")]
        } else {
            vec![("200 OK", r#"[{"tag_name":"fallback"}]"#)]
        });
        let repo = gitcode_repository();
        let route = RepositoryApiRoute::resolve(&repo, "global").unwrap();
        let web_api = GitcodeWebApi::for_test(&web.url, api_test_client());
        let client = api_test_client();
        let cache = RepoReleaseCache::default();
        let snapshots = std::sync::Mutex::new(Vec::new());
        let publish = |releases: &[ReleaseInfo]| snapshots.lock().unwrap().push(releases.len());
        let result = cache
            .list_with_expiry("fixture".into(), None, false, || async {
                fetch_release_snapshot(
                    &client,
                    &repo,
                    &route,
                    (v5.url.clone(), vec![(v5.url.clone(), None, None)]),
                    None,
                    Some(&web_api),
                    Some(&publish),
                )
                .await
                .map_err(|error| error.to_string())
            })
            .await;
        let hit = cache
            .list_with_expiry("fixture".into(), None, false, || async {
                Err("miss".into())
            })
            .await;
        if fail {
            assert!(result.is_err());
            assert_eq!(hit.unwrap_err(), "miss");
            assert_eq!(*snapshots.lock().unwrap(), [10, 0]);
        } else {
            assert!(Arc::ptr_eq(&result.unwrap().0, &hit.unwrap().0));
            assert_eq!(*snapshots.lock().unwrap(), [10, 0, 1]);
        }
        assert_eq!(v5.requests().len(), 1);
    }
}

#[tokio::test]
async fn gitcode_switches_from_web_to_v5_to_proxy_without_waiting_for_error_bodies() {
    use std::time::Duration;

    let body_delay = Duration::from_secs(3);
    let web = ApiTestServer::with_body_delay(vec![("429 Too Many Requests", "later")], body_delay);
    let official = ApiTestServer::with_body_delay(vec![("403 Forbidden", "denied")], body_delay);
    let proxy = ApiTestServer::new(vec![("200 OK", r#"[{"tag_name":"v3.0.0"}]"#)]);
    let repo = gitcode_repository();
    let route = RepositoryApiRoute::resolve(&repo, "global").unwrap();
    let web_api = GitcodeWebApi::for_test(&web.url, api_test_client());
    let client = api_test_client();
    let (releases, _) = tokio::time::timeout(
        Duration::from_millis(2500),
        fetch_release_snapshot(
            &client,
            &repo,
            &route,
            (
                official.url.clone(),
                vec![
                    (official.url.clone(), None, None),
                    (proxy.url.clone(), None, Some("fixture-proxy".into())),
                ],
            ),
            None,
            Some(&web_api),
            None,
        ),
    )
    .await
    .expect("GitCode 403/429 must fall back before error bodies arrive")
    .unwrap();
    assert_eq!(releases[0].tag_name, "v3.0.0");
    assert_eq!(web.requests().len(), 1);
    assert_eq!(official.requests().len(), 1);
    assert_eq!(proxy.requests().len(), 1);
}

#[tokio::test]
async fn gitcode_reports_the_last_http_status_when_all_paths_fail() {
    let web = ApiTestServer::new(vec![("429 Too Many Requests", "")]);
    let v5 = ApiTestServer::new(vec![("403 Forbidden", "")]);
    let repo = gitcode_repository();
    let route = RepositoryApiRoute::resolve(&repo, "global").unwrap();
    let web_api = GitcodeWebApi::for_test(&web.url, api_test_client());
    let result = fetch_release_snapshot(
        &api_test_client(),
        &repo,
        &route,
        (v5.url.clone(), vec![(v5.url.clone(), None, None)]),
        None,
        Some(&web_api),
        None,
    )
    .await;
    assert!(matches!(
        result,
        Err(ReleaseError::Status(reqwest::StatusCode::FORBIDDEN))
    ));
    assert_eq!(web.requests().len(), 1);
    assert_eq!(v5.requests().len(), 1);
}

#[tokio::test]
async fn gitcode_default_public_listing_prefers_anonymous_web_even_with_a_token() {
    let web = ApiTestServer::new(vec![("200 OK", WEB_ONE)]);
    let v5 = ApiTestServer::new(vec![]);
    let releases = read_fixture(&web, &v5, Some("dummy-token-not-a-secret")).await;
    assert_eq!(releases[0].tag_name, "v1.0.0");
    let requests = web.requests();
    assert_eq!(requests.len(), 1);
    let request = requests[0].to_ascii_lowercase();
    assert!(!request.contains("dummy-token-not-a-secret"));
    assert!(!request.contains("access_token="));
    assert!(!request.contains("authorization:"));
    assert!(v5.requests().is_empty());
}

#[test]
fn gitcode_default_branch_and_integrity_only_requests_stay_with_v5() {
    let repo = gitcode_repository();
    let route = resolve_release_route(&repo, "global", None, RELEASE_PAGE_SIZE).unwrap();
    assert!(route.route.prefers_web(true));
    assert!(!route.route.prefers_web(false));
    let mut explicit_v5 = repo.clone();
    explicit_v5.network_plan =
        toml::from_str("international = { api = { route = [{ kind = 'official' }] } }").unwrap();
    assert!(
        !resolve_release_route(&explicit_v5, "global", None, RELEASE_PAGE_SIZE)
            .unwrap()
            .route
            .prefers_web(true)
    );
    assert_ne!(route.key, release_cache_key_for_test(&repo, "global", None));
    let v5 = "https://api.atomgit.com/api/v5/repos/owner/repo";
    let targets = route
        .route
        .targets(v5, Some("dummy-token-not-a-secret"))
        .unwrap();
    assert!(
        targets.iter().any(|(url, _, _)| url != v5),
        "v5 proxy fallback must remain available"
    );
    assert!(targets.contains(&(v5.into(), Some("dummy-token-not-a-secret"), None)));
    assert!(targets.iter().all(|(url, token, _)| {
        !url.contains("web-api.gitcode.com") && (url == v5 || token.is_none())
    }));
}
