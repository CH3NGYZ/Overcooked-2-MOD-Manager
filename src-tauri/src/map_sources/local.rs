//! 一个本机文本对应一个虚拟 Release。仅探测附件，安装仍走共享的地图管线。
use super::assets::asset_name_for_version;
use super::release_tags::project_release_tag_maps;
use super::state::SourceLabel;
use crate::http_diagnostics::HttpRequestExt;
use crate::locale_tag::with_params;
use crate::models::{DeveloperSource, MapRepositoryConfig, ReleaseAsset, ReleaseInfo};
use crate::repository_sources::SourceLocation;
use reqwest::{Client, StatusCode, Url, header};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

const MAX_NOTE_BYTES: usize = 1024 * 1024;
const MAX_VERSIONS: usize = 100;
const INVALID_NOTE: &str = "source.localMetadataInvalid";
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

fn loopback(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|_| "source.localHint")?;
    // URL 解析会把 127.1、整数地址等别名标准化。原始主机也必须在白名单中。
    let authority = raw
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .ok_or("source.localHint")?;
    let host = url.host_str().ok_or("source.localHint")?;
    let raw_host = authority
        .rsplit_once(':')
        .filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()))
        .map_or(authority, |(host, _)| host);
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(host, "127.0.0.1" | "[::1]" | "localhost")
        || !raw_host.eq_ignore_ascii_case(host)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
    {
        return Err("source.localHint".into());
    }
    Ok(url)
}

fn endpoints(source: &DeveloperSource) -> Result<(Url, Url), String> {
    if source.kind != "local" || !source.id.starts_with("dev-local-") || source.id == "dev-local-" {
        return Err("source.sourceMissing".into());
    }
    Ok((
        loopback(&source.url)?,
        loopback(source.asset_base.trim_end_matches('/'))?,
    ))
}

pub(crate) fn validate(source: &DeveloperSource) -> Result<(), String> {
    endpoints(source).map(|_| ())
}

/// 下载端也复用该客户端，探测的总时限不能施加到 ZIP 下载上。
pub(crate) fn client() -> Result<Client, String> {
    Client::builder()
        .no_proxy()
        .read_timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(
            "localhost",
            &[
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
            ],
        )
        .build()
        .map_err(|_| "direct.clientFailed".into())
}

