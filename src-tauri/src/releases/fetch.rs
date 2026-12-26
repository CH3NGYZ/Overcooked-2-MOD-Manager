use super::error::ReleaseError;
use super::error::release_error_kind;
use super::gitcode_webapi::GitcodeWebApi;
use super::pagination::{PageObserver, RELEASE_PAGE_SIZE, listing_page_size};
use super::transport::api_target_kind;
use super::transport::{ApiTargets, RepositoryApiRoute, RepositoryApiTarget};
use super::transport::{fetch_api_with_retries, fetch_release_api_with_retries};
use crate::models::Provider;
use crate::models::ReleaseInfo;
#[cfg(test)]
use crate::network_policy::NetworkPolicy;
use crate::providers::repository_file_url;
use crate::providers::repository_release_api_url;
use crate::providers::repository_release_api_url_page;
use crate::release_cache::RepoReleaseCache;
use crate::releases::RepositoryRequest;
use reqwest::Client;
use serde_json::Value;
use std::sync::Arc;
use url::Url;

pub(crate) async fn cached_releases_with_expiry(
    cache: &RepoReleaseCache,
    client: &Client,
    repo: &RepositoryRequest,
    region: &str,
    token: Option<&str>,
    pass_id: Option<&str>,
    force: bool,
    previous_tag_times: Option<&crate::release_cache::TagTimes>,
) -> Result<(Arc<Vec<ReleaseInfo>>, i64), String> {
    cached_releases_with_pages(
        cache,
        client,
        repo,
        region,
        token,
        pass_id,
        force,
        previous_tag_times,
        None,
    )
    .await
}

pub(crate) async fn cached_releases_with_pages(
    cache: &RepoReleaseCache,
    client: &Client,
    repo: &RepositoryRequest,
    region: &str,
    token: Option<&str>,
    pass_id: Option<&str>,
    force: bool,
    previous_tag_times: Option<&crate::release_cache::TagTimes>,
    observer: PageObserver<'_>,
) -> Result<(Arc<Vec<ReleaseInfo>>, i64), String> {
    let ResolvedReleaseRoute { route, first, key } =
        resolve_release_route(repo, region, token, listing_page_size(observer))
            .map_err(|error| error.to_string())?;
    // A document integrity check stays on v5 and must not share a web snapshot.
    let prefer_web = route.prefers_web(previous_tag_times.is_some());
    let key = web_api_cache_key(key, prefer_web);
    let (releases, release_expires_at) = cache
        .list_with_expiry(key, pass_id, force, || async {
            let web = prefer_web.then(GitcodeWebApi::new).flatten();
            fetch_release_snapshot(client, repo, &route, first, token, web.as_ref(), observer)
                .await
                .map_err(|error| error.to_string())
        })
        .await?;
    let Some(previous_tag_times) = previous_tag_times else {
        return Ok((releases, release_expires_at));
    };
    if repo.provider != Provider::Gitee || releases.is_empty() {
        return Ok((releases, release_expires_at));
    }

    let tags_official = match crate::providers::repository_tags_api_url_page(
        &repo.provider,
        &repo.username,
        &repo.repository,
        Some(1),
    ) {
        Ok(url) => url,
        Err(_) => {
            log::warn!(
                "Tags API URL 无效，Release 列表继续使用：repository_id={} provider={:?}",
                repo.id,
                repo.provider
            );
            return Ok((
                enrich_release_tag_times(&releases, previous_tag_times),
                release_expires_at,
            ));
        }
    };
    let tag_targets = match route.targets(&tags_official, token) {
        Ok(targets) => targets,
        Err(_) => {
            log::warn!(
                "Tags API 路线不可用，Release 列表继续使用：repository_id={} provider={:?}",
                repo.id,
                repo.provider
            );
            return Ok((
                enrich_release_tag_times(&releases, previous_tag_times),
                release_expires_at,
            ));
        }
    };
    let mut tag_repository = repo.clone();
    tag_repository.source_id = None;
    let tag_key = format!(
        "tags:{}",
        release_route_cache_key(&tag_repository, &tags_official, &tag_targets)
    );
    cache.seed_tag_times(tag_key.clone(), previous_tag_times.clone());
    let (tag_times, tags_expires_at) = cache
        .tag_times_with_expiry(
            tag_key,
            pass_id,
            force,
            route.cache_seconds(),
            || async {
                fetch_tags_on_route(client, repo, &route, (tags_official, tag_targets), token)
                    .await
                    .map_err(|error| {
                        log::warn!(
                            "Tags API 获取失败，Release 列表继续使用：repository_id={} provider={:?} error_kind={}",
                            repo.id,
                            repo.provider,
                            release_error_kind(&error)
                        );
                        error.to_string()
                    })
            },
        )
        .await;
    let mut enriched = releases.as_ref().clone();
    if let Some(tag_times) = tag_times {
        merge_tag_created_at(&mut enriched, &tag_times);
    }
    Ok((Arc::new(enriched), release_expires_at.min(tags_expires_at)))
}

