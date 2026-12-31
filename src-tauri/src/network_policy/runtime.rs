use super::*;
use crate::repository_sources::{SourceLocation, load_text_document};
use std::sync::Arc;

#[cfg(test)]
mod tests;

tokio::task_local! { static ACTIVE: Arc<NetworkPolicy>; }

impl NetworkPolicy {
    pub(crate) fn canonical_proxy_id(&self, id: &str) -> Option<&str> {
        if let Some(proxy) = self.proxies.get(id) {
            return Some(proxy.id.as_str());
        }
        let merged_public_proxy = match id {
            "gh-api-public-eo"
            | "ghapi-public-eo"
            | "oc2ghapi-eo"
            | "oc2ghapi-edgeone"
            | "gh-api-public-cf"
            | "ghapi-public-cf"
            | "oc2ghapi-cf"
            | "oc2ghapi-cloudflare" => "gh-api-public-eo-cf",
            "gt-api-public-eo"
            | "gtapi-public-eo"
            | "oc2gtapi-eo"
            | "oc2gtapi-edgeone"
            | "gt-api-public-cf"
            | "gtapi-public-cf"
            | "oc2gtapi-cf"
            | "oc2gtapi-cloudflare" => "gt-api-public-eo-cf",
            "gc-api-public-eo"
            | "gcapi-public-eo"
            | "oc2gcapi-eo"
            | "oc2gcapi-edgeone"
            | "gc-api-public-cf"
            | "gcapi-public-cf"
            | "oc2gcapi-cf"
            | "oc2gcapi-cloudflare" => "gc-api-public-eo-cf",
            "gh-release-public-eo"
            | "gh-release-public-cf"
            | "oc2gh-release-public-eo"
            | "oc2gh-release-public-edgeone"
            | "oc2gh-release-public-cf"
            | "oc2gh-release-public-cloudflare" => "gh-release-public-eo-cf",
            "gh-raw-public-eo"
            | "gh-raw-public-cf"
            | "oc2gh-raw-eo"
            | "oc2gh-raw-edgeone"
            | "oc2gh-raw-cf"
            | "oc2gh-raw-cloudflare" => "gh-raw-public-eo-cf",
            _ => return None,
        };
        if let Some(proxy) = self.proxies.get(merged_public_proxy) {
            return Some(proxy.id.as_str());
        }
        // Existing source and proxy selections can reference either registry generation.
        let public_api_alternate = match id {
            "ghapi-public-eo" => Some("gh-api-public-eo"),
            "gtapi-public-eo" => Some("gt-api-public-eo"),
            "gcapi-public-eo" => Some("gc-api-public-eo"),
            "gh-api-public-eo" => Some("ghapi-public-eo"),
            "gt-api-public-eo" => Some("gtapi-public-eo"),
            "gc-api-public-eo" => Some("gcapi-public-eo"),
            _ => None,
        };
        if let Some(alternate) = public_api_alternate {
            return self.proxies.get(alternate).map(|proxy| proxy.id.as_str());
        }
        let (prefix, suffix) = id.rsplit_once('-')?;
        if !matches!(
            prefix,
            "oc2ghapi"
                | "oc2gtapi"
                | "oc2gcapi"
                | "oc2gh-release"
                | "oc2gh-release-public"
                | "oc2gh-raw"
        ) {
            return None;
        }
        let alternate = match suffix {
            "edgeone" => "eo",
            "eo" => "edgeone",
            "cloudflare" => "cf",
            "cf" => "cloudflare",
            _ => return None,
        };
        self.proxies
            .get(&format!("{prefix}-{alternate}"))
            .map(|proxy| proxy.id.as_str())
    }

    pub(crate) fn active() -> Result<Arc<Self>, String> {
        ACTIVE
            .try_with(Arc::clone)
            .or_else(|_| Self::shared().map(|policy| Arc::new(policy.clone())))
    }

    pub(crate) fn with_snapshot<T>(policy: Arc<Self>, work: impl FnOnce() -> T) -> T {
        ACTIVE.sync_scope(policy, work)
    }

    // Box before returning a future: an async fn would still capture the full
    // work in its initial state and propagate it through Tauri's release IPC.
    pub(crate) fn in_snapshot<T>(
        policy: Arc<Self>,
        work: impl std::future::Future<Output = T>,
    ) -> impl std::future::Future<Output = T> {
        ACTIVE.scope(policy, Box::pin(work))
    }

    pub(crate) async fn refresh_from(
        base: &SourceLocation,
        region: &str,
        network: &crate::models::NetworkConfig,
    ) -> Result<Self, String> {
        async fn read(
            base: &SourceLocation,
            path: &str,
            region: &str,
            network: &crate::models::NetworkConfig,
        ) -> Result<String, String> {
            let location =
                SourceLocation::resolve(path, Some(base)).map_err(|_| "proxy.validationFailed")?;
            if crate::repository_sources::package_document_path(&location).is_none()
                && let SourceLocation::Remote(url) = &location
            {
                if let Some(provider) =
                    crate::download::planning::provider_for_remote_url(url.as_str())
                {
                    let plan = crate::download::planning::plan_source_document(
                        &provider,
                        RepositoryKind::Mod,
                        &Default::default(),
                        region,
                        url.as_str(),
                        true,
                    )?;
                    return crate::repository_sources::load_verified_text_document(
                        &location,
                        plan,
                        &Default::default(),
                        network,
                        |text, _| {
                            let _: toml::Value = toml::from_str(text).map_err(|_| {
                                crate::config::ConfigError::Invalid("proxy.validationFailed".into())
                            })?;
                            Ok(text.to_owned())
                        },
                    )
                    .await
                    .map_err(|_| "proxy.validationFailed".into());
                }
            }
            load_text_document(&location, network, |text, _| Ok(text.to_owned()))
                .await
                .map_err(|_| "proxy.validationFailed".into())
        }
        let index = read(base, "proxies.toml", region, network).await?;
        let mut documents = BTreeMap::new();
        for path in proxy_documents(&index)? {
            documents.insert(path.clone(), read(base, &path, region, network).await?);
        }
        let plans = read(base, "network-plans.toml", region, network).await?;
        let package = crate::repository_sources::SourcePackage::active();
        Self::parse_with_release_api(
            &index,
            &documents,
            &plans,
            package
                .as_deref()
                .and_then(crate::repository_sources::SourcePackage::release_api_config),
        )
    }
}
