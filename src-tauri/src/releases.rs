//! Release 的坐标、版本、投影与请求各自拥有实现；MOD 和地图共用同一调用链。

mod assets;
mod client;
mod error;
pub(crate) use error::ReleaseError;
mod fetch;
mod gitcode_webapi;
pub(crate) mod pagination;
mod projection;
mod request;
pub(crate) use request::RepositoryRequest;
mod transport;
mod version;

pub(crate) use crate::providers::{
    release_asset_reference, repository_cache_key, repository_coordinates, repository_file_name,
    repository_file_url,
};
pub(crate) use assets::{select_cached_release, select_install_asset};
pub(crate) use client::{
    api_client_builder, build_client, build_download_client, download_client_builder,
};
pub(crate) use fetch::{
    cached_releases_with_expiry, cached_releases_with_pages, cached_releases_with_pages_limit,
    fetch_repository_default_branch,
};
#[cfg(test)]
pub(crate) use fetch::{fetch_releases, release_cache_key_for_test};
pub(crate) use projection::filter_channel;
pub(crate) use projection::project_mod_releases;
pub(crate) use projection::tag_times_from_releases;
pub(crate) use version::resolve_prerelease;
pub(crate) use version::{
    compare_release_versions, compare_version_segments, is_prerelease_version,
};

#[cfg(test)]
pub(crate) use assets::asset_matches;
#[cfg(test)]
pub(crate) use projection::parse_release_json;
#[cfg(test)]
pub(crate) use transport::fetch_release_api;
#[cfg(test)]
pub(crate) use version::parse_version;
#[cfg(test)]
mod test_support;
