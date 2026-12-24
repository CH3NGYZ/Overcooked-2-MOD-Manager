//! Installer inputs come from a confirmed native check, never from the webview.
use crate::app_state::AppState;
use crate::app_update::{
    UpdateTarget,
    channels::installer_region,
    distribution,
    download::download_confirmed_update,
    manifest::discover_installer_update,
    receipt::{self, Installation, InstallationState},
    recovery_links,
    staged::{DownloadStart, StagedInstaller},
};
use crate::archive;
use crate::models::{
    AppDistribution, AppUpdateCheckResult, AppUpdateInfo, AppUpdateInstallationStatus,
    OperationResult,
};
use crate::shell_open;
use tauri::{AppHandle, State};

#[tauri::command]
pub fn get_app_distribution() -> Result<AppDistribution, String> {
    distribution::current()
}

#[tauri::command]
pub async fn check_app_update(
    app: AppHandle,
    state: State<'_, AppState>,
    force: Option<bool>,
    on_manifest: tauri::ipc::Channel<String>,
    region: Option<String>,
) -> Result<AppUpdateCheckResult, String> {
    if distribution::current()? == AppDistribution::MicrosoftStore {
        let config = state.config.load_or_default();
        return Ok(distribution::store_check(
            installer_region(&config.region).as_str(),
        ));
    }
    let target = UpdateTarget::current()?;
    if region.as_deref().is_some_and(|region| {
        !matches!(
            region,
            crate::config::REGION_CHINESE_MAINLAND | crate::config::REGION_INTERNATIONAL
        )
    }) {
        return Err("config.invalidRegion".into());
    }
    let force = force.unwrap_or(false) || region.is_some();
    let (mut check, region) = {
        let _guard = state.operation.lock().map_err(|_| "lock.poisoned")?;
        let mut config = state.config.load_or_default();
        let check = state.app_updates.begin_check(region.is_some())?;
        if region.is_some() {
            state
                .config
                .save_with_selection(&mut config, region.as_deref(), None)
                .map_err(|error| error.to_string())?;
        }
        (check, installer_region(&config.region))
    };
    let (record, mode) = tauri::async_runtime::spawn_blocking(move || {
        (receipt::status(target), target.install_mode())
    })
    .await
    .map_err(|_| "update.checkInitFailed")?;
    let failed_version = record
        .as_ref()
        .filter(|record| record.status == Installation::Failed)
        .and_then(|record| record.version.as_ref());
    let cached = if !force && failed_version.is_none() {
        check.cached(region.as_str())
    } else {
        None
    };
    let minimum_version = check
        .minimum_version()
        .into_iter()
        .chain(failed_version)
        .max();
    let discovery = match cached {
        Some(result) => Ok(result),
        None => tokio::select! {
            biased;
            () = check.replaced() => return Err("download.cancelled".into()),
            result = discover_installer_update(&app, region, target, minimum_version, |attempt| {
                let _ = on_manifest.send(attempt.into());
            }) => result,
        },
    };
    let mut result = apply_receipt(discovery, record)?;
    if let Some(info) = &mut result.update {
        if info.installer_type != target.kind && info.has_signed_package() {
            return Err("update.manifestPlatformMismatch".into());
        }
        info.install_mode = mode;
    }
    let result = check.finish(result)?;
    log::info!(
        "[update] 检查完成：地区={}，强制联网={force}，新版={:?}，全部失败={}，安装状态={:?}",
        region.as_str(),
        result.update.as_ref().map(|info| &info.version),
        result.all_failed,
        result.installation_status
    );
    Ok(result)
}

fn apply_receipt(
    discovery: Result<AppUpdateCheckResult, String>,
    record: Option<InstallationState>,
) -> Result<AppUpdateCheckResult, String> {
    let Some(record) = record else {
        return discovery;
    };
    let mut result = match discovery {
        Ok(result) => result,
        Err(error) => {
            // Even on first launch offline, don't invite a second installer while
            // the OS is finishing an existing update or the new app needs opening.
            record.status.ensure_retryable()?;
            return Err(error);
        }
    };
    result.installation_status = match record.status {
        Installation::Applying => Some(AppUpdateInstallationStatus::Applying),
        Installation::RebootRequired => Some(AppUpdateInstallationStatus::RebootRequired),
        Installation::RestartFailed(path) => {
            result.restart_path = Some(crate::display_path::display_path(&path));
            Some(AppUpdateInstallationStatus::RestartFailed)
        }
        Installation::Failed => {
            // Receipts can never supply a URL, version to install, or permission to run.
            // Do not treat a lagging mirror as proof that the old app is current.
            if let Some(previous) = record.version
                && result
                    .update
                    .as_ref()
                    .and_then(|info| semver::Version::parse(&info.version).ok())
                    .is_none_or(|live| live.cmp_precedence(&previous).is_lt())
            {
                result.all_failed = true;
            }
            None
        }
    };
    Ok(result)
}

