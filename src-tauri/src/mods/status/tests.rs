use super::*;
use crate::mods::test_support::{config, repository};

#[test]
fn update_summary_uses_the_reconciled_version_for_both_numeric_and_opaque_tags() {
    for (tag, effective, remote) in [
        ("v99.0.0", "0.9.0", "v99.0.0"),
        ("old-nightly", "old-nightly", "new-nightly"),
    ] {
        let mut repo = repository("release", ModDownloadMode::Release);
        repo.cached_releases[0].tag_name = remote.into();
        let mut local = installed("release", "latest");
        local.version = Some("0.9.0".into());
        local.update_version = Some(effective.into());
        local.repository_binding = ModRepositoryBinding::from_release(&repo, tag);
        let status = collect_update_status(&config(vec![repo]), &[local]);
        assert_eq!(status[0].local_version.as_deref(), Some(effective));
        assert_eq!(status[0].remote_version.as_deref(), Some(remote));
        assert_eq!(status[0].state, "update_available");
    }
}

fn installed(repository_id: &str, status: &str) -> InstalledMod {
    serde_json::from_value(serde_json::json!({
        "repository_id": repository_id, "repository_ids": [repository_id],
        "name": "Example", "dll_file": "BepInEx/plugins/Example.dll",
        "enabled": true, "version": "1.2.3.4", "version_source": "BepInPlugin",
        "update_available": false, "duplicate_guid": false, "status": status
    }))
    .unwrap()
}

#[test]
fn raw_update_status_ignores_cached_releases_and_api_errors() {
    let mut raw = repository("raw", ModDownloadMode::RepositoryFile);
    raw.last_error = Some("obsolete Release request failure".into());
    let statuses =
        collect_update_status(&config(vec![raw]), &[installed("raw", "not_release_asset")]);
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].local_version.as_deref(), Some("1.2.3.4"));
    assert_eq!(statuses[0].remote_version, None);
    assert_eq!(statuses[0].state, "not_release_asset");
}

#[test]
fn raw_installed_mod_cannot_supply_a_release_local_version() {
    let raw = repository("raw", ModDownloadMode::RepositoryFile);
    let release = repository("release", ModDownloadMode::Release);
    let mut local = installed("raw", "not_release_asset");
    local.repository_ids.push("release".into());
    let statuses = collect_update_status(&config(vec![raw, release]), &[local]);
    assert_eq!(statuses[0].state, "not_release_asset");
    assert_eq!(statuses[1].local_version, None);
    assert_eq!(statuses[1].remote_version.as_deref(), Some("99.0.0"));
    assert_eq!(statuses[1].state, "unknown");
}

#[test]
fn developer_source_is_not_an_update_target_even_with_a_newer_release() {
    let mut dev = repository("fixture", ModDownloadMode::Release);
    dev.source_id = Some("dev-fixture".into());
    let mut local = installed("fixture", "latest");
    local.repository_binding = ModRepositoryBinding::from_release(&dev, "v1.0.0");
    apply_mod_update_state(Some(&dev), &mut local);
    assert!(!local.update_available);
    assert_eq!(local.status, "installed");
    let mut settings = config(vec![dev]);
    settings.repository_sources.push(
        serde_json::from_value(serde_json::json!({
            "id": "dev-fixture", "nickname": "Fixture", "url": "https://example.invalid/mods.toml"
        }))
        .unwrap(),
    );
    assert!(collect_update_status(&settings, &[local]).is_empty());
}

#[test]
fn release_installed_mod_still_reports_updates() {
    let release = repository("release", ModDownloadMode::Release);
    let statuses = collect_update_status(&config(vec![release]), &[installed("release", "latest")]);
    assert_eq!(statuses[0].local_version.as_deref(), Some("1.2.3.4"));
    assert_eq!(statuses[0].remote_version.as_deref(), Some("99.0.0"));
    assert_eq!(statuses[0].state, "update_available");
}

#[test]
fn failed_release_refresh_overrides_cached_update_summary() {
    for cached_version in ["1.2.3.4", "99.0.0"] {
        let mut release = repository("release", ModDownloadMode::Release);
        release.cached_releases[0].version = Some(cached_version.into());
        release.cached_releases[0].tag_name = format!("v{cached_version}");
        release.last_error = Some("Release request failed".into());
        let statuses =
            collect_update_status(&config(vec![release]), &[installed("release", "latest")]);
        assert_eq!(statuses[0].state, "repository_unavailable");
        assert_eq!(statuses[0].local_version.as_deref(), Some("1.2.3.4"));
        assert_eq!(statuses[0].remote_version, None);
    }
}

#[test]
fn empty_release_or_invalid_versions_cannot_confirm_latest() {
    let mut release = repository("release", ModDownloadMode::Release);
    release.cached_releases.clear();
    let local = installed("release", "latest");
    let statuses = collect_update_status(&config(vec![release]), std::slice::from_ref(&local));
    assert_eq!(statuses[0].state, "unknown");
    assert_eq!(statuses[0].remote_version, None);

    let mut release = repository("release", ModDownloadMode::Release);
    release.cached_releases[0].version = Some("not-a-version".into());
    let statuses = collect_update_status(&config(vec![release]), std::slice::from_ref(&local));
    assert_eq!(statuses[0].state, "unknown");
}

