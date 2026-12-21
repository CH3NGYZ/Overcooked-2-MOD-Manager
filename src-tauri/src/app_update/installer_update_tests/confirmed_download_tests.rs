use super::InstallerRegion::MainlandChina;
use super::*;
use crate::app_update::download::download_from_confirmed_manifests;
use crate::app_update::{TEST_SIGNATURE, UpdateTarget};

fn mac_target() -> UpdateTarget {
    UpdateTarget::from_parts("macos", "aarch64", Some("app")).unwrap()
}

fn signed(provider: Provider, version: &str) -> serde_json::Value {
    let mut document = fixture(provider);
    let entry = &mut document["platforms"][mac_target().manifest_key()];
    let url = entry["url"]
        .as_str()
        .unwrap()
        .replace("v9.0.0/", &format!("v{version}/"));
    entry["url"] = url.into();
    entry["signature"] = TEST_SIGNATURE.into();
    document["version"] = version.into();
    document
}

fn offer(primary: &InstallerChannel, version: &str) -> AppUpdateInfo {
    let mut info = inspect_installer_manifest(
        primary,
        &signed(primary.provider.clone(), version),
        mac_target(),
        &semver::Version::new(1, 0, 0),
    )
    .unwrap()
    .unwrap();
    info.install_mode = AppUpdateInstallMode::Deferred;
    info.body = Some("confirmed notes".into());
    info
}

fn manifest(document: serde_json::Value) -> Reply {
    response(200, serde_json::to_vec(&document).unwrap())
}

fn routes(server: &Server) -> Vec<InstallerChannel> {
    let mut routes = INSTALLER_PROVIDERS
        .into_iter()
        .map(direct)
        .collect::<Vec<_>>();
    for channel in &mut routes {
        channel.endpoint = format!("{}/{}", server.base, channel.id);
    }
    routes
}

// Replace transport addresses only; keep official URLs, manifest validation,
// package selection and authenticated-version verification as in production.
async fn download(
    server: &Server,
    channels: &[InstallerChannel],
    region: InstallerRegion,
    confirmed: &AppUpdateInfo,
    cancelled: impl Copy + Fn() -> bool,
) -> Result<(AppUpdateInfo, Vec<u8>), String> {
    let client = &client();
    let policy = &release_policy();
    download_from_confirmed_manifests(
        client,
        channels,
        region,
        mac_target(),
        &semver::Version::new(1, 0, 0),
        confirmed,
        cancelled,
        |_| {},
        |_| {},
        |info| async move {
            let mut packages = installer_package_sources(Some(policy), region, &info)?;
            for channel in &mut packages {
                channel.endpoint = format!("{}/{}-package", server.base, channel.id);
            }
            let bytes = download_verified_installer(
                client,
                &info,
                &packages,
                None,
                region,
                verify_fixture,
                &NetworkConfig::default(),
                cancelled,
                None,
            )
            .await?;
            Ok((info, bytes))
        },
    )
    .await
}

/// Read-only production transport check. Simulate an older installed version,
/// without changing the actual HTTP user agent or invoking any installer.
#[tokio::test]
#[ignore = "downloads a publicly released Windows installer into memory"]
async fn live_official_update_without_api_or_proxy_uses_the_production_signature() {
    let network = &NetworkConfig::default();
    let region = InstallerRegion::MainlandChina;
    let routes = INSTALLER_PROVIDERS.map(direct);
    let current = &semver::Version::new(2, 6, 2);
    let client = &manifest_client().unwrap();
    let packages = &crate::releases::build_download_client(network.first_byte_timeout()).unwrap();
    let status = |s: AppUpdateChannelStatus| println!("{}: {}", s.id, s.status);
    let confirmed = check_installer_manifest_routes(
        client,
        &routes,
        target(),
        current,
        None,
        || false,
        |_| {},
        status,
    )
    .await
    .unwrap()
    .expect("newer official version");
    let (bound, bytes) = download_from_confirmed_manifests(
        client,
        &routes,
        region,
        target(),
        current,
        &confirmed,
        || false,
        |_| {},
        status,
        |info| async move {
            let candidates = installer_package_sources(None, region, &info).unwrap();
            let bytes = download_verified_installer(
                packages,
                &info,
                &candidates,
                None,
                region,
                crate::app_update::verify_download,
                network,
                || false,
                None,
            )
            .await?;
            Ok((info, bytes))
        },
    )
    .await
    .unwrap();
    assert_eq!(bound.installer_signature, confirmed.installer_signature);
    assert_eq!(bound.version, confirmed.version);
    assert!(bytes.starts_with(b"MZ"));
    println!(
        "{}: {} verified: {} bytes",
        bound.source_channel.unwrap(),
        bound.version,
        bytes.len()
    );
}

