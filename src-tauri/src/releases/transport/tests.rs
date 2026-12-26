use super::super::test_support::{ApiTestServer, api_test_client};
use super::*;

#[test]
fn cache_expiration_uses_the_longest_remaining_network_or_cdn_lifetime() {
    let now = 1_800_000_000_000;
    let headers = |value: &str| {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::CACHE_CONTROL, value.parse().unwrap());
        headers
    };
    assert_eq!(
        response_cache_expires_at(&headers("max-age=300"), 400, now),
        now + 400_000
    );
    assert_eq!(
        response_cache_expires_at(&headers("max-age=500"), 400, now),
        now + 500_000
    );
    let mut aged = headers("public, s-maxage=500");
    aged.insert("x-oc2-age", "200".parse().unwrap());
    assert_eq!(response_cache_expires_at(&aged, 120, now), now + 300_000);
    aged.insert(
        reqwest::header::CACHE_CONTROL,
        "public, max-age=600, s-maxage=180".parse().unwrap(),
    );
    aged.insert("x-oc2-age", "0".parse().unwrap());
    assert_eq!(response_cache_expires_at(&aged, 120, now), now + 180_000);
}

#[test]
fn response_date_calibrates_cdn_ttl_without_subtracting_age_twice() {
    let now = 1_800_000_000_000;
    let date = chrono::DateTime::from_timestamp_millis(now - 20_000)
        .unwrap()
        .to_rfc2822();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::DATE, date.parse().unwrap());
    headers.insert(
        reqwest::header::CACHE_CONTROL,
        "max-age=300".parse().unwrap(),
    );
    headers.insert("age", "10".parse().unwrap());
    assert_eq!(response_cache_expires_at(&headers, 120, now), now + 280_000);
}

#[test]
fn future_response_date_is_ignored_when_calculating_apparent_age() {
    let now = 1_800_000_000_000;
    let date = chrono::DateTime::from_timestamp_millis(now + 60_000)
        .unwrap()
        .to_rfc2822();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::DATE, date.parse().unwrap());
    headers.insert(
        reqwest::header::CACHE_CONTROL,
        "max-age=300".parse().unwrap(),
    );
    assert_eq!(response_cache_expires_at(&headers, 120, now), now + 300_000);
}

#[test]
fn invalid_or_absent_cache_headers_fall_back_to_the_network_plan() {
    let now = 1_800_000_000_000;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-oc2-cache-control", "no-store".parse().unwrap());
    headers.insert("x-oc2-age", "unknown".parse().unwrap());
    assert_eq!(response_cache_expires_at(&headers, 120, now), now + 120_000);
    headers.insert("x-oc2-cache-control", "public, max-age=90".parse().unwrap());
    headers.insert("x-oc2-age", "120".parse().unwrap());
    assert_eq!(response_cache_expires_at(&headers, 120, now), now + 120_000);
    headers.insert(
        "x-oc2-cache-control",
        "private, max-age=600".parse().unwrap(),
    );
    headers.insert("x-oc2-age", "0".parse().unwrap());
    assert_eq!(response_cache_expires_at(&headers, 120, now), now + 120_000);
}

#[test]
fn standard_cache_headers_are_used_when_proxy_headers_are_absent() {
    let now = 1_800_000_000_000;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::AGE, "30".parse().unwrap());
    headers.insert(
        reqwest::header::CACHE_CONTROL,
        "public, max-age=400".parse().unwrap(),
    );
    assert_eq!(response_cache_expires_at(&headers, 120, now), now + 370_000);
}

#[tokio::test]
async fn successful_api_response_uses_oc2_age_and_cache_control_headers() {
    let server = ApiTestServer::with_headers(
        vec![("200 OK", "[]")],
        std::time::Duration::ZERO,
        "X-OC2-Age: 30\r\nX-OC2-Cache-Control: public, max-age=400\r\n",
    );
    let target =
        RepositoryApiTarget::new(&server.url, &Provider::Github, None).with_cache_seconds(120);
    let (_, expires_at) = fetch_api_with_retries(&api_test_client(), target, |_| Ok(()))
        .await
        .unwrap();
    let remaining = expires_at - crate::release_cache::freshness::now_millis();
    assert!(
        (369_000..=400_000).contains(&remaining),
        "remaining={remaining}ms"
    );
}

