use super::error::ReleaseError;
use reqwest::Client;
use std::time::Duration;

pub fn build_client(timeout: Duration) -> Result<Client, ReleaseError> {
    crate::dns::client_builder()
        .timeout(timeout)
        .connect_timeout(timeout)
        .referer(false)
        .build()
        .map_err(|e| {
            log::error!(
                "构建 Release API 客户端失败: requested_timeout_seconds={} error_kind=client_build",
                timeout.as_secs()
            );
            ReleaseError::Http(e.to_string())
        })
}

/// Builds a client for potentially large release assets. The total request
/// timeout is disabled so a download is allowed to run as long as data keeps
/// arriving. The read timeout still aborts a connection that has gone idle.
pub fn build_download_client(first_byte_timeout: Duration) -> Result<Client, ReleaseError> {
    crate::dns::client_builder()
        .connect_timeout(first_byte_timeout)
        .read_timeout(std::time::Duration::from_secs(120))
        .referer(false)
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
