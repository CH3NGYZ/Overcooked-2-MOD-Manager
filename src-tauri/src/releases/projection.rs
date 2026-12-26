use super::error::ReleaseError;
use super::version::SegmentVersion;
use super::version::is_strict_semver;
use super::version::parse_version;
use super::version::resolve_prerelease;
use crate::models::Channel;
use crate::models::Provider;
use crate::models::ReleaseAsset;
use crate::models::ReleaseInfo;
use serde_json::Value;

/// Capture raw platform verdicts only from a fully fetched list, before a Beta
/// entry promoted to stable disappears from that channel's installable cache.
pub(crate) fn project_mod_releases(
    releases: Vec<ReleaseInfo>,
    channel: &Channel,
) -> crate::models::ModRepositoryReleaseSnapshot {
    let release_prerelease_metadata = releases
        .iter()
        .filter_map(|release| {
            release
                .api_prerelease
                .map(|value| (release.tag_name.clone(), value))
        })
        .collect();
    crate::models::ModRepositoryReleaseSnapshot {
        cached_releases: filter_channel(releases, channel),
        cached_releases_complete: true,
        release_prerelease_metadata,
    }
}

pub(crate) fn tag_times_from_releases(
    releases: &[ReleaseInfo],
    fallback_tag: Option<&str>,
) -> std::collections::BTreeMap<String, Option<String>> {
    let mut times = std::collections::BTreeMap::new();
    for release in releases {
        let tag = release
            .shared_release_tag
            .as_deref()
            .or(fallback_tag)
            .unwrap_or(&release.tag_name);
        times
            .entry(tag.to_string())
            .and_modify(|existing: &mut Option<String>| {
                if existing.is_none() {
                    *existing = release.tag_created_at.clone();
                }
            })
            .or_insert_with(|| release.tag_created_at.clone());
    }
    times
}

pub fn filter_channel(mut releases: Vec<ReleaseInfo>, channel: &Channel) -> Vec<ReleaseInfo> {
    let before = releases.len();
    for release in &mut releases {
        release.prerelease = resolve_prerelease(
            release.api_prerelease,
            release.prerelease,
            Some(&release.tag_name),
        );
    }
    releases.retain(|release| {
        !release.draft
            && match channel {
                Channel::Stable => !release.prerelease,
                Channel::Beta => release.prerelease,
                Channel::All => true,
            }
    });
    // Sorting the display projection loses the fourth (beta) segment. Use
    // the complete tag first; old named tags can still have a version projection.
    releases.sort_by_cached_key(|release| {
        let version = SegmentVersion::parse(&release.tag_name)
            .or_else(|| release.version.as_deref().and_then(SegmentVersion::parse));
        std::cmp::Reverse((version, release.published_at.clone()))
    });
    log::debug!(
        "Release 渠道筛选完成: channel={:?} before={} after={}",
        channel,
        before,
        releases.len()
    );
    releases
}

pub fn parse_release_json(
    value: &Value,
    provider: &Provider,
) -> Result<Vec<ReleaseInfo>, ReleaseError> {
    parse_release_json_with_private_assets(value, provider, false)
}

pub(crate) fn parse_release_json_with_private_assets(
    value: &Value,
    provider: &Provider,
    private: bool,
) -> Result<Vec<ReleaseInfo>, ReleaseError> {
    let use_api_asset_url = private && *provider == Provider::Github;
    let owned;
    let array = if let Some(array) = value.as_array() {
        array
    } else if value.is_object() {
        owned = vec![value.clone()];
        &owned
    } else {
        log::warn!(
            "Release API 响应结构无效: provider={:?} expected=array_or_object",
            provider
        );
        return Err(ReleaseError::Json("source.releaseResponseInvalid".into()));
    };
    log::debug!(
        "开始解析 Release API 响应: provider={:?} item_count={}",
        provider,
        array.len()
    );
    let mut releases = Vec::new();
    let mut skipped_without_tag = 0usize;
    for item in array {
        let tag = item
            .get("tag_name")
            .or_else(|| item.get("tagName"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if tag.is_empty() {
            skipped_without_tag += 1;
            continue;
        }
        /*
         * 发布契约检查：只记日志，绝不拒绝。
         *
         * 解析器继续宽容处理历史 tag（四段序号、`v0.10` 两段号），
         * 因为已发布的 tag 改不了，拒绝只会让老用户看到「版本未知」。
         * 但新发布应当符合 semver，不合规要能被发现 —— 在这里用 debug
         * 级记录仓库与 tag，排查「某个仓库的更新总是不对」时看得到根因。
         */
        if !is_strict_semver(&tag) {
            log::debug!(
                "Release tag 不符合严格 semver（已按宽容规则解析）: provider={:?} tag={}",
                provider,
                tag
            );
        }
        let assets = item
            .get("assets")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|asset| {
                if *provider == Provider::Gitcode && crate::providers::is_generated_asset(&asset) {
                    return None;
                }
                let name = asset.get("name").and_then(Value::as_str)?.to_string();
                let download_fields = if use_api_asset_url {
                    [
                        "url",
                        "browser_download_url",
                        "browserDownloadUrl",
                        "download_url",
                        "downloadUrl",
                    ]
                } else {
                    [
                        "browser_download_url",
                        "browserDownloadUrl",
                        "download_url",
                        "downloadUrl",
                        "url",
                    ]
                };
                let download_url = download_fields
                    .iter()
                    .filter_map(|key| asset.get(*key).and_then(Value::as_str))
                    .find(|url| !url.trim().is_empty())?
                    .to_string();
                let digest = ["digest", "sha256"]
                    .iter()
                    .filter_map(|key| asset.get(*key).and_then(Value::as_str))
                    .find(|value| !value.trim().is_empty())
                    .map(str::to_string);
                Some(ReleaseAsset {
                    name,
                    size: asset
                        .get("size")
                        .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()))
                        .unwrap_or(0),
                    download_count: asset
                        .get("download_count")
                        .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok())),
                    download_url,
                    digest,
                    created_at: asset
                        .get("created_at")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                })
            })
            .collect();
        // Keep unknown distinct from false so old caches retain suffix fallback.
        let api_prerelease = item.get("prerelease").and_then(Value::as_bool);
        let prerelease = resolve_prerelease(api_prerelease, false, Some(&tag));
        let date = item
            .get("published_at")
            .or_else(|| item.get("created_at"))
            .and_then(Value::as_str)
            .map(str::to_string);
        releases.push(ReleaseInfo {
            release_id: item
                .get("id")
                .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok())),
            version: parse_version(&tag).map(|value| value.to_string()),
            tag_name: tag,
            name: item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            body: item
                .get("body")
                .or_else(|| item.get("description"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            published_at: date,
            tag_created_at: None,
            release_published_at: item
                .get("published_at")
                .and_then(Value::as_str)
                .map(str::to_string),
            // GitHub's root created_at is the associated commit time.
            release_created_at: (*provider != Provider::Github)
                .then(|| item.get("created_at").and_then(Value::as_str))
                .flatten()
                .map(str::to_string),
            shared_release_tag: None,
            api_prerelease,
            prerelease,
            draft: item.get("draft").and_then(Value::as_bool).unwrap_or(false),
            assets,
        });
    }
    log::debug!(
        "Release API 响应解析完成: provider={:?} release_count={} skipped_without_tag={}",
        provider,
        releases.len(),
        skipped_without_tag
    );
    Ok(releases)
}

#[cfg(test)]
mod tests;
