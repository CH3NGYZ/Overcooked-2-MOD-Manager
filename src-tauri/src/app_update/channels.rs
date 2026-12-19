use crate::archive::DownloadRoute as AssetDownloadRoute;
use crate::download::DownloadCandidate as AssetDownloadCandidate;
use crate::download::DownloadExecution;
use crate::download::history::{HistoryPurpose, RouteIdentity};
use crate::download::planning::materialize_route;
use crate::models::{
    AppConfig, AppUpdateChannelEvent, AppUpdateChannelStatus, AppUpdateInfo, AppUpdatePhaseEvent,
    NetworkPlanSelection, Provider, RepositoryKind,
};
use crate::network_policy::{Intent, NetworkPolicy};
use tauri::AppHandle;
use tauri::Emitter;

pub(crate) const INSTALLER_GITEE_OWNER: &str = "ch3ngyz";

pub(crate) const INSTALLER_GITEE_REPO: &str = "Overcooked-2-MOD-Manager";

pub(crate) const INSTALLER_GITHUB_OWNER: &str = "CH3NGYZ";

pub(crate) const INSTALLER_GITHUB_REPO: &str = "Overcooked-2-MOD-Manager";
pub(crate) const INSTALLER_GITCODE_OWNER: &str = "CH3NGYZ";
pub(crate) const INSTALLER_GITCODE_REPO: &str = "Overcooked-2-Manager";

pub(crate) const INSTALLER_PROVIDERS: [Provider; 3] =
    [Provider::Gitee, Provider::Gitcode, Provider::Github];

#[derive(Debug, Clone)]
pub(crate) struct InstallerChannel {
    pub(crate) id: String,
    pub(crate) provider: Provider,
    pub(crate) endpoint: String,
    pub(crate) route: AssetDownloadRoute,
    pub(crate) execution: DownloadExecution,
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

// The caller supplies either a built-in manifest URL or a package URL checked by
// manifest::package. A saved policy may add release transports, never replace it.
pub(super) fn installer_sources_for_url(
    policy: Option<&NetworkPolicy>,
    region: InstallerRegion,
    provider: &Provider,
    url: &str,
) -> Vec<InstallerChannel> {
    let name = match provider {
        Provider::Gitee => "gitee",
        Provider::Github => "github",
        Provider::Gitcode => "gitcode",
    };
    let mut sources = vec![InstallerChannel {
        id: format!("{name}-direct"),
        provider: provider.clone(),
        route: AssetDownloadRoute::Direct,
        endpoint: url.into(),
        execution: DownloadExecution {
            max_parallelism: 1,
            race: false,
        },
        identity: None,
    }];
    if let (Provider::Github, Some(policy)) = (provider, policy) {
        if let Err(error) = append_release_fallbacks(policy, region, url, &mut sources) {
            log::warn!(
                "[update] GitHub Release 备用计划不可用，保留官方直连：{}",
                crate::locale_tag::diagnostic_tag(&error)
            );
        }
    }
    sources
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
    let release = plan.route(Intent::Release)?;
    let path = url
        .strip_prefix("https://github.com/")
        .ok_or("update.manifestUrlInvalid")?;
    for (candidate, proxy_id) in materialize_route(policy, release, url, false, None, None, None)? {
        let Some(id) = proxy_id else { continue };
        let host = match id {
            "oc2gh-release-cloudflare" | "oc2gh-release-public-cloudflare" => "oc2gh.ch3ng.top",
            "oc2gh-release-edgeone" | "oc2gh-release-public-edgeone" => "oc2gh.5882778.xyz",
            _ => continue,
        };
        // Check the entire expansion, not just the host: no API paths, query
        // credentials, alternate repository, or URL supplied by the local plan.
        if candidate.url != format!("https://{host}/{path}") {
            continue;
        }
        sources.push(InstallerChannel {
            id: format!("github-proxy:{id}"),
            provider: Provider::Github,
            route: AssetDownloadRoute::Proxy,
            endpoint: candidate.url,
            execution: sources[0].execution,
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
        for source in sources {
            source.execution = DownloadExecution {
                max_parallelism: release.max_parallelism,
                race: release.race,
            };
        }
    }
    Ok(())
}

pub(super) fn installer_manifest_sources(
    policy: Option<&NetworkPolicy>,
    region: InstallerRegion,
) -> Vec<InstallerChannel> {
    INSTALLER_PROVIDERS
        .iter()
        .filter(|provider| {
            region == InstallerRegion::MainlandChina || **provider == Provider::Github
        })
        .flat_map(|provider| {
            installer_sources_for_url(policy, region, provider, &installer_manifest_url(provider))
        })
        .collect()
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
