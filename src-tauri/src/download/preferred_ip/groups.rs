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
    let api = policy
        .api_benchmark_url
        .as_deref()
        .and_then(|url| Url::parse(url).ok());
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
        let sample = match proxy.intent {
            Intent::Api if proxy.provider == Provider::Github => {
                // The configured API URL is already a proxy endpoint. Never send it
                // through a second proxy or use it to opt in a different origin.
                let endpoint = Url::parse(&proxy.template)
                    .ok()
                    .and_then(|url| origin(&url));
                api.as_ref().filter(|url| origin(url) == endpoint).cloned()
            }
            Intent::Release | Intent::Raw => {
                let raw = proxy.intent == Intent::Raw;
                let benchmark = if raw {
                    &policy.raw_benchmark
                } else {
                    &policy.release_benchmark
                };
                benchmark
                    .as_ref()
                    .filter(|asset| asset.provider == proxy.provider)
                    .and_then(|asset| {
                        crate::github_proxies::proxy_urls(
                            &[proxy.legacy_entry()],
                            &asset.url,
                            raw,
                            None,
                        )
                        .first()
                        .and_then(|url| Url::parse(url).ok())
                    })
            }
            _ => None,
        };
        let Some((sample, endpoint)) =
            sample.and_then(|url| origin(&url).map(|endpoint| (url, endpoint)))
        else {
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
