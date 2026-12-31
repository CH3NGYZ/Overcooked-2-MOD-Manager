use super::error::ReleaseError;
use super::error::release_error_kind;
#[cfg(test)]
use super::projection::parse_release_json;
use crate::api_scheduler::{ApiInFlight, ApiRequestExt};
use crate::models::Provider;
use crate::models::{ReleaseInfo, RepositoryKind};
use crate::network_policy::{Access, NetworkPolicy, Step};
use reqwest::Client;
use reqwest::StatusCode;
use serde_json::Value;

const REPOSITORY_API_ATTEMPTS: usize = 3;
pub(super) const DEFAULT_API_CACHE_SECONDS: u32 = 300;

pub(super) fn api_target_kind(
    official_url: &str,
    target_url: &str,
    request_token: Option<&str>,
) -> &'static str {
    if target_url != official_url {
        "proxy"
    } else if request_token.is_some() {
        "official_token"
    } else {
        "official_direct"
    }
}

#[cfg(test)]
pub(super) fn repository_api_targets<'a>(
    repo: &crate::releases::RepositoryRequest,
    region: &str,
    official: &str,
    token: Option<&'a str>,
) -> Result<ApiTargets<'a>, ReleaseError> {
    RepositoryApiRoute::resolve(repo, region)?.targets(official, token)
}

pub(super) type ApiTargets<'a> = Vec<(String, Option<&'a str>, Option<String>)>;

pub(super) struct RepositoryApiRoute {
    policy: std::sync::Arc<NetworkPolicy>,
    steps: Vec<Step>,
    access: Access,
    cache_seconds: u32,
    pub(super) max_parallelism: usize,
    pub(super) release_perpage: u32,
}

impl RepositoryApiRoute {
    pub(super) fn resolve(
        repo: &crate::releases::RepositoryRequest,
        region: &str,
    ) -> Result<Self, ReleaseError> {
        let policy = NetworkPolicy::active().map_err(ReleaseError::Http)?;
        let plan = policy
            .resolve(&repo.provider, repo.kind, region, &repo.network_plan)
            .map_err(ReleaseError::Http)?;
        Ok(Self {
            policy,
            steps: plan.api.route,
            access: plan.access,
            cache_seconds: plan.api.cache_seconds.unwrap_or(DEFAULT_API_CACHE_SECONDS),
            max_parallelism: plan.api.max_parallelism as usize,
            release_perpage: plan.api.release_perpage.unwrap_or(
                if repo.kind == RepositoryKind::Map {
                    10
                } else {
                    super::pagination::RELEASE_PAGE_SIZE
                },
            ),
        })
    }

    pub(super) fn cache_seconds(&self) -> u32 {
        self.cache_seconds
    }

    pub(super) fn is_private(&self) -> bool {
        self.access == Access::Private
    }

    pub(super) fn allows_web_fallback(&self, release_listing: bool) -> bool {
        release_listing && self.steps.first() == Some(&Step::WebApi)
    }

    pub(super) fn targets<'a>(
        &self,
        official: &str,
        token: Option<&'a str>,
    ) -> Result<ApiTargets<'a>, ReleaseError> {
        let mut targets = Vec::new();
        for step in &self.steps {
            match step {
                // WebAPI is an independent listing fallback, not a v5 route.
                Step::WebApi => continue,
                Step::Official => targets.push((official.to_string(), token, None)),
                Step::Proxy { id } => {
                    let proxy = self
                        .policy
                        .proxies
                        .get(id)
                        .ok_or_else(|| ReleaseError::Http("proxy.validationFailed".into()))?;
                    targets.extend(
                        crate::github_proxies::proxy_urls(
                            &[proxy.legacy_entry()],
                            official,
                            false,
                            None,
                        )
                        .into_iter()
                        .filter(|url| url != official)
                        .map(|url| (url, None, Some(id.clone()))),
                    );
                }
                _ => return Err(ReleaseError::Http("proxy.validationFailed".into())),
            }
        }
        let mut seen = std::collections::HashSet::new();
        targets.retain(|(url, _, _)| seen.insert(url.clone()));
        if targets.is_empty() {
            return Err(ReleaseError::Http("proxy.validationFailed".into()));
        }
        Ok(targets)
    }
}

pub(super) struct RepositoryApiTarget<'a> {
    url: &'a str,
    provider: &'a Provider,
    token: Option<&'a str>,
    cache_seconds: u32,
    kind: RepositoryKind,
    attempts: usize,
    progressive_page_size: Option<u32>,
    private_assets: bool,
    web: bool,
    proxy_id: Option<&'a str>,
}

impl<'a> RepositoryApiTarget<'a> {
    pub(super) fn new(url: &'a str, provider: &'a Provider, token: Option<&'a str>) -> Self {
        Self {
            url,
            provider,
            token,
            cache_seconds: DEFAULT_API_CACHE_SECONDS,
            kind: RepositoryKind::Mod,
            attempts: REPOSITORY_API_ATTEMPTS,
            progressive_page_size: None,
            private_assets: false,
            web: false,
            proxy_id: None,
        }
    }

