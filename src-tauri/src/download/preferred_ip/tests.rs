use super::*;
use crate::network_policy::NetworkPolicy;

const INDEX: &str =
    "schema_version = 1\n[[proxy_sources]]\nid = 'release'\nurl = 'proxies/release.toml'";
const PLANS: &str = "schema_version = 1";
const SAMPLE: &str = "https://github.com/example/fixture/releases/download/v3.1.0/sample.zip";

fn entry(id: &str, host: &str, options: &str) -> String {
    format!(
        r#"
[[proxies]]
id = '{id}'
name = '{id}'
provider = 'github'
intent = 'release'
access = 'public'
template = 'https://{host}/{{url_path}}'
token_transport = 'none'
{options}
"#
    )
}

fn parse(entries: &[String]) -> Result<NetworkPolicy, String> {
    parse_with_benchmark(entries, Some(SAMPLE))
}

fn parse_with_benchmark(
    entries: &[String],
    benchmark: Option<&str>,
) -> Result<NetworkPolicy, String> {
    let index = benchmark.map_or_else(
        || INDEX.to_owned(),
        |url| format!("release_benchmark_url = '{url}'\n{INDEX}"),
    );
    NetworkPolicy::parse(
        &index,
        &BTreeMap::from([(
            "proxies/release.toml".into(),
            format!("schema_version = 1\n{}", entries.concat()),
        )]),
        PLANS,
    )
}

#[test]
fn group_opted_in_entries_by_https_origin_and_normalize_domains() {
    let policy = parse(&[
        entry(
            "alpha",
            "com.example.mirror",
            "preferred_domains = ['first.example', 'com.example.SHARED.']",
        ),
        entry(
            "beta",
            "com.example.mirror",
            "preferred_domains = ['com.example.shared', 'second.example']",
        ),
        entry("legacy", "com.example.mirror", ""),
        entry(
            "regional",
            "com.example.mirror",
            "preferred_domains = ['cn.example']\nregions = ['cn']",
        ),
        entry(
            "different-port",
            "com.example.mirror:8443",
            "preferred_domains = ['com.example.shared']",
        ),
        entry(
            "disabled",
            "com.example.other",
            "preferred_domains = ['ignored.example']\nenabled = false",
        ),
    ])
    .unwrap();
    assert!(policy.proxies["legacy"].preferred_domains.is_none());
    let groups = groups::collect(&policy, crate::config::REGION_INTERNATIONAL);
    let main = &groups[&("com.example.mirror".into(), 443)];
    assert_eq!(main.ids, BTreeSet::from(["alpha".into(), "beta".into()]));
    assert_eq!(
        main.domains,
        BTreeSet::from([
            "first.example".into(),
            "com.example.shared".into(),
            "second.example".into()
        ])
    );
    assert_eq!(groups.len(), 2);
    assert_eq!(
        main.sample.path(),
        "/example/fixture/releases/download/v3.1.0/sample.zip"
    );
    assert_eq!(main.sample.domain(), Some("com.example.mirror"));
}

#[test]
fn benchmarking_requires_both_explicit_domains_and_a_matching_release_url() {
    let id = "gh-release-public-eo-cf";
    let host = "gh.ch3ng.top";
    let configured = entry(id, host, "preferred_domains = ['com.example.sample']");
    for policy in [
        parse(&[entry(id, host, "")]).unwrap(),
        parse(&[entry(id, host, "preferred_domains = []")]).unwrap(),
        parse_with_benchmark(std::slice::from_ref(&configured), None).unwrap(),
        parse_with_benchmark(
            std::slice::from_ref(&configured),
            Some(&SAMPLE.replace("github.com", "gitee.com")),
        )
        .unwrap(),
    ] {
        assert!(groups::collect(&policy, "").is_empty());
    }
    assert_eq!(groups::collect(&parse(&[configured]).unwrap(), "").len(), 1);
}

#[test]
fn refuses_unsafe_or_non_asset_benchmark_urls() {
    for url in [
        SAMPLE.replace("https://", "http://"),
        SAMPLE.replace("github.com", "127.0.0.1"),
        SAMPLE.replace("://", "://test-user@"),
        SAMPLE.replace("github.com", "github.com:8443"),
        SAMPLE.replace("download", "tag"),
        format!("{SAMPLE}?key=not-allowed"),
        format!("{SAMPLE}#not-allowed"),
    ] {
        assert!(parse_with_benchmark(&[], Some(&url)).is_err(), "{url}");
    }
}

#[test]
fn validates_domain_lists_but_only_release_entries_are_benchmarked() {
    for host in [
        "https://a.example",
        "a.example:443",
        "1.1.1.1",
        "localhost",
        "com.example.local",
        "-a.example",
        "a.example..",
    ] {
        assert!(
            parse(&[entry(
                "test",
                "com.example.mirror",
                &format!("preferred_domains = ['{host}']")
            )])
            .is_err(),
            "{host}"
        );
    }
    let raw = entry(
        "test",
        "com.example.mirror",
        "preferred_domains = ['test.example']",
    )
    .replace("intent = 'release'", "intent = 'raw'");
    let api = raw
        .replace("intent = 'raw'", "intent = 'api'")
        .replace(
            "token_transport = 'none'",
            "token_transport = 'matching_platform_token'",
        )
        .replace("id = 'test'", "id = 'api-test'");
    let policy = parse(&[raw, api]).unwrap();
    assert_eq!(policy.proxies.len(), 2);
    assert!(groups::collect(&policy, "").is_empty());
}

#[test]
fn only_current_ips_with_valid_scores_are_ranked_for_opted_in_route() {
    let policy = parse(&[entry(
        "alpha",
        "com.example.mirror",
        "preferred_domains = ['first.example']",
    )])
    .unwrap();
    let key = ("com.example.mirror".into(), 443);
    let a = "1.0.0.1".parse().unwrap();
    let b = "1.1.1.1".parse().unwrap();
    let c = "8.8.4.4".parse().unwrap();
    let d = "8.8.8.8".parse().unwrap();
    let mut state = Active {
        region: "international".into(),
        groups: groups::collect(&policy, ""),
        addresses: BTreeMap::from([(key.clone(), BTreeSet::from([a, b, c]))]),
        ..Active::default()
    };
    for (ip, speed) in [
        (a, Some(4000)),
        (b, Some(9000)),
        (c, None),
        (d, Some(99_000)),
    ] {
        state.scores.record(&state.region, &key, ip, speed, false);
    }
    assert_eq!(state.ranked(&key, "alpha"), vec![b, a]);
    assert!(state.ranked(&key, "legacy").is_empty());
    state.addresses.get_mut(&key).unwrap().remove(&b);
    assert_eq!(state.ranked(&key, "alpha"), vec![a]);
}
