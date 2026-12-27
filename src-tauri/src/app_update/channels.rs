use crate::archive::DownloadRoute as AssetDownloadRoute;
use crate::download::DownloadCandidate as AssetDownloadCandidate;
use crate::download::history::{HistoryPurpose, RouteIdentity};
use crate::download::planning::materialize_route;
use crate::models::{
    AppConfig, AppUpdateChannelEvent, AppUpdateChannelStatus, AppUpdateInfo, AppUpdatePhaseEvent,
    NetworkPlanSelection, Provider, RepositoryKind,
};
use crate::network_policy::{Intent, NetworkPolicy, Step, TokenTransport};
use tauri::AppHandle;
use tauri::Emitter;

pub(crate) const INSTALLER_GITEE_OWNER: &str = "ch3ngyz";

pub(crate) const INSTALLER_GITEE_REPO: &str = "Overcooked-2-MOD-Manager";

pub(crate) const INSTALLER_GITHUB_OWNER: &str = "CH3NGYZ";

pub(crate) const INSTALLER_GITHUB_REPO: &str = "Overcooked-2-MOD-Manager";
pub(crate) const INSTALLER_GITCODE_OWNER: &str = "CH3NGYZ";
pub(crate) const INSTALLER_GITCODE_REPO: &str = "Overcooked-2-Manager";

#[cfg(test)]
pub(crate) const INSTALLER_PROVIDERS: [Provider; 3] =
    [Provider::Gitee, Provider::Gitcode, Provider::Github];

const EDGEONE_RELEASE_HOST: &str = "oc2gh.5882778.xyz";
const CLOUDFLARE_RELEASE_HOST: &str = "oc2gh.ch3ng.top";

#[derive(Debug, Clone)]
pub(crate) struct InstallerChannel {
    pub(crate) id: String,
    pub(crate) provider: Provider,
    pub(crate) endpoint: String,
    pub(crate) route: AssetDownloadRoute,
    pub(crate) identity: Option<RouteIdentity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallerRegion {
    MainlandChina,
    International,
}

impl InstallerRegion {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::MainlandChina => crate::config::REGION_CHINESE_MAINLAND,
            Self::International => crate::config::REGION_INTERNATIONAL,
        }
    }
}

pub(crate) fn installer_region(region: &str) -> InstallerRegion {
    if region == crate::config::REGION_CHINESE_MAINLAND {
        InstallerRegion::MainlandChina
    } else {
        InstallerRegion::International
    }
}

pub(crate) fn installer_manifest_url(provider: &Provider) -> String {
    match provider {
        Provider::Gitcode => format!(
            "https://gitcode.com/{INSTALLER_GITCODE_OWNER}/{INSTALLER_GITCODE_REPO}/releases/download/latest/latest.json"
        ),
        Provider::Gitee => format!(
            "https://gitee.com/{INSTALLER_GITEE_OWNER}/{INSTALLER_GITEE_REPO}/releases/download/latest/latest.json"
        ),
        Provider::Github => format!(
            "https://github.com/{INSTALLER_GITHUB_OWNER}/{INSTALLER_GITHUB_REPO}/releases/latest/download/latest.json"
        ),
    }
}

pub(super) fn installer_policy(config: &AppConfig) -> Option<&NetworkPolicy> {
    config.network_policy.as_deref().or_else(|| {
        NetworkPolicy::shared()
            .inspect_err(|error| {
                log::warn!(
                    "[update] 内置计划不可用，仅使用官方直连：{}",
                    crate::locale_tag::diagnostic_tag(error)
                );
            })
            .ok()
    })
}

impl InstallerChannel {
    pub(super) fn direct(provider: &Provider, url: String) -> Self {
        let name = match provider {
            Provider::Gitee => "gitee",
            Provider::Github => "github",
            Provider::Gitcode => "gitcode",
        };
        Self {
            id: format!("{name}-direct"),
            provider: provider.clone(),
            endpoint: url,
            route: AssetDownloadRoute::Direct,
            identity: None,
        }
    }
}