fn enrich_release_tag_times(
    releases: &[ReleaseInfo],
    tag_times: &std::collections::BTreeMap<String, Option<String>>,
) -> Arc<Vec<ReleaseInfo>> {
    let mut enriched = releases.to_vec();
    merge_tag_created_at(&mut enriched, tag_times);
    Arc::new(enriched)
}

#[cfg(test)]
pub async fn fetch_releases(
    client: &Client,
    repo: &RepositoryRequest,
    region: &str,
    token: Option<&str>,
) -> Result<Vec<ReleaseInfo>, ReleaseError> {
    let result = resolve_release_route(repo, region, token, RELEASE_PAGE_SIZE)?;
    fetch_releases_on_route(client, repo, &result.route, result.first, token, None)
        .await
        .map(|(releases, _)| releases)
}

struct ResolvedReleaseRoute<'a> {
    route: RepositoryApiRoute,
    first: (String, ApiTargets<'a>),
    key: String,
}

fn resolve_release_route<'a>(
    repo: &RepositoryRequest,
    region: &str,
    token: Option<&'a str>,
    page_size: u32,
) -> Result<ResolvedReleaseRoute<'a>, ReleaseError> {
    let official = release_page_url(repo, 1, page_size)?;
    let route = RepositoryApiRoute::resolve(repo, region)?;
    let targets = route.targets(&official, token)?;
    // Page size is a transfer detail; only complete lists are shared across readers.
    let cache_url = repository_release_api_url_page(
        &repo.provider,
        &repo.username.to_lowercase(),
        &repo.repository.to_lowercase(),
        Some(1),
    )?;
    let key = if cache_url == official {
        release_route_cache_key(repo, &official, &targets)
    } else {
        release_route_cache_key(repo, &cache_url, &route.targets(&cache_url, token)?)
    };
    Ok(ResolvedReleaseRoute {
        route,
        first: (official, targets),
        key,
    })
}

fn release_route_cache_key(
    repo: &RepositoryRequest,
    official: &str,
    targets: &ApiTargets<'_>,
) -> String {
    use sha2::{Digest, Sha256};
    use std::sync::OnceLock;

    static CACHE_SECRET: OnceLock<uuid::Uuid> = OnceLock::new();
    let mut hash = Sha256::new();
    hash.update(CACHE_SECRET.get_or_init(uuid::Uuid::new_v4).as_bytes());
    hash.update([u8::from(crate::community::filters_source_archives(
        &repo.provider,
        repo.source_id.as_deref(),
    ))]);
    for (url, token, _) in targets {
        hash.update([u8::from(url == official), u8::from(token.is_some())]);
        hash.update((url.len() as u64).to_le_bytes());
        hash.update(url);
        if let Some(token) = token {
            hash.update((token.len() as u64).to_le_bytes());
            hash.update(token);
        }
    }
    let repo = super::repository_cache_key(repo.provider.clone(), &repo.username, &repo.repository);
    format!("{repo}:{:x}", hash.finalize())
}

fn web_api_cache_key(key: String, prefer_web: bool) -> String {
    if prefer_web {
        format!("webapi:{key}")
    } else {
        key
    }
}

#[cfg(test)]
pub(crate) fn release_cache_key_for_test(
    repo: &RepositoryRequest,
    region: &str,
    token: Option<&str>,
) -> String {
    let resolved = resolve_release_route(repo, region, token, RELEASE_PAGE_SIZE).unwrap();
    web_api_cache_key(resolved.key, resolved.route.prefers_web(true))
}

