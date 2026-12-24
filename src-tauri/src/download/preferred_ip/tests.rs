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
    let main = &groups[&(Intent::Release, ("com.example.mirror".into(), 443))];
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
fn file_gate_opens_on_five_strictly_fast_ips_or_completion_without_blocking_other_groups() {
    let origin = ("com.example.mirror".into(), 443);
    let api = (Intent::Release, origin.clone());
    let raw = (Intent::Raw, origin);
    let ips: Vec<IpAddr> = (1..=7).map(|n| [8, 8, 4, n].into()).collect();
    let mut state = Active::default();
    assert_eq!(state.ranked(&api), None);
    state.results = Some(Results::from([
        (
            api.clone(),
            ips.iter().map(|ip| (*ip, Sample::Pending)).collect(),
        ),
        (raw.clone(), BTreeMap::new()),
    ]));
    let put = |state: &mut Active, ip, sample| {
        state
            .results
            .as_mut()
            .unwrap()
            .get_mut(&api)
            .unwrap()
            .insert(ip, sample);
    };
    for ip in &ips[..4] {
        put(&mut state, *ip, Sample::Speed(READY_SPEED + 1));
    }
    put(&mut state, ips[4], Sample::Speed(READY_SPEED));
    put(&mut state, ips[5], Sample::Failed);
    assert_eq!(state.status().total, 7);
    assert_eq!(state.status().completed, 6);
    assert_eq!(state.ranked(&api), None);
    assert_eq!(state.ranked(&raw), Some(Vec::new()));
    // Five fast measurements open early, while a seventh IP remains pending.
    put(&mut state, ips[4], Sample::Speed(READY_SPEED + 2));
    assert_eq!(state.ranked(&api).unwrap()[0], ips[4]);
    assert_eq!(state.status().completed, 6);
    // On a slow network the last failure still opens the gate.
    put(&mut state, ips[4], Sample::Speed(READY_SPEED));
    put(&mut state, ips[6], Sample::Failed);
    assert_eq!(state.ranked(&api).unwrap().len(), 5);
    assert_eq!(state.status().completed, 7);
}

#[test]
fn api_gate_uses_one_fast_result_then_reads_the_latest_winner() {
    const THRESHOLD: u64 = 100 * 1024;
    let origin = ("com.example.mirror".into(), 443);
    let api = (Intent::Api, origin.clone());
    let release = (Intent::Release, origin);
    let first = "8.8.8.8".parse().unwrap();
    let faster = "1.1.1.1".parse().unwrap();
    let slow = "9.9.9.9".parse().unwrap();
    let mut state = Active {
        results: Some(Results::from([
            (
                api.clone(),
                BTreeMap::from([
                    (first, Sample::Pending),
                    (faster, Sample::Pending),
                    (slow, Sample::Speed(THRESHOLD - 1)),
                ]),
            ),
            (
                release.clone(),
                BTreeMap::from([
                    (first, Sample::Speed(THRESHOLD * 10)),
                    (faster, Sample::Pending),
                ]),
            ),
        ])),
        ..Active::default()
    };
    assert_eq!(state.ranked(&api), None);
    let put = |state: &mut Active, ip, sample| {
        state
            .results
            .as_mut()
            .unwrap()
            .get_mut(&api)
            .unwrap()
            .insert(ip, sample)
    };
    put(&mut state, first, Sample::Speed(THRESHOLD));
    assert_eq!(state.ranked(&api).unwrap()[0], first);
    assert_eq!(state.ranked(&release), None);
    put(&mut state, faster, Sample::Speed(THRESHOLD + 1));
    assert_eq!(state.ranked(&api).unwrap()[0], faster);
    put(&mut state, first, Sample::Failed);
    put(&mut state, faster, Sample::Failed);
    assert_eq!(state.ranked(&api), Some(vec![slow]));
}

#[test]
fn shared_ip_counts_once_and_finishes_only_after_each_proxy_probe() {
    let origin = ("com.example.mirror".into(), 443);
    let ip = "1.1.1.1".parse().unwrap();
    let mut state = Active {
        results: Some(Results::from([
            (
                (Intent::Raw, origin.clone()),
                BTreeMap::from([(ip, Sample::Speed(100))]),
            ),
            (
                (Intent::Api, origin.clone()),
                BTreeMap::from([(ip, Sample::Pending)]),
            ),
        ])),
        ..Active::default()
    };
    assert_eq!((state.status().completed, state.status().total), (0, 1));
    state
        .results
        .as_mut()
        .unwrap()
        .get_mut(&(Intent::Api, origin))
        .unwrap()
        .insert(ip, Sample::Failed);
    assert_eq!((state.status().completed, state.status().total), (1, 1));
}