#[tokio::test]
async fn successful_api_response_uses_http_age_and_cache_control_headers() {
    let server = ApiTestServer::with_headers(
        vec![("200 OK", "[]")],
        std::time::Duration::ZERO,
        "Age: 30\r\nCache-Control: public, max-age=400\r\n",
    );
    let target =
        RepositoryApiTarget::new(&server.url, &Provider::Github, None).with_cache_seconds(120);
    let (_, expires_at) = fetch_api_with_retries(&api_test_client(), target, |_| Ok(()))
        .await
        .unwrap();
    let remaining = expires_at - crate::release_cache::freshness::now_millis();
    assert!(
        (369_000..=400_000).contains(&remaining),
        "remaining={remaining}ms"
    );
}

#[tokio::test]
async fn release_api_uses_the_client_configured_timeout() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/releases", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "request did not reach fixture");
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => panic!("fixture accept failed: {error}"),
            }
        };
        // Windows accepted sockets inherit the listener's nonblocking mode.
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let mut buffer = [0_u8; 1024];
            let count = socket.read(&mut buffer).unwrap();
            assert!(count > 0 && request.len() + count <= 8192);
            request.extend_from_slice(&buffer[..count]);
        }
        // A configured ten-second API budget must survive the former five-second limit.
        std::thread::sleep(Duration::from_secs(6));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]")
            .unwrap();
    });
    let started = Instant::now();
    let result = fetch_release_api(
        &crate::releases::build_client(Duration::from_secs(10)).unwrap(),
        &url,
        &Provider::Gitee,
        None,
    )
    .await;
    server.join().unwrap();
    assert!(result.unwrap().is_empty());
    assert!(started.elapsed() >= Duration::from_secs(6));
}

#[tokio::test]
async fn release_api_short_custom_client_timeout_is_not_overridden() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/releases", listener.local_addr().unwrap());
    let (request_received_tx, request_received_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        // Admission is shared across parallel tests, some of which hold the
        // Gitee slot for several seconds. This is only the fixture watchdog.
        let accept_deadline = Instant::now() + Duration::from_secs(30);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < accept_deadline);
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => panic!("{error}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let mut buffer = [0; 1024];
            let count = socket.read(&mut buffer).unwrap();
            assert!(count > 0 && request.len() + count <= 8192);
            request.extend_from_slice(&buffer[..count]);
        }
        request_received_tx.send(Instant::now()).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let _ = socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]");
    });
    let result = fetch_release_api(
        &crate::releases::build_client(Duration::from_millis(150)).unwrap(),
        &url,
        &Provider::Gitee,
        None,
    )
    .await;
    // Exclude the shared provider scheduler queue from the HTTP timeout budget.
    let completed = Instant::now();
    let request_received = request_received_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let elapsed = completed.duration_since(request_received);
    server.join().unwrap();
    assert!(
        result.is_err(),
        "a transport override must not extend the caller's timeout"
    );
    assert!(elapsed < Duration::from_millis(450), "elapsed={elapsed:?}");
}

#[tokio::test]
async fn failed_api_requests_do_not_expose_query_credentials() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let client = Client::builder().no_proxy().build().unwrap();
    let url = format!("http://{address}/api?access_token=placeholder-credential");
    let error = fetch_release_api(&client, &url, &Provider::Gitee, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(!error.contains("access_token"));
    assert!(!error.contains("placeholder-credential"));
    assert!(!error.contains(&address.to_string()));
}

#[tokio::test]
async fn release_api_non_rate_limit_failures_try_three_times() {
    for status in ["404 Not Found", "500 Internal Server Error"] {
        let server = ApiTestServer::new(vec![(status, ""); 3]);
        let target = RepositoryApiTarget::new(&server.url, &Provider::Gitee, None);
        let result = fetch_release_api_with_retries(&api_test_client(), target).await;
        assert!(result.is_err());
        assert_eq!(server.requests().len(), 3, "{status}");
    }
}

