use super::*;

#[test]
fn official_mirrors_can_share_a_manifest_without_bypassing_mainland_github_priority() {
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
            let policy = release_policy();
            let mainland =
                installer_package_sources(Some(&policy), InstallerRegion::MainlandChina, &info);
            if package_provider == Provider::Github && manifest_provider != Provider::Github {
                assert_eq!(mainland.unwrap_err(), "update.manifestPlatformMismatch");
            } else {
                let candidates = mainland.unwrap();
                assert_eq!(candidates.len(), 1);
                assert_eq!(candidates[0].route, AssetDownloadRoute::Direct);
                assert_eq!(
                    Some(candidates[0].endpoint.as_str()),
                    info.installer_url.as_deref()
                );
            }
            let international = package_channels(&info, InstallerRegion::International);
            assert_eq!(
                international.len(),
                if package_provider == Provider::Github {
                    3
                } else {
                    1
                }
            );
            assert_eq!(international[0].route, AssetDownloadRoute::Direct);
            assert_eq!(
                Some(international[0].endpoint.as_str()),
                info.installer_url.as_deref()
            );
        }
    }
}

fn json(document: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&document).unwrap()
}

fn loopback_channels(server: &Server, region: InstallerRegion) -> Vec<InstallerChannel> {
    let mut channels = installer_manifest_sources(region);
    for channel in &mut channels {
        channel.endpoint = format!("{}/{}", server.base, channel.name());
    }
    channels
}

async fn discover(
    channels: &[InstallerChannel],
    current: &str,
    floor: Option<&str>,
) -> (
    Result<Option<AppUpdateInfo>, String>,
    Vec<&'static str>,
    Vec<AppUpdateChannelStatus>,
) {
    let mut attempts = Vec::new();
    let mut statuses = Vec::new();
    let result = check_installer_manifest_routes(
        &client(),
        channels,
        target(),
        &semver::Version::parse(current).unwrap(),
        floor
            .map(|value| semver::Version::parse(value).unwrap())
            .as_ref(),
        || false,
        |attempt| attempts.push(attempt),
        |status| statuses.push(status),
    )
    .await;
    (result, attempts, statuses)
}

#[tokio::test]
async fn first_usable_manifest_stops_without_contacting_lower_priority_routes() {
    for (region, first, provider) in [
        (InstallerRegion::MainlandChina, "Gitee", Provider::Gitee),
        (InstallerRegion::International, "GitHub", Provider::Github),
    ] {
        for current in ["1.0.0", "9.0.0"] {
            let server = Server::new(HashMap::from([(
                format!("/{first}"),
                delayed(200, json(fixture(provider.clone())), 50),
            )]));
            let channels = loopback_channels(&server, region);
            let (result, attempts, statuses) = discover(&channels, current, None).await;
            let info = result.unwrap();
            if current == "1.0.0" {
                assert_eq!(info.unwrap().provider.as_ref(), Some(&provider));
            } else {
                assert!(info.is_none());
            }
            assert_eq!(server.paths(), [format!("/{first}")]);
            assert_eq!(attempts, [first]);
            assert_eq!(statuses.len(), 2);
            assert_eq!(statuses[0].status, "checking");
            let requests = server.requests.lock().unwrap();
            assert_anonymous(&requests[0]);
            let request = requests[0].to_ascii_lowercase();
            assert!(request.contains("cache-control: no-cache, no-store"));
            assert!(request.contains("pragma: no-cache"));
            assert!(!request.contains("if-none-match:"));
        }
    }
}

#[tokio::test]
async fn the_first_working_cdn_wins_and_later_routes_are_not_contacted() {
    for (region, failing) in [
        (InstallerRegion::MainlandChina, &["Gitee", "GitCode"][..]),
        (InstallerRegion::International, &["GitHub"][..]),
    ] {
        let mut replies = HashMap::from([(
            "/EdgeOne".into(),
            response(200, json(fixture(Provider::Github))),
        )]);
        for name in failing {
            replies.insert(format!("/{name}"), response(403, Vec::new()));
        }
        let server = Server::new(replies);
        let channels = loopback_channels(&server, region);
        let (result, attempts, _) = discover(&channels, "1.0.0", None).await;
        let info = result.unwrap().unwrap();
        assert_eq!(
            info.source_channel.as_deref(),
            Some(channels[failing.len()].id.as_str())
        );
        assert_eq!(package_channels(&info, region)[0].name(), "EdgeOne");
        let expected = failing
            .iter()
            .copied()
            .chain(["EdgeOne"])
            .collect::<Vec<_>>();
        assert_eq!(
            server.paths(),
            expected
                .iter()
                .map(|source| format!("/{source}"))
                .collect::<Vec<_>>()
        );
        assert_eq!(attempts, expected);
    }
}

