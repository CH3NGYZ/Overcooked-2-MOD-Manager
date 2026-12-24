use super::UpdateTarget;
use super::channels::{
    InstallerChannel, InstallerRegion, emit_installer_channel_status, emit_installer_phase,
    installer_channel_status, installer_manifest_sources, wait_for_cancellation,
};
use crate::http_diagnostics::HttpRequestExt;
use crate::models::{
    AppDistribution, AppUpdateChannelStatus, AppUpdateCheckResult, AppUpdateInfo,
    AppUpdateInstallMode,
};
use futures_util::StreamExt;
use semver::Version;
use serde::Deserialize;
use std::cmp::Ordering;
use std::time::Duration;
use tauri::AppHandle;

mod changelog;
pub(super) mod package;

pub(super) const MANIFEST_TIMEOUT: Duration = Duration::from_secs(10);
const MANIFEST_OLDER: &str = "update.manifestOlder";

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
    let package = package::select(
        document,
        target,
        &manifest.version,
        channel.release_proxy_host(),
    )?;
    match manifest.version.cmp_precedence(current_version) {
        Ordering::Less => {
            log::info!(
                "[update] 清单版本低于本机：渠道={}，版本={}，当前={current_version}",
                channel.id,
                manifest.version
            );
            return Ok(None);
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
        info.installer_url = package.url.map(|url| url.to_string());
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
    let deadline = tokio::time::Instant::now() + MANIFEST_TIMEOUT;
    const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
    let request = async {
        let response = client
            .get(&channel.endpoint)
            .header("Cache-Control", "no-cache, no-store")
            .header("Pragma", "no-cache")
            .send_logged_metadata()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    "update.checkTimeout"
                } else {
                    "update.manifestRequestFailed"
                }
            })?;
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
            let chunk = chunk.map_err(|error| {
                if error.is_timeout() {
                    "update.checkTimeout"
                } else {
                    "update.manifestReadFailed"
                }
            })?;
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
        _ = tokio::time::sleep_until(deadline) => Err("update.checkTimeout".into()),
        result = request => result,
    }
}

pub(super) async fn check_installer_manifest_routes(
    client: &reqwest::Client,
    channels: &[InstallerChannel],
    target: UpdateTarget,
    current_version: &Version,
    minimum_version: Option<&Version>,
    is_cancelled: impl Copy + Fn() -> bool,
    mut on_attempt: impl FnMut(&'static str),
    mut on_status: impl FnMut(AppUpdateChannelStatus),
) -> Result<Option<AppUpdateInfo>, String> {
    let mut unavailable = None;
    let mut floor = minimum_version.unwrap_or(current_version).clone();
    let mut older = None;
    let mut failed = None;
    for channel in channels {
        if is_cancelled() {
            return Err("download.cancelled".into());
        }
        on_attempt(channel.name());
        on_status(installer_channel_status(channel, "checking", None));
        let result =
            fetch_installer_manifest(client, channel, target, current_version, is_cancelled).await;
        if is_cancelled() {
            return Err("download.cancelled".into());
        }
        let error = match result {
            Ok(Some(info)) => {
                let version =
                    Version::parse(&info.version).map_err(|_| "update.manifestInvalid")?;
                if version.cmp_precedence(&floor).is_ge() {
                    on_status(installer_channel_status(channel, "update_available", None));
                    if info.has_signed_package() {
                        return Ok(Some(info));
                    }
                    // A newer version without the correct package is still evidence
                    // that later mirrors must not unlock or downgrade this session.
                    floor = version;
                    unavailable = Some(info);
                    continue;
                }
                older_manifest_error(&floor)
            }
            Ok(None) if current_version.cmp_precedence(&floor).is_ge() => {
                on_status(installer_channel_status(channel, "latest", None));
                return Ok(None);
            }
            Ok(None) => older_manifest_error(&floor),
            Err(error) if error == "download.cancelled" => return Err(error),
            Err(error) => error,
        };
        on_status(installer_channel_status(
            channel,
            "failed",
            Some(error.clone()),
        ));
        if crate::locale_tag::diagnostic_tag(&error) == MANIFEST_OLDER {
            older = Some(error);
        } else {
            failed = Some(error);
        }
    }
    if unavailable.is_some() {
        Ok(unavailable)
    } else {
        // A reachable route with an older release explains the block better than a later timeout.
        Err(older
            .or(failed)
            .unwrap_or_else(|| "update.manifestRequestFailed".into()))
    }
}

fn older_manifest_error(minimum: &Version) -> String {
    crate::locale_tag::with_params(MANIFEST_OLDER, &[("minimum", &minimum.to_string())])
}

pub(super) fn manifest_client() -> Result<reqwest::Client, String> {
    // The explicit per-attempt deadline covers redirects and the entire body.
    // The client timeout is a backstop, independent of the API settings.
    crate::dns::system_client_builder()
        .timeout(MANIFEST_TIMEOUT)
        .connect_timeout(MANIFEST_TIMEOUT)
        .referer(false)
        .build()
        .map_err(|_| "update.checkInitFailed".into())
}

pub(crate) async fn discover_installer_update(
    app: &AppHandle,
    region: InstallerRegion,
    target: UpdateTarget,
    minimum_version: Option<&Version>,
    on_attempt: impl FnMut(&'static str),
) -> Result<AppUpdateCheckResult, String> {
    emit_installer_phase(app, region, "manifest", None, None);
    let current_version = &app.package_info().version;
    let channels = installer_manifest_sources(region);
    let client = manifest_client()?;
    log::info!(
        "[update] 开始检查：当前={current_version}，目标={}，地区={}，渠道数={}",
        target.manifest_key(),
        region.as_str(),
        channels.len()
    );
    let mut statuses = Vec::new();
    let update = check_installer_manifest_routes(
        &client,
        &channels,
        target,
        current_version,
        minimum_version,
        || false,
        on_attempt,
        |status| {
            emit_installer_channel_status(app, region, status.clone());
            if status.status != "checking" {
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