async fn fetch_tags_on_route(
    client: &Client,
    repo: &RepositoryRequest,
    route: &RepositoryApiRoute,
    first: (String, ApiTargets<'_>),
    token: Option<&str>,
) -> Result<(std::collections::BTreeMap<String, Option<String>>, i64), ReleaseError> {
    let mut first = Some(first);
    let cache_seconds = route.cache_seconds();
    let (tags, expires_at) = super::pagination::collect_release_pages_with_expiry(RELEASE_PAGE_SIZE, |page| {
        let target: Result<_, ReleaseError> = first.take().map(Ok).unwrap_or_else(|| {
            let official = crate::providers::repository_tags_api_url_page(
                &repo.provider,
                &repo.username,
                &repo.repository,
                Some(page),
            )?;
            let targets = route.targets(&official, token)?;
            Ok((official, targets))
        });
        async move {
            let (official, request_targets) = target?;
            log::debug!(
                "开始获取 Tags：repository_id={} provider={:?} per_page={} page={} token_configured={} api_target_count={}",
                repo.id,
                repo.provider,
                super::pagination::RELEASE_PAGE_SIZE,
                page,
                token.is_some(),
                request_targets.len()
            );
            fetch_tags_from_targets_with_expiry(
                client,
                repo,
                &official,
                request_targets,
                cache_seconds,
            )
            .await
        }
    }, |_| {})
    .await?;
    let mut by_name = std::collections::BTreeMap::new();
    for (name, created_at) in tags {
        by_name.entry(name).or_insert(created_at);
    }
    Ok((by_name, expires_at))
}

fn parse_tag_json(value: &Value) -> Result<(Vec<(String, Option<String>)>, usize), ReleaseError> {
    let tags = value
        .as_array()
        .ok_or_else(|| ReleaseError::Json("source.releaseResponseInvalid".into()))?;
    let received = tags.len();
    let projected = tags
        .iter()
        .filter_map(|tag| {
            let name = tag.get("name").and_then(Value::as_str)?;
            if name.trim().is_empty() {
                return None;
            }
            let tagger_date = tag
                .get("tagger")
                .and_then(|tagger| tagger.get("date"))
                .and_then(Value::as_str)
                .map(str::to_string);
            Some((name.to_string(), tagger_date))
        })
        .collect();
    Ok((projected, received))
}

fn merge_tag_created_at(
    releases: &mut [ReleaseInfo],
    tags: &std::collections::BTreeMap<String, Option<String>>,
) {
    for release in releases {
        release.tag_created_at = tags.get(&release.tag_name).cloned().flatten();
    }
}

async fn fetch_tags_from_targets_with_expiry(
    client: &Client,
    repo: &RepositoryRequest,
    official: &str,
    request_targets: ApiTargets<'_>,
    cache_seconds: u32,
) -> Result<(Vec<(String, Option<String>)>, usize, i64), ReleaseError> {
    let mut last_error = None;
    let mut skip_official = false;
    for (index, (url, request_token, proxy_id)) in request_targets.into_iter().enumerate() {
        if skip_official && url == official {
            continue;
        }
        let target_kind = api_target_kind(official, &url, request_token);
        let target = RepositoryApiTarget::new(&url, &repo.provider, request_token)
            .with_proxy_id(proxy_id.as_deref())
            .with_kind(repo.kind)
            .with_cache_seconds(cache_seconds);
        match fetch_api_with_retries(client, target, |value| parse_tag_json(&value)).await {
            Ok(((tags, received), expires_at)) => {
                log::debug!(
                    "Tags API 获取成功：repository_id={} provider={:?} target_kind={} target_index={} tag_count={}",
                    repo.id,
                    repo.provider,
                    target_kind,
                    index + 1,
                    tags.len()
                );
                return Ok((tags, received, expires_at));
            }
            Err(error) => {
                log::warn!(
                    "Tags API 目标失败：repository_id={} provider={:?} target_kind={} error_kind={}",
                    repo.id,
                    repo.provider,
                    target_kind,
                    release_error_kind(&error)
                );
                if url == official && error.should_advance_network_path() {
                    skip_official = true;
                }
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| ReleaseError::Http("proxy.validationFailed".into())))
}

async fn fetch_release_snapshot(
    client: &Client,
    repo: &RepositoryRequest,
    route: &RepositoryApiRoute,
    first: (String, ApiTargets<'_>),
    token: Option<&str>,
    web: Option<&GitcodeWebApi>,
    observer: PageObserver<'_>,
) -> Result<(Vec<ReleaseInfo>, i64), ReleaseError> {
    if let Some(web) = web {
        match web
            .releases_with_pages(repo, route.cache_seconds(), observer)
            .await
        {
            Ok((releases, expires_at)) => {
                log::info!(
                    "Release API 获取成功: repository_id={} provider=Gitcode target_kind=webapi release_count={}",
                    repo.id,
                    releases.len()
                );
                return Ok((releases, expires_at));
            }
            Err(error) => {
                if let Some(publish) = observer {
                    publish(&[]);
                }
                log::warn!(
                    "GitCode 网页 Release 读取失败，切换到下一条线路: repository_id={} error_kind={}",
                    repo.id,
                    release_error_kind(&error)
                );
            }
        }
    }
    fetch_releases_on_route(client, repo, route, first, token, observer).await
}

async fn fetch_releases_on_route(
    client: &Client,
    repo: &RepositoryRequest,
    route: &RepositoryApiRoute,
    first: (String, ApiTargets<'_>),
    token: Option<&str>,
    observer: PageObserver<'_>,
) -> Result<(Vec<ReleaseInfo>, i64), ReleaseError> {
    let mut first = Some(first);
    let cache_seconds = route.cache_seconds();
    let page_size = listing_page_size(observer);
    super::pagination::collect_release_pages_with_expiry(page_size, |page| {
        let target: Result<_, ReleaseError> = first.take().map(Ok).unwrap_or_else(|| {
            let official = release_page_url(repo, page, page_size)?;
            let targets = route.targets(&official, token)?;
            Ok((official, targets))
        });
        async move {
            let (official, request_targets) = target?;
            log::debug!(
                "开始获取 Release: repository_id={} provider={:?} per_page={} page={} token_configured={} api_target_count={}",
                repo.id,
                repo.provider,
                page_size,
                page,
                token.is_some(),
                request_targets.len()
            );
            fetch_releases_from_targets_with_expiry(
                client,
                repo,
                &official,
                request_targets,
                cache_seconds,
                route.is_private()
                    && repo.provider == Provider::Github
                    && repo.kind == crate::models::RepositoryKind::Map,
                observer.map(|_| page_size),
            )
            .await
        }
    }, |releases| { if let Some(publish) = observer { publish(releases); } })
    .await
}

fn release_page_url(
    repo: &RepositoryRequest,
    page: u32,
    page_size: u32,
) -> Result<String, ReleaseError> {
    crate::providers::repository_release_page_with_size(
        &repo.provider,
        &repo.username,
        &repo.repository,
        page,
        page_size,
    )
}

#[cfg(test)]
async fn fetch_releases_from_targets(
    client: &Client,
    repo: &RepositoryRequest,
    official: &str,
    request_targets: ApiTargets<'_>,
) -> Result<(Vec<ReleaseInfo>, usize), ReleaseError> {
    fetch_releases_from_targets_with_expiry(
        client,
        repo,
        official,
        request_targets,
        NetworkPolicy::active()
            .map_err(ReleaseError::Http)?
            .resolve(&repo.provider, repo.kind, "global", &repo.network_plan)
            .map_err(ReleaseError::Http)?
            .api
            .cache_seconds
            .unwrap_or(300),
        false,
        None,
    )
    .await
    .map(|(releases, received, _)| (releases, received))
}

async fn fetch_releases_from_targets_with_expiry(
    client: &Client,
    repo: &RepositoryRequest,
    official: &str,
    request_targets: ApiTargets<'_>,
    cache_seconds: u32,
    private_assets: bool,
    progressive_page_size: Option<u32>,
) -> Result<(Vec<ReleaseInfo>, usize, i64), ReleaseError> {
    let mut last_error = None;
    let mut skip_official = false;
    for (index, (url, request_token, proxy_id)) in request_targets.into_iter().enumerate() {
        if skip_official && url == official {
            continue;
        }
        let target_kind = api_target_kind(official, &url, request_token);
        log::debug!(
            "尝试 Release API: repository_id={} provider={:?} target_kind={} target_index={} token_attached={}",
            repo.id,
            repo.provider,
            target_kind,
            index + 1,
            request_token.is_some()
        );
        let target = RepositoryApiTarget::new(&url, &repo.provider, request_token)
            .with_proxy_id(proxy_id.as_deref())
            .with_kind(repo.kind)
            .with_cache_seconds(cache_seconds)
            .with_private_assets(private_assets)
            .with_progressive_page(progressive_page_size);
        match fetch_release_api_with_retries(client, target).await {
            Ok((mut releases, received, expires_at)) => {
                for release in &mut releases {
                    release.assets.retain(|asset| {
                        !crate::community::is_source_archive(
                            &repo.provider,
                            repo.source_id.as_deref(),
                            &release.tag_name,
                            &asset.name,
                        )
                    });
                }
                log::info!(
                    "Release API 获取成功: repository_id={} provider={:?} target_kind={} release_count={}",
                    repo.id,
                    repo.provider,
                    target_kind,
                    releases.len()
                );
                return Ok((releases, received, expires_at));
            }
            Err(error) => {
                log::warn!(
                    "Release API 目标失败: repository_id={} provider={:?} target_kind={} error_kind={}",
                    repo.id,
                    repo.provider,
                    target_kind,
                    release_error_kind(&error)
                );
                if url == official && error.should_advance_network_path() {
                    log::debug!(
                        "官方 API 返回 403/429，跳过剩余官方目标并切换 network plan 路径: repository_id={} provider={:?}",
                        repo.id,
                        repo.provider
                    );
                    skip_official = true;
                }
                last_error = Some(error);
            }
        }
    }
    let error = last_error.unwrap_or_else(|| ReleaseError::Http("proxy.validationFailed".into()));
    log::error!(
        "Release API 所有目标均失败: repository_id={} provider={:?} error_kind={}",
        repo.id,
        repo.provider,
        release_error_kind(&error)
    );
    Err(error)
}

pub async fn fetch_repository_default_branch(
    client: &Client,
    repo: &RepositoryRequest,
    region: &str,
    token: Option<&str>,
) -> Result<String, ReleaseError> {
    let mut url = Url::parse(&repository_release_api_url(
        &repo.provider,
        &repo.username,
        &repo.repository,
    )?)
    .map_err(|error| ReleaseError::InvalidUrl(error.to_string()))?;
    url.path_segments_mut()
        .expect("validated repository API URL")
        .pop();
    url.set_query(None);
    let official = url.to_string();
    let route = RepositoryApiRoute::resolve(repo, region)?;
    let targets = route.targets(&official, token)?;
    let cache_seconds = route.cache_seconds();
    fetch_default_branch_from_targets(client, repo, &official, targets, cache_seconds).await
}

async fn fetch_default_branch_from_targets(
    client: &Client,
    repo: &RepositoryRequest,
    official: &str,
    targets: ApiTargets<'_>,
    cache_seconds: u32,
) -> Result<String, ReleaseError> {
    let mut last_error = None;
    let mut skip_official = false;
    for (url, request_token, proxy_id) in targets {
        if skip_official && url == official {
            continue;
        }
        log::info!(
            "正在读取仓库默认分支：仓库={}，渠道={}",
            repo.id,
            api_target_kind(official, &url, request_token)
        );
        let target = RepositoryApiTarget::new(&url, &repo.provider, request_token)
            .with_proxy_id(proxy_id.as_deref())
            .with_kind(repo.kind)
            .with_cache_seconds(cache_seconds);
        let fetched = fetch_api_with_retries(client, target, |value| {
            let branch = value
                .get("default_branch")
                .and_then(Value::as_str)
                .filter(|branch| !branch.trim().is_empty())
                .ok_or_else(|| ReleaseError::Json("source.defaultBranchMissing".into()))?;
            repository_file_url(
                &repo.provider,
                &repo.username,
                &repo.repository,
                branch,
                "README.md",
            )?;
            Ok(branch.to_string())
        })
        .await;
        match fetched {
            Ok((branch, _)) => return Ok(branch),
            Err(error) => {
                if url == official && error.should_advance_network_path() {
                    skip_official = true;
                }
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| ReleaseError::Http("proxy.validationFailed".into())))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod web_tests;
