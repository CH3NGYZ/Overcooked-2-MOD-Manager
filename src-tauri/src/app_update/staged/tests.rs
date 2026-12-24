use super::*;
use crate::models::{AppDistribution, AppUpdateCheckResult, AppUpdateInstallationStatus};

fn offer(version: &str) -> AppUpdateInfo {
    serde_json::from_value(serde_json::json!({
        "version": version, "current_version": "99.0.0",
        "installer_name": format!("OC2ModManager_{version}_x64-setup.exe"),
        "installer_type": "exe", "installer_url": "https://example.test/signed-installer",
        "installer_signature": "fixture", "source_channel": "primary",
        "install_mode": "deferred",
    }))
    .unwrap()
}

fn response(update: Option<AppUpdateInfo>) -> AppUpdateCheckResult {
    AppUpdateCheckResult {
        update,
        channels: vec![],
        region: "cn".into(),
        distribution: AppDistribution::Standalone,
        all_failed: false,
        installation_status: None,
        restart_path: None,
    }
}

fn check(updates: &AppUpdates, update: Option<AppUpdateInfo>) -> AppUpdateCheckResult {
    updates
        .begin_check(false)
        .unwrap()
        .finish(response(update))
        .unwrap()
}

fn start(updates: &AppUpdates) -> StageGuard<'_> {
    match updates
        .start_download("primary", AppUpdateInstallMode::Deferred)
        .unwrap()
    {
        DownloadStart::Started(guard) => guard,
        DownloadStart::Ready(_) => panic!("a new offer must not inherit a staged package"),
    }
}

#[test]
fn locked_ipc_allows_update_recovery_and_quit_but_not_new_work_or_unknown_commands() {
    for allowed in [
        "get_config",
        "get_install_language",
        "get_app_distribution",
        "check_app_update",
        "stage_app_update",
        "apply_staged_app_update",
        "open_app_update_website_and_exit",
        "exit_app",
        "cancel_download",
        "validate_diychef_draft",
        "save_diychef_config",
        "retry_mod_change_recovery",
    ] {
        assert!(!requires_current(allowed), "{allowed}");
    }
    for denied in [
        "evaluate_mod_changes",
        "execute_mod_changes",
        "open_diychef_editor",
        "initialize_diychef_config",
        "delete_diychef_resource",
        "migrate_diychef_resources",
        "install_local_mod",
        "launch_normal",
        "launch_no_mod",
        "refresh_mod_repository",
        "get_dashboard",
        "migrate_manager_data",
        "clear_all_config",
        "relaunch_as_admin",
        "open_devtools",
        "future_business_command",
    ] {
        assert!(requires_current(denied), "{denied}");
    }
}

#[test]
fn only_a_successful_live_check_opens_the_gate_and_failures_revoke_the_cache() {
    let updates = AppUpdates::default();
    assert!(!updates.is_current().unwrap());
    let mut first = updates.begin_check(false).unwrap();
    assert!(first.cached("cn").is_none());
    assert!(updates.begin_check(false).is_err());
    assert!(!updates.is_current().unwrap());
    first.finish(response(None)).unwrap();
    assert!(updates.is_current().unwrap());
    let mut retry = updates.begin_check(false).unwrap();
    assert!(retry.cached("cn").is_some());
    assert!(retry.cached("global").is_none());
    assert!(!updates.is_current().unwrap());
    drop(retry); // timeout, cancellation or an early ?
    let mut next = updates.begin_check(false).unwrap();
    assert!(next.cached("cn").is_none());
    next.finish(AppUpdateCheckResult {
        all_failed: true,
        ..response(None)
    })
    .unwrap();
    assert!(!updates.is_current().unwrap());
    check(&updates, None);
    assert!(updates.is_current().unwrap());
}

#[tokio::test]
async fn region_restart_cancels_discovery_without_allowing_the_old_check_to_unlock() {
    let updates = AppUpdates::default();
    let old = updates.begin_check(false).unwrap();
    let mut replacement = updates.begin_check(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), old.replaced())
        .await
        .expect("old request must wake even before it begins waiting");
    assert!(old.finish(response(Some(offer("99.2.0")))).is_err());
    assert!(!updates.is_current().unwrap());
    assert!(
        updates.begin_check(false).is_err(),
        "dropping the old check must not revoke the replacement"
    );
    assert!(replacement.cached("cn").is_none());
    replacement.finish(response(None)).unwrap();
    assert!(updates.is_current().unwrap());
    let live_retry = updates.begin_check(true).unwrap();
    assert!(live_retry.cache.is_none(), "a region switch must go online");
}

#[test]
fn in_progress_reboot_and_restart_are_never_a_version_confirmation() {
    let updates = AppUpdates::default();
    for status in [
        AppUpdateInstallationStatus::Applying,
        AppUpdateInstallationStatus::RebootRequired,
        AppUpdateInstallationStatus::RestartFailed,
    ] {
        updates
            .begin_check(false)
            .unwrap()
            .finish(AppUpdateCheckResult {
                installation_status: Some(status),
                ..response(None)
            })
            .unwrap();
        assert!(!updates.is_current().unwrap());
        assert!(updates.closing().unwrap().ready().is_err());
    }
}