async fn read_note(client: &Client, url: &Url) -> Result<String, String> {
    let mut response = client
        .get(url.clone())
        .timeout(PROBE_TIMEOUT)
        .send_logged_metadata()
        .await
        .map_err(|_| "direct.infoFailed")?;
    if response.status() != StatusCode::OK {
        return Err("direct.infoFailed".into());
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_NOTE_BYTES as u64)
    {
        return Err("source.documentTooLarge".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "direct.infoFailed")? {
        if chunk.len() > MAX_NOTE_BYTES - bytes.len() {
            return Err("source.documentTooLarge".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| INVALID_NOTE.into())
}

fn asset_url(base: &Url, name: &str) -> Result<Url, String> {
    crate::archive::validate_asset_file_name(name)?;
    if name.len() > 255
        || name.chars().any(char::is_control)
        || name.contains(['%', '*', '?', '"', '<', '>', '|'])
        || !name.to_ascii_lowercase().ends_with(".zip")
    {
        return Err("source.fileNameUnsafe".into());
    }
    let mut url = base.clone();
    url.path_segments_mut()
        .map_err(|_| "source.localHint")?
        .pop_if_empty()
        .push(name);
    Ok(url)
}

async fn probe_size(client: &Client, url: &Url) -> Option<u64> {
    let mut response = client
        .head(url.clone())
        .timeout(PROBE_TIMEOUT)
        .send_logged_metadata()
        .await
        .ok()?;
    // 部分本机静态服务器只实现 GET。仅取响应头，不把 ZIP 读进内存。
    if matches!(
        response.status(),
        StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
    ) || (response.status() == StatusCode::OK
        && !response.headers().contains_key(header::CONTENT_LENGTH))
    {
        response = client
            .get(url.clone())
            .timeout(PROBE_TIMEOUT)
            .send_logged_metadata()
            .await
            .ok()?;
    }
    if response.status() != StatusCode::OK
        || response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().starts_with("text/html"))
    {
        return None;
    }
    // HEAD 的响应体为空，必须取文件的 Content-Length，不能用正文长度。
    let size = response
        .headers()
        .get(header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .parse()
        .ok()?;
    (size > 0).then_some(size)
}

async fn local_release(client: &Client, url: &Url, base: &Url) -> Result<ReleaseInfo, String> {
    let body = read_note(client, url).await?;
    let note = crate::map_note::parse_release_note(&body)
        .map_err(|_| INVALID_NOTE)?
        .ok_or(INVALID_NOTE)?;
    let metadata = note.metadata;
    if note.body.contains(crate::map_note::NOTE_BLOCK_OPEN)
        || !(1..=MAX_VERSIONS).contains(&metadata.asset_versions.len())
    {
        return Err(INVALID_NOTE.into());
    }
    // 本机没有平台 tag，默认用元数据的文件名生成包名，如 hhm.txt → hhm_v1.zip。
    let file =
        crate::providers::repository_file_name(url.path()).map_err(|_| "source.fileNameUnsafe")?;
    let tag = file
        .rsplit_once('.')
        .map_or(file.as_str(), |(stem, _)| stem)
        .trim();
    if tag.is_empty() {
        return Err(INVALID_NOTE.into());
    }
    let map = metadata.level_set_name.trim();
    let rule = crate::map_note::versioned_asset_rule(metadata.asset.as_deref(), tag)
        .ok_or_else(|| with_params("mapSource.assetRuleNeedsVersion", &[("map", map)]))?;
    let mut assets = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in metadata.asset_versions.iter().rev() {
        let version = entry.mapset_version.trim();
        if version.is_empty() {
            return Err(INVALID_NOTE.into());
        }
        if !seen.insert(version) {
            return Err(with_params(
                "mapSource.duplicateVersion",
                &[("map", map), ("version", version)],
            ));
        }
        let (name, _) =
            asset_name_for_version(std::slice::from_ref(&rule), version).ok_or(INVALID_NOTE)?;
        let target = asset_url(base, &name)?;
        let Some(size) = probe_size(client, &target).await else {
            // 末项必须真实可用，不能让旧包冒充最新版。
            if assets.is_empty() {
                return Err(with_params(
                    "mapSource.latestVersionMissing",
                    &[("map", map), ("version", version)],
                ));
            }
            continue;
        };
        assets.push(ReleaseAsset {
            name,
            size,
            download_url: target.into(),
            download_count: None,
            digest: None,
            created_at: None,
        });
    }
    Ok(ReleaseInfo {
        release_id: None,
        tag_name: tag.into(),
        version: None,
        name: map.into(),
        body,
        published_at: None,
        tag_created_at: None,
        release_published_at: None,
        release_created_at: None,
        shared_release_tag: None,
        api_prerelease: None,
        prerelease: false,
        draft: false,
        assets,
    })
}

pub(crate) async fn load(source: &DeveloperSource) -> Result<Vec<MapRepositoryConfig>, String> {
    let (url, base) = endpoints(source)?;
    let client = client()?;
    let release =
        tokio::time::timeout(Duration::from_secs(20), local_release(&client, &url, &base))
            .await
            .map_err(|_| "direct.infoFailed")??;
    let declaration = serde_json::from_value(serde_json::json!({
        "id": source.id,
        "mode": "release-tags",
        "username": "localhost",
        "repository": source.id,
    }))
    .map_err(|_| INVALID_NOTE)?;
    let label = SourceLabel {
        id: source.id.clone(),
        name: source.name.trim().into(),
        ..Default::default()
    };
    let mut maps = project_release_tag_maps(
        &declaration,
        &label,
        false,
        &SourceLocation::Remote(url),
        &[release],
        crate::release_cache::freshness::now_millis(),
        None,
    );
    let map = maps.first_mut().ok_or(INVALID_NOTE)?;
    if let Some(error) = map.last_error.take() {
        return Err(error);
    }
    if map.cached_releases.is_empty() {
        return Err("source.noInstallableRelease".into());
    }
    if map.source_name.is_empty() {
        map.source_name.clone_from(&map.name);
    }
    map.asset_versions.retain(|entry| {
        map.cached_releases
            .iter()
            .any(|release| release.tag_name == entry.mapset_version.trim())
    });
    Ok(maps)
}

pub(crate) mod watch;

#[cfg(test)]
pub(crate) mod tests;