#[tauri::command]
pub async fn stage_app_update(
    app: AppHandle,
    state: State<'_, AppState>,
    channel: String,
    on_update: tauri::ipc::Channel<archive::DownloadProgress>,
    on_manifest: tauri::ipc::Channel<String>,
) -> Result<AppUpdateInfo, String> {
    let target = UpdateTarget::current()?;
    let mode = tauri::async_runtime::spawn_blocking(move || {
        if let Some(record) = receipt::status(target) {
            record.status.ensure_retryable()?;
        }
        Ok::<_, String>(target.install_mode())
    })
    .await
    .map_err(|_| "update.stageFailed")??;
    let transfer = match state.app_updates.start_download(&channel, mode)? {
        DownloadStart::Ready(info) => return Ok(*info),
        DownloadStart::Started(transfer) => transfer,
    };
    let (info, download) = archive::channel_download_progress(
        false,
        on_update,
        download_confirmed_update(
            &state,
            &app,
            (*transfer.info).clone(),
            || transfer.cancelled(),
            |attempt| {
                let _ = on_manifest.send(attempt.into());
            },
        ),
    )
    .await?;
    if transfer.cancelled() {
        return Err("download.cancelled".into());
    }
    if info.installer_type != target.kind || info.install_mode != mode {
        return Err("update.manifestPlatformMismatch".into());
    }
    let staged = tauri::async_runtime::spawn_blocking(move || {
        if target.install_mode() != mode {
            return Err("update.formatUnsupported".into());
        }
        StagedInstaller::prepare(download, info)
    })
    .await
    .map_err(|_| "update.stageFailed")??;
    transfer.publish(staged)
}

#[tauri::command]
pub fn open_app_update_website() -> Result<(), String> {
    shell_open::open_web_page(
        recovery_links::OFFICIAL_WEBSITE,
        shell_open::WebPageKind::External,
    )
    .map_err(|error| {
        log::warn!("[update] 打开官网失败：{error}");
        crate::locale_tag::with_params(
            "update.websiteOpenFailed",
            &[("url", recovery_links::OFFICIAL_WEBSITE)],
        )
    })
}

#[tauri::command]
pub async fn open_app_update_website_and_exit(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    if matches!(distribution::current(), Ok(AppDistribution::MicrosoftStore)) {
        return Err("update.microsoftStoreOnly".into());
    }
    super::system::request_user_exit(
        app,
        state.inner().clone(),
        super::system::ExitAction::OpenRecoveryWebsite,
    )
    .await
}

#[tauri::command]
pub fn open_update_repository(
    state: State<'_, AppState>,
    version: Option<String>,
) -> Result<OperationResult, String> {
    if distribution::current()? == AppDistribution::MicrosoftStore {
        shell_open::open_url(distribution::STORE_UPDATES_URI)?;
        return Ok(OperationResult {
            ok: true,
            message: "update.microsoftStoreOpened".into(),
        });
    }
    let config = state.config.load_or_default();
    let url = version
        .as_deref()
        .map(recovery_links::official_release_url)
        .unwrap_or_else(|| recovery_links::release_list_url(installer_region(&config.region)));
    open_release_page(url)
}

#[tauri::command]
pub fn open_release_page(url: String) -> Result<OperationResult, String> {
    shell_open::open_web_page(&url, shell_open::WebPageKind::Release)?;
    Ok(OperationResult {
        ok: true,
        message: "update.pageOpenedDetail".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(version: Option<&str>) -> AppUpdateCheckResult {
        serde_json::from_value(serde_json::json!({
            "update": version.map(|version| serde_json::json!({
                "version": version, "current_version": "1.0.0", "install_mode": "deferred",
            })), "all_failed": false, "channels": [], "region": "cn"
        }))
        .unwrap()
    }

    #[test]
    fn retry_after_failure_requires_live_evidence_and_does_not_create_a_fake_package() {
        for (version, failed) in [
            (None, true),
            (Some("1.1.0"), true),
            (Some("1.2.0"), false),
            (Some("1.3.0"), false),
        ] {
            let result = apply_receipt(
                Ok(live(version)),
                Some(InstallationState {
                    status: Installation::Failed,
                    version: Some(semver::Version::new(1, 2, 0)),
                }),
            )
            .unwrap();
            assert_eq!(result.all_failed, failed);
            assert!(result.installation_status.is_none());
            assert_eq!(
                result.update.as_ref().map(|info| info.version.as_str()),
                version
            );
        }
    }

    #[test]
    fn offline_first_launch_preserves_pending_installer_instructions_but_never_grants_access() {
        for (status, expected) in [
            (Installation::Applying, "update.inProgress"),
            (Installation::RebootRequired, "update.rebootRequired"),
            (
                Installation::RestartFailed("manager".into()),
                "update.restartFailed?reason=manager",
            ),
            (Installation::Failed, "update.manifestRequestFailed"),
        ] {
            let outcome = apply_receipt(
                Err("update.manifestRequestFailed".into()),
                Some(InstallationState {
                    status,
                    version: None,
                }),
            );
            assert_eq!(outcome.unwrap_err(), expected);
        }
    }

    #[test]
    fn a_repaired_manager_reports_its_verified_location_instead_of_a_second_install() {
        let result = apply_receipt(
            Ok(live(Some("1.2.0"))),
            Some(InstallationState {
                status: Installation::RestartFailed("manager".into()),
                version: Some(semver::Version::new(1, 2, 0)),
            }),
        )
        .unwrap();
        assert!(matches!(
            result.installation_status,
            Some(AppUpdateInstallationStatus::RestartFailed)
        ));
        assert_eq!(result.restart_path.as_deref(), Some("manager"));
    }

    #[test]
    fn an_unreadable_old_receipt_does_not_disable_updates_or_forge_a_release() {
        let result = apply_receipt(
            Ok(live(None)),
            Some(InstallationState {
                status: Installation::Failed,
                version: None,
            }),
        )
        .unwrap();
        assert!(result.update.is_none());
        assert!(!result.all_failed);
    }
}
