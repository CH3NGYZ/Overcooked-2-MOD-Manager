use super::*;
use crate::network_policy::NetworkPolicy;
use std::collections::BTreeMap;

const INDEX: &str = "schema_version = 1\n[[proxy_sources]]\nid = 'test'\nurl = 'proxies/test.toml'";
const SAMPLE: &str = "https://benchmark.example/download?bytes=1048576";
const OPT_IN: &str = "use_cloudflare_preferred_ip = true";

fn entry(id: &str, provider: &str, intent: &str, host: &str, options: &str) -> String {
    let token = if intent == "api" {
        "matching_platform_token"
    } else {
        "none"
    };
    format!(
        r#"
[[proxies]]
id = '{id}'
name = '{id}'
provider = '{provider}'
intent = '{intent}'
access = 'public'
template = 'https://{host}/{{url_path}}'
token_transport = '{token}'
{options}
"#
    )
}

fn parse(entries: &[String], index: &str) -> Result<NetworkPolicy, String> {
    NetworkPolicy::parse(
        index,
        &BTreeMap::from([(
            "proxies/test.toml".into(),
            format!("schema_version = 1\n{}", entries.concat()),
        )]),
        "schema_version = 1",
    )
}

fn config(url: &str, domains: &str) -> String {
    format!(
        "{INDEX}\n[cloudflare_preferred_ip]\ndownload_url = '{url}'\npreferred_domains = {domains}"
    )
}

#[test]
fn all_five_routes_use_the_same_cloudflare_sample_and_ranking() {
    let routes = [
        ("gh-api", "github", "api", "github-api.example"),
        ("gt-api", "gitee", "api", "gitee-api.example"),
        ("gc-api", "gitcode", "api", "gitcode-api.example"),
        ("raw", "github", "raw", "com.example.mirror"),
        ("release", "github", "release", "com.example.mirror"),
    ];
    let mut entries = routes
        .map(|(id, provider, intent, host)| entry(id, provider, intent, host, OPT_IN))
        .to_vec();
    entries.push(entry(
        "same-origin",
        "github",
        "api",
        "github-api.example",
        "",
    ));
    entries.push(entry(
        "legacy",
        "github",
        "api",
        "github-api.example",
        "preferred_domains = ['edge.example']",
    ));
    entries.push(entry(
        "off",
        "github",
        "raw",
        "com.example.mirror",
        "use_cloudflare_preferred_ip = false",
    ));
    entries.push(entry(
        "disabled",
        "github",
        "raw",
        "com.example.mirror",
        &format!("{OPT_IN}\nenabled = false"),
    ));
    entries.push(entry(
        "mainland-only",
        "github",
        "raw",
        "com.example.mirror",
        &format!("{OPT_IN}\nregions = ['cn']"),
    ));
    let policy = parse(
        &entries,
        &config(
            SAMPLE,
            "['Second.example.', 'First.example', 'SECOND.example']",
        ),
    )
    .unwrap();
    let preference = Preference::from_policy(&policy, "global").unwrap();
    assert_eq!(preference.sample.as_str(), SAMPLE);
    assert_eq!(preference.domains, ["first.example", "second.example"]);
    let ip = "8.8.8.8".parse().unwrap();
    let end = Active {
        results: Some(Results::from([(ip, Sample::Speed(API_READY_SPEED))])),
        ..Active::default()
    };
    for (id, _, intent, host) in routes {
        let origin = (host.into(), 443);
        let api = intent == "api";
        assert!(preference.allows(&origin, id, api), "{id}");
        assert!(!preference.allows(&origin, id, !api));
        assert!(!preference.allows(&(host.into(), 8443), id, api));
        assert!(!preference.allows(&("com.example.wrong".into(), 443), id, api));
        assert_eq!(end.ranked(api), Some(vec![ip]));
    }
    let gh = ("github-api.example".into(), 443);
    for id in ["same-origin", "legacy"] {
        assert!(!preference.allows(&gh, id, true));
    }
    let mirror = ("com.example.mirror".into(), 443);
    for id in ["off", "disabled", "mainland-only"] {
        assert!(!preference.allows(&mirror, id, false));
    }
    assert!(Preference::from_policy(&policy, "cn").unwrap().allows(
        &mirror,
        "mainland-only",
        false
    ));
    assert_eq!((end.status().completed, end.status().total), (1, 1));
}