    pub(super) fn gitcode_web(url: &'a str) -> Self {
        Self {
            web: true,
            attempts: 1,
            ..Self::new(url, &Provider::Gitcode, None)
        }
    }

    pub(super) fn with_proxy_id(mut self, proxy_id: Option<&'a str>) -> Self {
        self.proxy_id = proxy_id;
        self
    }

    pub(super) fn with_kind(mut self, kind: RepositoryKind) -> Self {
        self.kind = kind;
        self
    }

    pub(super) fn with_listing_page(mut self, size: u32) -> Self {
        self.progressive_page_size = Some(size);
        self.attempts = 1;
        self
    }

    pub(super) fn with_private_assets(mut self, private: bool) -> Self {
        self.private_assets = private;
        self
    }

    pub(super) fn with_cache_seconds(mut self, cache_seconds: u32) -> Self {
        self.cache_seconds = cache_seconds;
        self
    }
}

pub(super) async fn fetch_release_api_with_retries(
    client: &Client,
    target: RepositoryApiTarget<'_>,
) -> Result<(Vec<ReleaseInfo>, usize, i64), ReleaseError> {
    let provider = target.provider;
    let page_size = target.progressive_page_size;
    let private_assets = target.private_assets;
    fetch_api_with_retries(client, target, |value| {
        let count = value
            .as_array()
            .ok_or_else(|| ReleaseError::Json("source.releaseResponseInvalid".into()))?
            .len();
        if page_size.is_some_and(|size| count > size as usize) {
            return Err(ReleaseError::Json("source.releaseResponseInvalid".into()));
        }
        Ok((
            super::projection::parse_release_json_with_private_assets(
                &value,
                provider,
                private_assets,
            )?,
            count,
        ))
    })
    .await
    .map(|((releases, count), expires_at)| (releases, count, expires_at))
}

pub(super) async fn fetch_api_with_retries<T>(
    client: &Client,
    target: RepositoryApiTarget<'_>,
    parse: impl Fn(Value) -> Result<T, ReleaseError>,
) -> Result<(T, i64), ReleaseError> {
    let provider = target.provider;
    let attempts = target.attempts;
    let mut last_error = None;
    for attempt in 0..attempts {
        log::debug!(
            "Release API 请求: provider={:?} attempt={}/{} token_attached={}",
            provider,
            attempt + 1,
            attempts,
            target.token.is_some()
        );
        // Keep the slot until the response is consumed or dropped.
        let (_in_flight, result) = match send_repository_api(client, &target).await {
            Ok((in_flight, response)) => {
                let result =
                    fetch_api_json(response, &target)
                        .await
                        .and_then(|(value, expires_at)| {
                            parse(value).map(|result| (result, expires_at))
                        });
                (Some(in_flight), result)
            }
            Err(error) => (None, Err(error)),
        };
        match result {
            Ok(result) => {
                log::debug!(
                    "API 请求成功: provider={:?} attempt={}",
                    provider,
                    attempt + 1
                );
                return Ok(result);
            }
            Err(error) if error.should_advance_network_path() => {
                log::warn!(
                    "Release API 停止当前目标重试: provider={:?} attempt={} error_kind={}",
                    provider,
                    attempt + 1,
                    release_error_kind(&error)
                );
                return Err(error);
            }
            Err(error) => {
                log::debug!(
                    "Release API 请求失败: provider={:?} attempt={} error_kind={}",
                    provider,
                    attempt + 1,
                    release_error_kind(&error)
                );
                last_error = Some(error);
                if attempt + 1 < attempts {
                    log::debug!(
                        "Release API 将重试: provider={:?} next_attempt={}/{}",
                        provider,
                        attempt + 2,
                        attempts
                    );
                    continue;
                }
            }
        }
    }
    let error = last_error.expect("repository API attempts must not be empty");
    log::warn!(
        "Release API 重试耗尽: provider={:?} attempts={} error_kind={}",
        provider,
        attempts,
        release_error_kind(&error)
    );
    Err(error)
}