#[tokio::test]
async fn foreground_downloads_abort_and_resume_only_unfinished_probes() {
    use std::cell::Cell;

    struct Cancelled<'a>(&'a Cell<usize>);
    impl Drop for Cancelled<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    let key = (Intent::Release, ("com.example.mirror".into(), 443));
    let done = "1.1.1.1".parse().unwrap();
    let failed = "8.8.8.8".parse().unwrap();
    let slow = "9.9.9.9".parse().unwrap();
    let state = Mutex::new(Active {
        results: Some(Results::from([(
            key,
            BTreeMap::from([
                (done, Sample::Pending),
                (failed, Sample::Pending),
                (slow, Sample::Pending),
            ]),
        )])),
        ..Active::default()
    });
    let (downloads, watch) = watch::channel(0);
    let calls = Cell::new([0; 3]);
    let cancelled = Cell::new(0);
    let status = || state.lock().unwrap().status();
    let mut round = std::pin::pin!(priority::measure_pending(&state, watch, |_, ip| {
        let calls = &calls;
        let cancelled = &cancelled;
        async move {
            let index = if ip == done {
                0
            } else if ip == failed {
                1
            } else {
                2
            };
            let mut counts = calls.get();
            counts[index] += 1;
            calls.set(counts);
            if ip == failed {
                return Err("request");
            }
            if ip == slow && counts[index] == 1 {
                let _cancelled = Cancelled(cancelled);
                std::future::pending::<()>().await;
            }
            Ok(200_000)
        }
    }));
    let initial = priority::ForegroundDownload::start(&downloads);
    assert!(futures_util::poll!(round.as_mut()).is_pending());
    assert_eq!(calls.get(), [0, 0, 0]);
    drop(initial);
    assert!(futures_util::poll!(round.as_mut()).is_pending());
    assert_eq!(calls.get(), [1, 1, 1]);
    assert_eq!(status().completed, 2);

    let release = priority::ForegroundDownload::start(&downloads);
    let raw = priority::ForegroundDownload::start(&downloads);
    assert!(futures_util::poll!(round.as_mut()).is_pending());
    assert_eq!(cancelled.get(), 1, "the active probe must be dropped");
    drop(release);
    assert!(futures_util::poll!(round.as_mut()).is_pending());
    assert_eq!(calls.get(), [1, 1, 1]);
    assert_eq!(status().completed, 2);
    drop(raw);
    assert!(futures_util::poll!(round.as_mut()).is_ready());
    assert_eq!(calls.get(), [1, 1, 2]);
    assert_eq!(status().completed, 3);
}

#[test]
fn all_benchmark_intents_use_the_corresponding_proxy_templates() {
    let fields = format!(
        "api_benchmark_url = 'https://github.com/repos/test/repo/releases?per_page=50&page=1&direction=desc&sort=created'\nraw_benchmark_url = 'https://github.com/test/repo/raw/refs/heads/main/Assets/a.dll'\nrelease_benchmark_url = '{SAMPLE}'"
    );
    let domains = "preferred_domains = ['dns.example']";
    let raw =
        entry("raw", "com.example.mirror", domains).replace("intent = 'release'", "intent = 'raw'");
    let api = raw
        .replace("id = 'raw'", "id = 'api'")
        .replace("intent = 'raw'", "intent = 'api'")
        .replace(
            "token_transport = 'none'",
            "token_transport = 'matching_platform_token'",
        );
    let other_api = api.replace("id = 'api'", "id = 'other-api'").replace(
        "com.example.mirror/{url_path}",
        "com.example.other/proxy/{url}",
    );
    let unlisted = api
        .replace("id = 'api'", "id = 'unlisted'")
        .replace(domains, "");
    let release = entry("release", "com.example.mirror", domains);
    let documents = BTreeMap::from([(
        "proxies/release.toml".into(),
        format!("schema_version = 1\n{raw}{api}{other_api}{unlisted}{release}"),
    )]);
    let policy = NetworkPolicy::parse(&format!("{fields}\n{INDEX}"), &documents, PLANS).unwrap();
    let groups = groups::collect(&policy, "");
    let origin = ("com.example.mirror".into(), 443);
    let api = matching_key(&groups, &origin, "api", true).unwrap();
    let other_api = matching_key(
        &groups,
        &("com.example.other".into(), 443),
        "other-api",
        true,
    )
    .unwrap();
    let raw = matching_key(&groups, &origin, "raw", false).unwrap();
    let release = matching_key(&groups, &origin, "release", false).unwrap();
    assert_eq!(matching_key(&groups, &origin, "unlisted", true), None);
    assert_eq!(matching_key(&groups, &origin, "raw", true), None);
    assert_eq!(groups.len(), 4);
    assert_eq!(api.0, Intent::Api);
    assert_eq!(
        groups[api].sample.as_str(),
        "https://com.example.mirror/repos/test/repo/releases?per_page=50&page=1&direction=desc&sort=created"
    );
    assert_eq!(
        groups[other_api].sample.as_str(),
        "https://com.example.other/proxy/https://github.com/repos/test/repo/releases?per_page=50&page=1&direction=desc&sort=created"
    );
    assert_eq!(raw.0, Intent::Raw);
    assert_eq!(
        groups[raw].sample.as_str(),
        "https://com.example.mirror/test/repo/raw/refs/heads/main/Assets/a.dll"
    );
    assert_eq!(release.0, Intent::Release);
    assert_eq!(
        groups[release].sample.as_str(),
        "https://com.example.mirror/example/fixture/releases/download/v3.1.0/sample.zip"
    );
    assert!(
        NetworkPolicy::parse(
            &format!("{}\n{INDEX}", fields.replace("page=1", "token=invalid")),
            &documents,
            PLANS
        )
        .is_err()
    );
}
