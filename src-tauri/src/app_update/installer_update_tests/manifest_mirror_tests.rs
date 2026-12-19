use super::*;

#[test]
fn official_mirrors_can_share_a_manifest_and_plan_by_package_provider() {
    for manifest_provider in INSTALLER_PROVIDERS {
        for package_provider in INSTALLER_PROVIDERS {
            let mut document = fixture(package_provider.clone());
            if package_provider == Provider::Gitcode {
                // Both the current and the historical official GitCode repository are valid.
                document["platforms"]["windows-x86_64-nsis"]["url"] =
                    "https://gitcode.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/download/v9.0.0/OC2ModManager_9.0.0_x64-setup.exe".into();
            }
            let info = inspect_installer_manifest(
                &direct(manifest_provider.clone()),
                &document,
                target(),
                &semver::Version::new(1, 0, 0),
            )
            .unwrap()
            .unwrap();
            assert_eq!(info.provider, Some(package_provider.clone()));
            let candidates = package_channels(&info, InstallerRegion::MainlandChina);
            assert_eq!(
                candidates.len(),
                if package_provider == Provider::Github {
                    3
                } else {
                    1
                }
            );
            assert_eq!(candidates[0].route, AssetDownloadRoute::Direct);
            assert_eq!(
                Some(candidates[0].endpoint.as_str()),
                info.installer_url.as_deref()
            );
        }
    }
}

fn json(document: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&document).unwrap()
}

fn mainland(server: &Server) -> Vec<InstallerChannel> {
    installer_manifest_sources(None, InstallerRegion::MainlandChina)
        .into_iter()
        .map(|mut channel| {
            channel.endpoint = format!("{}/{}", server.base, channel.id);
            channel
        })
        .collect()
}

async fn discover(
    channels: &[InstallerChannel],
    current: &str,
    statuses: &mut Vec<AppUpdateChannelStatus>,
) -> Result<Option<AppUpdateInfo>, String> {
    compare_all_installer_manifest_routes(
        &client(),
        channels,
        target(),
        &semver::Version::parse(current).unwrap(),
        || false,
        |status| statuses.push(status),
    )
    .await
}

#[tokio::test]
async fn direct_manifests_start_together_and_equal_signed_releases_keep_region_priority() {
    let server = Server::new(HashMap::from([
        (
            "/gitee-direct".into(),
            delayed(200, json(fixture(Provider::Gitee)), 100),
        ),
        (
            "/gitcode-direct".into(),
            response(200, json(fixture(Provider::Gitcode))),
        ),
        (
            "/github-direct".into(),
            response(200, json(fixture(Provider::Github))),
        ),
    ]));
    let mut statuses = Vec::new();
    let info = discover(&mainland(&server), "1.0.0", &mut statuses)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info.provider, Some(Provider::Gitee));
    assert_eq!(info.body.as_deref(), Some("Release notes"));
    assert_eq!(statuses.len(), 6);
    assert!(statuses[..3].iter().all(|s| s.status == "checking"));
    assert!(statuses[3..].iter().all(|s| s.status == "update_available"));
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    for request in requests.iter() {
        assert_anonymous(request);
        let request = request.to_ascii_lowercase();
        assert!(request.contains("cache-control: no-cache, no-store"));
        assert!(request.contains("pragma: no-cache"));
        assert!(!request.contains("if-none-match:"));
    }
}

#[tokio::test]
async fn slow_newer_manifest_wins_over_stale_or_current_mirrors_even_without_a_package() {
    let mut older = fixture(Provider::Gitee);
    older["version"] = "8.0.0".into();
    older["platforms"][target().manifest_key()]["url"] =
        "https://gitee.com/ch3ngyz/Overcooked-2-MOD-Manager/releases/download/v8.0.0/OC2ModManager_8.0.0_x64-setup.exe".into();
    for field in [None, Some("signature"), Some("url"), Some("platform")] {
        let mut latest = fixture(Provider::Github);
        let key = target().manifest_key();
        match field {
            Some("platform") => {
                latest["platforms"].as_object_mut().unwrap().remove(&key);
            }
            Some(field) => {
                latest["platforms"][&key]
                    .as_object_mut()
                    .unwrap()
                    .remove(field);
            }
            None => {}
        }
        let server = Server::new(HashMap::from([
            ("/gitee-direct".into(), response(200, json(older.clone()))),
            (
                "/gitcode-direct".into(),
                response(200, json(serde_json::json!({"version":"1.0.0"}))),
            ),
            ("/github-direct".into(), delayed(200, json(latest), 35)),
        ]));
        let info = discover(&mainland(&server), "1.0.0", &mut Vec::new())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(info.version, "9.0.0");
        assert_eq!(info.source_channel.as_deref(), Some("github-direct"));
        assert_eq!(info.has_signed_package(), field.is_none());
    }
}

