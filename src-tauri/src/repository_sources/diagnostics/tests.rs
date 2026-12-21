use super::*;

#[test]
fn log_addresses_preserve_source_identity_without_credentials_or_queries() {
    assert_eq!(
        safe_log_address(
            "https://user:password@example.com/scripts/proxies.user.js?token=secret#private"
        ),
        "https://example.com/scripts/proxies.user.js"
    );
    assert_eq!(
        safe_log_address("repositories-proxies.toml"),
        "repositories-proxies.toml"
    );
}

#[test]
fn official_addresses_use_diagnostic_ids_not_transport_paths() {
    for (host, label) in [
        (format!("oc2gh.{CLOUDFLARE_DOMAIN}"), "oc2gh-cloudflare"),
        (format!("oc2gh.{EDGEONE_DOMAIN}"), "oc2gh-edgeone"),
        (format!("oc2ghapi.{EDGEONE_DOMAIN}"), "oc2ghapi-edgeone"),
        (
            format!("oc2gtapi.{CLOUDFLARE_DOMAIN}"),
            "oc2gtapi-cloudflare",
        ),
        (format!("oc2gcapi.{EDGEONE_DOMAIN}"), "oc2gcapi-edgeone"),
        (
            format!("oc2modmanager-notice.{CLOUDFLARE_DOMAIN}"),
            "oc2modmanager-notice-cloudflare",
        ),
    ] {
        let url = format!("https://user:secret@{host}/private/path?token=secret#fragment");
        assert_eq!(safe_log_address(&url), label);
        assert_eq!(safe_log_origin(&Url::parse(&url).unwrap()), label);
    }
}

#[test]
fn persisted_diagnostics_mask_bare_hosts_and_announcement_urls_but_not_other_hosts() {
    let notice = format!(
        "OC2MODMANAGER-NOTICE.{}",
        EDGEONE_DOMAIN.to_ascii_uppercase()
    );
    let download = format!("oc2gh.{CLOUDFLARE_DOMAIN}");
    let unrelated = format!("https://{download}.example/api");
    assert_eq!(
        mask_owned_proxy_hosts(&format!(
            "https://{notice}/api/announcements, {download}:443; {unrelated}"
        )),
        format!(
            "https://oc2modmanager-notice-edgeone/api/announcements, oc2gh-cloudflare:443; {unrelated}"
        ),
    );
}
