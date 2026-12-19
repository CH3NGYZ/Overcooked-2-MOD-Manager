use super::*;

#[tokio::test]
async fn oversized_and_empty_manifests_fail_without_json_fallback() {
    let server = Server::new(HashMap::from([
        (
            "/large".into(),
            (
                200,
                "Content-Length: 1048577\r\n".into(),
                Vec::new(),
                Duration::ZERO,
                Duration::ZERO,
            ),
        ),
        (
            "/stream".into(),
            (
                200,
                String::new(),
                vec![b' '; 1048577],
                Duration::ZERO,
                Duration::ZERO,
            ),
        ),
        ("/empty".into(), response(200, Vec::new())),
    ]));
    for (path, expected) in [
        ("/large", "update.manifestTooLarge"),
        ("/stream", "update.manifestTooLarge"),
        ("/empty", "update.manifestInvalid"),
    ] {
        let result = fetch_installer_manifest(
            &client(),
            &server.route(path, None),
            target(),
            &semver::Version::new(1, 0, 0),
            || false,
        )
        .await;
        let error = result.unwrap_err();
        assert_eq!(crate::locale_tag::diagnostic_tag(&error), expected);
        if expected == "update.manifestTooLarge" {
            assert!(error.contains("bytes=1048577"), "{error}");
        }
    }
}

#[tokio::test]
async fn actual_package_stream_retains_length_checks_and_unknown_size_progress() {
    let server = Server::new(HashMap::from([
        (
            "/package".into(),
            (
                200,
                String::new(),
                b"package bytes".to_vec(),
                Duration::ZERO,
                Duration::ZERO,
            ),
        ),
        (
            "/truncated".into(),
            (
                200,
                "Content-Length: 100\r\n".into(),
                b"short".to_vec(),
                Duration::ZERO,
                Duration::ZERO,
            ),
        ),
        ("/empty".into(), response(200, Vec::new())),
        (
            "/too-large".into(),
            (
                200,
                "Content-Length: 134217729\r\n".into(),
                Vec::new(),
                Duration::ZERO,
                Duration::ZERO,
            ),
        ),
    ]));
    let reporter = archive::DownloadReporter::new("update");
    let error = download_installer(
        &client(),
        &format!("{}/too-large", server.base),
        &reporter,
        "update",
        &NetworkConfig::default(),
        || false,
    )
    .await
    .unwrap_err();
    assert_eq!(error, "update.downloadFailed");
    assert_eq!(reporter.snapshot().downloaded, 0);
    let bytes = download_installer(
        &client(),
        &format!("{}/package", server.base),
        &reporter,
        "update",
        &NetworkConfig::default(),
        || false,
    )
    .await
    .unwrap();
    assert_eq!(bytes, b"package bytes");
    assert_eq!(reporter.snapshot().total, None);
    assert_eq!(reporter.snapshot().downloaded, bytes.len() as u64);
    for path in ["/truncated", "/empty"] {
        assert!(
            download_installer(
                &client(),
                &format!("{}{path}", server.base),
                &reporter,
                "update",
                &NetworkConfig::default(),
                || false
            )
            .await
            .is_err()
        );
    }
}

#[tokio::test]
async fn cancelling_a_stalled_installer_does_not_cancel_another_request() {
    let package = b"second package".to_vec();
    let server = Server::new(HashMap::from([
        ("/stalled".into(), delayed(200, package.clone(), 1000)),
        ("/other".into(), delayed(200, package.clone(), 100)),
    ]));
    let client = client();
    let network = NetworkConfig::default();
    let cancelled = AtomicBool::new(false);
    let cancelled_reporter = archive::DownloadReporter::new("stalled");
    let other_reporter = archive::DownloadReporter::new("other");
    let stalled_url = format!("{}/stalled", server.base);
    let other_url = format!("{}/other", server.base);
    let stalled = download_installer(
        &client,
        &stalled_url,
        &cancelled_reporter,
        "stalled",
        &network,
        || cancelled.load(Ordering::Acquire),
    );
    let other = download_installer(
        &client,
        &other_url,
        &other_reporter,
        "other",
        &network,
        || false,
    );
    let cancel = async {
        while server.requests.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        cancelled.store(true, Ordering::Release);
    };
    let (result, other_result, ()) = tokio::time::timeout(Duration::from_millis(800), async {
        tokio::join!(stalled, other, cancel)
    })
    .await
    .expect("cancellation must not wait for the stalled response");
    assert_eq!(result.unwrap_err(), "download.cancelled");
    assert_eq!(cancelled_reporter.snapshot().downloaded, 0);
    assert_eq!(other_result.unwrap(), package);
}

