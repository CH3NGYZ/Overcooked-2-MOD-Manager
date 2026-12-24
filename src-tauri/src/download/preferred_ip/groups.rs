use crate::network_policy::{Intent, NetworkPolicy};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

pub(super) type Origin = (String, u16);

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

pub(super) fn collect(policy: &NetworkPolicy, region: &str) -> BTreeMap<Origin, Group> {
    let mut groups = BTreeMap::new();
    let Some(benchmark) = &policy.release_benchmark else {
        return groups;
    };
    for proxy in policy.proxies.values() {
        if !proxy.enabled
            || proxy.intent != Intent::Release
            || proxy.provider != benchmark.provider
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
        let Some(sample) =
            crate::github_proxies::proxy_urls(&[proxy.legacy_entry()], &benchmark.url, false, None)
                .first()
                .and_then(|sample| Url::parse(sample).ok())
        else {
            continue;
        };
        let Some(key) = origin(&sample) else { continue };
        let group = groups.entry(key).or_insert_with(|| Group {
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
