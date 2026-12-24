use super::*;
use std::collections::HashSet;

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

fn dns_name(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    host.len() <= 253
        && host.contains('.')
        && host.rsplit('.').next().is_some_and(|tld| {
            tld.bytes().any(|c| c.is_ascii_alphabetic())
                && !matches!(
                    tld.to_ascii_lowercase().as_str(),
                    "localhost" | "local" | "internal" | "lan"
                )
        })
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

pub(super) fn proxy(proxy: &Proxy) -> Result<(), String> {
    let parsed = url::Url::parse(&proxy.template).map_err(|_| "proxy.validationFailed")?;
    let preferred = proxy.preferred_domains.as_deref().unwrap_or_default();
    if !valid_id(&proxy.id)
        || proxy.name.trim().is_empty()
        || parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
        || proxy
            .template
            .split_once('?')
            .is_some_and(|(_, query)| !matches!(query, "{url}" | "{url_no_scheme}"))
        || parsed.authority().contains(['{', '}'])
        || proxy.template.trim() != proxy.template
        || proxy.template.contains('\\')
        || proxy.template.chars().any(char::is_control)
        || (!preferred.is_empty() && !parsed.domain().is_some_and(dns_name))
        || preferred.len() > 8
        || preferred.iter().any(|host| !dns_name(host))
        || (proxy.intent != Intent::Api && proxy.token_transport != TokenTransport::None)
        || (proxy.intent == Intent::Api
            && proxy.token_transport != TokenTransport::MatchingPlatformToken)
        || proxy
            .regions
            .iter()
            .any(|r| crate::config::normalize_repository_region(Some(r)).is_empty())
    {
        return Err("proxy.validationFailed".into());
    }
    // Reuse the authoritative HTTPS/template placeholder validator.
    crate::github_proxies::validate_template(&proxy.legacy_entry())?;
    Ok(())
}

const INVALID: &str = "proxy.validationFailed";

fn public_sample(url: &str) -> Result<url::Url, String> {
    if url.len() > 2048
        || url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(INVALID.into());
    }
    let parsed = url::Url::parse(url).map_err(|_| INVALID)?;
    if parsed.scheme() != "https"
        || !parsed.domain().is_some_and(dns_name)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err(INVALID.into());
    }
    Ok(parsed)
}

pub(super) fn file_benchmark(url: String, intent: Intent) -> Result<FileBenchmark, String> {
    use crate::download::planning::{RemoteUrlKind, classify_remote_url, provider_for_remote_url};
    let parsed = public_sample(&url)?;
    if parsed.port().is_some() || parsed.query().is_some() {
        return Err(INVALID.into());
    }
    let provider = match intent {
        Intent::Release
            if parsed
                .path_segments()
                .is_some_and(|parts| parts.count() == 6) =>
        {
            crate::providers::release_asset_reference(&parsed).map(|asset| asset.provider)
        }
        Intent::Raw if classify_remote_url(&url) == RemoteUrlKind::Raw => {
            provider_for_remote_url(&url)
        }
        _ => None,
    }
    .ok_or(INVALID)?;
    Ok(FileBenchmark { provider, url })
}

pub(super) fn api_benchmark(url: String) -> Result<String, String> {
    let parsed = public_sample(&url)?;
    let path: Vec<_> = parsed.path().trim_start_matches('/').split('/').collect();
    if !matches!(path.as_slice(), ["repos", owner, repo, "releases"] if valid_id(owner) && valid_id(repo))
        || parsed.query_pairs().any(|(key, value)| match key.as_ref() {
            "per_page" => !value.parse::<u32>().is_ok_and(|n| (1..=100).contains(&n)),
            "page" => !value.parse::<u32>().is_ok_and(|n| n > 0),
            "direction" => !matches!(value.as_ref(), "asc" | "desc"),
            "sort" => !matches!(value.as_ref(), "created" | "updated"),
            _ => true,
        })
    {
        return Err(INVALID.into());
    }
    Ok(url)
}

pub(super) fn kinds(kinds: &[RepositoryKind]) -> Result<(), String> {
    if kinds.is_empty()
        || kinds
            .iter()
            .enumerate()
            .any(|(index, kind)| kinds[..index].contains(kind))
    {
        return Err("proxy.validationFailed".into());
    }
    Ok(())
}

pub(super) fn plan(snapshot: &NetworkPolicy, plan: &RequestPlan) -> Result<(), String> {
    kinds(&plan.kinds)?;
    if !valid_id(&plan.id)
        || plan.aliases.len() > 128
        || plan.aliases.iter().any(|id| !valid_id(id))
    {
        return Err("proxy.validationFailed".into());
    }
    for intent in [Intent::Api, Intent::Release, Intent::Raw, Intent::Avatar] {
        // Older plan documents have no avatar capability.
        if intent == Intent::Avatar && plan.avatars.is_none() {
            continue;
        }
        let route = plan.route(intent)?;
        let threads = route.download_threads();
        if intent == Intent::Avatar {
            let endpoint = format!(
                "{}{{owner}}.png",
                crate::providers::infrastructure(&plan.provider).homepage
            );
            if route.url_template.as_deref() != Some(endpoint.as_str())
                || route.race
                || threads != 1
                || route.cache_seconds.is_some()
                || route.route.first() != Some(&Step::Direct)
                || (plan.provider != Provider::Github && route.route != [Step::Direct])
            {
                return Err("proxy.validationFailed".into());
            }
        } else if route.url_template.is_some() {
            return Err("proxy.validationFailed".into());
        }
        let parallelism_limit = if intent == Intent::Avatar { 5 } else { 3 };
        if route.route.is_empty()
            || route.route.len() > MAX_ROUTE_STEPS
            || !(1..=crate::archive::MAX_SEGMENTS).contains(&threads)
            || !(1..=parallelism_limit).contains(&route.max_parallelism)
            || (route.race && threads * route.max_parallelism > crate::archive::MAX_SEGMENTS)
            || (intent == Intent::Api && threads != 1)
            || (intent != Intent::Avatar && !route.race && route.max_parallelism != 1)
            || (intent == Intent::Api && (route.race || route.max_parallelism != 1))
            || (intent != Intent::Api && route.cache_seconds.is_some())
            || route.cache_seconds.is_some_and(|seconds| seconds > 86_400)
        {
            return Err("proxy.validationFailed".into());
        }
        let mut steps = HashSet::new();
        for (index, step) in route.route.iter().enumerate() {
            let key = match step {
                Step::WebApi
                    if intent == Intent::Api
                        && plan.provider == Provider::Gitcode
                        && plan.access == Access::Public
                        && index == 0
                        && route.route.len() > 1 =>
                {
                    "webapi"
                }
                Step::Official if intent == Intent::Api => "official",
                Step::Direct if intent != Intent::Api => "direct",
                Step::Proxy { id } => {
                    let proxy = snapshot.proxies.get(id).ok_or("proxy.validationFailed")?;
                    if proxy.provider != plan.provider
                        || proxy.intent != intent
                        || (plan.access == Access::Private && proxy.access != Access::Private)
                        || !proxy.enabled
                    {
                        return Err("proxy.validationFailed".into());
                    }
                    id.as_str()
                }
                _ => return Err("proxy.validationFailed".into()),
            };
            if !steps.insert(key) {
                return Err("proxy.validationFailed".into());
            }
        }
    }
    Ok(())
}