#[tokio::test]
async fn same_version_prefers_a_signed_package_and_never_needs_a_proxy_if_direct_succeeds() {
    let mut unsigned = fixture(Provider::Gitee);
    unsigned["platforms"][target().manifest_key()]["signature"] = " ".into();
    let server = Server::new(HashMap::from([
        ("/gitee-direct".into(), response(200, json(unsigned))),
        ("/gitcode-direct".into(), response(503, Vec::new())),
        (
            "/github-direct".into(),
            response(200, json(fixture(Provider::Github))),
        ),
    ]));
    let mut channels = mainland(&server);
    channels.push(server.route("/blocked", Some("release")));
    let mut statuses = Vec::new();
    let info = discover(&channels, "1.0.0", &mut statuses)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info.provider, Some(Provider::Github));
    assert!(info.has_signed_package());
    assert!(
        statuses
            .iter()
            .any(|s| s.id == "github-proxy:release" && s.status == "skipped")
    );
    assert_eq!(server.requests.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn transient_direct_failure_recovers_on_retry_without_any_policy_or_proxies() {
    let server = Server::fail_once(
        HashMap::from([(
            "/github".into(),
            response(200, json(fixture(Provider::Github))),
        )]),
        "/github",
    );
    let channel = server.route("/github", None);
    let mut statuses = Vec::new();
    let info = discover(&[channel], "1.0.0", &mut statuses)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info.version, "9.0.0");
    assert_eq!(server.paths(), ["/github", "/github"]);
    assert_eq!(
        statuses
            .iter()
            .map(|s| s.status.as_str())
            .collect::<Vec<_>>(),
        ["checking", "failed", "checking", "update_available"]
    );
}

#[tokio::test]
async fn timed_out_direct_gets_a_fresh_retry_budget_and_the_best_fallback_wins() {
    let server = Server::new(HashMap::from([
        (
            "/slow".into(),
            delayed(200, json(fixture(Provider::Github)), 700),
        ),
        (
            "/current".into(),
            response(200, json(serde_json::json!({"version":"1.0.0"}))),
        ),
        (
            "/new".into(),
            delayed(200, json(fixture(Provider::Github)), 45),
        ),
    ]));
    let channels = [
        server.route("/slow", None),
        server.route("/current", Some("current")),
        server.route("/new", Some("new")),
    ];
    let timeout = Duration::from_millis(300);
    let mut statuses = Vec::new();
    let result = compare_all_installer_manifest_routes(
        &reqwest::Client::builder()
            .no_proxy()
            .timeout(timeout)
            .build()
            .unwrap(),
        &channels,
        target(),
        &semver::Version::new(1, 0, 0),
        || false,
        |s| statuses.push(s),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.source_channel.as_deref(), Some("github-proxy:new"));
    assert!(
        statuses
            .iter()
            .any(|s| s.id == "/slow" && s.status == "failed")
    );
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.starts_with("GET /slow "))
            .count(),
        2
    );
}

#[tokio::test]
async fn all_failed_is_an_error_only_after_direct_retry_and_all_release_fallbacks() {
    let server = Server::new(HashMap::from([
        ("/bad".into(), response(200, b"not JSON".to_vec())),
        ("/blocked".into(), response(403, Vec::new())),
        ("/down".into(), response(503, Vec::new())),
    ]));
    let channels = [
        server.route("/bad", None),
        server.route("/blocked", Some("a")),
        server.route("/down", Some("b")),
    ];
    let mut statuses = Vec::new();
    assert!(discover(&channels, "1.0.0", &mut statuses).await.is_err());
    for channel in &channels {
        let last = statuses.iter().rev().find(|s| s.id == channel.id).unwrap();
        assert_eq!(last.status, "failed");
        assert!(last.error.is_some());
    }
    let requests = server.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.starts_with("GET /bad "))
            .count(),
        2
    );
    assert!(requests.iter().any(|r| r.starts_with("GET /blocked ")));
    assert!(requests.iter().any(|r| r.starts_with("GET /down ")));
}

#[tokio::test]
async fn no_stale_manifest_can_confirm_the_current_version_or_undo_a_newer_offer() {
    let server = Server::new(HashMap::from([
        (
            "/old".into(),
            delayed(200, json(serde_json::json!({"version":"1.0.0"})), 30),
        ),
        (
            "/equal".into(),
            response(200, json(serde_json::json!({"version":"2.0.0"}))),
        ),
        (
            "/new".into(),
            response(200, json(fixture(Provider::Github))),
        ),
    ]));
    let old = server.route("/old", None);
    assert!(
        discover(std::slice::from_ref(&old), "2.0.0", &mut Vec::new())
            .await
            .is_err()
    );
    let equal = server.route("/equal", None);
    assert!(
        discover(std::slice::from_ref(&equal), "2.0.0", &mut Vec::new())
            .await
            .unwrap()
            .is_none()
    );
    let info = discover(
        &[server.route("/new", None), old, equal],
        "2.0.0",
        &mut Vec::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(info.version, "9.0.0");
}

#[tokio::test]
async fn cancellation_drops_the_inflight_direct_checks_and_never_starts_fallbacks() {
    let server = Server::new(HashMap::from([
        ("/gitee-direct".into(), delayed(503, Vec::new(), 450)),
        ("/gitcode-direct".into(), delayed(503, Vec::new(), 450)),
        ("/github-direct".into(), delayed(503, Vec::new(), 450)),
    ]));
    let mut channels = mainland(&server);
    channels.push(server.route("/never", Some("fallback")));
    let cancelled = AtomicBool::new(false);
    let client = client();
    let current = semver::Version::new(1, 0, 0);
    let checking = compare_all_installer_manifest_routes(
        &client,
        &channels,
        target(),
        &current,
        || cancelled.load(Ordering::Acquire),
        |_| {},
    );
    let cancel = async {
        while server.requests.lock().unwrap().len() < 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        cancelled.store(true, Ordering::Release);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(checking, cancel)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err(), "download.cancelled");
    assert_eq!(server.requests.lock().unwrap().len(), 3);
}
