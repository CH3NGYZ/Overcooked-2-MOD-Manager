use super::{
    LEGACY_MACOS_PRELOADER_DIGEST, LEGACY_MACOS_PRELOADER_SIZE, Package,
    legacy_macos_preloader_url, requires_legacy_macos_preloader,
};
use crate::archive::release_download::{self, DownloadedRelease};
use crate::archive::{DownloadProgress, observe_download_progress};
use crate::download::history::{DownloadHistory, HistoryPurpose};
use crate::download::planning::{
    RepositoryDownloadPlan, plan_repository_download, provider_for_remote_url,
};
use crate::models::{AppConfig, Provider, ReleaseAsset, RepositoryKind};
use crate::network_policy::NetworkPolicy;
use std::path::Path;
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(crate) struct FrameworkDownloads {
    pub(crate) archive: DownloadedRelease,
    pub(crate) legacy_preloader: Option<DownloadedRelease>,
}

pub(super) fn plan_framework_asset(
    url: &str,
    region: &str,
) -> Result<RepositoryDownloadPlan, String> {
    let provider = provider_for_remote_url(url).ok_or("direct.invalidUrl")?;
    let mut plan = plan_repository_download(
        &provider,
        RepositoryKind::Mod,
        &Default::default(),
        region,
        url,
        None,
        None,
        None,
    )?;
    for candidate in &mut plan.candidates {
        candidate.identity = candidate
            .identity
            .as_ref()
            .map(|identity| identity.with_purpose(HistoryPurpose::Framework));
    }
    Ok(plan)
}

pub(crate) async fn download_framework(
    config: &AppConfig,
    history: &Arc<DownloadHistory>,
    cache_dir: &Path,
    package: Package,
    provider: &Provider,
    os_version: Option<&str>,
    on_progress: impl Fn(DownloadProgress) + Send + Sync + 'static,
) -> Result<FrameworkDownloads, String> {
    let legacy = requires_legacy_macos_preloader(package, os_version).inspect_err(|error| {
        log::warn!("无法按原生 macOS 产品版本选择 Preloader：版本={os_version:?}，原因={error}");
    })?;
    if package.native() {
        log::info!("原生 macOS BepInEx：系统版本={os_version:?}，需要旧版 Preloader={legacy}");
    }
    let client = crate::releases::build_download_client(config.network.first_byte_timeout())
        .map_err(|error| error.to_string())?;
    let policy = config
        .network_policy
        .clone()
        .map(Ok)
        .unwrap_or_else(NetworkPolicy::active)?;
    let on_progress = Arc::new(on_progress);
    let download = |url: &str, digest: &str, size, last| {
        let asset = ReleaseAsset {
            name: url.rsplit('/').next().unwrap_or_default().into(),
            created_at: None,
            size,
            download_count: None,
            download_url: url.into(),
            digest: Some(digest.into()),
        };
        log::debug!("开始下载 BepInEx 资产：文件={}，URL={url}", asset.name);
        let on_progress = Arc::clone(&on_progress);
        observe_download_progress(
            true,
            move |progress| {
                if last || !progress.finished {
                    on_progress(progress);
                }
            },
            release_download::download(
                &client,
                vec![asset],
                cache_dir,
                None,
                "BepInEx",
                Some(history),
                &config.network,
                |url| plan_framework_asset(url, &config.region),
            ),
        )
    };
    NetworkPolicy::in_snapshot(policy, async {
        let archive = download(package.url(provider), package.digest(), 0, !legacy).await?;
        let legacy_preloader = if legacy {
            Some(
                download(
                    legacy_macos_preloader_url(provider),
                    LEGACY_MACOS_PRELOADER_DIGEST,
                    LEGACY_MACOS_PRELOADER_SIZE,
                    true,
                )
                .await?,
            )
        } else {
            None
        };
        Ok(FrameworkDownloads {
            archive,
            legacy_preloader,
        })
    })
    .await
}