#[test]
fn a_failed_check_or_stale_mirror_cannot_unlock_or_downgrade_a_known_newer_version() {
    let updates = AppUpdates::default();
    check(&updates, Some(offer("99.2.0")));
    drop(updates.begin_check(false).unwrap());
    assert!(check(&updates, None).all_failed);
    assert!(check(&updates, Some(offer("99.1.0"))).all_failed);
    assert!(!updates.is_current().unwrap());
    assert!(
        updates
            .start_download("primary", AppUpdateInstallMode::Deferred)
            .is_err()
    );
    assert_eq!(
        check(&updates, Some(offer("99.2.0")))
            .update
            .unwrap()
            .version,
        "99.2.0"
    );
    assert_eq!(start(&updates).info.version, "99.2.0");
}

#[test]
fn an_unsigned_update_is_mandatory_but_never_executable() {
    let updates = AppUpdates::default();
    for signature in ["", " \t"] {
        let result = check(
            &updates,
            Some(AppUpdateInfo {
                installer_signature: signature.into(),
                ..offer("99.1.0")
            }),
        );
        assert_eq!(
            result.update.unwrap().install_mode,
            AppUpdateInstallMode::Unavailable
        );
        assert!(!updates.is_current().unwrap());
        assert!(
            updates
                .start_download("primary", AppUpdateInstallMode::Deferred)
                .is_err()
        );
    }
}

#[test]
fn only_one_transfer_can_run_and_failure_releases_the_slot_for_online_retry() {
    let updates = AppUpdates::default();
    check(&updates, Some(offer("99.1.0")));
    assert!(
        updates
            .start_download("other", AppUpdateInstallMode::Deferred)
            .is_err()
    );
    assert!(
        updates
            .start_download("primary", AppUpdateInstallMode::Administrator)
            .is_err()
    );
    let first = start(&updates);
    assert!(updates.begin_check(false).is_err());
    assert!(
        matches!(updates.start_download("primary", AppUpdateInstallMode::Deferred), Err(error) if error == IN_PROGRESS)
    );
    assert!(!first.cancelled());
    drop(first);
    check(&updates, Some(offer("99.1.0")));
    assert!(!start(&updates).cancelled());
}

#[test]
fn quit_during_check_cannot_publish_after_the_exit_guard_is_taken() {
    let updates = AppUpdates::default();
    let check = updates.begin_check(false).unwrap();
    let closing = updates.closing().unwrap();
    assert!(check.finish(response(None)).is_err());
    drop(closing);
    assert!(!updates.is_current().unwrap());
    assert!(updates.begin_check(false).is_ok());
}

#[test]
fn quit_cancels_the_download_and_does_not_schedule_an_install() {
    let updates = AppUpdates::default();
    check(&updates, Some(offer("99.1.0")));
    let download = start(&updates);
    let closing = updates.closing().unwrap();
    assert!(!download.cancelled());
    assert!(updates.closing().is_err());
    assert!(!closing.wait_for_download(Duration::ZERO).unwrap());
    assert!(download.cancelled());
    std::thread::scope(|scope| {
        scope.spawn(move || drop(download));
        assert!(closing.wait_for_download(Duration::from_secs(5)).unwrap());
    });
    assert!(closing.ready().is_err());
    drop(closing);
    assert!(!start(&updates).cancelled());
}

#[test]
fn a_mirror_can_change_the_route_but_not_the_signed_identity_or_privilege() {
    let expected = offer("99.1.0");
    let mut alternative = expected.clone();
    alternative.installer_url = Some("https://mirror.test/signed-installer".into());
    alternative.source_channel = Some("backup".into());
    assert!(matches_package(&expected, &alternative));
    for changed in [
        AppUpdateInfo {
            installer_signature: "other".into(),
            ..alternative.clone()
        },
        AppUpdateInfo {
            installer_type: "msi".into(),
            ..alternative.clone()
        },
        AppUpdateInfo {
            installer_name: "other.exe".into(),
            ..alternative.clone()
        },
        AppUpdateInfo {
            install_mode: AppUpdateInstallMode::Administrator,
            ..alternative.clone()
        },
        AppUpdateInfo {
            version: "99.0.1".into(),
            ..alternative
        },
    ] {
        assert!(!matches_package(&expected, &changed));
    }
}

#[cfg(windows)]
#[test]
fn rechecking_revokes_even_an_already_verified_payload_and_never_reuses_consent() {
    let updates = AppUpdates::default();
    let info = offer("99.1.0");
    check(&updates, Some(info.clone()));
    start(&updates)
        .publish(StagedInstaller {
            info: info.clone(),
            prepared: Prepared::test_fixture(),
        })
        .unwrap();
    assert!(updates.closing().unwrap().ready().is_ok());
    assert!(matches!(
        updates.start_download("primary", info.install_mode),
        Ok(DownloadStart::Ready(_))
    ));
    check(
        &updates,
        Some(AppUpdateInfo {
            installer_signature: "replacement".into(),
            ..info
        }),
    );
    assert!(updates.closing().unwrap().ready().is_err());
    assert_eq!(start(&updates).info.installer_signature, "replacement");
}
