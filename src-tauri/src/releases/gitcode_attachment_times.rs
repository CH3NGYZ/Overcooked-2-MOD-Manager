//! The public v5 Release list omits attachment creation time. GitCode's
//! website exposes it in its paginated Release list; use only that metadata.

use crate::archive::normalize_sha256;
use crate::models::{ReleaseAsset, ReleaseInfo};
use crate::releases::RepositoryRequest;
use reqwest::{Client, redirect::Policy};
use serde::Deserialize;
use std::{collections::HashMap, sync::OnceLock, time::Duration};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(6);
const PAGE_LIMIT: u32 = 10;
const PROJECTS_URL: &str = "https://web-api.gitcode.com/api/v2/projects";

#[derive(Deserialize)]
struct Project {
    id: u64,
    path_with_namespace: String,
}

#[derive(Deserialize)]
struct Page {
    page_num: u32,
    page_count: u32,
    content: Vec<WebRelease>,
}

#[derive(Deserialize)]
struct WebRelease {
    tag_name: String,
    assets: WebAssets,
}

#[derive(Deserialize)]
struct WebAssets {
    #[serde(default)]
    links: Vec<Attachment>,
}

#[derive(Deserialize)]
struct Attachment {
    name: String,
    url: String,
    external: Option<bool>,
    created_at: Option<String>,
    sha256: Option<String>,
}

fn needs_time(asset: &ReleaseAsset) -> bool {
    !asset.created_at.as_deref().is_some_and(valid_time)
}

fn valid_time(value: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(value).is_ok()
}

// The v5 API can return atomgit.com while the web list uses gitcode.com.
// Compare the rest of the URL unchanged and only normalize known Release hosts.
fn same_download_url(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    let (Ok(mut left), Ok(mut right)) = (Url::parse(left), Url::parse(right)) else {
        return false;
    };
    for url in [&mut left, &mut right] {
        if url.scheme() != "https"
            || !crate::releases::release_asset_reference(url)
                .is_some_and(|reference| reference.provider == crate::models::Provider::Gitcode)
            || url.set_host(Some("gitcode.com")).is_err()
        {
            return false;
        }
    }
    left == right
}

fn matches_asset(link: &Attachment, asset: &ReleaseAsset) -> bool {
    link.external == Some(false)
        && link.name == asset.name
        && same_download_url(&link.url, &asset.download_url)
        && match asset.digest.as_deref().and_then(normalize_sha256) {
            Some(digest) => link
                .sha256
                .as_deref()
                .and_then(normalize_sha256)
                .is_some_and(|value| value.eq_ignore_ascii_case(digest)),
            None => true,
        }
}

async fn read_metadata<T: serde::de::DeserializeOwned>(client: &Client, url: Url) -> Option<T> {
    client
        .get(url)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()
}

pub(super) async fn enrich(repo: &RepositoryRequest, releases: &mut [ReleaseInfo]) {
    let mut by_tag: HashMap<_, _> = releases
        .iter_mut()
        .filter(|release| release.assets.iter().any(needs_time))
        .map(|release| (release.tag_name.as_str(), &mut release.assets))
        .collect();
    if by_tag.is_empty() {
        return;
    }
    // Fixed host, anonymous and no redirect: never forward repository credentials.
    static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
    let Some(client) = CLIENT.get_or_init(|| {
        Client::builder()
            .redirect(Policy::none())
            .referer(false)
            .user_agent(crate::http_user_agent::app_user_agent())
            .timeout(TIMEOUT)
            .build()
            .ok()
    }) else {
        return;
    };
    let _ = tokio::time::timeout(TIMEOUT, async {
        let coordinate = format!("{}/{}", repo.username, repo.repository);
        let mut project_url = Url::parse(PROJECTS_URL).expect("valid GitCode projects URL");
        project_url
            .path_segments_mut()
            .expect("hierarchical GitCode URL")
            .push(&coordinate);
        let Some(project) = read_metadata::<Project>(client, project_url).await else {
            return;
        };
        if project.id == 0
            || !project
                .path_with_namespace
                .eq_ignore_ascii_case(&coordinate)
        {
            return;
        }

        for number in 1..=PAGE_LIMIT {
            let url = Url::parse(&format!(
                "{PROJECTS_URL}/{}/releases?page={number}&per_page=100",
                project.id
            ))
            .expect("valid GitCode releases URL");
            let Some(page) = read_metadata::<Page>(client, url).await else {
                break;
            };
            if page.page_num != number || page.content.is_empty() {
                break;
            }
            for web in page.content {
                let Some(assets) = by_tag.remove(web.tag_name.as_str()) else {
                    continue;
                };
                for asset in assets.iter_mut().filter(|asset| needs_time(asset)) {
                    let mut matches = web
                        .assets
                        .links
                        .iter()
                        .filter(|link| matches_asset(link, asset));
                    let Some(link) = matches.next() else {
                        continue;
                    };
                    if matches.next().is_none() {
                        asset.created_at = link
                            .created_at
                            .as_deref()
                            .filter(|value| valid_time(value))
                            .map(str::to_owned);
                    }
                }
            }
            if by_tag.is_empty() || number >= page.page_count {
                break;
            }
        }
    })
    .await;
}
