use super::error::ReleaseError;
use reqwest::Client;
use std::time::Duration;

pub(crate) fn api_client_builder(timeout: Duration) -> reqwest::ClientBuilder {
    crate::dns::client_builder()
        .timeout(timeout)
        .connect_timeout(timeout)
        .referer(false)
}

pub fn build_client(timeout: Duration) -> Result<Client, ReleaseError> {
    api_client_builder(timeout).build().map_err(|e| {
        log::error!(
            "构建 Release API 客户端失败: requested_timeout_seconds={} error_kind=client_build",
            timeout.as_secs()
        );
        ReleaseError::Http(e.to_string())
    })
}

/// No total timeout: a file may keep transferring while bytes are arriving.
pub(crate) fn download_client_builder(first_byte_timeout: Duration) -> reqwest::ClientBuilder {
    crate::dns::client_builder()
        .connect_timeout(first_byte_timeout)
        .read_timeout(Duration::from_secs(120))
        .referer(false)
}

pub fn build_download_client(first_byte_timeout: Duration) -> Result<Client, ReleaseError> {
    download_client_builder(first_byte_timeout)
        .build()
        .map_err(|e| {
            log::error!(
                "构建 Release 下载客户端失败: requested_timeout_seconds={} error_kind=client_build",
                first_byte_timeout.as_secs()
            );
            ReleaseError::Http(e.to_string())
        })
}

#[cfg(test)]
mod tests;
