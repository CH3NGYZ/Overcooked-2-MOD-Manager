use crate::config::ConfigError;
use regex::{Captures, Regex};
use std::borrow::Cow;
use std::sync::LazyLock;
use url::Url;

// Display-only. Shared origins cannot identify the exact registry entry without
// a resolved route; these labels never grant path or transport trust.
const CLOUDFLARE_DOMAIN: &str = "https://ch3ng.top".split_at("https://".len()).1;
const EDGEONE_DOMAIN: &str = "5882778.xyz";
const OWN_SERVICES: &str = "oc2gh|oc2ghapi|oc2gtapi|oc2gcapi|oc2modmanager-notice";

fn owned_route_label(host: &str) -> Option<String> {
    let (service, domain) = host.trim_end_matches('.').split_once('.')?;
    if !OWN_SERVICES.split('|').any(|name| name == service) {
        return None;
    }
    let cdn = match domain {
        CLOUDFLARE_DOMAIN => "cloudflare",
        EDGEONE_DOMAIN => "edgeone",
        _ => return None,
    };
    Some(format!("{service}-{cdn}"))
}

pub(crate) fn mask_owned_proxy_hosts(value: &str) -> Cow<'_, str> {
    static HOST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?i)\b(?:{OWN_SERVICES})\.(?:{}|{})\b",
            regex::escape(CLOUDFLARE_DOMAIN),
            regex::escape(EDGEONE_DOMAIN),
        ))
        .expect("built-in diagnostic host pattern")
    });
    let continues_hostname = |ch: u8| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_');
    HOST.replace_all(value, |captures: &Captures<'_>| {
        let found = captures.get(0).unwrap();
        let before = value.as_bytes()[..found.start()].last().copied();
        let after = &value.as_bytes()[found.end()..];
        if before.is_some_and(|ch| ch == b'.' || continues_hostname(ch))
            || after.first().copied().is_some_and(continues_hostname)
            || (after.first() == Some(&b'.')
                && after.get(1).copied().is_some_and(continues_hostname))
        {
            return found.as_str().to_owned();
        }
        owned_route_label(&found.as_str().to_ascii_lowercase())
            .unwrap_or_else(|| found.as_str().into())
    })
}

pub(crate) fn safe_log_origin(url: &Url) -> String {
    url.host_str()
        .and_then(owned_route_label)
        .unwrap_or_else(|| url.origin().ascii_serialization())
}

pub(crate) fn safe_log_address(value: &str) -> String {
    let Ok(mut url) = Url::parse(value) else {
        return mask_owned_proxy_hosts(value).into_owned();
    };
    if let Some(label) = url.host_str().and_then(owned_route_label) {
        return label;
    }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    mask_owned_proxy_hosts(url.as_str()).into_owned()
}

pub(crate) fn error_category(error: &ConfigError) -> &'static str {
    match error {
        ConfigError::Directory(_) => "directory",
        ConfigError::Read(_) => "read",
        ConfigError::Parse(_) => "parse",
        ConfigError::Write(_) => "write",
        ConfigError::Invalid(_) => "invalid",
    }
}

#[cfg(test)]
mod tests;
