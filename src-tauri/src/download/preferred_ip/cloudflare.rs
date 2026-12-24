use crate::network_policy::{Intent, NetworkPolicy};
use std::collections::BTreeMap;
use url::Url;

pub(super) type Origin = (String, u16);

#[derive(Clone)]
pub(super) struct Preference {
    pub domains: Vec<String>,
    pub sample: Url,
    routes: BTreeMap<String, (Intent, Origin)>,
}

pub(super) fn origin(url: &Url) -> Option<Origin> {
    (url.scheme() == "https").then_some(())?;
    Some((url.domain()?.to_owned(), url.port_or_known_default()?))
}

impl Preference {
    pub fn from_policy(policy: &NetworkPolicy, region: &str) -> Option<Self> {
        let config = policy.cloudflare_preferred_ip.as_ref()?;
        if config.regions.as_ref().is_some_and(|regions| {
            !regions
                .iter()
                .any(|allowed| crate::config::region_matches(Some(allowed), region))
        }) {
            return None;
        }
        let routes: BTreeMap<_, _> = policy
            .proxies
            .values()
            .filter(|proxy| {
                proxy.enabled
                    && proxy.use_cloudflare_preferred_ip
                    && (proxy.regions.is_empty()
                        || proxy
                            .regions
                            .iter()
                            .any(|r| crate::config::region_matches(Some(r), region)))
            })
            .filter_map(|proxy| {
                let endpoint = origin(&Url::parse(&proxy.template).ok()?)?;
                Some((proxy.id.clone(), (proxy.intent, endpoint)))
            })
            .collect();
        if routes.is_empty() {
            return None;
        }
        Some(Self {
            domains: config.preferred_domains.clone(),
            sample: Url::parse(&config.download_url).ok()?,
            routes,
        })
    }

    pub fn allows(&self, origin: &Origin, proxy_id: &str, api: bool) -> bool {
        self.routes.get(proxy_id).is_some_and(|(intent, endpoint)| {
            endpoint == origin
                && if api {
                    *intent == Intent::Api
                } else {
                    matches!(intent, Intent::Release | Intent::Raw)
                }
        })
    }
}