fn info(provider: Provider) -> AppUpdateInfo {
    let mut document = fixture(provider.clone());
    let entry = &mut document["platforms"][target().manifest_key()];
    entry["url"] = entry["url"]
        .as_str()
        .unwrap()
        .replace("9.0.0", "1.2.0")
        .into();
    entry["signature"] = crate::app_update::TEST_SIGNATURE.into();
    document["version"] = "1.2.0".into();
    inspect_installer_manifest(
        &direct(provider),
        &document,
        target(),
        &semver::Version::new(1, 0, 0),
    )
    .unwrap()
    .unwrap()
}

#[tokio::test]
async fn github_package_race_rejects_bad_signatures_limits_parallelism_and_drops_losers() {
    let server = Server::new(HashMap::from([
        ("/bad".into(), response(200, b"tampered package".to_vec())),
        ("/slow1".into(), delayed(200, SIGNED_BYTES.to_vec(), 500)),
        ("/slow2".into(), delayed(200, SIGNED_BYTES.to_vec(), 500)),
        ("/valid".into(), delayed(200, SIGNED_BYTES.to_vec(), 50)),
    ]));
    let candidates = [
        server.route("/bad", Some("manifest-winner")),
        server.route("/slow1", None),
        server.route("/slow2", Some("backup")),
        server.route("/valid", Some("valid")),
        server.route("/never", Some("never")),
    ];
    let bytes = download_verified_installer(
        &client(),
        &info(Provider::Github),
        &candidates,
        None,
        InstallerRegion::MainlandChina,
        verify_fixture,
        &NetworkConfig::default(),
        || false,
        None,
    )
    .await
    .unwrap();
    assert_eq!(bytes, SIGNED_BYTES);
    let paths = server.paths();
    assert_eq!(paths.len(), 4);
    assert!(paths.iter().any(|p| p == "/valid"));
    assert!(!paths.iter().any(|p| p == "/never"));
}

#[tokio::test]
async fn gitee_uses_one_anonymous_get_and_reports_a_verified_result() {
    let server = Server::new(HashMap::from([(
        "/package".into(),
        response(200, SIGNED_BYTES.to_vec()),
    )]));
    let info = info(Provider::Gitee);
    let mut channel = direct(Provider::Gitee);
    channel.endpoint = format!("{}/package", server.base);
    let progress = Arc::new(Mutex::new(Vec::new()));
    let captured = progress.clone();
    let bytes = archive::observe_download_progress(
        false,
        move |value| captured.lock().unwrap().push(value),
        download_verified_installer(
            &client(),
            &info,
            &[channel],
            None,
            InstallerRegion::MainlandChina,
            verify_fixture,
            &NetworkConfig::default(),
            || false,
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(bytes, SIGNED_BYTES);
    let seen = progress.lock().unwrap();
    let finished = seen.last().unwrap();
    assert!(finished.finished);
    assert_eq!(finished.route, Some(AssetDownloadRoute::Direct));
    assert_eq!(finished.downloaded, SIGNED_BYTES.len() as u64);
    assert!(finished.race.is_none());
    assert!(seen.iter().all(|p| p.label == "update.downloadingInstaller"
        && p.file_name.as_deref() == Some(info.installer_name.as_str())));
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /package "));
    assert!(!requests[0].to_ascii_lowercase().contains("range:"));
    assert_anonymous(&requests[0]);
}
