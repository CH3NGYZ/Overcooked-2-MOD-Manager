use super::error::ReleaseError;
use super::error::release_error_kind;
use super::projection::parse_release_json;
use crate::api_rate_gate::{ApiRateGate, GateKind, RateLimitSignal, body_reports_rate_limit};
use crate::api_scheduler::{ApiInFlight, ApiRequestExt};
use crate::models::Provider;
use crate::models::ReleaseInfo;
use crate::network_policy::{NetworkPolicy, Step};
use reqwest::Client;
use reqwest::StatusCode;
use serde_json::Value;

const REPOSITORY_API_ATTEMPTS: usize = 3;
pub(super) const DEFAULT_API_CACHE_SECONDS: u32 = 300;

fn gate_kind<'a>(official_url: &str, target_url: &'a str, token: Option<&str>) -> GateKind<'a> {
    if target_url != official_url {
        GateKind::Proxy(target_url)
    } else if token.is_some() {
        GateKind::Token
    } else {
        GateKind::Anonymous
    }
}

pub(super) fn api_target_kind(
    official_url: &str,
    target_url: &str,
    request_token: Option<&str>,
) -> &'static str {
    gate_kind(official_url, target_url, request_token).label()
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

pub(super) type ApiTargets<'a> = Vec<(String, Option<&'a str>)>;

pub(super) struct RepositoryApiRoute {
    policy: std::sync::Arc<NetworkPolicy>,
    steps: Vec<Step>,
    cache_seconds: u32,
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
            cache_seconds: plan.api.cache_seconds.unwrap_or(DEFAULT_API_CACHE_SECONDS),
        })
    }

    pub(super) fn cache_seconds(&self) -> u32 {
        self.cache_seconds
    }

    pub(super) fn prefers_web(&self, token: Option<&str>, include_times: bool) -> bool {
        include_times && token.is_none() && self.steps.first() == Some(&Step::WebApi)
    }

    pub(super) fn targets<'a>(
        &self,
        official: &str,
        token: Option<&'a str>,
    ) -> Result<ApiTargets<'a>, ReleaseError> {
        let mut targets = Vec::new();
        for step in &self.steps {
            match step {
                // The web route owns the complete Release list, not v5 pages or other API verbs.
                Step::WebApi => continue,
                Step::Official => targets.push((official.to_string(), token)),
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
                        .map(|url| (url, None)),
                    );
                }
                _ => return Err(ReleaseError::Http("proxy.validationFailed".into())),
            }
        }
        let mut seen = std::collections::HashSet::new();
        targets.retain(|(url, _)| seen.insert(url.clone()));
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
    gate: Option<(&'a ApiRateGate, GateKind<'a>)>,
}

impl<'a> RepositoryApiTarget<'a> {
    pub(super) fn new(
        official: &str,
        url: &'a str,
        provider: &'a Provider,
        token: Option<&'a str>,
        gate: Option<&'a ApiRateGate>,
    ) -> Self {
        Self {
            url,
            provider,
            token,
            cache_seconds: DEFAULT_API_CACHE_SECONDS,
            gate: gate.map(|gate| (gate, gate_kind(official, url, token))),
        }
    }

    pub(super) fn gitcode_web(url: &'a str, gate: &'a ApiRateGate) -> Self {
        Self {
            url,
            provider: &Provider::Gitcode,
            token: None,
            cache_seconds: DEFAULT_API_CACHE_SECONDS,
            gate: Some((gate, GateKind::GitcodeWeb)),
        }
    }

    pub(super) fn with_cache_seconds(mut self, cache_seconds: u32) -> Self {
        self.cache_seconds = cache_seconds;
        self
    }

    fn is_web(&self) -> bool {
        matches!(self.gate, Some((_, GateKind::GitcodeWeb)))
    }

    fn check(&self) -> Result<(), ReleaseError> {
        if let Some((gate, kind)) = self.gate
            && let Err(wait) = gate.check(self.provider, kind)
        {
            log::warn!(
                "Release API 被限流闸门跳过: provider={:?} channel={} 剩余等待={}秒",
                self.provider,
                kind.label(),
                wait.as_secs()
            );
            return Err(ReleaseError::Cooldown);
        }
        Ok(())
    }

    fn record_limit(&self, status: StatusCode, signal: &RateLimitSignal) {
        if let Some((gate, kind)) = self.gate
            && let Some(block) = gate.record_limit(self.provider, kind, status, signal)
        {
            log::warn!(
                "Release API 触发限流锁: provider={:?} channel={} 锁定={}秒",
                self.provider,
                kind.label(),
                block.as_secs()
            );
        }
    }
}

pub(super) async fn fetch_release_api_with_retries(
    client: &Client,
    target: RepositoryApiTarget<'_>,
) -> Result<(Vec<ReleaseInfo>, usize, i64), ReleaseError> {
    let provider = target.provider;
    fetch_api_with_retries(client, target, |value| {
        let count = value
            .as_array()
            .ok_or_else(|| ReleaseError::Json("source.releaseResponseInvalid".into()))?
            .len();
        Ok((parse_release_json(&value, provider)?, count))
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
    let attempts = if target.is_web() {
        1
    } else {
        REPOSITORY_API_ATTEMPTS
    };
    let mut last_error = None;
    for attempt in 0..attempts {
        log::debug!(
            "Release API 请求: provider={:?} attempt={}/{} token_attached={}",
            provider,
            attempt + 1,
            attempts,
            target.token.is_some()
        );
        // Keep the slot until response consumption and cooldown updates finish.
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
                if let Some((gate, kind)) = target.gate {
                    gate.record_success(provider, kind);
                }
                log::debug!(
                    "API 请求成功: provider={:?} attempt={}",
                    provider,
                    attempt + 1
                );
                return Ok(result);
            }
            Err(ReleaseError::Cooldown) => return Err(ReleaseError::Cooldown),
            Err(error) if error.should_advance_network_path() => {
                if let ReleaseError::RateLimited { status, signal } = &error {
                    target.record_limit(*status, signal);
                }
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
    if let ReleaseError::RateLimited { status, signal } = &error {
        target.record_limit(*status, signal);
    }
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
    let request = crate::providers::api_request(client, url, provider, token)?
        .header(
            reqwest::header::CACHE_CONTROL,
            "no-cache, no-store, max-age=0",
        )
        .header(reqwest::header::PRAGMA, "no-cache");
    request
        .send_api_checked(provider.clone(), || target.check())
        .await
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
    if !status.is_success() || (target.is_web() && status != StatusCode::OK) {
        // 403/429 可能是限流：把响应头与正文交给闸门判定，并上报给调用方
        if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
            let mut signal = RateLimitSignal::from_headers(provider, status, response.headers());
            if !target.is_web()
                && (*provider != Provider::Gitcode || status != StatusCode::TOO_MANY_REQUESTS)
            {
                signal.body_limit_message =
                    body_reports_rate_limit(&response.text().await.unwrap_or_default());
            }
            return Err(ReleaseError::RateLimited {
                status,
                signal: Box::new(signal),
            });
        }
        return Err(ReleaseError::Status(status));
    }
    let fetched_at = crate::release_cache::freshness::now_millis();
    let expires_at =
        response_cache_expires_at(response.headers(), target.cache_seconds, fetched_at);
    let value = if target.is_web() {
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