#[tokio::test]
async fn preferred_manifest_or_package_failure_switches_only_to_a_reconfirmed_signed_mirror() {
    for fail_reread in [true, false] {
        let server = Server::new(HashMap::from([
            (
                "/gitcode-direct".into(),
                if fail_reread {
                    response(503, Vec::new())
                } else {
                    manifest(signed(Provider::Gitcode, "1.2.0"))
                },
            ),
            (
                "/gitcode-direct-package".into(),
                response(200, b"tampered".to_vec()),
            ),
            (
                "/gitee-direct".into(),
                manifest(signed(Provider::Gitee, "1.1.0")),
            ),
            (
                "/github-direct".into(),
                manifest(signed(Provider::Github, "1.2.0")),
            ),
            (
                "/github-direct-package".into(),
                response(200, SIGNED_BYTES.to_vec()),
            ),
        ]));
        let channels = routes(&server);
        let confirmed = offer(&channels[1], "1.2.0");
        let progress = Arc::new(Mutex::new(Vec::new()));
        let captured = progress.clone();
        let (info, bytes) = archive::observe_download_progress(
            false,
            move |event| captured.lock().unwrap().push(event),
            download(&server, &channels, MainlandChina, &confirmed, || false),
        )
        .await
        .unwrap();
        assert_eq!(bytes, SIGNED_BYTES);
        assert_eq!(info.version, "1.2.0");
        assert_eq!(info.provider, Some(Provider::Github));
        assert_eq!(info.manifest_url, channels[2].endpoint);
        assert_eq!(info.source_channel.as_deref(), Some("github-direct"));
        assert!(
            info.installer_url
                .as_deref()
                .unwrap()
                .starts_with("https://github.com/")
        );
        assert_eq!(info.installer_signature, TEST_SIGNATURE);
        assert_eq!(info.installer_name, confirmed.installer_name);
        assert_eq!(info.installer_type, "app");
        assert_eq!(info.install_mode, AppUpdateInstallMode::Deferred);
        assert_eq!(info.body, confirmed.body);
        let progress = progress.lock().unwrap();
        let finished = progress.last().unwrap();
        assert!(finished.finished);
        assert_eq!(
            finished.file_name.as_deref(),
            Some(confirmed.installer_name.as_str())
        );
        assert_eq!(finished.downloaded, SIGNED_BYTES.len() as u64);
        let requests = server.requests.lock().unwrap();
        assert!(requests[0].starts_with("GET /gitcode-direct "));
        assert_eq!(requests.len(), if fail_reread { 4 } else { 5 });
        assert!(
            !requests
                .iter()
                .any(|r| r.starts_with("GET /gitee-direct-package "))
        );
        for request in requests.iter() {
            assert_anonymous(request);
        }
    }
}

#[tokio::test]
async fn cdn_package_stays_on_the_manifest_route_until_another_cdn_is_reconfirmed() {
    for primary_ok in [true, false] {
        let region = InstallerRegion::International;
        let mut channels = installer_manifest_sources(region);
        let primary = channels[1].id.clone();
        let secondary = channels[2].id.clone();
        let document = signed(Provider::Github, "1.2.0");
        let server = Server::new(HashMap::from([
            (format!("/{primary}"), manifest(document.clone())),
            (format!("/{secondary}"), manifest(document)),
            (
                format!("/{primary}-package"),
                response(
                    200,
                    if primary_ok {
                        SIGNED_BYTES.to_vec()
                    } else {
                        b"tampered".to_vec()
                    },
                ),
            ),
            (
                format!("/{secondary}-package"),
                response(200, SIGNED_BYTES.to_vec()),
            ),
        ]));
        for channel in &mut channels {
            channel.endpoint = format!("{}/{}", server.base, channel.id);
        }
        let confirmed = offer(&channels[1], "1.2.0");
        let (bound, bytes) = download(&server, &channels, region, &confirmed, || false)
            .await
            .unwrap();
        assert_eq!(bytes, SIGNED_BYTES);
        assert_eq!(bound.installer_signature, confirmed.installer_signature);
        assert_eq!(bound.installer_name, confirmed.installer_name);
        assert_eq!(
            bound.source_channel.as_deref(),
            Some(if primary_ok { &primary } else { &secondary }.as_str())
        );
        let mut expected = vec![format!("/{primary}"), format!("/{primary}-package")];
        if !primary_ok {
            expected.extend([
                "/github-direct".into(),
                format!("/{secondary}"),
                format!("/{secondary}-package"),
            ]);
        }
        assert_eq!(server.paths(), expected);
    }
}

