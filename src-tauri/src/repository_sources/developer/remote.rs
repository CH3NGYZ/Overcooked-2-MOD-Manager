use super::super::document::parse_document;
use super::super::transport::{download_document, parse_remote_document};
use super::super::{RepositorySourceDocument, SourceLocation};
use crate::config::ConfigError;
use crate::dns::is_public_ip as public;
use crate::models::{DataProvider, NetworkConfig, NetworkPlanSelection};
use url::Url;

fn invalid() -> ConfigError {
    ConfigError::Invalid("direct.invalidUrl".into())
}

pub(crate) fn url(address: &str) -> Result<Url, ConfigError> {
    let url = Url::parse(address).map_err(|_| invalid())?;
    let host = url.domain().ok_or_else(invalid)?.trim_end_matches('.');
    if url.scheme() != "https"
        || !host.contains('.')
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".lan")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.path().to_ascii_lowercase().ends_with(".toml")
        || DataProvider::official_document_path(url.as_str()).is_some()
    {
        return Err(invalid());
    }
    Ok(url)
}

pub(crate) async fn load(
    source_id: &str,
    location: &SourceLocation,
    inherited: &NetworkPlanSelection,
    network: &NetworkConfig,
) -> Result<RepositorySourceDocument, ConfigError> {
    load_public_document(location, network, |text, origin| {
        let mut document = parse_document(text, origin, inherited)?;
        super::prepare_document(source_id, &mut document)?;
        Ok(document)
    })
    .await
}

pub(crate) async fn load_public_document<T>(
    location: &SourceLocation,
    network: &NetworkConfig,
    parse: impl FnOnce(&str, &SourceLocation) -> Result<T, ConfigError>,
) -> Result<T, ConfigError> {
    let url = url(&location.address())?;
    let host = url.domain().ok_or_else(invalid)?;
    let timeout = network.api_timeout();
    let (bytes, _) = tokio::time::timeout(timeout, async {
        let addresses = crate::dns::lookup(host, url.port().unwrap_or(443))
            .await
            .map_err(|e| ConfigError::Read(e.to_string()))?;
        if addresses.is_empty() || addresses.iter().any(|addr| !public(addr.ip())) {
            return Err(invalid());
        }
        // Pin the validated DNS answers and forbid proxy/redirect hops to unchecked destinations.
        let client = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(host, &addresses)
            .build()
            .map_err(|e| ConfigError::Read(e.without_url().to_string()))?;
        download_document(&client, url.as_str(), timeout, None).await
    })
    .await
    .map_err(|e| ConfigError::Read(e.to_string()))??;
    parse_remote_document(url.as_str(), bytes, location, parse)
}

#[cfg(test)]
#[test]
fn rejects_non_public_dns_answers() {
    for ip in [
        "127.0.0.1",
        "10.0.0.1",
        "100.64.1.1",
        "169.254.169.254",
        "192.168.0.1",
        "::1",
        "fd00::1",
        "::ffff:10.0.0.1",
        "2001:db8::1",
    ] {
        assert!(!public(ip.parse().unwrap()), "{ip}");
    }
    assert!(public("1.1.1.1".parse().unwrap()));
    assert!(public("2606:4700:4700::1111".parse().unwrap()));
}
