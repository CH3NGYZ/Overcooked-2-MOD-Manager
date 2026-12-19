use super::channels::*;
use super::download::{download_installer, download_verified_installer};
use super::manifest::*;
use crate::archive::{self, DownloadRoute as AssetDownloadRoute};
use crate::download::DownloadExecution;
use crate::models::*;
use crate::network_policy::{NetworkPolicy, Step};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod confirmed_download_tests;
mod loopback;
mod manifest_changelog_tests;
mod manifest_mirror_tests;
mod transfer_tests;
use loopback::*;

const SIGNED_BYTES: &[u8] = b"OC2 signed update fixture";

fn verify_fixture(bytes: &[u8], signature: &str, version: &str) -> Result<(), String> {
    super::verify_with_key(bytes, signature, super::TEST_KEY, version)
}

fn target() -> super::UpdateTarget {
    super::UpdateTarget::from_parts("windows", "x86_64", Some("exe")).unwrap()
}

fn fixture(provider: Provider) -> serde_json::Value {
    let base = match provider {
        Provider::Github => "https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager",
        Provider::Gitee => "https://gitee.com/ch3ngyz/Overcooked-2-MOD-Manager",
        Provider::Gitcode => "https://gitcode.com/CH3NGYZ/Overcooked-2-Manager",
    };
    let platforms = [
        ("windows-x86_64-nsis", "OC2ModManager_9.0.0_x64-setup.exe"),
        ("windows-x86_64-msi", "OC2ModManager_9.0.0_x64_en-US.msi"),
        ("darwin-aarch64-app", "OC2ModManager_aarch64.app.tar.gz"),
        ("darwin-x86_64-app", "OC2ModManager_x64.app.tar.gz"),
    ]
    .into_iter()
    .map(|(key, name)| {
        (
            key.into(),
            serde_json::json!({
                "url": format!("{base}/releases/download/v9.0.0/{name}"),
                "signature": "public signature fixture",
            }),
        )
    })
    .collect::<serde_json::Map<_, _>>();
    serde_json::json!({
        "version": "9.0.0", "notes": "Release notes",
        "pub_date": "2026-10-13T19:33:14.785Z", "platforms": platforms,
    })
}

fn direct(provider: Provider) -> InstallerChannel {
    installer_sources_for_url(
        None,
        InstallerRegion::MainlandChina,
        &provider,
        &installer_manifest_url(&provider),
    )
    .into_iter()
    .find(|channel| channel.route == AssetDownloadRoute::Direct)
    .unwrap()
}

