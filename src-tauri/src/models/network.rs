use super::config::default_true;
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    Direct,
    AutoDirect,
    AutoProxy,
    Fixed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitHubProxy {
    pub id: String,
    pub name: String,
    pub template: String,
    #[serde(default)]
    pub regions: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub builtin: bool,
    /// Origin of this session snapshot: online manifest rather than bundled fallback.
    #[serde(default)]
    pub remote: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitHubProxyConfig {
    #[serde(default)]
    pub release_proxies: Vec<GitHubProxy>,
    #[serde(default)]
    pub raw_proxies: Vec<GitHubProxy>,
    #[serde(default)]
    pub github_api_proxies: Vec<GitHubProxy>,
    #[serde(default)]
    pub gitee_api_proxies: Vec<GitHubProxy>,
    #[serde(default)]
    pub gitcode_api_proxies: Vec<GitHubProxy>,
    /// 头像专用代理。
    ///
    /// 单独一组而不是复用 raw：实测 raw 组全部取不到 `github.com/{owner}.png`
    /// （模板都按 `{owner}/{repo}/{branch}/{path}` 设计），能取到头像的是
    /// 「纯 {url} 包装」型。随包定义位于 `proxies/proxies-avatar.toml`，
    /// 完整校验代理索引与请求计划闭包后投影到此组，随快照整份替换。
    /// 条目不持久化到用户配置。
    #[serde(default)]
    pub avatar_proxies: Vec<GitHubProxy>,
}

#[cfg(test)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitHubProxyManifest {
    #[serde(default = "default_proxy_manifest_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub release_proxies: Vec<GitHubProxy>,
    #[serde(default)]
    pub raw_proxies: Vec<GitHubProxy>,
    #[serde(default)]
    pub github_api_proxies: Vec<GitHubProxy>,
    #[serde(default)]
    pub gitee_api_proxies: Vec<GitHubProxy>,
    #[serde(default)]
    pub gitcode_api_proxies: Vec<GitHubProxy>,
    /// 头像代理（`[[avatar_proxies]]`），与另外四组同一套清单格式。
    #[serde(default)]
    pub avatar_proxies: Vec<GitHubProxy>,
}

#[cfg(test)]
fn default_proxy_manifest_version() -> u32 {
    1
}

impl Default for ProxyMode {
    fn default() -> Self {
        Self::AutoDirect
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkConfig {
    /// Kept for old configuration files; requests use the explicit settings below.
    pub timeout_seconds: u64,
    pub download_threads: u32,
    pub max_retry_count: u32,
    #[serde(default = "default_api_timeout_seconds")]
    pub api_timeout_seconds: u64,
    #[serde(default = "default_first_byte_timeout_seconds")]
    pub first_byte_timeout_seconds: u64,
    /// Whether manager-owned business HTTP requests use `proxy_url`.
    #[serde(default)]
    pub proxy_enabled: bool,
    /// HTTP proxy address. A missing scheme is interpreted as `http://`.
    #[serde(default)]
    pub proxy_url: String,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            timeout_seconds: 10,
            download_threads: 32,
            max_retry_count: 3,
            api_timeout_seconds: default_api_timeout_seconds(),
            first_byte_timeout_seconds: default_first_byte_timeout_seconds(),
            proxy_enabled: false,
            proxy_url: String::new(),
        }
    }
}

// Built from the same defaults used by the settings UI and tutorial.
include!(concat!(env!("OUT_DIR"), "/download_defaults.rs"));

const fn default_api_timeout_seconds() -> u64 {
    API_TIMEOUT_SECONDS
}
const fn default_first_byte_timeout_seconds() -> u64 {
    FIRST_BYTE_TIMEOUT_SECONDS
}

impl NetworkConfig {
    /// Used by persisted config, settings patches and runtime snapshots alike.
    pub(crate) fn normalize(&mut self) -> bool {
        let previous = self.clone();
        self.api_timeout_seconds = self.api_timeout().as_secs();
        self.first_byte_timeout_seconds = self.first_byte_timeout().as_secs();
        let proxy = parse_proxy_address(&self.proxy_url).ok().flatten();
        self.proxy_enabled &= proxy.is_some();
        self.proxy_url = stored_proxy_address(proxy.as_ref());
        *self != previous
    }

    pub(crate) fn apply_proxy_patch(
        &mut self,
        enabled: Option<bool>,
        address: Option<String>,
    ) -> Result<(), &'static str> {
        if enabled.is_none() && address.is_none() {
            return Ok(());
        }
        let enabled = enabled.unwrap_or(self.proxy_enabled);
        let proxy = parse_proxy_address(address.as_deref().unwrap_or(&self.proxy_url))?;
        if enabled && proxy.is_none() {
            return Err("proxy.invalidAddress");
        }
        self.proxy_enabled = enabled;
        self.proxy_url = stored_proxy_address(proxy.as_ref());
        Ok(())
    }

    pub(crate) fn configured_proxy_url(&self) -> Option<Url> {
        if !self.proxy_enabled {
            return None;
        }
        parse_proxy_address(&self.proxy_url).ok().flatten()
    }

    pub(crate) fn api_timeout(&self) -> std::time::Duration {
        request_timeout(self.api_timeout_seconds)
    }

    pub(crate) fn first_byte_timeout(&self) -> std::time::Duration {
        request_timeout(self.first_byte_timeout_seconds)
    }
}

fn parse_proxy_address(address: &str) -> Result<Option<Url>, &'static str> {
    const INVALID: &str = "proxy.invalidAddress";
    let address = address.trim();
    if address.is_empty() {
        return Ok(None);
    }
    let authority = match address.split_once("://") {
        Some((scheme, authority)) if scheme.eq_ignore_ascii_case("http") => authority,
        Some(_) => return Err(INVALID),
        None => address,
    };
    // Reject authority delimiters before URL normalization can discard them.
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if authority.is_empty()
        || authority.contains(['/', '\\', '@', '?', '#', '%'])
        || authority
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(INVALID);
    }
    let url = Url::parse(&format!("http://{authority}")).map_err(|_| INVALID)?;
    let host = url.host_str().ok_or(INVALID)?;
    if url.port() == Some(0)
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_:[]".contains(&c))
    {
        return Err(INVALID);
    }
    Ok(Some(url))
}

fn stored_proxy_address(proxy: Option<&Url>) -> String {
    proxy.map_or_else(String::new, |url| url.as_str().trim_end_matches('/').into())
}

fn request_timeout(seconds: u64) -> std::time::Duration {
    std::time::Duration::from_secs(seconds.clamp(TIMEOUT_MIN_SECONDS, TIMEOUT_MAX_SECONDS))
}

#[cfg(test)]
mod tests;
