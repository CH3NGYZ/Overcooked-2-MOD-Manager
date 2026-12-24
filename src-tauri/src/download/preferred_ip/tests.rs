use super::*;
use crate::network_policy::NetworkPolicy;

const INDEX: &str =
    "schema_version = 1\n[[proxy_sources]]\nid = 'release'\nurl = 'proxies/release.toml'";
const PLANS: &str = "schema_version = 1";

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
    NetworkPolicy::parse(
        INDEX,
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
    assert!(main.sample.path().contains("/releases/download/v2.6.6/"));
    assert_eq!(main.sample.domain(), Some("com.example.mirror"));
}

#[test]
fn legacy_bundle_opt_in_is_exact_and_can_be_explicitly_disabled() {
    let id = "gh-release-public-eo-cf";
    let host = "gh.ch3ng.top";
    let policy = parse(&[entry(id, host, "")]).unwrap();
    assert_eq!(
        groups::collect(&policy, "")
            .values()
            .next()
            .unwrap()
            .domains,
        BTreeSet::from(["www.visa.com".into()])
    );
    for policy in [
        parse(&[entry(id, "com.example.other", "")]).unwrap(),
        parse(&[entry(id, host, "preferred_domains = []")]).unwrap(),
    ] {
        assert!(groups::collect(&policy, "").is_empty());
    }
}

#[test]
fn rejects_non_dns_inputs_and_preferred_domains_on_other_intents() {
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
    assert!(parse(&[raw]).is_err());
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
