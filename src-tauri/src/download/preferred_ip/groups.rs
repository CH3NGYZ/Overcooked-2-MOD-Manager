use crate::models::Provider;
use crate::network_policy::{Access, Intent, NetworkPolicy};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

pub(super) type Origin = (String, u16);
pub(super) type Key = (Intent, Origin);
pub(super) type Groups = BTreeMap<Key, Group>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Group {
    pub ids: BTreeSet<String>,
    pub domains: BTreeSet<String>,
    pub sample: Url,
}

pub(super) fn origin(url: &Url) -> Option<Origin> {
    (url.scheme() == "https").then_some(())?;
    Some((url.domain()?.to_owned(), url.port_or_known_default()?))
}

pub(super) fn collect(policy: &NetworkPolicy, region: &str) -> Groups {
    let mut groups = Groups::new();
    for proxy in policy.proxies.values() {
        if !proxy.enabled
            || proxy.access != Access::Public
            || (!proxy.regions.is_empty()
                && !proxy
                    .regions
                    .iter()
                    .any(|r| crate::config::region_matches(Some(r), region)))
        {
            continue;
        }
        let Some(domains) = proxy
            .preferred_domains
            .as_ref()
            .filter(|domains| !domains.is_empty())
        else {
            continue;
        };
        let raw = proxy.intent == Intent::Raw;
        let target = match proxy.intent {
            Intent::Api if proxy.provider == Provider::Github => {
                policy.api_benchmark_url.as_deref()
            }
            Intent::Release | Intent::Raw => {
                let benchmark = if raw {
                    &policy.raw_benchmark
                } else {
                    &policy.release_benchmark
                };
                benchmark
                    .as_ref()
                    .filter(|asset| asset.provider == proxy.provider)
                    .map(|asset| asset.url.as_str())
            }
            _ => None,
        };
        let Some(target) = target else { continue };
        let Some(sample) =
            crate::github_proxies::proxy_urls(&[proxy.legacy_entry()], target, raw, None)
                .first()
                .and_then(|url| Url::parse(url).ok())
        else {
            continue;
        };
        let Some(endpoint) = origin(&sample) else {
            continue;
        };
        let group = groups
            .entry((proxy.intent, endpoint))
            .or_insert_with(|| Group {
                ids: BTreeSet::new(),
                domains: BTreeSet::new(),
                sample,
            });
        group.ids.insert(proxy.id.clone());
        group.domains.extend(
            domains
                .iter()
                .map(|host| host.trim_end_matches('.').to_ascii_lowercase()),
        );
    }
    groups
}
