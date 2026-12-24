use super::UpdateTarget;
use super::channels::{
    InstallerChannel, InstallerRegion, emit_installer_channel_status, emit_installer_phase,
    installer_candidate, installer_channel_status, installer_manifest_sources,
    installer_package_sources, installer_policy, installer_region, wait_for_cancellation,
};
use super::manifest::{fetch_installer_manifest, manifest_client};
use crate::app_state::AppState;
use crate::archive;
use crate::download::history::RaceSession;
use crate::download::{DownloadContext, DownloadExecution, try_download_candidates_with_progress};
use crate::models::{AppUpdateChannelStatus, AppUpdateInfo, NetworkConfig, Provider};
use futures_util::StreamExt;
use semver::Version;
use std::collections::HashSet;
use tauri::AppHandle;

// Also bounds the Windows elevation handoff. A missing Content-Length must
// not let a faulty mirror exhaust memory before another source can be tried.
pub(super) const MAX_PACKAGE_BYTES: u64 = 128 * 1024 * 1024;

pub(crate) struct VerifiedInstallerDownload {
    pub(crate) bytes: Vec<u8>,
    #[cfg(target_os = "macos")]
    pub(crate) update: tauri_plugin_updater::Update,
}

pub(super) async fn download_installer(
    client: &reqwest::Client,
    url: &str,
    reporter: &archive::DownloadReporter,
    label: &str,
    network: &NetworkConfig,
    is_cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>, String> {
    tokio::select! {
        biased;
        _ = wait_for_cancellation(is_cancelled) => Err("download.cancelled".into()),
        result = read_installer(client, url, reporter, label, network) => result,
    }
}

async fn read_installer(
    client: &reqwest::Client,
    url: &str,
    reporter: &archive::DownloadReporter,
    label: &str,
    network: &NetworkConfig,
) -> Result<Vec<u8>, String> {
    let deadline = Some(tokio::time::Instant::now() + network.first_byte_timeout());
    let response = archive::send_before_first_byte_deadline(client.get(url), deadline).await?;
    super::channels::check_update_transport(response.url())?;
    if !response.status().is_success() {
        log::warn!("[update] 安装包 HTTP 状态={}", response.status().as_u16());
        return Err("update.downloadFailed".into());
    }
    let total = response.content_length();
    if total.is_some_and(|size| size > MAX_PACKAGE_BYTES) {
        return Err("update.downloadFailed".into());
    }
    let started = std::time::Instant::now();
    let mut downloaded = 0_u64;
    let mut bytes = Vec::with_capacity(total.unwrap_or_default().min(64 * 1024 * 1024) as usize);
    let mut stream = response.bytes_stream();
    let first_chunk = archive::first_nonempty_chunk(&mut stream, deadline).await?;
    let mut next_chunk = first_chunk.map(Ok::<_, reqwest::Error>);
    while let Some(chunk) = next_chunk {
        let chunk = chunk.map_err(|_| "download.incomplete")?;
        downloaded += chunk.len() as u64;
        if downloaded > MAX_PACKAGE_BYTES {
            return Err("update.downloadFailed".into());
        }
        reporter.received(chunk.len() as u64);
        bytes.extend_from_slice(&chunk);
        archive::emit_progress(reporter, label, downloaded, total, started.elapsed(), false);
        next_chunk = stream.next().await;
    }
    if downloaded == 0 {
        return Err("download.empty".into());
    }
    if total.is_some_and(|expected| expected != downloaded) {
        return Err("download.incomplete".into());
    }
    archive::emit_progress(reporter, label, downloaded, total, started.elapsed(), true);
    Ok(bytes)
}

pub(super) async fn download_verified_installer(
    client: &reqwest::Client,
    info: &AppUpdateInfo,
    channels: &[InstallerChannel],
    app: Option<&AppHandle>,
    region: InstallerRegion,
    verify: fn(&[u8], &str, &str) -> Result<(), String>,
    network: &NetworkConfig,
    is_cancelled: impl Copy + Fn() -> bool,
    race_session: Option<&RaceSession>,
) -> Result<Vec<u8>, String> {
    if channels.is_empty() {
        return Err("download.noCandidate".into());
    }
    let label = "update.downloadingInstaller";
    try_download_candidates_with_progress(
        channels.iter().map(installer_candidate).collect(),
        is_cancelled,
        |candidate, reporter| async move {
            let channel = channels
                .iter()
                .find(|channel| channel.endpoint == candidate.url)
                .ok_or("download.noCandidate")?;
            let report = |status, error| {
                if let Some(app) = app {
                    emit_installer_channel_status(
                        app,
                        region,
                        installer_channel_status(channel, status, error),
                    );
                }
            };
            report("downloading", None);
            let result = async {
                let bytes = download_installer(
                    client,
                    &candidate.url,
                    &reporter,
                    label,
                    network,
                    is_cancelled,
                )
                .await?;
                if is_cancelled() {
                    return Err("download.cancelled".into());
                }
                reporter.verifying();
                let size = info.download_size.filter(|size| *size > 0);
                let signature = info.installer_signature.clone();
                let version = info.version.clone();
                let verified = tauri::async_runtime::spawn_blocking(move || {
                    archive::validate_download_bytes(&bytes, size, None)?;
                    verify(&bytes, &signature, &version)?;
                    Ok::<_, String>(bytes)
                })
                .await
                .map_err(|_| "update.stageFailed")?;
                if is_cancelled() {
                    return Err("download.cancelled".into());
                }
                verified
            }
            .await;
            match &result {
                Ok(_) => report("downloaded", None),
                Err(error) if error == "download.cancelled" => report("cancelled", None),
                Err(error) => report("failed", Some(error.clone())),
            }
            result
        },
        network,
        Some(DownloadContext {
            execution: Some(DownloadExecution {
                max_parallelism: 1,
                race: false,
            }),
            label,
            file_name: Some(&info.installer_name),
            expected_size: info.download_size,
            race_session,
        }),
        archive::publish_download_progress,
    )
    .await
}

// Only a newly parsed official manifest can authorize a new URL. Retain all
// confirmed display and install metadata; the webview cannot supply a package.
fn bind_mirror(confirmed: &AppUpdateInfo, mirror: AppUpdateInfo) -> Result<AppUpdateInfo, String> {
    if mirror.installer_type != confirmed.installer_type
        || mirror.installer_name != confirmed.installer_name
    {
        return Err("update.manifestPlatformMismatch".into());
    }
    let url = mirror
        .installer_url
        .ok_or("update.manifestOrSignatureUnavailable")?;
    let bound = AppUpdateInfo {
        manifest_url: mirror.manifest_url,
        source_channel: mirror.source_channel,
        provider: mirror.provider,
        installer_url: Some(url.clone()),
        ..confirmed.clone()
    };
    super::validate_update_metadata(
        &mirror.version,
        &url::Url::parse(&url).map_err(|_| "update.manifestUrlInvalid")?,
        &mirror.installer_signature,
        &bound,
    )?;
    Ok(bound)
}

pub(super) async fn download_from_confirmed_manifests<T, Fut>(
    client: &reqwest::Client,
    channels: &[InstallerChannel],
    region: InstallerRegion,
    target: UpdateTarget,
    current_version: &Version,
    confirmed: &AppUpdateInfo,
    is_cancelled: impl Copy + Fn() -> bool,
    mut on_attempt: impl FnMut(&'static str),
    mut on_status: impl FnMut(AppUpdateChannelStatus),
    mut download: impl FnMut(AppUpdateInfo) -> Fut,
) -> Result<T, String>
where
    Fut: std::future::Future<Output = Result<T, String>>,
{
    if is_cancelled() {
        return Err("download.cancelled".into());
    }
    if target.kind != confirmed.installer_type
        || !confirmed.has_signed_package()
        || confirmed.current_version != current_version.to_string()
    {
        return Err("update.manifestPlatformMismatch".into());
    }
    let mut ordered = channels.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|channel| {
        // Keep mainland GitHub direct last even if it supplied the initial offer.
        if region == InstallerRegion::MainlandChina
            && channel.provider == Provider::Github
            && channel.route == archive::DownloadRoute::Direct
        {
            2
        } else if channel.endpoint == confirmed.manifest_url
            && Some(channel.id.as_str()) == confirmed.source_channel.as_deref()
        {
            0
        } else {
            1
        }
    });
    let mut package_error = None;
    let mut manifest_error = None;
    // A transient outage may affect even the only available direct route. Each
    // pass starts with a fresh manifest; shared package URLs are tried once per pass.
    for round in 1..=2 {
        let mut attempted = HashSet::new();
        for &channel in &ordered {
            if is_cancelled() {
                return Err("download.cancelled".into());
            }
            on_attempt(channel.name());
            on_status(installer_channel_status(channel, "checking", None));
            let reread =
                fetch_installer_manifest(client, channel, target, current_version, is_cancelled)
                    .await
                    .and_then(|info| {
                        info.ok_or_else(|| "update.manifestPlatformMismatch".to_string())
                    })
                    .and_then(|mirror| bind_mirror(confirmed, mirror));
            if is_cancelled() {
                return Err("download.cancelled".into());
            }
            let bound = match reread {
                Ok(info) => info,
                Err(error) if error == "download.cancelled" => return Err(error),
                Err(error) => {
                    on_status(installer_channel_status(
                        channel,
                        "failed",
                        Some(error.clone()),
                    ));
                    manifest_error = Some(error);
                    continue;
                }
            };
            let url = bound
                .installer_url
                .clone()
                .ok_or("update.manifestOrSignatureUnavailable")?;
            if !attempted.insert(url.clone()) {
                on_status(installer_channel_status(channel, "skipped", None));
                continue;
            }
            on_status(installer_channel_status(channel, "update_available", None));
            if is_cancelled() {
                return Err("download.cancelled".into());
            }
            let result = download(bound).await;
            if is_cancelled() {
                return Err("download.cancelled".into());
            }
            match result {
                Ok(download) => return Ok(download),
                Err(error) if error == "download.cancelled" => return Err(error),
                Err(error) => {
                    log::warn!(
                        "[update] 下载未通过，继续复核备用渠道：轮次={round}，渠道={}，原因={}",
                        channel.id,
                        crate::locale_tag::diagnostic_tag(&error)
                    );
                    on_status(installer_channel_status(
                        channel,
                        "failed",
                        Some(error.clone()),
                    ));
                    if error == "update.manifestOrSignatureUnavailable"
                        || error == "update.manifestPlatformMismatch"
                    {
                        // The route or macOS descriptor failed before fetching the package.
                        attempted.remove(&url);
                        manifest_error = Some(error);
                    } else if package_error.as_deref() != Some("update.signatureInvalid") {
                        package_error = Some(error);
                    }
                }
            }
        }
    }
    Err(package_error
        .or(manifest_error)
        .unwrap_or_else(|| "update.manifestOrSignatureUnavailable".into()))
}

// macOS needs the plugin's Update for the final .app install. Windows stages
// authenticated bytes directly and does not make an extra plugin request.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
async fn macos_update(
    app: &AppHandle,
    target: UpdateTarget,
    info: &AppUpdateInfo,
    is_cancelled: impl Fn() -> bool,
) -> Result<tauri_plugin_updater::Update, String> {
    use super::{
        channels::release_proxy_host,
        manifest::{MANIFEST_TIMEOUT, package},
    };
    use tauri_plugin_updater::UpdaterExt;
    let endpoint = url::Url::parse(&info.manifest_url).map_err(|_| "update.manifestUrlInvalid")?;
    let failed = |error: tauri_plugin_updater::Error| {
        log::warn!(
            "[update] macOS 清单复核失败：{}",
            super::updater_error_details(&error)
        );
        "update.manifestOrSignatureUnavailable"
    };
    let updater = app
        .updater_builder()
        .configure_client(|client| client.dns_resolver(crate::dns::ManagerDns))
        .target(target.manifest_key())
        .timeout(MANIFEST_TIMEOUT)
        .header("Cache-Control", "no-cache, no-store")
        .map_err(failed)?
        .header("Pragma", "no-cache")
        .map_err(failed)?
        .endpoints(vec![endpoint])
        .and_then(|builder| builder.build())
        .map_err(failed)?;
    let mut update = tokio::select! {
        biased;
        _ = wait_for_cancellation(is_cancelled) => return Err("download.cancelled".into()),
        _ = tokio::time::sleep(MANIFEST_TIMEOUT) => return Err("update.checkTimeout".into()),
        result = updater.check() => result.map_err(failed)?.ok_or("update.manifestOrSignatureUnavailable")?,
    };
    let version = Version::parse(&update.version).map_err(|_| "update.manifestPlatformMismatch")?;
    let package = package::validate(
        update.download_url.clone(),
        Some(&update.signature),
        target,
        &version,
        info.source_channel.as_deref().and_then(release_proxy_host),
    )?;
    let url = package.url.ok_or("update.manifestOrSignatureUnavailable")?;
    super::validate_update_metadata(&update.version, &url, &update.signature, info)?;
    update.download_url = url;
    Ok(update)
}

pub(crate) async fn download_confirmed_update(
    state: &AppState,
    app: &AppHandle,
    info: AppUpdateInfo,
    is_cancelled: impl Copy + Fn() -> bool,
    on_attempt: impl FnMut(&'static str),
) -> Result<(AppUpdateInfo, VerifiedInstallerDownload), String> {
    if is_cancelled() {
        return Err("download.cancelled".into());
    }
    let target = UpdateTarget::current()?;
    let config = state.config.load_or_default();
    let network = &config.network;
    let region = installer_region(&config.region);
    let policy = installer_policy(&config);
    let channels = installer_manifest_sources(region);
    let client = manifest_client()?;
    // Use the same system network path as the mandatory manifest check.
    let download_client = &crate::dns::system_client_builder()
        .connect_timeout(network.first_byte_timeout())
        .read_timeout(std::time::Duration::from_secs(120))
        .referer(false)
        .build()
        .map_err(|_| "update.downloadFailed")?;
    let race_session = &state.download_history.session();
    emit_installer_phase(app, region, "download", None, Some(info.clone()));
    let result = download_from_confirmed_manifests(
        &client,
        &channels,
        region,
        target,
        &app.package_info().version,
        &info,
        is_cancelled,
        on_attempt,
        |status| emit_installer_channel_status(app, region, status),
        |bound| async move {
            let packages = installer_package_sources(policy, region, &bound)?;
            #[cfg(target_os = "macos")]
            let update = macos_update(app, target, &bound, is_cancelled).await?;
            let bytes = download_verified_installer(
                download_client,
                &bound,
                &packages,
                Some(app),
                region,
                super::verify_download,
                network,
                is_cancelled,
                Some(race_session),
            )
            .await?;
            Ok((
                bound,
                VerifiedInstallerDownload {
                    bytes,
                    #[cfg(target_os = "macos")]
                    update,
                },
            ))
        },
    )
    .await?;
    race_session.commit();
    Ok(result)
}