// The updater must work even if the bundled or saved policy is unparseable.
// Exercise valid plans independently from the contents of the resource submodule.
fn release_policy() -> NetworkPolicy {
    let index = "schema_version=1\n[[proxy_sources]]\nid='release'\nurl='proxies/release.toml'";
    let mut proxies = String::from("schema_version=1\n");
    let mut plans = String::from(
        "schema_version=1\n[[default_plans]]\ntype='mod'\nprovider='github'\nmainland='github-mainland'\ninternational='github-public'\n",
    );
    for (plan, prefix) in [
        ("github-mainland", "oc2gh-release-public"),
        ("github-public", "oc2gh-release"),
    ] {
        for (platform, host) in [
            ("cloudflare", "oc2gh.ch3ng.top"),
            ("edgeone", "oc2gh.5882778.xyz"),
        ] {
            proxies.push_str(&format!(
                r#"
[[proxies]]
id = "{prefix}-{platform}"
name = "{platform}"
provider = "github"
intent = "release"
access = "public"
template = "https://{host}/{{url_path}}"
token_transport = "none"
"#
            ));
        }
        plans.push_str(&format!(r#"
[[request_plans]]
id = "{plan}"
provider = "github"
access = "public"
[request_plans.api]
route = [{{kind="official"}}]
max_parallelism = 1
[request_plans.release]
route = [{{kind="proxy", id="{prefix}-edgeone"}}, {{kind="direct"}}, {{kind="proxy", id="{prefix}-cloudflare"}}]
race = true
max_parallelism = 2
[request_plans.raw]
route = [{{kind="direct"}}]
max_parallelism = 1
"#));
    }
    NetworkPolicy::parse(
        index,
        &[("proxies/release.toml".into(), proxies)].into(),
        &plans,
    )
    .unwrap()
}

fn package_channels(info: &AppUpdateInfo, region: InstallerRegion) -> Vec<InstallerChannel> {
    installer_sources_for_url(
        Some(&release_policy()),
        region,
        info.provider.as_ref().unwrap(),
        info.installer_url.as_deref().unwrap(),
    )
}

#[test]
fn installer_channels_follow_the_configured_region_per_call() {
    let policy = &release_policy();
    for (configured, expected) in [
        ("cn", InstallerRegion::MainlandChina),
        ("global", InstallerRegion::International),
        ("cn", InstallerRegion::MainlandChina),
    ] {
        let region = installer_region(configured);
        assert_eq!(region, expected);
        let sources = installer_manifest_sources(Some(policy), region);
        let ids = sources
            .iter()
            .map(|source| source.id.as_str())
            .collect::<Vec<_>>();
        let mainland = [
            "gitee-direct",
            "gitcode-direct",
            "github-direct",
            "github-proxy:oc2gh-release-public-edgeone",
            "github-proxy:oc2gh-release-public-cloudflare",
        ];
        let international = [
            "github-direct",
            "github-proxy:oc2gh-release-edgeone",
            "github-proxy:oc2gh-release-cloudflare",
        ];
        assert_eq!(
            ids,
            if configured == "cn" {
                &mainland[..]
            } else {
                &international[..]
            }
        );
        assert_eq!(
            sources.len(),
            sources
                .iter()
                .map(|source| &source.endpoint)
                .collect::<HashSet<_>>()
                .len()
        );
        for channel in &sources {
            let github = channel.provider == Provider::Github;
            assert_eq!(channel.execution.race, github);
            assert_eq!(
                channel.execution.max_parallelism,
                if github { 2 } else { 1 }
            );
            if channel.route == AssetDownloadRoute::Direct {
                assert_eq!(channel.endpoint, installer_manifest_url(&channel.provider));
            } else {
                let host = if channel.id.ends_with("cloudflare") {
                    "oc2gh.ch3ng.top"
                } else {
                    "oc2gh.5882778.xyz"
                };
                assert_eq!(
                    channel.endpoint,
                    installer_manifest_url(&Provider::Github).replace("github.com", host)
                );
            }
        }
    }
}

#[test]
fn missing_or_broken_plans_never_remove_official_https_routes() {
    let mut broken = release_policy();
    broken.plans.clear();
    for policy in [None, Some(&broken)] {
        let mainland = installer_manifest_sources(policy, InstallerRegion::MainlandChina);
        assert_eq!(mainland.len(), 3);
        for (channel, provider) in mainland.iter().zip(INSTALLER_PROVIDERS) {
            assert_eq!(channel.provider, provider);
            assert_eq!(channel.route, AssetDownloadRoute::Direct);
            assert_eq!(channel.endpoint, installer_manifest_url(&provider));
            let document = fixture(provider.clone());
            let url = document["platforms"][target().manifest_key()]["url"]
                .as_str()
                .unwrap();
            let packages =
                installer_sources_for_url(policy, InstallerRegion::MainlandChina, &provider, url);
            assert_eq!(packages.len(), 1);
            assert_eq!(packages[0].endpoint, url);
            assert_eq!(packages[0].route, AssetDownloadRoute::Direct);
        }
        let international = installer_manifest_sources(policy, InstallerRegion::International);
        assert_eq!(international.len(), 1);
        assert_eq!(
            international[0].endpoint,
            installer_manifest_url(&Provider::Github)
        );
    }
}

#[test]
fn a_saved_release_proxy_cannot_remove_direct_or_change_the_official_path() {
    let mut policy = release_policy();
    for template in [
        "https://oc2gh.ch3ng.top/untrusted/{url}",
        "https://oc2gh.ch3ng.top/{url}?access_token=should-not-be-sent",
        "https://oc2gh.ch3ng.top.example/{url}",
    ] {
        policy
            .proxies
            .get_mut("oc2gh-release-cloudflare")
            .unwrap()
            .template = template.into();
        let channels = installer_manifest_sources(Some(&policy), InstallerRegion::International);
        assert_eq!(
            channels[0].endpoint,
            installer_manifest_url(&Provider::Github)
        );
        assert!(
            channels
                .iter()
                .all(|channel| !channel.id.contains("cloudflare"))
        );
    }
    let release = &mut policy.plans.get_mut("github-public").unwrap().release;
    release.route = vec![Step::Proxy {
        id: "oc2gh-release-edgeone".into(),
    }];
    release.max_parallelism = 1;
    release.race = false;
    policy
        .proxies
        .get_mut("oc2gh-release-edgeone")
        .unwrap()
        .template = "https://custom.example/{url}".into();
    let supplied = installer_manifest_sources(Some(&policy), InstallerRegion::International);
    assert_eq!(supplied.len(), 1);
    assert_eq!(
        supplied[0].endpoint,
        installer_manifest_url(&Provider::Github)
    );
}

#[test]
fn each_released_format_is_selected_from_json_without_api_size_or_digest() {
    for provider in INSTALLER_PROVIDERS {
        let route = direct(provider.clone());
        let github = provider == Provider::Github;
        let document = fixture(provider);
        for (os, arch, kind) in [
            ("windows", "x86_64", "exe"),
            ("windows", "x86_64", "msi"),
            ("macos", "aarch64", "app"),
            ("macos", "x86_64", "app"),
        ] {
            let target = super::UpdateTarget::from_parts(os, arch, Some(kind)).unwrap();
            let info = inspect_installer_manifest(
                &route,
                &document,
                target,
                &semver::Version::new(1, 2, 3),
            )
            .unwrap()
            .unwrap();
            assert_eq!(info.installer_type, kind);
            assert_eq!(
                info.installer_url.as_deref(),
                document["platforms"][target.manifest_key()]["url"].as_str()
            );
            assert_eq!(info.body.as_deref(), Some("Release notes"));
            assert_eq!(info.date.as_deref(), Some("2026-10-13T19:33:14.785Z"));
            assert_eq!(info.download_size, None);
            let candidates = package_channels(&info, InstallerRegion::International);
            assert_eq!(candidates.len(), if github { 3 } else { 1 });
            let direct = &candidates[0];
            assert_eq!(direct.route, AssetDownloadRoute::Direct);
            assert_eq!(
                Some(direct.endpoint.as_str()),
                info.installer_url.as_deref()
            );
            if github {
                let path = direct.endpoint.strip_prefix("https://github.com").unwrap();
                for (candidate, host) in candidates[1..]
                    .iter()
                    .zip(["oc2gh.5882778.xyz", "oc2gh.ch3ng.top"])
                {
                    assert_eq!(candidate.route, AssetDownloadRoute::Proxy);
                    assert_eq!(candidate.endpoint, format!("https://{host}{path}"));
                }
            }
        }
    }
}

#[test]
fn manifest_winner_does_not_restrict_the_independent_package_pool() {
    let document = fixture(Provider::Github);
    let current = semver::Version::new(1, 0, 0);
    let region = InstallerRegion::MainlandChina;
    let mut expected = None;
    for route in installer_manifest_sources(Some(&release_policy()), region) {
        let info = inspect_installer_manifest(&route, &document, target(), &current)
            .unwrap()
            .unwrap();
        assert_eq!(info.manifest_url, route.endpoint);
        let candidates = package_channels(&info, region)
            .iter()
            .map(installer_candidate)
            .collect::<Vec<_>>();
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0].route, AssetDownloadRoute::Direct);
        assert_eq!(candidates[1].route, AssetDownloadRoute::Proxy);
        assert_eq!(candidates[2].route, AssetDownloadRoute::Proxy);
        assert_eq!(
            expected.get_or_insert_with(|| candidates.clone()),
            &candidates
        );
    }
}