pub(super) fn release_proxy_host(channel: &str) -> Option<&'static str> {
    match channel.strip_prefix("github-proxy:")? {
        "gh-release-public-eo" => Some("gh.5882778.xyz"),
        "gh-release-public-eo-cf" | "gh-release-public-cf" => Some("gh.ch3ng.top"),
        "oc2gh-release-edgeone"
        | "oc2gh-release-public-edgeone"
        | "oc2gh-release-eo"
        | "oc2gh-release-public-eo" => Some(EDGEONE_RELEASE_HOST),
        "oc2gh-release-cloudflare"
        | "oc2gh-release-public-cloudflare"
        | "oc2gh-release-cf"
        | "oc2gh-release-public-cf" => Some(CLOUDFLARE_RELEASE_HOST),
        _ => None,
    }
}

fn github_proxy_url(host: &str, url: &str) -> Option<String> {
    let path = url.strip_prefix("https://github.com/")?;
    Some(format!("https://{host}/{path}"))
}

impl InstallerChannel {
    pub(super) fn release_proxy_host(&self) -> Option<&'static str> {
        release_proxy_host(&self.id)
    }

    pub(super) fn name(&self) -> &'static str {
        match (self.release_proxy_host(), &self.provider) {
            (Some(EDGEONE_RELEASE_HOST | "gh.5882778.xyz"), _) => "EdgeOne",
            (Some(CLOUDFLARE_RELEASE_HOST | "gh.ch3ng.top"), _) => "Cloudflare",
            (_, Provider::Gitee) => "Gitee",
            (_, Provider::Gitcode) => "GitCode",
            (_, Provider::Github) => "GitHub",
        }
    }
}

pub(super) fn installer_package_sources(
    policy: Option<&NetworkPolicy>,
    region: InstallerRegion,
    info: &AppUpdateInfo,
) -> Result<Vec<InstallerChannel>, String> {
    let provider = info
        .provider
        .as_ref()
        .ok_or("update.manifestPlatformMismatch")?;
    let url = info
        .installer_url
        .as_deref()
        .ok_or("update.manifestPlatformMismatch")?;
    let mut sources = vec![InstallerChannel::direct(provider, url.into())];
    if let Some((channel, host)) = info
        .source_channel
        .as_deref()
        .and_then(|channel| Some((channel, release_proxy_host(channel)?)))
    {
        if provider != &Provider::Github || !url.starts_with(&format!("https://{host}/")) {
            return Err("update.manifestPlatformMismatch".into());
        }
        // A fresh manifest from another channel must authorize a different host.
        sources[0].id = channel.into();
        sources[0].route = AssetDownloadRoute::Proxy;
    } else if provider == &Provider::Github {
        if region == InstallerRegion::MainlandChina {
            // Only the last manifest route can authorize a mainland GitHub direct download.
            if info.source_channel.as_deref() != Some(sources[0].id.as_str()) {
                return Err("update.manifestPlatformMismatch".into());
            }
        } else if let Some(policy) = policy
            && let Err(error) = append_release_fallbacks(policy, region, url, &mut sources)
        {
            log::warn!(
                "[update] GitHub Release 备用计划不可用，保留官方直连：{}",
                crate::locale_tag::diagnostic_tag(&error)
            );
        }
    }
    Ok(sources)
}

fn append_release_fallbacks(
    policy: &NetworkPolicy,
    region: InstallerRegion,
    url: &str,
    sources: &mut Vec<InstallerChannel>,
) -> Result<(), String> {
    let plan = policy.resolve(
        &Provider::Github,
        RepositoryKind::Mod,
        region.as_str(),
        &NetworkPlanSelection::default(),
    )?;
    let mut release = plan.route(Intent::Release)?.clone();
    if plan.id == "github-global" {
        // The public file plan no longer lists the installer CDNs. Keep only
        // the registered official entries, with the usual exact URL check below.
        for id in ["oc2gh-release-eo", "oc2gh-release-cf"] {
            let Some(id) = policy.canonical_proxy_id(id) else {
                continue;
            };
            let proxy = &policy.proxies[id];
            let step = Step::Proxy { id: id.into() };
            if proxy.enabled
                && proxy.provider == Provider::Github
                && proxy.intent == Intent::Release
                && proxy.token_transport == TokenTransport::None
                && !release.route.contains(&step)
            {
                release.route.push(step);
            }
        }
    }
    for (candidate, proxy_id) in materialize_route(policy, &release, url, false, None, None, None)?
    {
        let Some(id) = proxy_id else { continue };
        let channel = format!("github-proxy:{id}");
        // A saved plan can select a transport, but cannot supply an asset URL.
        if release_proxy_host(&channel)
            .and_then(|host| github_proxy_url(host, url))
            .as_deref()
            != Some(candidate.url.as_str())
        {
            continue;
        }
        sources.push(InstallerChannel {
            id: channel,
            provider: Provider::Github,
            route: AssetDownloadRoute::Proxy,
            endpoint: candidate.url,
            identity: RouteIdentity::for_candidate(
                region.as_str(),
                &Provider::Github,
                HistoryPurpose::Installer,
                url,
                policy.proxies.get(id),
            ),
        });
    }
    if sources.len() > 1 {
        sources[0].identity = RouteIdentity::for_candidate(
            region.as_str(),
            &Provider::Github,
            HistoryPurpose::Installer,
            url,
            None,
        );
    }
    Ok(())
}