async fn send_repository_api(
    client: &Client,
    target: &RepositoryApiTarget<'_>,
) -> Result<(ApiInFlight<'static>, reqwest::Response), ReleaseError> {
    let RepositoryApiTarget {
        url,
        provider,
        token,
        ..
    } = *target;
    log::trace!(
        "发送 Release API 请求: provider={:?} token_attached={}",
        provider,
        token.is_some()
    );
    let request = |client: &Client| {
        Ok::<_, ReleaseError>(
            crate::providers::api_request(client, url, provider, token)?
                .header(
                    reqwest::header::CACHE_CONTROL,
                    "no-cache, no-store, max-age=0",
                )
                .header(reqwest::header::PRAGMA, "no-cache"),
        )
    };
    // Only opt-in proxies wait, before taking a scheduler slot.
    if let Some(proxy_id) = target.proxy_id
        && let Ok(parsed) = url::Url::parse(url)
    {
        use crate::download::preferred_ip::transfer::{api_clients, api_peer_matches};
        for (ip, pinned) in api_clients(&parsed, proxy_id).await {
            match request(&pinned)?
                .send_api_read(provider.clone(), target.kind)
                .await
            {
                Ok((permit, response)) if api_peer_matches(&parsed, ip, &response) => {
                    return Ok((permit, response));
                }
                Ok(_) => break,
                Err(error) if error.is_connect() || error.is_timeout() => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(request(client)?
        .send_api_read(provider.clone(), target.kind)
        .await?)
}

async fn fetch_api_json(
    response: reqwest::Response,
    target: &RepositoryApiTarget<'_>,
) -> Result<(Value, i64), ReleaseError> {
    let provider = target.provider;
    log::trace!(
        "收到 Release API 响应: provider={:?} status={}",
        provider,
        response.status()
    );
    let status = response.status();
    if !status.is_success() || (target.web && status != StatusCode::OK) {
        return Err(ReleaseError::Status(status));
    }
    let fetched_at = crate::release_cache::freshness::now_millis();
    let expires_at =
        response_cache_expires_at(response.headers(), target.cache_seconds, fetched_at);
    let value = if target.web {
        read_web_json(response).await?
    } else {
        response.json::<Value>().await.map_err(|e| {
            let error = ReleaseError::Json(e.without_url().to_string());
            log::warn!(
                "Release API JSON 解析失败: provider={:?} error_kind={}",
                provider,
                release_error_kind(&error)
            );
            error
        })?
    };
    Ok((value, expires_at))
}

async fn read_web_json(mut response: reqwest::Response) -> Result<Value, ReleaseError> {
    const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;
    let invalid = || ReleaseError::Json("source.releaseResponseInvalid".into());
    if response
        .content_length()
        .is_some_and(|size| size > MAX_PAGE_BYTES as u64)
    {
        return Err(invalid());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > MAX_PAGE_BYTES - body.len() {
            return Err(invalid());
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| invalid())
}

fn response_cache_expires_at(
    headers: &reqwest::header::HeaderMap,
    plan_seconds: u32,
    now: i64,
) -> i64 {
    let response_date = headers
        .get(reqwest::header::DATE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| chrono::DateTime::parse_from_rfc2822(value).ok())
        .map(|date| date.timestamp_millis())
        .filter(|date| *date <= now);
    let age = ["x-oc2-age", "x-gh-age", "age"]
        .iter()
        .filter_map(|name| headers.get(*name).and_then(|value| value.to_str().ok()))
        .filter_map(parse_cache_seconds)
        .max();
    let cache_control = ["x-oc2-cache-control", "x-gh-cache-control", "cache-control"]
        .iter()
        .filter_map(|name| headers.get(*name).and_then(|value| value.to_str().ok()))
        .collect::<Vec<_>>();
    let cache_control_forbids_storage = cache_control.iter().any(|value| {
        value.split(',').any(|directive| {
            matches!(
                directive
                    .trim()
                    .split('=')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str(),
                "no-store" | "no-cache" | "private"
            )
        })
    });
    if cache_control_forbids_storage {
        return now.saturating_add(i64::from(plan_seconds) * 1000);
    }
    let cdn_seconds = [
        "x-oc2-cache-control",
        "x-gh-cache-control",
        "cloudflare-cdn-cache-control",
        "cdn-cache-control",
        "surrogate-control",
        "cache-control",
    ]
    .iter()
    .filter_map(|name| headers.get(*name).and_then(|value| value.to_str().ok()))
    .filter_map(parse_cache_control_seconds)
    .map(|seconds| {
        let apparent_age = response_date
            .map(|date| now.saturating_sub(date).max(0) as u64 / 1000)
            .unwrap_or(0);
        seconds.saturating_sub(age.unwrap_or(0).max(apparent_age))
    })
    .max()
    .unwrap_or(0);
    let plan_expires_at = now.saturating_add(i64::from(plan_seconds) * 1000);
    let cdn_expires_at =
        now.saturating_add((cdn_seconds.min(i64::MAX as u64 / 1000) * 1000) as i64);
    plan_expires_at.max(cdn_expires_at)
}

fn parse_cache_seconds(value: &str) -> Option<u64> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn parse_cache_control_seconds(value: &str) -> Option<u64> {
    let directives = value.split(',').collect::<Vec<_>>();
    if directives.iter().any(|directive| {
        matches!(
            directive
                .trim()
                .split('=')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "no-store" | "no-cache" | "private"
        )
    }) {
        return None;
    }
    let seconds_for = |wanted: &str| {
        directives.iter().find_map(|directive| {
            let (name, seconds) = directive.trim().split_once('=')?;
            name.trim()
                .eq_ignore_ascii_case(wanted)
                .then(|| parse_cache_seconds(seconds.trim().trim_matches('"')))
                .flatten()
        })
    };
    seconds_for("s-maxage").or_else(|| seconds_for("max-age"))
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
pub use test_support::fetch_release_api;

#[cfg(test)]
mod concurrency_tests;
#[cfg(test)]
mod tests;