#[test]
fn successful_release_retry_restores_update_summary() {
    let mut release = repository("release", ModDownloadMode::Release);
    release.last_error = Some("Release request failed".into());
    let local = installed("release", "repository_unavailable");
    let failed =
        collect_update_status(&config(vec![release.clone()]), std::slice::from_ref(&local));
    assert_eq!(failed[0].state, "repository_unavailable");
    release.last_error = None;
    let recovered =
        collect_update_status(&config(vec![release.clone()]), std::slice::from_ref(&local));
    assert_eq!(recovered[0].state, "update_available");
    release.cached_releases[0].version = local.version.clone();
    let current = collect_update_status(&config(vec![release]), std::slice::from_ref(&local));
    assert_eq!(current[0].state, "latest");
}

#[test]
fn failed_release_does_not_borrow_a_successful_bound_repositories_state() {
    let mut failed = repository("failed", ModDownloadMode::Release);
    failed.last_error = Some("Release request failed".into());
    let mut current = repository("current", ModDownloadMode::Release);
    current.cached_releases[0].version = Some("1.2.3.4".into());
    let mut local = installed("failed", "repository_unavailable");
    local.repository_ids.push("current".into());
    let statuses = collect_update_status(&config(vec![failed, current]), &[local]);
    assert_eq!(statuses[0].state, "repository_unavailable");
    assert_eq!(statuses[0].remote_version, None);
    assert_eq!(statuses[1].state, "latest");
}

#[test]
fn release_update_summary_uses_the_loaded_copy_in_both_scan_orders() {
    for online_version in ["19.0", "20.0"] {
        let mut release = repository("release", ModDownloadMode::Release);
        release.cached_releases[0].version = Some(online_version.into());
        release.cached_releases[0].tag_name = format!("v{online_version}");
        let config = config(vec![release]);
        let mut old = installed("release", "duplicate_lower_version");
        old.version = Some("18.3".into());
        old.load_warning = Some("存在更高版本，建议卸载".into());
        let mut loaded = installed("release", "latest");
        loaded.version = Some("19.0".into());
        for copies in [
            vec![old.clone(), loaded.clone()],
            vec![loaded.clone(), old.clone()],
        ] {
            let statuses = collect_update_status(&config, &copies);
            assert_eq!(statuses[0].local_version.as_deref(), Some("19.0"));
            assert_eq!(
                statuses[0].state,
                if online_version == "19.0" {
                    "latest"
                } else {
                    "update_available"
                }
            );
        }
    }
}

#[test]
fn lower_raw_copy_keeps_its_installation_source_and_never_reports_a_release_update() {
    let raw = repository("raw", ModDownloadMode::RepositoryFile);
    let release = repository("release", ModDownloadMode::Release);
    let mut lower_raw = installed("raw", "not_release_asset");
    lower_raw.version = Some("18.3".into());
    lower_raw.load_warning = Some("存在更高版本，建议卸载".into());
    lower_raw.repository_ids.push("release".into());
    let statuses = collect_update_status(&config(vec![raw, release]), &[lower_raw]);
    assert_eq!(statuses[0].local_version.as_deref(), Some("18.3"));
    assert_eq!(statuses[0].state, "not_release_asset");
    assert_eq!(statuses[1].local_version, None);
    assert_eq!(statuses[1].state, "unknown");
}

#[test]
fn bound_channel_keeps_explicit_suffix_and_platform_numeric_promotion() {
    for (api, legacy, tag, expected_beta) in [
        (Some(false), true, "v99.0.0.1", false),
        (Some(false), false, "v2.0.0-beta.3", true),
        (Some(false), false, "2.0-beta.3", true),
        (Some(false), true, "3.4.1-fix", false),
        (Some(false), true, "2.0.0+build.3", false),
        (Some(true), false, "v99.0.0", true),
        (None, true, "v99.0.0", true),
        (None, false, "v99.0.0-beta", true),
        (None, false, "v99.0.0", false),
    ] {
        let mut repo = repository("release", ModDownloadMode::Release);
        repo.cached_releases[0].api_prerelease = api;
        repo.cached_releases[0].prerelease = legacy;
        repo.cached_releases[0].tag_name = tag.into();
        for channel in [Channel::All, Channel::Stable, Channel::Beta] {
            let mut binding = ModRepositoryBinding::from_release(&repo, "v1.0.0").unwrap();
            binding.channel = channel;
            let expected = match binding.channel {
                Channel::All => true,
                Channel::Stable => !expected_beta,
                Channel::Beta => expected_beta,
            };
            assert_eq!(
                bound_release(&repo, &binding).is_some(),
                expected,
                "api={api:?}, legacy={legacy}, tag={tag}, channel={:?}",
                binding.channel
            );
        }
    }
}

#[test]
fn no_update_until_the_selected_release_has_a_downloadable_asset() {
    let mut repo = repository("release", ModDownloadMode::Release);
    let target = repo.cached_releases[0].clone();
    let mut current = target.clone();
    current.tag_name = "v1.0.0".into();
    current.version = Some("1.0.0".into());
    let mut mismatched = target.assets[0].clone();
    mismatched.name = "source.zip".into();
    let mut unavailable = target.assets[0].clone();
    unavailable.download_url = " ".into();
    for (assets, expected) in [
        (vec![], (false, "latest")),
        (vec![mismatched], (false, "latest")),
        (vec![unavailable], (false, "latest")),
        (target.assets.clone(), (true, "update_available")),
    ] {
        let mut release = target.clone();
        release.assets = assets;
        repo.cached_releases = vec![release, current.clone()];
        let mut local = installed("release", "latest");
        local.version = current.version.clone();
        for binding in [
            None,
            ModRepositoryBinding::from_release(&repo, &current.tag_name),
        ] {
            local.repository_binding = binding;
            assert_eq!(mod_update_state(Some(&repo), &local), expected);
            let status =
                collect_update_status(&config(vec![repo.clone()]), std::slice::from_ref(&local));
            assert_eq!(status[0].state, expected.1);
        }
    }
}