#[tokio::test]
async fn missing_package_or_a_known_version_floor_keeps_the_gate_locked_until_a_valid_offer() {
    let mut unsigned = fixture(Provider::Gitee);
    unsigned["platforms"][target().manifest_key()]["signature"] = " ".into();
    let mut stale = fixture(Provider::Github);
    stale["version"] = "8.0.0".into();
    let entry = &mut stale["platforms"][target().manifest_key()]["url"];
    *entry = entry.as_str().unwrap().replace("9.0.0", "8.0.0").into();
    for (initial, floor) in [
        (unsigned, None),
        (serde_json::json!({"version":"1.0.0"}), Some("9.0.0")),
    ] {
        let server = Server::new(HashMap::from([
            ("/Gitee".into(), response(200, json(initial))),
            (
                "/GitCode".into(),
                response(200, json(serde_json::json!({"version":"1.0.0"}))),
            ),
            ("/EdgeOne".into(), response(200, json(stale.clone()))),
            (
                "/Cloudflare".into(),
                response(200, json(fixture(Provider::Github))),
            ),
        ]));
        let channels = loopback_channels(&server, InstallerRegion::MainlandChina);
        let (result, attempts, _) = discover(&channels, "1.0.0", floor).await;
        let info = result.unwrap().unwrap();
        assert_eq!(info.version, "9.0.0");
        assert!(info.has_signed_package());
        assert_eq!(attempts.last().copied(), Some("Cloudflare"));
        assert_eq!(
            server.paths(),
            ["/Gitee", "/GitCode", "/EdgeOne", "/Cloudflare"]
        );
    }
}

#[tokio::test]
async fn a_known_newer_release_without_a_package_is_not_erased_by_fallbacks() {
    let server = Server::new(HashMap::from([
        (
            "/GitHub".into(),
            response(200, json(serde_json::json!({"version":"9.0.0"}))),
        ),
        (
            "/EdgeOne".into(),
            response(200, json(serde_json::json!({"version":"1.0.0"}))),
        ),
    ]));
    let channels = loopback_channels(&server, InstallerRegion::International);
    let (result, attempts, _) = discover(&channels, "1.0.0", None).await;
    let info = result.unwrap().unwrap();
    assert_eq!(info.version, "9.0.0");
    assert!(!info.has_signed_package());
    assert_eq!(attempts.len(), 3);
    assert_eq!(server.paths(), ["/GitHub", "/EdgeOne", "/Cloudflare"]);
}

#[tokio::test]
async fn all_failed_tries_each_route_once_and_rejects_an_invalid_older_manifest() {
    let server = Server::new(HashMap::from([
        ("/Gitee".into(), response(200, b"not JSON".to_vec())),
        ("/GitCode".into(), response(403, Vec::new())),
        ("/EdgeOne".into(), response(503, Vec::new())),
        (
            "/GitHub".into(),
            response(
                200,
                json(serde_json::json!({"version":"1.0.0", "pub_date":"invalid"})),
            ),
        ),
    ]));
    let channels = loopback_channels(&server, InstallerRegion::MainlandChina);
    let (result, attempts, statuses) = discover(&channels, "2.0.0", None).await;
    assert_eq!(result.unwrap_err(), "update.manifestInvalid");
    assert_eq!(
        attempts,
        ["Gitee", "GitCode", "EdgeOne", "Cloudflare", "GitHub"]
    );
    assert_eq!(
        server.paths(),
        ["/Gitee", "/GitCode", "/EdgeOne", "/Cloudflare", "/GitHub"]
    );
    assert_eq!(statuses.len(), 10);
    assert!(
        statuses
            .iter()
            .skip(1)
            .step_by(2)
            .all(|s| s.status == "failed" && s.error.is_some())
    );
}

#[tokio::test]
async fn a_valid_older_manifest_confirms_current_without_trying_other_routes() {
    let body = fixture(Provider::Gitee)
        .to_string()
        .replace("9.0.0", "2.6.3");
    let server = Server::new(HashMap::from([(
        "/Gitee".into(),
        response(200, body.into_bytes()),
    )]));
    let channels = loopback_channels(&server, InstallerRegion::MainlandChina);
    let (result, attempts, statuses) = discover(&channels, "2.6.4", None).await;
    assert!(result.unwrap().is_none());
    assert_eq!(attempts, ["Gitee"]);
    assert_eq!(server.paths(), ["/Gitee"]);
    assert_eq!(statuses.last().unwrap().status, "latest");
}

