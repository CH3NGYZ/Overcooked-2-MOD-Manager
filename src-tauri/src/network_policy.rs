//! Trusted network configuration. Parse the entire registry/plan closure before
//! publishing it; source documents may reference plans but cannot define proxies.
mod runtime;
mod validation;

use crate::models::{GitHubProxy, Provider};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_ROUTE_STEPS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Intent {
    Api,
    Release,
    Raw,
    Avatar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Access {
    Public,
    Private,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TokenTransport {
    None,
    MatchingPlatformToken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Proxy {
    pub id: String,
    pub name: String,
    pub provider: Provider,
    pub intent: Intent,
    pub access: Access,
    pub template: String,
    pub token_transport: TokenTransport,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub use_cloudflare_preferred_ip: bool,
    // Old resource packs can still supply this field; it never opts a proxy in.
    #[serde(default, skip_serializing)]
    pub preferred_domains: Option<Vec<String>>,
    #[serde(default)]
    pub description: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub regions: Vec<String>,
}

fn enabled() -> bool {
    true
}

impl Proxy {
    pub(crate) fn legacy_entry(&self) -> GitHubProxy {
        GitHubProxy {
            id: self.id.clone(),
            name: self.name.clone(),
            template: self.template.clone(),
            regions: self.regions.clone(),
            description: self.description.clone(),
            enabled: self.enabled,
            builtin: true,
            remote: false,
        }
    }
}

pub(crate) use crate::models::PlanStep as Step;
use crate::models::{
    NetworkPlanSelection, PlanOverride, PlanReference, RepositoryKind, RouteOverride,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Route {
    /// Owner endpoint for avatars only; repository URLs come from their callers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_template: Option<String>,
    pub route: Vec<Step>,
    /// Concurrent routes; for avatars this only counts backups after direct.
    pub max_parallelism: u32,
    /// Explicitly race the whole route group for file downloads.
    #[serde(default)]
    pub race: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    download_threads: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_perpage: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RequestPlan {
    pub id: String,
    #[serde(
        rename = "type",
        default = "default_kinds",
        deserialize_with = "deserialize_kinds"
    )]
    pub kinds: Vec<RepositoryKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    pub provider: Provider,
    pub access: Access,
    pub api: Route,
    pub release: Route,
    pub raw: Route,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatars: Option<Route>,
}

impl RequestPlan {
    pub(crate) fn route(&self, intent: Intent) -> Result<&Route, String> {
        match intent {
            Intent::Api => Ok(&self.api),
            Intent::Release => Ok(&self.release),
            Intent::Raw => Ok(&self.raw),
            Intent::Avatar => self
                .avatars
                .as_ref()
                .ok_or_else(|| "avatar.noSource".into()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NetworkPolicy {
    pub proxies: BTreeMap<String, Proxy>,
    pub plans: BTreeMap<String, RequestPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloudflare_preferred_ip: Option<CloudflarePreferredIp>,
    proxy_order: Vec<String>,
    defaults: Vec<DefaultPlan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CloudflarePreferredIp {
    pub download_url: String,
    pub preferred_domains: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub regions: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyIndex {
    schema_version: u32,
    cloudflare_preferred_ip: Option<CloudflarePreferredIp>,
    // Accept older source packs without running their per-proxy benchmarks.
    #[serde(rename = "release_benchmark_url")]
    _release_benchmark_url: Option<String>,
    #[serde(rename = "raw_benchmark_url")]
    _raw_benchmark_url: Option<String>,
    #[serde(rename = "api_benchmark_url")]
    _api_benchmark_url: Option<String>,
    #[serde(default)]
    proxy_sources: Vec<ProxySource>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxySource {
    id: String,
    url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyDocument {
    schema_version: u32,
    #[serde(default)]
    proxies: Vec<Proxy>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanDocument {
    #[serde(default)]
    default_plans: Vec<DefaultPlan>,
    schema_version: u32,
    #[serde(default)]
    request_plans: Vec<RequestPlan>,
}

fn default_kinds() -> Vec<RepositoryKind> {
    vec![RepositoryKind::Mod]
}

/// Legacy scalar types and shared type lists normalize to one representation.
fn deserialize_kinds<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<RepositoryKind>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Kinds {
        One(RepositoryKind),
        Many(Vec<RepositoryKind>),
    }
    let kinds = match Kinds::deserialize(deserializer)? {
        Kinds::One(kind) => vec![kind],
        Kinds::Many(kinds) => kinds,
    };
    validation::kinds(&kinds).map_err(serde::de::Error::custom)?;
    Ok(kinds)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultPlan {
    #[serde(rename = "type", deserialize_with = "deserialize_kinds")]
    kinds: Vec<RepositoryKind>,
    provider: Provider,
    mainland: String,
    international: String,
}

impl Route {
    pub(crate) fn download_threads(&self) -> u32 {
        // Omit the field in shared two-route plans so older clients still use one thread.
        self.download_threads
            .unwrap_or(if self.race && self.max_parallelism == 2 {
                4
            } else {
                1
            })
    }

    fn apply(&mut self, policy: &NetworkPolicy, patch: Option<&RouteOverride>) {
        if let Some(patch) = patch {
            if let Some(route) = &patch.route {
                self.route = route.clone();
                for step in &mut self.route {
                    if let Step::Proxy { id } = step
                        && let Some(canonical) = policy.canonical_proxy_id(id)
                    {
                        canonical.clone_into(id);
                    }
                }
            }
            if let Some(value) = patch.race {
                self.race = value;
            }
            if let Some(value) = patch.max_parallelism {
                self.max_parallelism = value;
            }
            self.download_threads = patch.download_threads.or(self.download_threads);
            if let Some(value) = patch.cache_seconds {
                self.cache_seconds = Some(value);
            }
            if let Some(value) = patch.release_perpage {
                self.release_perpage = Some(value);
            }
        }
    }
}

fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    if text.len() > 1024 * 1024 {
        return Err("proxy.manifestTooLarge".into());
    }
    toml::from_str(text).map_err(|_| "proxy.validationFailed".into())
}

/// Return safe relative paths only. An index cannot redirect configuration
/// loading to another origin, a local file, or a parent directory.
pub(crate) fn proxy_documents(index: &str) -> Result<Vec<String>, String> {
    proxy_paths(&parse(index)?)
}

fn proxy_paths(index: &ProxyIndex) -> Result<Vec<String>, String> {
    let mut ids = std::collections::HashSet::new();
    let mut paths = std::collections::HashSet::new();
    if index.schema_version != 1 || index.proxy_sources.len() > 32 {
        return Err("proxy.validationFailed".into());
    }
    index
        .proxy_sources
        .iter()
        .map(|source| {
            let path = &source.url;
            if !validation::valid_id(&source.id)
                || !ids.insert(&source.id)
                || !path.starts_with("proxies/")
                || !path.ends_with(".toml")
                || path
                    .chars()
                    .any(|c| c.is_control() || matches!(c, ':' | '\\' | '?' | '#' | '%'))
                || path
                    .split('/')
                    .any(|part| part.is_empty() || matches!(part, "." | ".."))
                || !paths.insert(path.clone())
            {
                return Err("proxy.validationFailed".into());
            }
            Ok(source.url.clone())
        })
        .collect()
}

/// Optional policy for the legacy wire format, in the same resource archive.
/// Keeping it out of network-plans.toml lets older clients read the package.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseApiDocument {
    api: ReleaseApiDefaults,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseApiDefaults {
    release_perpage: u32,
    max_parallelism: u32,
}

impl NetworkPolicy {
    /// Both local embedding and remote refresh use this same closure parser.
    /// The caller must fetch all declared documents before invoking it.
    #[cfg(test)]
    pub(crate) fn parse(
        index: &str,
        documents: &BTreeMap<String, String>,
        plans: &str,
    ) -> Result<Self, String> {
        Self::parse_with_release_api(index, documents, plans, None)
    }

    fn parse_with_release_api(
        index: &str,
        documents: &BTreeMap<String, String>,
        plans: &str,
        release_api: Option<&str>,
    ) -> Result<Self, String> {
        let release_api = release_api.map(parse::<ReleaseApiDocument>).transpose()?;
        let index: ProxyIndex = parse(index)?;
        let paths = proxy_paths(&index)?;
        if paths.len() != documents.len() {
            return Err("proxy.validationFailed".into());
        }
        let mut snapshot = Self {
            cloudflare_preferred_ip: index
                .cloudflare_preferred_ip
                .map(validation::cloudflare_preference)
                .transpose()?,
            ..Self::default()
        };
        for path in paths {
            let document: ProxyDocument =
                parse(documents.get(&path).ok_or("proxy.validationFailed")?)?;
            if document.schema_version != 1 || document.proxies.len() > 128 {
                return Err("proxy.validationFailed".into());
            }
            for mut proxy in document.proxies {
                validation::proxy(&proxy)?;
                proxy.regions = proxy
                    .regions
                    .iter()
                    .map(|region| crate::config::normalize_repository_region(Some(region)))
                    .collect();
                proxy.regions.sort();
                proxy.regions.dedup();
                snapshot.proxy_order.push(proxy.id.clone());
                if snapshot.proxies.insert(proxy.id.clone(), proxy).is_some() {
                    return Err("proxy.validationFailed".into());
                }
                if snapshot.proxies.len() > 128 {
                    return Err("proxy.validationFailed".into());
                }
            }
        }
        let plans: PlanDocument = parse(plans)?;
        if plans.schema_version != 1 || plans.request_plans.len() > 128 {
            return Err("proxy.validationFailed".into());
        }
        for mut plan in plans.request_plans {
            if let Some(defaults) = &release_api
                && plan.api.release_perpage.is_none()
            {
                plan.api.release_perpage = Some(defaults.api.release_perpage);
                if plan.api.max_parallelism == 1 {
                    plan.api.max_parallelism = defaults.api.max_parallelism;
                }
            }
            validation::plan(&snapshot, &plan)?;
            if snapshot.plans.insert(plan.id.clone(), plan).is_some() {
                return Err("proxy.validationFailed".into());
            }
        }
        // Aliases preserve saved references without retaining duplicate plans.
        let mut names = std::collections::HashSet::new();
        for plan in snapshot.plans.values() {
            for id in std::iter::once(&plan.id).chain(&plan.aliases) {
                if !names.insert(id) {
                    return Err("proxy.validationFailed".into());
                }
            }
        }
        for default in plans.default_plans {
            if snapshot.defaults.iter().any(|item| {
                item.provider == default.provider
                    && item.kinds.iter().any(|kind| default.kinds.contains(kind))
            }) {
                return Err("proxy.validationFailed".into());
            }
            for id in [&default.mainland, &default.international] {
                if !default.kinds.iter().all(|kind| {
                    snapshot
                        .plan(id, &default.provider)
                        .is_ok_and(|plan| plan.kinds.contains(kind))
                }) {
                    return Err("proxy.validationFailed".into());
                }
            }
            snapshot.defaults.push(default);
        }
        Ok(snapshot)
    }

    pub(crate) fn resolve(
        &self,
        provider: &Provider,
        kind: RepositoryKind,
        region: &str,
        selection: &NetworkPlanSelection,
    ) -> Result<RequestPlan, String> {
        let international =
            crate::config::region_matches(Some(crate::config::REGION_INTERNATIONAL), region);
        let reference = if international {
            &selection.international
        } else {
            &selection.mainland
        };
        let patch: PlanOverride = reference
            .as_ref()
            .map(PlanReference::override_value)
            .unwrap_or_default();
        let id = if let Some(id) = &patch.id {
            id.as_str()
        } else {
            let default = self
                .defaults
                .iter()
                .find(|item| &item.provider == provider && item.kinds.contains(&kind))
                .ok_or("proxy.validationFailed")?;
            if international {
                &default.international
            } else {
                &default.mainland
            }
        };
        let mut plan = self.plan(id, provider)?.clone();
        if !plan.kinds.contains(&kind) {
            return Err("proxy.validationFailed".into());
        }
        plan.api.apply(self, patch.api.as_ref());
        // Keep WebAPI first when this client reads an older public plan without the step.
        if plan.id == "gitcode-public"
            && plan.provider == Provider::Gitcode
            && plan.access == Access::Public
            && patch.api.as_ref().is_none_or(|api| api.route.is_none())
            && plan.api.route.contains(&Step::Official)
            && !plan.api.route.contains(&Step::WebApi)
            && plan.api.route.len() < MAX_ROUTE_STEPS
        {
            plan.api.route.insert(0, Step::WebApi);
        }
        plan.release.apply(self, patch.release.as_ref());
        plan.raw.apply(self, patch.raw.as_ref());
        validation::plan(self, &plan)?;
        Ok(plan)
    }

    pub(crate) fn validate_selection(
        &self,
        provider: &Provider,
        kind: RepositoryKind,
        selection: &NetworkPlanSelection,
    ) -> Result<(), String> {
        for region in [
            crate::config::REGION_CHINESE_MAINLAND,
            crate::config::REGION_INTERNATIONAL,
        ] {
            self.resolve(provider, kind, region, selection)?;
        }
        Ok(())
    }

    pub(crate) fn shared() -> Result<&'static Self, String> {
        static POLICY: std::sync::OnceLock<Result<NetworkPolicy, String>> =
            std::sync::OnceLock::new();
        POLICY
            .get_or_init(Self::bundled)
            .as_ref()
            .map_err(Clone::clone)
    }

    pub(crate) fn plan(&self, id: &str, provider: &Provider) -> Result<&RequestPlan, String> {
        let lookup = |id: &str| {
            self.plans.get(id).or_else(|| {
                self.plans
                    .values()
                    .find(|plan| plan.aliases.iter().any(|alias| alias == id))
            })
        };
        lookup(id)
            .or_else(|| {
                // Saved source references and older source packages can outlive a rename.
                if provider != &Provider::Github {
                    return None;
                }
                self.plans.get(match id {
                    "github-mainland" | "github-mainland-mod" | "github-mainland-map" => {
                        "github-cn"
                    }
                    "github-public" | "github-public-mod" | "github-public-map" => "github-global",
                    "github-cn" | "github-cn-mod" | "github-cn-map" => "github-mainland",
                    "qingyuqingxue-map-proxy-only" => "qingyuqingxue-map-private-cn",
                    "github-global" | "github-global-mod" | "github-global-map" => "github-public",
                    _ => return None,
                })
            })
            .filter(|plan| &plan.provider == provider)
            .ok_or_else(|| "proxy.validationFailed".into())
    }

    pub(crate) fn bundled() -> Result<Self, String> {
        let index = crate::repository_sources::SourceLocation::parse("proxies.toml")
            .map_err(|_| "proxy.validationFailed")?;
        let text = index.bundled_text().map_err(|_| "proxy.validationFailed")?;
        let mut documents = BTreeMap::new();
        for path in proxy_documents(text)? {
            let location = crate::repository_sources::SourceLocation::parse(&path)
                .map_err(|_| "proxy.validationFailed")?;
            documents.insert(
                path,
                location
                    .bundled_text()
                    .map_err(|_| "proxy.validationFailed")?
                    .into(),
            );
        }
        let plans = crate::repository_sources::SourceLocation::parse("network-plans.toml")
            .map_err(|_| "proxy.validationFailed")?;
        let package = crate::repository_sources::SourcePackage::bundled();
        Self::parse_with_release_api(
            text,
            &documents,
            plans.bundled_text().map_err(|_| "proxy.validationFailed")?,
            package.release_api_config(),
        )
    }

    /// Transitional projection for existing consumers. It only selects proxy
    /// groups; API credential grants and source-specific routes are not implied
    /// by this view. The typed closure is validated before any group is exposed.
    pub(crate) fn bundled_proxy_groups(&self) -> Result<crate::models::GitHubProxyConfig, String> {
        let entries = |provider: &Provider,
                       region: &str,
                       intent: Intent|
         -> Result<Vec<GitHubProxy>, String> {
            self.resolve(
                provider,
                RepositoryKind::Mod,
                region,
                &NetworkPlanSelection::default(),
            )?
            .route(intent)?
            .route
            .iter()
            .filter_map(|step| match step {
                Step::Proxy { id } => Some(
                    self.proxies
                        .get(id)
                        .map(Proxy::legacy_entry)
                        .ok_or_else(|| "proxy.validationFailed".to_string()),
                ),
                _ => None,
            })
            .collect()
        };
        Ok(crate::models::GitHubProxyConfig {
            release_proxies: entries(&Provider::Github, "cn", Intent::Release)?,
            raw_proxies: entries(&Provider::Github, "cn", Intent::Raw)?,
            github_api_proxies: entries(&Provider::Github, "global", Intent::Api)?,
            gitee_api_proxies: entries(&Provider::Gitee, "global", Intent::Api)?,
            gitcode_api_proxies: entries(&Provider::Gitcode, "global", Intent::Api)?,
            avatar_proxies: self
                .proxy_order
                .iter()
                .filter_map(|id| self.proxies.get(id))
                .filter(|proxy| {
                    proxy.provider == Provider::Github
                        && proxy.intent == Intent::Avatar
                        && proxy.access == Access::Public
                })
                .map(Proxy::legacy_entry)
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests;
