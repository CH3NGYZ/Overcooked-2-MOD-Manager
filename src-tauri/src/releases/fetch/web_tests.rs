use super::super::test_support::{ApiTestServer, api_test_client, api_test_repository};
use super::*;
use std::time::Duration;

fn page_url(base: &str, number: u32, size: u32) -> String {
    format!("{base}?per_page={size}&page={number}")
}

fn web_page(number: u32, size: u32, total: u32, tags: &[&str]) -> &'static str {
    serde_json::json!({
        "page_num": number, "page_size": size, "total": total, "page_count": total.div_ceil(size),
        "content": tags.iter().map(|tag| serde_json::json!({
            "tag_name": tag, "name": "Version", "description": "Notes", "release_status": 2,
            "created_at": "2026-12-01T00:00:00Z", "assets": { "links": [] },
        })).collect::<Vec<_>>(),
    })
    .to_string()
    .leak()
}

#[tokio::test]
async fn initial_race_admits_three_four_or_five_without_starting_reserve() {
    for count in [3, 4, 6] {
        let fixtures: Vec<_> = (0..count)
            .map(|index| {
                ApiTestServer::with_body_delay(
                    vec![("200 OK", r#"[{"tag_name":"winner"}]"#)],
                    Duration::from_millis(if index == 0 { 180 } else { 500 }),
                )
            })
            .collect();
        let targets = fixtures
            .iter()
            .map(|srv| (page_url(&srv.url, 1, 30), None, None))
            .collect();
        let repo = api_test_repository();
        let client = api_test_client();
        let (rows, count_received, _) = tokio::time::timeout(
            Duration::from_millis(480),
            fetch_releases_from_targets_with_expiry(
                &client,
                &repo,
                &fixtures[0].url,
                targets,
                60,
                false,
                Some(30),
                5,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!((rows[0].tag_name.as_str(), count_received), ("winner", 1));
        for (index, fixture) in fixtures.iter().enumerate() {
            let requests = fixture.requests();
            assert_eq!(
                requests.len(),
                usize::from(index < 5),
                "route {index} / {count}"
            );
            if let Some(first) = requests.first() {
                assert!(first.starts_with("GET /releases?per_page=30&page=1 "));
            }
        }
    }
}

#[tokio::test]
async fn invalid_fast_response_admits_the_sixth_route_and_later_page_starts_after_winner() {
    let first = ApiTestServer::with_body_delay(
        vec![("200 OK", r#"{"error":"not a list"}"#)],
        Duration::from_millis(90),
    );
    let slow: Vec<_> = (0..4)
        .map(|_| ApiTestServer::with_body_delay(vec![("200 OK", "[]")], Duration::from_secs(1)))
        .collect();
    let reserve = ApiTestServer::new(vec![(
        "200 OK",
        r#"[{"tag_name":"new"},{"tag_name":"old"}]"#,
    )]);
    let second = ApiTestServer::new(vec![
        ("200 OK", r#"[{"tag_name":"old"},{"tag_name":"older"}]"#),
        ("200 OK", "[]"),
    ]);
    let client = api_test_client();
    let repo = api_test_repository();
    let seen = std::sync::Mutex::new(Vec::new());
    let publish = |page: AcceptedPage<'_>, releases: &[ReleaseInfo]| {
        seen.lock()
            .unwrap()
            .push((page.number, page.size, releases.len()));
    };
    let (rows, _) = tokio::time::timeout(
        Duration::from_millis(800),
        super::super::pagination::collect_release_window(
            2,
            None,
            |page, size| {
                let fixtures: Vec<_> = if page == 1 {
                    std::iter::once(&first)
                        .chain(&slow)
                        .chain(std::iter::once(&reserve))
                        .collect()
                } else {
                    assert_eq!(seen.lock().unwrap().len(), page as usize - 1);
                    vec![&second]
                };
                let targets = fixtures
                    .iter()
                    .map(|srv| (page_url(&srv.url, page, size), None, None))
                    .collect();
                fetch_releases_from_targets_with_expiry(
                    &client,
                    &repo,
                    &first.url,
                    targets,
                    60,
                    false,
                    Some(size),
                    5,
                )
            },
            Some(&publish),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        rows.iter().map(|r| r.tag_name.as_str()).collect::<Vec<_>>(),
        ["new", "old", "older"]
    );
    assert_eq!(*seen.lock().unwrap(), [(1, 2, 2), (2, 2, 3), (3, 2, 3)]);
    assert_eq!(first.requests().len(), 1);
    assert_eq!(reserve.requests().len(), 1);
    assert!(slow.iter().all(|server| server.requests().len() == 1));
    assert!(second.requests()[1].contains("per_page=2&page=3 "));
}

async fn gitcode_listing(
    v5: &ApiTestServer,
    web: &ApiTestServer,
    size: u32,
) -> Result<Vec<ReleaseInfo>, ReleaseError> {
    let api = GitcodeWebApi::for_test(&web.url, api_test_client());
    let client = api_test_client();
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitcode;
    collect_listing(&repo, 60, size, None, None, Some(&api), |page, size| {
        fetch_releases_from_targets_with_expiry(
            &client,
            &repo,
            &v5.url,
            vec![(page_url(&v5.url, page, size), Some("fixture-token"), None)],
            60,
            false,
            Some(size),
            5,
        )
    })
    .await
    .map(|(releases, _)| releases)
}

#[tokio::test]
async fn gitcode_later_v5_failure_cannot_mix_pages_or_use_web_fallback() {
    let v5 = ApiTestServer::new(vec![
        ("200 OK", r#"[{"tag_name":"new"},{"tag_name":"old"}]"#),
        ("429 Too Many Requests", "retry later"),
    ]);
    let web = ApiTestServer::new(vec![("200 OK", web_page(1, 2, 1, &["different"]))]);
    assert!(gitcode_listing(&v5, &web, 2).await.is_err());
    assert!(v5.requests()[1].contains("per_page=2&page=2 "));
    assert!(web.requests().is_empty());
}

#[tokio::test]
async fn gitcode_web_restarts_from_page_one_only_if_no_v5_page_is_accepted() {
    let v5 = ApiTestServer::new(vec![("403 Forbidden", "denied")]);
    let web = ApiTestServer::new(vec![
        ("200 OK", web_page(1, 2, 3, &["new", "old"])),
        ("200 OK", web_page(2, 2, 3, &["older"])),
    ]);
    let releases = gitcode_listing(&v5, &web, 2).await.unwrap();
    assert_eq!(
        releases
            .iter()
            .map(|r| r.tag_name.as_str())
            .collect::<Vec<_>>(),
        ["new", "old", "older"]
    );
    assert_eq!(v5.requests().len(), 1);
    let requests = web.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].starts_with("GET /releases/owner%2Frepo/releases?page=1&per_page=2 "));
    assert!(requests[1].contains("page=2&per_page=2 "));
    for request in requests {
        let request = request.to_ascii_lowercase();
        assert!(
            !request.contains("fixture-token")
                && !request.contains("authorization:")
                && !request.contains("cookie:")
        );
    }
}

#[tokio::test]
async fn gitcode_empty_web_fallback_is_not_a_complete_listing() {
    let v5 = ApiTestServer::new(vec![("403 Forbidden", "denied")]);
    let web = ApiTestServer::new(vec![("200 OK", web_page(1, 2, 0, &[]))]);
    assert!(
        matches!(gitcode_listing(&v5, &web, 2).await, Err(ReleaseError::Status(status)) if status.as_u16() == 403)
    );
    assert_eq!(web.requests().len(), 1);
}

#[tokio::test]
async fn capped_mod_window_requests_three_without_overfetch_and_does_not_seed_map_cache() {
    let server = ApiTestServer::new(vec![(
        "200 OK",
        r#"[{"tag_name":"a"},{"tag_name":"b"},{"tag_name":"c"}]"#,
    )]);
    let client = api_test_client();
    let repo = api_test_repository();
    let (rows, _) = super::super::pagination::collect_release_window(
        30,
        Some(3),
        |page, size| {
            fetch_releases_from_targets_with_expiry(
                &client,
                &repo,
                &server.url,
                vec![(page_url(&server.url, page, size), None, None)],
                60,
                false,
                Some(size),
                5,
            )
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(rows.len(), 3);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].contains("per_page=3&page=1 "));
    let route = resolve_release_route(&repo, "global", None, 3).unwrap();
    assert_ne!(
        route.key,
        resolve_release_route(&repo, "global", None, 30)
            .unwrap()
            .key
    );
}

#[tokio::test]
async fn last_page_failure_does_not_publish_success_or_fill_cache() {
    let server = ApiTestServer::new(vec![
        ("200 OK", r#"[{"tag_name":"one"}]"#),
        ("403 Forbidden", "denied"),
    ]);
    let client = api_test_client();
    let repo = api_test_repository();
    let cache = RepoReleaseCache::default();
    let result = cache
        .list_with_expiry("fixture".into(), None, false, || async {
            super::super::pagination::collect_release_window(
                1,
                None,
                |page, size| {
                    fetch_releases_from_targets_with_expiry(
                        &client,
                        &repo,
                        &server.url,
                        vec![(page_url(&server.url, page, size), None, None)],
                        60,
                        false,
                        Some(size),
                        5,
                    )
                },
                None,
            )
            .await
            .map_err(|error| error.to_string())
        })
        .await;
    assert!(result.is_err());
    assert_eq!(server.requests().len(), 2);
    assert_eq!(
        cache
            .list_with_expiry("fixture".into(), None, false, || async {
                Err("miss".into())
            })
            .await
            .unwrap_err(),
        "miss"
    );
}

#[test]
fn gitcode_default_branch_and_integrity_only_requests_stay_with_v5() {
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitcode;
    let route = resolve_release_route(&repo, "global", None, RELEASE_PAGE_SIZE).unwrap();
    assert!(route.route.allows_web_fallback(true));
    assert!(!route.route.allows_web_fallback(false));
    let mut explicit_v5 = repo.clone();
    explicit_v5.network_plan =
        toml::from_str("international = { api = { route = [{ kind = 'official' }] } }").unwrap();
    assert!(
        !resolve_release_route(&explicit_v5, "global", None, RELEASE_PAGE_SIZE)
            .unwrap()
            .route
            .allows_web_fallback(true)
    );
    let v5 = "https://api.atomgit.com/api/v5/repos/owner/repo";
    let targets = route.route.targets(v5, Some("fixture-token")).unwrap();
    assert!(targets.iter().any(|(url, _, _)| url != v5));
    assert!(targets.contains(&(v5.into(), Some("fixture-token"), None)));
    assert!(
        targets
            .iter()
            .all(|(url, token, _)| !url.contains("web-api.gitcode.com")
                && (url == v5 || token.is_none()))
    );
}
