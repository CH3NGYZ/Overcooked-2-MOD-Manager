use crate::models::Provider;
use crate::network_policy::{Access, Intent, NetworkPolicy};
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

// Keep the opt-in in the new app until older clients accept the field in shared
// source packages. Only this exact, unchanged registry entry inherits it.
const BUNDLED_ID: &str = "gh-release-public-eo-cf";
const BUNDLED_TEMPLATE: &str = "https://gh.ch3ng.top/{url_path}";

fn domains(proxy: &crate::network_policy::Proxy) -> &[String] {
    static BUNDLED_DOMAINS: std::sync::LazyLock<Vec<String>> =
        std::sync::LazyLock::new(|| vec!["www.visa.com".to_owned()]);
    proxy.preferred_domains.as_deref().unwrap_or_else(|| {
        if proxy.id == BUNDLED_ID
            && proxy.template == BUNDLED_TEMPLATE
            && proxy.provider == Provider::Github
            && proxy.access == Access::Public
        {
            &BUNDLED_DOMAINS
        } else {
            &[]
        }
    })
}

fn sample_target(provider: &Provider) -> String {
    use crate::app_update::channels::*;
    // One fixed, public Release attachment, mirrored under this tag on all
    // three sites. The probe never sends credentials or takes a user file URL.
    const ASSET: &str = "OC2ModManager_2.6.6_x64-setup.exe";
    let (host, owner, repo) = match provider {
        Provider::Github => ("github.com", INSTALLER_GITHUB_OWNER, INSTALLER_GITHUB_REPO),
        Provider::Gitee => ("gitee.com", INSTALLER_GITEE_OWNER, INSTALLER_GITEE_REPO),
        Provider::Gitcode => (
            "gitcode.com",
            INSTALLER_GITCODE_OWNER,
            INSTALLER_GITCODE_REPO,
        ),
    };
    format!("https://{host}/{owner}/{repo}/releases/download/v2.6.6/{ASSET}")
}

pub(super) fn collect(policy: &NetworkPolicy, region: &str) -> BTreeMap<Origin, Group> {
    let mut groups = BTreeMap::new();
    for proxy in policy.proxies.values() {
        if !proxy.enabled
            || proxy.intent != Intent::Release
            || (!proxy.regions.is_empty()
                && !proxy
                    .regions
                    .iter()
                    .any(|r| crate::config::region_matches(Some(r), region)))
        {
            continue;
        }
        let domains = domains(proxy);
        if domains.is_empty() {
            continue;
        }
        let Some(sample) = crate::github_proxies::proxy_urls(
            &[proxy.legacy_entry()],
            &sample_target(&proxy.provider),
            false,
            None,
        )
        .first()
        .and_then(|sample| Url::parse(sample).ok()) else {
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