#[test]
fn configured_regions_control_shared_scores_without_changing_proxy_routes() {
    let entries = [entry("api", "github", "api", "github-api.example", OPT_IN)];
    let index = config(SAMPLE, "['edge.example']");
    for (regions, mainland, international) in [
        ("", true, true),
        ("regions = ['  mainland-china  ', 'CN']", true, false),
        ("regions = ['international']", false, true),
        ("regions = ['cn', 'global']", true, true),
        ("regions = []", false, false),
    ] {
        let policy = parse(&entries, &format!("{index}\n{regions}")).unwrap();
        for (region, configured) in [("cn", mainland), ("global", international)] {
            let preference = Preference::from_policy(&policy, region);
            assert_eq!(preference.is_some(), configured, "{regions} / {region}");
            assert!(policy.proxies["api"].enabled);
            assert_eq!(
                Active {
                    preference,
                    ..Active::default()
                }
                .status()
                .configured,
                configured
            );
        }
    }
    assert!(parse(&entries, &format!("{index}\nregions = ['cn', 'unknown']")).is_err());
}

#[test]
fn pre_cloudflare_packs_and_disabled_routes_do_not_start_benchmarking() {
    let entry = entry(
        "release",
        "github",
        "release",
        "com.example.mirror",
        "preferred_domains = ['edge.example']",
    );
    let index = format!(
        "schema_version = 1\nrelease_benchmark_url = 'https://github.com/example/fixture/releases/download/v1/sample.zip'\n{}",
        INDEX.lines().skip(1).collect::<Vec<_>>().join("\n")
    );
    let legacy = parse(std::slice::from_ref(&entry), &index).unwrap();
    assert!(Preference::from_policy(&legacy, "global").is_none());
    let no_opt_in = parse(&[entry], &config(SAMPLE, "['edge.example']")).unwrap();
    assert!(Preference::from_policy(&no_opt_in, "global").is_none());
}