pub(super) fn installer_manifest_sources(region: InstallerRegion) -> Vec<InstallerChannel> {
    let github =
        InstallerChannel::direct(&Provider::Github, installer_manifest_url(&Provider::Github));
    let proxy = |cdn: &str| {
        let scope = if region == InstallerRegion::MainlandChina {
            "-public"
        } else {
            ""
        };
        let id = format!("github-proxy:oc2gh-release{scope}-{cdn}");
        let host = release_proxy_host(&id).expect("built-in installer CDN");
        let endpoint =
            github_proxy_url(host, &github.endpoint).expect("built-in GitHub Release URL");
        InstallerChannel {
            id,
            endpoint,
            route: AssetDownloadRoute::Proxy,
            ..github.clone()
        }
    };
    let edgeone = proxy("edgeone");
    let cloudflare = proxy("cloudflare");
    match region {
        InstallerRegion::MainlandChina => vec![
            InstallerChannel::direct(&Provider::Gitee, installer_manifest_url(&Provider::Gitee)),
            InstallerChannel::direct(
                &Provider::Gitcode,
                installer_manifest_url(&Provider::Gitcode),
            ),
            edgeone,
            cloudflare,
            github,
        ],
        InstallerRegion::International => vec![github, edgeone, cloudflare],
    }
}

// Release hosts redirect to signed CDN URLs. A query on the final URL is
// expected, but a response delivered over plain HTTP cannot confirm a version.
pub(super) fn check_update_transport(url: &url::Url) -> Result<(), String> {
    #[cfg(test)]
    if url.scheme() == "http" && url.host_str() == Some("127.0.0.1") {
        return Ok(());
    }
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err("update.manifestUrlInvalid".into());
    }
    Ok(())
}

pub(super) async fn wait_for_cancellation(is_cancelled: impl Fn() -> bool) {
    while !is_cancelled() {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

pub(crate) fn installer_candidate(channel: &InstallerChannel) -> AssetDownloadCandidate {
    AssetDownloadCandidate {
        route: channel.route,
        url: channel.endpoint.clone(),
        identity: channel.identity.clone(),
    }
}

pub(crate) fn installer_channel_status(
    channel: &InstallerChannel,
    status: &str,
    error: Option<String>,
) -> AppUpdateChannelStatus {
    AppUpdateChannelStatus {
        id: channel.id.clone(),
        provider: channel.provider.clone(),
        mode: if channel.route == AssetDownloadRoute::Proxy {
            "proxy"
        } else {
            "direct"
        }
        .into(),
        status: status.into(),
        error,
    }
}

pub(crate) fn emit_installer_channel_status(
    app: &AppHandle,
    region: InstallerRegion,
    status: AppUpdateChannelStatus,
) {
    match status.status.as_str() {
        "failed" => log::warn!(
            "安装器更新渠道失败: id={} mode={} error={}",
            status.id,
            status.mode,
            status
                .error
                .as_deref()
                .map(crate::locale_tag::diagnostic_tag)
                .unwrap_or("unclassified")
        ),
        _ => log::info!(
            "安装器更新渠道状态: id={} mode={} status={}",
            status.id,
            status.mode,
            status.status
        ),
    }
    let _ = app.emit(
        "app-update-channel",
        AppUpdateChannelEvent {
            region: region.as_str().into(),
            channel: status,
        },
    );
}

pub(crate) fn emit_installer_phase(
    app: &AppHandle,
    region: InstallerRegion,
    phase: &str,
    message: Option<String>,
    update: Option<AppUpdateInfo>,
) {
    let _ = app.emit(
        "app-update-phase",
        AppUpdatePhaseEvent {
            region: region.as_str().into(),
            phase: phase.into(),
            message,
            update,
        },
    );
}

#[cfg(test)]
mod update_status_tests;
