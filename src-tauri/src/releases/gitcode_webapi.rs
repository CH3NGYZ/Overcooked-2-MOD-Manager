//! Anonymous GitCode website Release lists, adapted to the existing Release projection.
use super::error::ReleaseError;
use super::pagination::{PageObserver, RELEASE_PAGE_SIZE, listing_page_size};
use super::projection::parse_release_json;
use super::transport::{RepositoryApiTarget, fetch_api_with_retries};
use crate::archive::normalize_sha256;
use crate::models::{Provider, ReleaseInfo};
use crate::providers::{release_asset_reference, repository_coordinates, repository_file_name};
use crate::releases::RepositoryRequest;
use reqwest::{Client, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};
use url::Url;

const PROJECTS_URL: &str = "https://web-api.gitcode.com/api/v2/projects";
// shortcut: web API reads at most 10,000 releases; larger repositories fall back to v5.
const RELEASE_LIMIT: u32 = 10_000;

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

    #[cfg(test)]
    pub(super) async fn releases(
        &self,
        repo: &RepositoryRequest,
        cache_seconds: u32,
    ) -> Result<(Vec<ReleaseInfo>, i64), ReleaseError> {
        self.releases_with_pages(repo, cache_seconds, None).await
    }

    pub(super) async fn releases_with_pages(
        &self,
        repo: &RepositoryRequest,
        cache_seconds: u32,
        observer: PageObserver<'_>,
    ) -> Result<(Vec<ReleaseInfo>, i64), ReleaseError> {
        let kind = repo.kind;
        let (owner, repo) = repository_coordinates(&repo.username, &repo.repository)?;
        let page_size = listing_page_size(observer);
        let mut endpoint = self.projects.clone();
        endpoint
            .path_segments_mut()
            .expect("hierarchical GitCode projects URL")
            .push(&format!("{owner}/{repo}"))
            .push("releases");

        let mut previous = None;
        let mut releases = Vec::new();
        let mut tags = HashSet::new();
        let mut expires_at = i64::MAX;
        let page_limit = RELEASE_LIMIT / page_size;
        for number in 1..=page_limit {
            let mut url = endpoint.clone();
            url.query_pairs_mut()
                .append_pair("page", &number.to_string())
                .append_pair("per_page", &page_size.to_string());
            let target = RepositoryApiTarget::gitcode_web(url.as_str())
                .with_kind(kind)
                .with_cache_seconds(cache_seconds)
                .with_progressive_page(observer.map(|_| page_size));
            let ((pagination, page_tags, projected), page_expires_at) =
                fetch_api_with_retries(&self.client, target, |value| {
                    let page = serde_json::from_value::<Page>(value).map_err(|_| invalid())?;
                    let pagination = page.validate(number, previous, page_limit)?;
                    if observer.is_some() && page.page_size != page_size {
                        return Err(invalid());
                    }
                    let mut page_tags = HashSet::new();
                    let mut projected = Vec::with_capacity(page.content.len());
                    for release in page.content {
                        if tags.contains(&release.tag_name)
                            || !page_tags.insert(release.tag_name.clone())
                        {
                            return Err(invalid());
                        }
                        projected.push(release.into_release_json(&owner, &repo)?);
                    }
                    Ok((
                        pagination,
                        page_tags,
                        parse_release_json(&Value::Array(projected), &Provider::Gitcode)?,
                    ))
                })
                .await?;
            expires_at = expires_at.min(page_expires_at);
            tags.extend(page_tags);
            let has_items = !projected.is_empty();
            releases.extend(projected);
            if has_items && let Some(publish) = observer {
                publish(&releases);
            }
            if number >= pagination.2 {
                return Ok((releases, expires_at));
            }
            previous = Some(pagination);
        }
        Err(invalid())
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
    fn validate(
        &self,
        number: u32,
        previous: Option<(u32, u32, u32)>,
        page_limit: u32,
    ) -> Result<(u32, u32, u32), ReleaseError> {
        let shape = (self.total, self.page_size, self.page_count);
        if self.page_num != number
            || !(1..=RELEASE_PAGE_SIZE).contains(&self.page_size)
            || self.page_count > page_limit
            || previous.is_some_and(|first| first != shape)
        {
            return Err(invalid());
        }
        // A real empty project still reports the requested page and nonzero page size.
        let page_count = self.total.div_ceil(self.page_size);
        if self.total == 0 {
            if number != 1 || self.page_count > 1 || !self.content.is_empty() {
                return Err(invalid());
            }
        } else if self.page_count != page_count
            || number > page_count
            || self.content.len()
                != self
                    .page_size
                    .min(self.total - (number - 1) * self.page_size) as usize
        {
            return Err(invalid());
        }
        Ok(shape)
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