#[test]
fn rejects_invalid_cloudflare_samples_and_candidates() {
    for url in [
        "http://benchmark.example/download",
        "https://127.0.0.1/download",
        "https://localhost/download",
        "https://benchmark.internal/download",
        "https://alice@benchmark.example/download",
        "https://benchmark.example/download#fragment",
        "https://benchmark.example:8443/download",
    ] {
        assert!(
            parse(&[], &config(url, "['edge.example']")).is_err(),
            "{url}"
        );
    }
    for domains in [
        "[]",
        "['127.0.0.1']",
        "['local.internal']",
        "['https://edge.example']",
    ] {
        assert!(parse(&[], &config(SAMPLE, domains)).is_err(), "{domains}");
    }
    let excessive = format!(
        "[{}]",
        (1..=9)
            .map(|index| format!("'edge{index}.example'"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let parsed = parse(&[], &config(SAMPLE, &excessive)).unwrap();
    assert_eq!(
        parsed
            .cloudflare_preferred_ip
            .unwrap()
            .preferred_domains
            .len(),
        9
    );
}

#[test]
fn cloudflare_opt_in_supports_private_api_or_file_routes_with_dns_hosts() {
    let private_release = entry(
        "private-release",
        "github",
        "release",
        "com.example.mirror",
        OPT_IN,
    )
    .replace("access = 'public'", "access = 'private'");
    let private_api = entry("private-api", "github", "api", "com.example.api", OPT_IN)
        .replace("access = 'public'", "access = 'private'");
    let policy = parse(
        &[private_release.clone(), private_api],
        &config(SAMPLE, "['edge.example']"),
    )
    .unwrap();
    let preference = Preference::from_policy(&policy, "global").unwrap();
    assert!(preference.allows(
        &("com.example.mirror".into(), 443),
        "private-release",
        false
    ));
    assert!(preference.allows(&("com.example.api".into(), 443), "private-api", true));
    assert!(!preference.allows(&("com.example.mirror".into(), 443), "private-release", true));
    assert!(!preference.allows(&("com.example.api".into(), 443), "private-api", false));
    for invalid in [
        private_release.replace("intent = 'release'", "intent = 'avatar'"),
        private_release.replace("com.example.mirror", "127.0.0.1"),
    ] {
        assert!(parse(&[invalid], &config(SAMPLE, "['edge.example']")).is_err());
    }
    let no_sample = parse(&[private_release], INDEX).unwrap();
    assert!(Preference::from_policy(&no_sample, "global").is_none());
}

#[test]
fn shared_scores_keep_the_api_and_file_readiness_thresholds() {
    let ips: Vec<IpAddr> = (1..=7).map(|n| [8, 8, 4, n].into()).collect();
    let mut state = Active::default();
    assert_eq!(state.ranked(true), None);
    state.results = Some(ips.iter().map(|ip| (*ip, Sample::Pending)).collect());
    let put = |state: &mut Active, n: usize, sample| {
        state.results.as_mut().unwrap().insert(ips[n], sample);
    };
    put(&mut state, 0, Sample::Speed(API_READY_SPEED - 1));
    assert_eq!(state.ranked(true), None);
    put(&mut state, 1, Sample::Speed(API_READY_SPEED));
    assert_eq!(state.ranked(true), None);
    assert_eq!(state.ranked(false), None);
    put(&mut state, 2, Sample::Speed(API_READY_SPEED + 1));
    assert_eq!(state.ranked(true).unwrap()[0], ips[2]);
    put(&mut state, 3, Sample::Speed(READY_SPEED + 1));
    put(&mut state, 4, Sample::Speed(READY_SPEED));
    put(&mut state, 5, Sample::Failed);
    assert_eq!(state.ranked(false), None);
    put(&mut state, 4, Sample::Speed(READY_SPEED + 2));
    assert_eq!(state.ranked(false).unwrap(), state.ranked(true).unwrap());
    assert_eq!((state.status().completed, state.status().total), (6, 7));
    put(&mut state, 4, Sample::Speed(READY_SPEED));
    put(&mut state, 6, Sample::Failed);
    assert_eq!(state.ranked(false).unwrap().len(), 5);
    state
        .results
        .as_mut()
        .unwrap()
        .values_mut()
        .for_each(|sample| *sample = Sample::Failed);
    assert_eq!(state.ranked(true), Some(Vec::new()));
    assert_eq!(state.ranked(false), Some(Vec::new()));
}

#[tokio::test]
async fn five_probes_refill_immediately_and_api_uses_the_latest_fastest_ip() {
    use std::cell::RefCell;
    use tokio::sync::oneshot;

    let ips: [IpAddr; 7] = std::array::from_fn(|i| [8, 8, 4, i as u8 + 1].into());
    let state = Mutex::new(Active {
        results: Some(ips.iter().map(|&ip| (ip, Sample::Pending)).collect()),
        ..Active::default()
    });
    let (mut senders, receivers): (BTreeMap<_, _>, BTreeMap<_, _>) = ips
        .into_iter()
        .map(|ip| {
            let (send, receive) = oneshot::channel();
            ((ip, send), (ip, receive))
        })
        .unzip();
    let receivers = RefCell::new(receivers);
    let started = RefCell::new(Vec::new());
    let (_downloads, watch) = watch::channel(0);
    let mut round = std::pin::pin!(priority::measure_pending(&state, watch, |ip| {
        started.borrow_mut().push(ip);
        let receiver = receivers.borrow_mut().remove(&ip).unwrap();
        async move { receiver.await.unwrap() }
    }));
    let first_api_ip = || state.lock().unwrap().ranked(true).map(|ips| ips[0]);
    assert!(futures_util::poll!(round.as_mut()).is_pending());
    assert_eq!(&*started.borrow(), &ips[..5]);
    assert_eq!(first_api_ip(), None);

    senders
        .remove(&ips[4])
        .unwrap()
        .send(Ok(API_READY_SPEED + 1))
        .unwrap();
    assert!(futures_util::poll!(round.as_mut()).is_pending());
    assert_eq!(&*started.borrow(), &ips[..6]);
    assert_eq!(first_api_ip(), Some(ips[4]));

    senders
        .remove(&ips[5])
        .unwrap()
        .send(Err("request"))
        .unwrap();
    assert!(futures_util::poll!(round.as_mut()).is_pending());
    assert_eq!(&*started.borrow(), &ips);
    senders
        .remove(&ips[6])
        .unwrap()
        .send(Ok(API_READY_SPEED + 2))
        .unwrap();
    assert!(futures_util::poll!(round.as_mut()).is_pending());
    assert_eq!(first_api_ip(), Some(ips[6]));

    for sender in senders.into_values() {
        sender.send(Err("request")).unwrap();
    }
    assert!(futures_util::poll!(round.as_mut()).is_ready());
    assert_eq!(state.lock().unwrap().status().completed, ips.len());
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

    let done = "1.1.1.1".parse().unwrap();
    let failed = "8.8.8.8".parse().unwrap();
    let slow = "9.9.9.9".parse().unwrap();
    let state = Mutex::new(Active {
        results: Some(Results::from([
            (done, Sample::Pending),
            (failed, Sample::Pending),
            (slow, Sample::Pending),
        ])),
        ..Active::default()
    });
    let (downloads, watch) = watch::channel(0);
    let calls = Cell::new([0; 3]);
    let cancelled = Cell::new(0);
    let status = || state.lock().unwrap().status();
    let mut round = std::pin::pin!(priority::measure_pending(&state, watch, |ip| {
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
