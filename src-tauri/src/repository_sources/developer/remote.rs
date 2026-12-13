use super::super::document::parse_document;
use super::super::transport::{download_document, parse_remote_document};
use super::super::{RepositorySourceDocument, SourceLocation};
use crate::config::ConfigError;
use crate::models::{DataProvider, NetworkConfig, NetworkPlanSelection};
use std::net::IpAddr;
use url::Url;

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(ip) => {
            matches!(ip.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..]
                )
        }
    }
}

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
        let addresses = tokio::net::lookup_host((host, url.port().unwrap_or(443)))
            .await
            .map_err(|e| ConfigError::Read(e.to_string()))?
            .collect::<Vec<_>>();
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
