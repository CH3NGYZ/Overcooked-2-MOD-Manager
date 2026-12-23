use super::*;
use crate::archive::DownloadRoute;
use download::plan_framework_asset;

fn assert_github_framework_plan(url: &str, region: &str) {
    let plan = plan_framework_asset(url, region).unwrap();
    let path = url.strip_prefix("https://github.com").unwrap();
    let edgeone = (
        DownloadRoute::Proxy,
        format!("https://oc2gh.5882778.xyz{path}"),
    );
    let cloudflare = (
        DownloadRoute::Proxy,
        format!("https://oc2gh.ch3ng.top{path}"),
    );
    let direct = (DownloadRoute::Direct, url.to_string());
    let routes = plan
        .candidates
        .iter()
        .map(|candidate| (candidate.route, candidate.url.clone()))
        .collect::<Vec<_>>();
    let ids = plan
        .candidates
        .iter()
        .filter_map(|candidate| candidate.public_route_id())
        .collect::<Vec<_>>();
    if region == "cn" {
        assert_eq!(
            routes[0],
            (
                DownloadRoute::Proxy,
                format!("https://edgeone.gh-proxy.org/{url}")
            )
        );
        assert!(routes.ends_with(&[edgeone, cloudflare, direct]));
        assert_eq!(ids[0], "edgeone-gh-proxy-org");
        assert!(ids.ends_with(&["oc2gh-release-public-eo", "oc2gh-release-public-cf"]));
    } else {
        assert_eq!(routes, [direct, edgeone, cloudflare]);
        assert_eq!(ids, ["oc2gh-release-eo", "oc2gh-release-cf"]);
    }
    for candidate in &plan.candidates {
        assert!(candidate.history_identity().is_none());
        assert_eq!(
            candidate.public_route_id().is_some(),
            candidate.route == DownloadRoute::Proxy
        );
    }
    assert!(!plan.execution.race);
    assert_eq!(plan.execution.max_parallelism, 1);
    let policy = crate::network_policy::NetworkPolicy::active().unwrap();
    let configured = policy
        .resolve(
            &crate::models::Provider::Github,
            crate::models::RepositoryKind::Mod,
            region,
            &crate::models::NetworkPlanSelection::default(),
        )
        .unwrap();
    assert_eq!(plan.download_threads, configured.release.download_threads());
}

#[test]
fn fixed_framework_release_uses_the_asset_platform_and_region_plan() {
    for package in [Package::Windows, Package::MacOS] {
        for region in ["cn", "global"] {
            for provider in [Provider::Github, Provider::Gitcode] {
                assert_github_framework_plan(package.url(&provider), region);
            }
            let gitee = plan_framework_asset(package.url(&Provider::Gitee), region).unwrap();
            assert_eq!(gitee.candidates.len(), 1);
            assert_eq!(gitee.candidates[0].url, package.url(&Provider::Gitee));
            assert_eq!(gitee.candidates[0].route, DownloadRoute::Direct);
        }
    }
}

#[test]
fn legacy_macos_preloader_uses_the_selected_platform_and_region_route() {
    let gitee_url = "https://gitee.com/ch3ngyz/Overcooked-2-Installer-ResourceFiles/releases/download/bepinex/BepInEx.Preloader.dll";
    let github_url = "https://github.com/CH3NGYZ/Overcooked-2-Installer-ResourceFiles/releases/download/bepinex/BepInEx.Preloader.dll";
    for region in ["cn", "global"] {
        let url = legacy_macos_preloader_url(&Provider::Gitee);
        assert_eq!(url, gitee_url);
        let gitee = plan_framework_asset(url, region).unwrap();
        assert_eq!(gitee.candidates.len(), 1);
        assert_eq!(gitee.candidates[0].url, gitee_url);
        assert_eq!(gitee.candidates[0].route, DownloadRoute::Direct);
        assert!(gitee.candidates[0].identity.is_none());
        assert!(!gitee.execution.race);

        for provider in [Provider::Github, Provider::Gitcode] {
            let url = legacy_macos_preloader_url(&provider);
            assert_eq!(url, github_url);
            assert_github_framework_plan(url, region);
        }
    }
}

fn winhttp_state(root: &Path) -> WinhttpState {
    crate::bepinex::state(
        root,
        &GameConfig {
            path: String::new(),
            runtime: crate::models::GameRuntime::Wine,
        },
    )
}

#[test]
fn winhttp_state_machine() {
    let root = std::env::temp_dir().join(format!("oc2-winhttp-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    assert_eq!(winhttp_state(&root), WinhttpState::Missing);
    fs::write(root.join("winhttp.dll"), b"loader").unwrap();
    assert_eq!(winhttp_state(&root), WinhttpState::ModEnabled);
    fs::rename(root.join("winhttp.dll"), root.join("winhttp.dll.disabled")).unwrap();
    assert_eq!(winhttp_state(&root), WinhttpState::ModDisabled);
    fs::rename(root.join("winhttp.dll.disabled"), root.join("winhttp.dll")).unwrap();
    assert_eq!(winhttp_state(&root), WinhttpState::ModEnabled);
    assert_eq!(fs::read(root.join("winhttp.dll")).unwrap(), b"loader");
    fs::write(root.join("winhttp.dll.disabled"), b"disabled loader").unwrap();
    assert_eq!(winhttp_state(&root), WinhttpState::Conflict);
    fs::remove_file(root.join("winhttp.dll")).unwrap();
    fs::remove_file(root.join("winhttp.dll.disabled")).unwrap();
    assert_eq!(winhttp_state(&root), WinhttpState::Missing);
    fs::remove_dir(root).unwrap();
}

#[test]
fn winhttp_state_does_not_recognize_obsolete_marker() {
    let root = std::env::temp_dir().join(format!("oc2-winhttp-marker-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let obsolete = root.join("winhttp.dll.oc2mod.disabled");
    fs::write(&obsolete, b"obsolete loader").unwrap();
    assert_eq!(winhttp_state(&root), WinhttpState::Missing);
    fs::write(root.join("winhttp.dll"), b"loader").unwrap();
    assert_eq!(winhttp_state(&root), WinhttpState::ModEnabled);
    fs::remove_file(root.join("winhttp.dll")).unwrap();
    fs::remove_file(obsolete).unwrap();
    fs::remove_dir(root).unwrap();
}