#[tokio::test]
async fn mainland_github_package_waits_for_both_cdns_even_with_a_shared_or_github_offer() {
    for initial in [0, 4] {
        for winner in 2..=4 {
            let mut channels = installer_manifest_sources(MainlandChina);
            let document = signed(Provider::Github, "1.2.0");
            let mut replies = HashMap::new();
            let mut expected = Vec::new();
            for (i, channel) in channels.iter().enumerate() {
                let path = format!("/{}", channel.id);
                replies.insert(path.clone(), manifest(document.clone()));
                if i <= winner {
                    expected.push(path.clone());
                }
                if i >= 2 {
                    let package = format!("{path}-package");
                    let bytes = if i == winner || i == 4 {
                        SIGNED_BYTES
                    } else {
                        b"tampered"
                    };
                    replies.insert(package.clone(), response(200, bytes.to_vec()));
                    if i <= winner {
                        expected.push(package);
                    }
                }
            }
            let server = Server::new(replies);
            for channel in &mut channels {
                channel.endpoint = format!("{}/{}", server.base, channel.id);
            }
            let confirmed = inspect_installer_manifest(
                &channels[initial],
                &document,
                mac_target(),
                &semver::Version::new(1, 0, 0),
            )
            .unwrap()
            .unwrap();
            let (bound, bytes) = download(&server, &channels, MainlandChina, &confirmed, || false)
                .await
                .unwrap();
            assert_eq!(bytes, SIGNED_BYTES);
            assert_eq!(
                bound.source_channel.as_deref(),
                Some(channels[winner].id.as_str())
            );
            assert_eq!(server.paths(), expected);
        }
    }
}

#[tokio::test]
async fn a_retired_proxy_is_never_contacted_and_cannot_block_an_official_reread() {
    let server = Server::new(HashMap::from([
        (
            "/github-direct".into(),
            manifest(signed(Provider::Github, "1.2.0")),
        ),
        (
            "/github-direct-package".into(),
            response(200, SIGNED_BYTES.to_vec()),
        ),
    ]));
    let channels = &routes(&server)[2..];
    let mut confirmed = offer(&channels[0], "1.2.0");
    confirmed.manifest_url = format!("{}/retired-proxy", server.base);
    confirmed.source_channel = Some("github-proxy:retired".into());
    let (result, bytes) = download(&server, channels, MainlandChina, &confirmed, || false)
        .await
        .unwrap();
    assert_eq!(bytes, SIGNED_BYTES);
    assert_eq!(result.source_channel.as_deref(), Some("github-direct"));
    assert_eq!(server.paths(), ["/github-direct", "/github-direct-package"]);
}

#[tokio::test]
async fn wrong_format_missing_signature_and_changed_current_version_stop_before_network() {
    let server = Server::new(HashMap::new());
    let channels = routes(&server);
    let mut confirmed = offer(&channels[0], "1.2.0");
    confirmed.installer_type = "msi".into();
    assert!(
        download(&server, &channels, MainlandChina, &confirmed, || false)
            .await
            .is_err()
    );
    confirmed.installer_type = "app".into();
    confirmed.current_version = "1.1.0".into();
    assert!(
        download(&server, &channels, MainlandChina, &confirmed, || false)
            .await
            .is_err()
    );
    confirmed.current_version = "1.0.0".into();
    confirmed.installer_signature.clear();
    assert!(
        download(&server, &channels, MainlandChina, &confirmed, || false)
            .await
            .is_err()
    );
    assert!(server.paths().is_empty());
}

