use crate::app_update::UpdateTarget;
use crate::app_update::channels::{
    INSTALLER_GITCODE_OWNER, INSTALLER_GITCODE_REPO, INSTALLER_GITEE_OWNER, INSTALLER_GITEE_REPO,
    INSTALLER_GITHUB_OWNER, INSTALLER_GITHUB_REPO,
};
use crate::models::Provider;
use semver::Version;
use serde::Deserialize;
use serde_json::Value;
use url::Url;

#[derive(Deserialize)]
struct ManifestPackage {
    url: Option<Url>,
    signature: Option<String>,
}

pub(in crate::app_update) struct Package {
    pub(in crate::app_update) url: Option<Url>,
    pub(super) signature: String,
    pub(super) name: String,
    pub(super) provider: Provider,
}

pub(super) fn select(
    document: &Value,
    target: UpdateTarget,
    version: &Version,
    proxy: Option<&str>,
) -> Result<Option<Package>, String> {
    let Some(platforms) = document.get("platforms") else {
        if document.get("url").is_some() || document.get("signature").is_some() {
            return Err("update.manifestInvalid".into());
        }
        return Ok(None);
    };
    let platforms = platforms.as_object().ok_or("update.manifestInvalid")?;
    let Some(entry) = platforms.get(&target.manifest_key()) else {
        return Ok(None);
    };
    let ManifestPackage { url, signature } =
        ManifestPackage::deserialize(entry).map_err(|_| "update.manifestInvalid".to_string())?;
    let Some(url) = url else {
        return Ok(None);
    };
    Ok(Some(validate(
        url,
        signature.as_deref(),
        target,
        version,
        proxy,
    )?))
}

pub(in crate::app_update) fn validate(
    mut url: Url,
    signature: Option<&str>,
    target: UpdateTarget,
    version: &Version,
    proxy: Option<&str>,
) -> Result<Package, String> {
    let mismatch = "update.manifestPlatformMismatch";
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(mismatch.into());
    }
    // Validate the same official GitHub asset whether the CDN rewrote it or not.
    if proxy.is_some_and(|host| url.host_str() == Some(host)) {
        url.set_host(Some("github.com")).map_err(|_| mismatch)?;
    }
    let reference = crate::providers::release_asset_reference(&url).ok_or(mismatch)?;
    let (host, owner, repositories): (_, _, &[&str]) = match reference.provider {
        Provider::Github => (
            "github.com",
            INSTALLER_GITHUB_OWNER,
            &[INSTALLER_GITHUB_REPO],
        ),
        Provider::Gitee => ("gitee.com", INSTALLER_GITEE_OWNER, &[INSTALLER_GITEE_REPO]),
        Provider::Gitcode => (
            "gitcode.com",
            INSTALLER_GITCODE_OWNER,
            &[INSTALLER_GITCODE_REPO, "Overcooked-2-MOD-Manager"],
        ),
    };
    if url.host_str() != Some(host)
        || (proxy.is_some() && reference.provider != Provider::Github)
        || reference.username != owner
        || !repositories.contains(&reference.repository.as_str())
        || !url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .is_some_and(|segment| segment == reference.asset)
        || reference.tag != format!("v{version}")
        || url.path()
            != format!(
                "/{owner}/{}/releases/download/{}/{}",
                reference.repository, reference.tag, reference.asset
            )
        || !target.matches_name(reference.asset.as_str(), version)
    {
        return Err(mismatch.into());
    }
    if let Some(host) = proxy {
        url.set_host(Some(host)).map_err(|_| mismatch)?;
    }
    let signature = signature.unwrap_or_default().trim();
    Ok(Package {
        url: (!signature.is_empty()).then_some(url),
        signature: signature.to_owned(),
        name: reference.asset,
        provider: reference.provider,
    })
}
