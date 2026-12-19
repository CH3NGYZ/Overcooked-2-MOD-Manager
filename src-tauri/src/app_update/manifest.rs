use super::UpdateTarget;
use super::channels::{
    InstallerChannel, InstallerRegion, emit_installer_channel_status, emit_installer_phase,
    installer_channel_status, installer_manifest_sources, installer_policy, wait_for_cancellation,
};
use crate::archive::DownloadRoute;
use crate::http_diagnostics::HttpRequestExt;
use crate::models::{
    AppConfig, AppDistribution, AppUpdateChannelStatus, AppUpdateCheckResult, AppUpdateInfo,
    AppUpdateInstallMode, Provider,
};
use crate::releases;
use futures_util::{StreamExt, stream::FuturesUnordered};
use semver::Version;
use serde::Deserialize;
use std::cmp::{Ordering, Reverse};
use tauri::AppHandle;

mod changelog;
mod package;

#[derive(Deserialize)]
struct ReleaseMetadata {
    version: Version,
    notes: Option<String>,
    pub_date: Option<String>,
}

pub(super) fn inspect_installer_manifest(
    channel: &InstallerChannel,
    document: &serde_json::Value,
    target: UpdateTarget,
    current_version: &Version,
) -> Result<Option<AppUpdateInfo>, String> {
    let manifest = ReleaseMetadata::deserialize(document).map_err(|_| "update.manifestInvalid")?;
    if !manifest.version.pre.is_empty() || !manifest.version.build.is_empty() {
        return Err("update.manifestNotStable".into());
    }
    if manifest
        .pub_date
        .as_deref()
        .is_some_and(|date| chrono::DateTime::parse_from_rfc3339(date).is_err())
    {
        return Err("update.manifestInvalid".into());
    }
    let package = package::select(document, target, &manifest.version)?;
    match manifest.version.cmp_precedence(current_version) {
        Ordering::Less => {
            log::warn!(
                "[update] 忽略落后清单：渠道={}，版本={}，当前={current_version}",
                channel.id,
                manifest.version
            );
            return Err("update.manifestInvalid".into());
        }
        Ordering::Equal => return Ok(None),
        Ordering::Greater => {}
    }
    let mut info = AppUpdateInfo {
        version: manifest.version.to_string(),
        current_version: current_version.to_string(),
        changelog: changelog::versioned_notes(
            document.get("changelog"),
            current_version,
            &manifest.version,
            manifest.notes.as_deref(),
        ),
        body: manifest.notes,
        date: manifest.pub_date,
        download_size: None,
        manifest_url: channel.endpoint.clone(),
        installer_url: None,
        installer_signature: String::new(),
        installer_name: String::new(),
        installer_type: target.kind.into(),
        provider: None,
        source_channel: Some(channel.id.clone()),
        install_mode: AppUpdateInstallMode::Unavailable,
    };
    if let Some(package) = package {
        info.installer_url = package.url;
        info.installer_signature = package.signature;
        info.installer_name = package.name;
        info.provider = Some(package.provider);
    }
    Ok(Some(info))
}

pub(super) async fn fetch_installer_manifest(
    client: &reqwest::Client,
    channel: &InstallerChannel,
    target: UpdateTarget,
    current_version: &Version,
    is_cancelled: impl Fn() -> bool,
) -> Result<Option<AppUpdateInfo>, String> {
    const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
    let request = async {
        let response = client
            .get(&channel.endpoint)
            .header("Cache-Control", "no-cache, no-store")
            .header("Pragma", "no-cache")
            .send_logged_metadata()
            .await
            .map_err(|_| "update.manifestRequestFailed")?;
        super::channels::check_update_transport(response.url())?;
        if !response.status().is_success() {
            return Err(crate::locale_tag::with_params(
                "update.manifestHttpStatus",
                &[("status", &response.status().as_u16().to_string())],
            ));
        }
        let too_large = |size: u64| {
            crate::locale_tag::with_params(
                "update.manifestTooLarge",
                &[("bytes", &size.to_string())],
            )
        };
        if let Some(size) = response
            .content_length()
            .filter(|&size| size > MAX_MANIFEST_BYTES as u64)
        {
            return Err(too_large(size));
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| "update.manifestReadFailed")?;
            let size = bytes.len().saturating_add(chunk.len());
            if size > MAX_MANIFEST_BYTES {
                return Err(too_large(size as u64));
            }
            bytes.extend_from_slice(&chunk);
        }
        let document = serde_json::from_slice(&bytes).map_err(|error| {
            log::warn!(
                "[update] 清单解析失败：渠道={}，字节={}，JSON={:?}，行={}，列={}",
                channel.id,
                bytes.len(),
                error.classify(),
                error.line(),
                error.column()
            );
            "update.manifestInvalid"
        })?;
        inspect_installer_manifest(channel, &document, target, current_version)
    };
    tokio::select! {
        biased;
        _ = wait_for_cancellation(is_cancelled) => Err("download.cancelled".into()),
        result = request => result,
    }
}