#[test]
fn malformed_manifests_unsafe_urls_and_bad_package_names_fail() {
    let valid = fixture(Provider::Github);
    let mut invalid = vec![
        serde_json::json!({}),
        serde_json::json!({ "version": "invalid" }),
        serde_json::json!({ "version": "9.0.0", "pub_date": "yesterday" }),
        serde_json::json!({ "version": "9.0.0", "url": "https://example.com" }),
        serde_json::json!({ "version": "9.0.0+build" }),
    ];
    for url in [
        "http://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/download/v9.0.0/OC2ModManager_9.0.0_x64-setup.exe",
        "https://github.com/wrong/repo/releases/download/v9.0.0/OC2ModManager_9.0.0_x64-setup.exe",
        "https://gitcode.com/CH3NGYZ/untrusted/releases/download/v9.0.0/OC2ModManager_9.0.0_x64-setup.exe",
        "https://github.com.evil.example/CH3NGYZ/Overcooked-2-MOD-Manager/releases/download/v9.0.0/OC2ModManager_9.0.0_x64-setup.exe",
        "https://user@github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/download/v9.0.0/OC2ModManager_9.0.0_x64-setup.exe",
        "https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/download/v9.0.0/OC2ModManager_9.0.0_x64-setup.exe?token=x",
        "https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/download/v9.0.0/OC2ModManager_9.0.0_x64-setup.exe#fragment",
        "https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/download/v9.0.0/OC2ModManager_9.0.0_x64_en-US.msi",
        "https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/download/v9.0.0/OC2ModManager_8.0.0_x64-setup.exe",
    ] {
        let mut value = valid.clone();
        value["platforms"]["windows-x86_64-nsis"]["url"] = url.into();
        invalid.push(value);
    }
    for value in invalid {
        assert!(
            inspect_installer_manifest(
                &direct(Provider::Github),
                &value,
                target(),
                &semver::Version::new(1, 0, 0)
            )
            .is_err()
        );
    }
}

#[test]
fn empty_signature_keeps_a_confirmed_but_unavailable_release() {
    let mut document = fixture(Provider::Github);
    document["platforms"]["windows-x86_64-nsis"]["signature"] = String::new().into();
    let info = inspect_installer_manifest(
        &direct(Provider::Github),
        &document,
        target(),
        &semver::Version::new(1, 0, 0),
    )
    .unwrap()
    .unwrap();
    assert_eq!(info.version, "9.0.0");
    assert!(info.installer_url.is_none());
    assert_eq!(info.installer_signature, "");
    assert_eq!(info.installer_name, "OC2ModManager_9.0.0_x64-setup.exe");
    assert_eq!(info.install_mode, AppUpdateInstallMode::Unavailable);
}