#[tokio::test]
async fn old_new_substituted_and_unsigned_manifests_never_authorize_a_package_request() {
    let mut renamed = signed(Provider::Github, "1.2.0");
    let entry = &mut renamed["platforms"][mac_target().manifest_key()];
    let url = entry["url"]
        .as_str()
        .unwrap()
        .replace("_aarch64.app", "_1.2.0_aarch64.app");
    entry["url"] = url.into();
    let mut changed_signature = signed(Provider::Github, "1.2.0");
    changed_signature["platforms"][mac_target().manifest_key()]["signature"] = "other".into();
    for invalid in [
        renamed,
        changed_signature,
        signed(Provider::Github, "1.3.0"),
        serde_json::json!({"version":"1.2.0"}),
    ] {
        let server = Server::new(HashMap::from([
            (
                "/gitee-direct".into(),
                manifest(signed(Provider::Gitee, "1.1.0")),
            ),
            (
                "/gitcode-direct".into(),
                manifest(serde_json::json!({"version":"1.0.0"})),
            ),
            ("/github-direct".into(), manifest(invalid)),
        ]));
        let channels = routes(&server);
        let confirmed = offer(&channels[0], "1.2.0");
        assert!(
            download(&server, &channels, MainlandChina, &confirmed, || false)
                .await
                .is_err()
        );
        let requests = server.requests.lock().unwrap();
        for channel in &channels {
            assert!(
                requests
                    .iter()
                    .any(|r| r.starts_with(&format!("GET /{} ", channel.id)))
            );
        }
        assert!(!requests.iter().any(|r| r.contains("-package ")));
    }
}

#[tokio::test]
async fn a_real_signature_for_other_version_fails_every_package_and_duplicate_urls_are_bounded() {
    let server = Server::new(HashMap::from([
        (
            "/gitee-direct".into(),
            manifest(signed(Provider::Gitee, "1.2.1")),
        ),
        (
            "/gitcode-direct".into(),
            manifest(signed(Provider::Gitee, "1.2.1")),
        ),
        (
            "/github-direct".into(),
            manifest(signed(Provider::Github, "1.2.1")),
        ),
        (
            "/gitee-direct-package".into(),
            response(200, SIGNED_BYTES.to_vec()),
        ),
        (
            "/github-direct-package".into(),
            response(200, SIGNED_BYTES.to_vec()),
        ),
    ]));
    let channels = routes(&server);
    let result = download(
        &server,
        &channels,
        MainlandChina,
        &offer(&channels[0], "1.2.1"),
        || false,
    )
    .await;
    assert_eq!(result.unwrap_err(), "update.signatureInvalid");
    let paths = server.paths();
    for path in ["/gitee-direct-package", "/github-direct-package"] {
        assert_eq!(paths.iter().filter(|p| *p == path).count(), 2);
    }
    assert!(!paths.iter().any(|p| p == "/gitcode-direct-package"));
}

#[tokio::test]
async fn one_surviving_channel_rechecks_the_manifest_before_automatic_download_retry() {
    let server = Server::fail_once(
        HashMap::from([
            (
                "/github-direct".into(),
                manifest(signed(Provider::Github, "1.2.0")),
            ),
            (
                "/github-direct-package".into(),
                response(200, SIGNED_BYTES.to_vec()),
            ),
        ]),
        "/github-direct-package",
    );
    let channels = &routes(&server)[2..];
    let (_, bytes) = download(
        &server,
        channels,
        MainlandChina,
        &offer(&channels[0], "1.2.0"),
        || false,
    )
    .await
    .unwrap();
    assert_eq!(bytes, SIGNED_BYTES);
    assert_eq!(
        server.paths(),
        [
            "/github-direct",
            "/github-direct-package",
            "/github-direct",
            "/github-direct-package"
        ]
    );
}

#[tokio::test]
async fn cancelled_before_during_manifest_or_during_package_never_starts_a_new_request() {
    for count in 0..=2 {
        let mut primary = manifest(signed(Provider::Gitee, "1.2.0"));
        if count == 1 {
            primary.3 = Duration::from_millis(350);
        }
        let server = Server::new(HashMap::from([
            ("/gitee-direct".into(), primary),
            (
                "/gitee-direct-package".into(),
                delayed(200, SIGNED_BYTES.to_vec(), 350),
            ),
        ]));
        let channels = routes(&server);
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            download(
                &server,
                &channels,
                MainlandChina,
                &offer(&channels[0], "1.2.0"),
                || server.requests.lock().unwrap().len() >= count,
            ),
        )
        .await
        .unwrap();
        assert_eq!(result.unwrap_err(), "download.cancelled");
        assert_eq!(server.requests.lock().unwrap().len(), count);
    }
}
