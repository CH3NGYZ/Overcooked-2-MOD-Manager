//! Anonymous GitCode website Release lists, adapted to the existing Release projection.
use super::error::ReleaseError;
use super::projection::parse_release_json;
use super::transport::{RepositoryApiTarget, fetch_api_with_retries};
use crate::archive::normalize_sha256;
use crate::models::{Provider, ReleaseInfo};
use crate::providers::{release_asset_reference, repository_coordinates, repository_file_name};
use crate::releases::RepositoryRequest;
use reqwest::{Client, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;

const PROJECTS_URL: &str = "https://web-api.gitcode.com/api/v2/projects";

pub(super) struct GitcodeWebApi {
    projects: Url,
    client: Client,
}

impl GitcodeWebApi {
    pub(super) fn new() -> Option<Self> {
        Some(Self {
            projects: Url::parse(PROJECTS_URL).expect("fixed GitCode projects URL"),
            client: crate::dns::client_builder()
                .redirect(Policy::none())
                .referer(false)
                .timeout(Duration::from_secs(6))
                .build()
                .ok()?,
        })
    }

    pub(super) async fn release_page(
        &self,
        repo: &RepositoryRequest,
        number: u32,
        size: u32,
        cache_seconds: u32,
    ) -> Result<(Vec<ReleaseInfo>, usize, i64), ReleaseError> {
        let (owner, repository) = repository_coordinates(&repo.username, &repo.repository)?;
        let mut endpoint = self.projects.clone();
        endpoint
            .path_segments_mut()
            .expect("hierarchical GitCode projects URL")
            .push(&format!("{owner}/{repository}"))
            .push("releases");
        endpoint
            .query_pairs_mut()
            .append_pair("page", &number.to_string())
            .append_pair("per_page", &size.to_string());
        let target = RepositoryApiTarget::gitcode_web(endpoint.as_str())
            .with_kind(repo.kind)
            .with_cache_seconds(cache_seconds)
            .with_listing_page(size);
        let ((releases, count), expires_at) =
            fetch_api_with_retries(&self.client, target, |value| {
                let page = serde_json::from_value::<Page>(value).map_err(|_| invalid())?;
                page.validate(number, size)?;
                let count = page.content.len();
                let entries = page
                    .content
                    .into_iter()
                    .map(|release| release.into_release_json(&owner, &repository))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((
                    parse_release_json(&Value::Array(entries), &Provider::Gitcode)?,
                    count,
                ))
            })
            .await?;
        Ok((releases, count, expires_at))
    }

    #[cfg(test)]
    pub(super) fn for_test(projects: &str, client: Client) -> Self {
        Self {
            projects: Url::parse(projects).unwrap(),
            client,
        }
    }
}

#[derive(Deserialize)]
struct Page {
    page_num: u32,
    page_size: u32,
    total: u32,
    page_count: u32,
    content: Vec<WebRelease>,
}

impl Page {
    fn validate(&self, number: u32, size: u32) -> Result<(), ReleaseError> {
        let offset = (u64::from(number) - 1) * u64::from(size);
        let count = u64::from(self.total)
            .saturating_sub(offset)
            .min(u64::from(size));
        if self.page_num != number
            || self.page_size != size
            || (self.page_count != self.total.div_ceil(size)
                && !(self.total == 0 && self.page_count == 1))
            || self.content.len() != count as usize
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct WebRelease {
    id: Option<u64>,
    tag_name: String,
    name: String,
    description: String,
    release_status: u8,
    #[serde(default)]
    draft: bool,
    created_at: String,
    published_at: Option<String>,
    assets: WebAssets,
}

impl WebRelease {
    fn into_release_json(self, owner: &str, repo: &str) -> Result<Value, ReleaseError> {
        if self.tag_name.trim().is_empty() || self.draft || !valid_time(&self.created_at) {
            return Err(invalid());
        }
        // Compared by exact tag against v5's none/pre/latest and raw prerelease fields.
        let prerelease = match self.release_status {
            0 | 2 => false,
            1 => true,
            _ => return Err(invalid()),
        };
        let assets = self
            .assets
            .links
            .into_iter()
            .filter(|link| !link.external)
            .map(|link| link.into_asset_json(owner, repo, &self.tag_name))
            .collect::<Result<Vec<_>, _>>()?;
        let mut release = json!({
            "id": self.id,
            "tag_name": self.tag_name,
            "name": self.name,
            "body": self.description,
            "created_at": self.created_at,
            "prerelease": prerelease,
            "assets": assets,
        });
        if let Some(published) = self.published_at.filter(|value| valid_time(value)) {
            release["published_at"] = Value::String(published);
        }
        Ok(release)
    }
}

#[derive(Deserialize)]
struct WebAssets {
    links: Vec<Attachment>,
}

#[derive(Deserialize)]
struct Attachment {
    name: String,
    url: String,
    external: bool,
    attachment_id: Option<String>,
    #[serde(rename = "size")]
    rounded_kib: Option<u64>,
    size_bytes: Option<u64>,
    created_at: Option<String>,
    sha256: Value,
}

impl Attachment {
    fn into_asset_json(self, owner: &str, repo: &str, tag: &str) -> Result<Value, ReleaseError> {
        let url = Url::parse(&self.url).map_err(|_| invalid())?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path().contains("//")
            || url.path().ends_with('/')
        {
            return Err(invalid());
        }
        let reference = release_asset_reference(&url).ok_or_else(invalid)?;
        if reference.provider != Provider::Gitcode
            || !repository_file_name(&reference.username)?.eq_ignore_ascii_case(owner)
            || !repository_file_name(&reference.repository)?.eq_ignore_ascii_case(repo)
            || repository_file_name(&reference.tag)? != tag
            || reference.asset.contains('/')
            || repository_file_name(&reference.asset)? != self.name
        {
            return Err(invalid());
        }
        let digest = if self.sha256.is_null()
            && self.attachment_id.is_none()
            && self.rounded_kib.is_none()
            && self.size_bytes.is_none()
            && self.created_at.is_none()
        {
            // Legacy links with no upload record also have no digest in v5.
            None
        } else {
            Some(
                self.sha256
                    .as_str()
                    .and_then(normalize_sha256)
                    .ok_or_else(invalid)?,
            )
        };
        Ok(json!({
            "name": self.name,
            "browser_download_url": self.url,
            // Web `size` is rounded KiB. Unknown exact byte counts must remain unknown.
            "size": self.size_bytes,
            "sha256": digest,
            "created_at": self.created_at.filter(|value| valid_time(value)),
        }))
    }
}

fn valid_time(value: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(value).is_ok()
}

fn invalid() -> ReleaseError {
    ReleaseError::Json("source.releaseResponseInvalid".into())
}

#[cfg(test)]
mod tests;