#[tokio::test]
async fn older_release_explains_the_failure_even_if_the_last_route_fails() {
    let older = |provider| {
        let body = fixture(provider).to_string().replace("9.0.0", "2.6.3");
        response(200, body.into_bytes())
    };
    let server = Server::new(HashMap::from([
        ("/Gitee".into(), older(Provider::Gitee)),
        ("/GitCode".into(), older(Provider::Gitcode)),
        ("/EdgeOne".into(), older(Provider::Github)),
        ("/Cloudflare".into(), older(Provider::Github)),
        ("/GitHub".into(), response(503, Vec::new())),
    ]));
    let channels = loopback_channels(&server, InstallerRegion::MainlandChina);
    let (result, attempts, statuses) = discover(&channels, "2.6.4", Some("2.6.5")).await;
    assert_eq!(attempts.len(), 5);
    assert_eq!(
        statuses.last().unwrap().error.as_deref(),
        Some("update.manifestHttpStatus?status=503")
    );
    let explanation = "update.manifestOlder?minimum=2.6.5";
    assert_eq!(result.unwrap_err(), explanation);
    assert_eq!(
        statuses
            .iter()
            .filter(|status| status.error.as_deref() == Some(explanation))
            .count(),
        4
    );
}

#[tokio::test]
async fn one_ten_second_deadline_covers_the_redirect_and_the_response_body() {
    let document = json(fixture(Provider::Github));
    let server = Server::new(HashMap::from([
        (
            "/GitHub".into(),
            (
                302,
                "Location: /slow-body\r\nContent-Length: 0\r\n".into(),
                vec![],
                Duration::from_millis(700),
                Duration::ZERO,
            ),
        ),
        (
            "/slow-body".into(),
            (
                200,
                format!("Content-Length: {}\r\n", document.len()),
                document.clone(),
                Duration::ZERO,
                Duration::from_millis(1700),
            ),
        ),
        ("/EdgeOne".into(), response(200, document)),
    ]));
    let channels = loopback_channels(&server, InstallerRegion::International);
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    let start = tokio::time::Instant::now();
    let current = semver::Version::new(1, 0, 0);
    let mut statuses = Vec::new();
    let mut attempts = Vec::new();
    let checking = check_installer_manifest_routes(
        &client,
        &channels,
        target(),
        &current,
        None,
        || false,
        |source| attempts.push((source, start.elapsed())),
        |status| statuses.push(status),
    );
    let advance_clock = async {
        // Start the actual request deadline first, then fast-forward the clock
        // and resume it for the real socket delays (700 + 1700 ms > 2 seconds).
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(8)).await;
        tokio::time::resume();
    };
    let (result, ()) = tokio::join!(biased; checking, advance_clock);
    let result = result.unwrap().unwrap();
    assert_eq!(
        result.source_channel.as_deref(),
        Some(channels[1].id.as_str())
    );
    assert_eq!(statuses[1].error.as_deref(), Some("update.checkTimeout"));
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[1].0, "EdgeOne");
    assert!(
        (MANIFEST_TIMEOUT..MANIFEST_TIMEOUT + Duration::from_secs(1)).contains(&attempts[1].1),
        "{attempts:?}"
    );
    assert_eq!(server.paths(), ["/GitHub", "/slow-body", "/EdgeOne"]);
}

#[tokio::test]
async fn cancellation_drops_the_inflight_check_and_never_starts_fallbacks() {
    let server = Server::new(HashMap::from([(
        "/Gitee".into(),
        delayed(503, Vec::new(), 450),
    )]));
    let channels = loopback_channels(&server, InstallerRegion::MainlandChina);
    let cancelled = AtomicBool::new(false);
    let client = client();
    let current = semver::Version::new(1, 0, 0);
    let checking = check_installer_manifest_routes(
        &client,
        &channels,
        target(),
        &current,
        None,
        || cancelled.load(Ordering::Acquire),
        |_| {},
        |_| {},
    );
    let cancel = async {
        while server.requests.lock().unwrap().is_empty() {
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
    assert_eq!(server.paths(), ["/Gitee"]);
}