// Direct sources run concurrently. Only an unavailable or incomplete source
// needs a second request. Release proxies never decide ahead of an official GET.
pub(super) async fn compare_all_installer_manifest_routes(
    client: &reqwest::Client,
    channels: &[InstallerChannel],
    target: UpdateTarget,
    current_version: &Version,
    is_cancelled: impl Copy + Fn() -> bool,
    mut on_status: impl FnMut(AppUpdateChannelStatus),
) -> Result<Option<AppUpdateInfo>, String> {
    let mut best = None;
    let mut rank = None;
    let mut current = false;
    let mut failed = None;
    let mut retry = Vec::new();
    let mut pending = channels
        .iter()
        .enumerate()
        .filter(|(_, channel)| channel.route == DownloadRoute::Direct)
        .collect::<Vec<_>>();
    for round in 0..2 {
        let mut checks = FuturesUnordered::new();
        for (index, channel) in pending.drain(..) {
            if is_cancelled() {
                return Err("download.cancelled".into());
            }
            on_status(installer_channel_status(channel, "checking", None));
            checks.push(async move {
                (
                    index,
                    channel,
                    fetch_installer_manifest(
                        client,
                        channel,
                        target,
                        current_version,
                        is_cancelled,
                    )
                    .await,
                )
            });
        }
        while let Some((index, channel, result)) = checks.next().await {
            if is_cancelled() {
                return Err("download.cancelled".into());
            }
            let (status, error) = match result {
                Ok(Some(info)) => {
                    let signed = info.has_signed_package();
                    let version =
                        Version::parse(&info.version).map_err(|_| "update.manifestInvalid")?;
                    let candidate = (version, signed, Reverse(index));
                    if rank.as_ref().is_none_or(|previous| &candidate > previous) {
                        rank = Some(candidate);
                        best = Some(info);
                    }
                    if !signed {
                        retry.push((index, channel));
                    }
                    ("update_available", None)
                }
                Ok(None) => {
                    current = true;
                    ("latest", None)
                }
                Err(error) if error == "download.cancelled" => return Err(error),
                Err(error) => {
                    retry.push((index, channel));
                    failed = Some(error.clone());
                    ("failed", Some(error))
                }
            };
            on_status(installer_channel_status(channel, status, error));
        }
        if round == 1 {
            break;
        }
        let needs_package = best.as_ref().is_some_and(|info| !info.has_signed_package());
        let needs_github = retry
            .iter()
            .any(|(_, channel)| channel.provider == Provider::Github);
        if (best.is_none() && !current) || needs_package || needs_github {
            pending.append(&mut retry);
        }
        for (index, channel) in channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| channel.route == DownloadRoute::Proxy)
        {
            if needs_github || needs_package {
                pending.push((index, channel));
            } else {
                on_status(installer_channel_status(channel, "skipped", None));
            }
        }
        if pending.is_empty() {
            break;
        }
    }
    if is_cancelled() {
        return Err("download.cancelled".into());
    }
    if best.is_some() || current {
        Ok(best)
    } else {
        Err(failed.unwrap_or_else(|| "update.manifestRequestFailed".into()))
    }
}

pub(crate) async fn discover_installer_update(
    config: &AppConfig,
    app: &AppHandle,
    region: InstallerRegion,
) -> Result<AppUpdateCheckResult, String> {
    emit_installer_phase(app, region, "manifest", None, None);
    let target = UpdateTarget::current()?;
    let current_version = &app.package_info().version;
    let channels = installer_manifest_sources(installer_policy(config), region);
    let client = releases::build_client(config.network.api_timeout())
        .map_err(|_| "update.checkInitFailed")?;
    log::info!(
        "[update] 开始检查：当前={current_version}，目标={}，地区={}，渠道数={}",
        target.manifest_key(),
        region.as_str(),
        channels.len()
    );
    let mut statuses = Vec::<AppUpdateChannelStatus>::new();
    let update = compare_all_installer_manifest_routes(
        &client,
        &channels,
        target,
        current_version,
        || false,
        |status| {
            emit_installer_channel_status(app, region, status.clone());
            if let Some(previous) = statuses
                .iter_mut()
                .find(|previous| previous.id == status.id)
            {
                *previous = status;
            } else {
                statuses.push(status);
            }
        },
    )
    .await
    .inspect_err(|error| {
        log::error!(
            "[update] 无法确认当前版本，已尝试地区内全部更新渠道：{}",
            crate::locale_tag::diagnostic_tag(error)
        );
    })?;
    Ok(AppUpdateCheckResult {
        distribution: AppDistribution::Standalone,
        update,
        channels: statuses,
        all_failed: false,
        region: region.as_str().into(),
        installation_status: None,
        restart_path: None,
    })
}