#[tokio::test]
async fn private_github_asset_projection_keeps_the_api_asset_url() {
    let server = ApiTestServer::new(vec![(
        "200 OK",
        r#"[{"tag_name":"v1.0.0","assets":[{"name":"map.zip","url":"https://api.github.com/repos/owner/repo/releases/assets/123","browser_download_url":"https://github.com/owner/repo/releases/download/v1.0.0/map.zip"}]}]"#,
    )]);
    let target =
        RepositoryApiTarget::new(&server.url, &Provider::Github, None).with_private_assets(true);
    let (releases, _, _) = fetch_release_api_with_retries(&api_test_client(), target)
        .await
        .unwrap();
    assert_eq!(
        releases[0].assets[0].download_url,
        "https://api.github.com/repos/owner/repo/releases/assets/123"
    );
}

#[tokio::test]
async fn release_api_429_stops_retries_on_the_current_target() {
    let server = ApiTestServer::new(vec![("429 Too Many Requests", ""); 3]);
    let target = RepositoryApiTarget::new(&server.url, &Provider::Github, None);
    let error = fetch_release_api_with_retries(&api_test_client(), target)
        .await
        .unwrap_err();
    assert_eq!(release_error_kind(&error), "http_429");
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn release_api_403_and_429_stop_retries_on_the_current_target() {
    for status in ["403 Forbidden", "429 Too Many Requests"] {
        let server = ApiTestServer::new(vec![(status, ""); 3]);
        let target = RepositoryApiTarget::new(&server.url, &Provider::Github, None);
        let error = fetch_release_api_with_retries(&api_test_client(), target)
            .await
            .unwrap_err();
        assert!(error.should_advance_network_path(), "{status}: {error:?}");
        assert_eq!(server.requests().len(), 1, "{status}");
    }
}

#[tokio::test]
async fn gitcode_release_api_429_ends_the_target_on_its_first_response() {
    let server = ApiTestServer::new(vec![(
        "429 Too Many Requests",
        r#"{"error_code":429,"error_message":"The number of times the user invokes this API is too large."}"#,
    )]);
    let target = RepositoryApiTarget::new(&server.url, &Provider::Gitcode, None);
    let error = fetch_release_api_with_retries(&api_test_client(), target)
        .await
        .unwrap_err();
    assert_eq!(release_error_kind(&error), "http_429");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn default_repository_api_plan_respects_the_snapshot_order_and_registry() {
    use crate::network_policy::{NetworkPolicy, Step};

    let mut repo = crate::releases::test_support::api_test_repository();
    repo.provider = Provider::Github;
    let official = "https://api.github.com/repos/a/b/releases?per_page=100&page=2";
    let mut policy = NetworkPolicy::shared().unwrap().clone();
    let plan_id = policy
        .plan("github-global", &Provider::Github)
        .unwrap()
        .id
        .clone();
    let plan = policy.plans.get_mut(&plan_id).unwrap();
    plan.api.route = vec![
        Step::Proxy {
            id: "gh-api-public-eo-cf".into(),
        },
        Step::Proxy {
            id: "fixture-preferred-api".into(),
        },
        Step::Official,
    ];
    let proxy = policy.proxies.get_mut("gh-api-public-eo-cf").unwrap();
    proxy.template = "https://alternate.example/{url_path}".into();
    proxy.use_cloudflare_preferred_ip = false;
    let mut sibling = proxy.clone();
    sibling.id = "fixture-preferred-api".into();
    sibling.use_cloudflare_preferred_ip = true;
    policy.proxies.insert(sibling.id.clone(), sibling);
    NetworkPolicy::with_snapshot(std::sync::Arc::new(policy), || {
        for token in [Some("test-token"), None] {
            assert_eq!(
                repository_api_targets(&repo, "global", official, token).unwrap(),
                [
                    (
                        "https://alternate.example/repos/a/b/releases?per_page=100&page=2".into(),
                        None,
                        Some("gh-api-public-eo-cf".into()),
                    ),
                    (official.into(), token, None),
                ]
            );
        }
    });
}

#[test]
fn repository_api_plan_uses_the_requested_region_for_each_call() {
    let mut repo = crate::releases::test_support::api_test_repository();
    repo.provider = Provider::Github;
    repo.kind = crate::models::RepositoryKind::Map;
    repo.network_plan = toml::from_str(
        "mainland = { id = 'github-cn', api = { route = [{ kind = 'proxy', id = 'gh-api-public-eo-cf' }] } }\ninternational = { id = 'github-global', api = { route = [{ kind = 'official' }] } }",
    )
    .unwrap();
    let official = "https://api.github.com/repos/user/repo/releases?per_page=100&page=2";
    for region in ["cn", "global", "cn"] {
        let targets =
            repository_api_targets(&repo, region, official, Some("never-forward-this")).unwrap();
        let urls = targets
            .iter()
            .map(|(url, _, _)| url.as_str())
            .collect::<Vec<_>>();
        if region == "cn" {
            assert_eq!(
                urls,
                ["https://ghapi.ch3ng.top/repos/user/repo/releases?per_page=100&page=2"]
            );
        } else {
            assert_eq!(urls, [official]);
        }
        for (url, token, proxy_id) in &targets {
            assert_eq!(*token, (url == official).then_some("never-forward-this"));
            assert_eq!(
                proxy_id.as_deref(),
                (url != official).then_some("gh-api-public-eo-cf")
            );
        }
    }
}

#[test]
fn repository_api_plan_can_exclude_official_without_forwarding_credentials() {
    let mut proxies = String::from("schema_version = 1\n");
    for (id, host) in [("oc2ghapi-eo", "edgeone"), ("oc2ghapi-cf", "cloudflare")] {
        proxies.push_str(&format!(
            "[[proxies]]\nid = '{id}'\nname = '{id}'\nprovider = 'github'\nintent = 'api'\naccess = 'public'\ntemplate = 'https://{host}.example/{{url_path}}'\ntoken_transport = 'matching_platform_token'\n"
        ));
    }
    let policy = NetworkPolicy::parse(
        "schema_version = 1\n[[proxy_sources]]\nid = 'fixture'\nurl = 'proxies/api.toml'",
        &std::collections::BTreeMap::from([("proxies/api.toml".into(), proxies)]),
        r#"schema_version = 1
[[request_plans]]
id = 'fixture'
type = 'map'
provider = 'github'
access = 'public'
api = { route = [{ kind = 'official' }], max_parallelism = 1 }
release = { route = [{ kind = 'direct' }], max_parallelism = 1 }
raw = { route = [{ kind = 'direct' }], max_parallelism = 1 }"#,
    )
    .unwrap();
    let mut repo = crate::releases::test_support::api_test_repository();
    repo.provider = Provider::Github;
    repo.kind = RepositoryKind::Map;
    let official = "https://api.github.com/repos/user/repo/releases?per_page=100&page=2";
    repo.network_plan = toml::from_str(
        "international = { id = 'fixture', api = { route = [{ kind = 'proxy', id = 'oc2ghapi-edgeone' }, { kind = 'proxy', id = 'oc2ghapi-cloudflare' }] } }",
    )
    .unwrap();
    let targets = NetworkPolicy::with_snapshot(std::sync::Arc::new(policy), || {
        repository_api_targets(&repo, "global", official, Some("never-forward-this")).unwrap()
    });
    assert_eq!(
        targets
            .iter()
            .map(|(url, token, proxy_id)| (url.as_str(), *token, proxy_id.as_deref()))
            .collect::<Vec<_>>(),
        [
            (
                "https://edgeone.example/repos/user/repo/releases?per_page=100&page=2",
                None,
                Some("oc2ghapi-eo"),
            ),
            (
                "https://cloudflare.example/repos/user/repo/releases?per_page=100&page=2",
                None,
                Some("oc2ghapi-cf"),
            ),
        ],
    );
}
