use super::*;

#[test]
fn avatars_validate_endpoint_intent_and_bounded_parallelism() {
    let mut policy = NetworkPolicy::bundled().unwrap();
    let plan = policy
        .plan("github-global", &Provider::Github)
        .unwrap()
        .clone();
    for parallelism in [0, 1, 2, 3, 4, 5, 6, u32::MAX] {
        let mut configured = plan.clone();
        configured.avatars.as_mut().unwrap().max_parallelism = parallelism;
        assert_eq!(
            validation::plan(&policy, &configured).is_ok(),
            (1..=5).contains(&parallelism),
            "avatar max_parallelism={parallelism}"
        );
    }
    for invalid in [
        "endpoint",
        "race",
        "threads",
        "raw",
        "official",
        "proxy-first",
    ] {
        let mut bad = plan.clone();
        let route = bad.avatars.as_mut().unwrap();
        match invalid {
            "endpoint" => route.url_template = Some("https://example.com/{owner}.png".into()),
            "race" => route.race = true,
            "threads" => route.download_threads = Some(2),
            "raw" => route.route.push(proxy_step("oc2gh-raw-cf")),
            "official" => route.route.push(Step::Official),
            "proxy-first" => {
                route.route.remove(0);
            }
            _ => unreachable!(),
        }
        assert!(validation::plan(&policy, &bad).is_err(), "{invalid}");
    }
    let mut bad = plan.clone();
    bad.release.url_template = plan.avatars.as_ref().unwrap().url_template.clone();
    assert!(validation::plan(&policy, &bad).is_err());
    policy
        .proxies
        .get_mut("cors-isteed-avatar")
        .unwrap()
        .provider = Provider::Gitee;
    let mut bad = policy
        .plan("gitee-public", &Provider::Gitee)
        .unwrap()
        .clone();
    bad.avatars.as_mut().unwrap().route.push(Step::Proxy {
        id: "cors-isteed-avatar".into(),
    });
    assert!(
        validation::plan(&policy, &bad).is_err(),
        "Gitee must remain direct-only"
    );
    policy
        .proxies
        .get_mut("cors-isteed-avatar")
        .unwrap()
        .provider = Provider::Github;

    let mut private = policy
        .plan("qingyuqingxue-map-private-cn", &Provider::Github)
        .unwrap()
        .clone();
    private.avatars = plan.avatars.clone();
    assert!(validation::plan(&policy, &private).is_ok());
    private.api.route = vec![proxy_step("gh-api-public-eo-cf")];
    assert!(validation::plan(&policy, &private).is_err());
}

#[test]
fn preferred_domain_lists_use_all_configured_entries_without_a_count_cap() {
    let domains = (1..=9)
        .map(|index| format!("edge{index}.example.com"))
        .collect::<Vec<_>>();
    let preference = CloudflarePreferredIp {
        download_url: "https://sample.example.com/fixture.zip".into(),
        preferred_domains: domains.clone(),
        regions: None,
    };
    let normalized = validation::cloudflare_preference(preference).unwrap();
    assert_eq!(normalized.preferred_domains.len(), domains.len());

    let proxy = Proxy {
        id: "test-release".into(),
        name: "Test release".into(),
        provider: Provider::Github,
        intent: Intent::Release,
        access: Access::Public,
        template: "https://proxy.example.com/{url_path}".into(),
        token_transport: TokenTransport::None,
        use_cloudflare_preferred_ip: false,
        preferred_domains: Some(domains),
        description: String::new(),
        enabled: true,
        regions: Vec::new(),
    };
    assert!(validation::proxy(&proxy).is_ok());
}

fn fixture() -> (String, BTreeMap<String, String>, String) {
    let index =
        "schema_version = 1\n[[proxy_sources]]\nid = 'api'\nurl = 'proxies/api.toml'".into();
    let document = r#"schema_version = 1
[[proxies]]
id = "test-api"
name = "Test"
provider = "github"
intent = "api"
access = "public"
template = "https://proxy.example/{url_path}"
token_transport = "matching_platform_token"
"#;
    let plans = r#"schema_version = 1
[[request_plans]]
id = "test"
provider = "github"
access = "public"
[request_plans.api]
route = [{kind = "official"}, {kind = "proxy", id = "test-api"}]
max_parallelism = 1
cache_seconds = 60
[request_plans.release]
route = [{kind = "direct"}]
max_parallelism = 1
[request_plans.raw]
route = [{kind = "direct"}]
max_parallelism = 1
"#
    .into();
    (
        index,
        BTreeMap::from([("proxies/api.toml".into(), document.into())]),
        plans,
    )
}

fn proxy_step(id: impl Into<String>) -> Step {
    Step::Proxy { id: id.into() }
}

const MAINLAND_RELEASE_PROXIES: [&str; 11] = [
    "edgeone-gh-proxy-org",
    "cdn-gh-proxy-org",
    "gh-monlor",
    "ghfast",
    "gh-chjina",
    "gh-proxy-org",
    "cdn-crashmc",
    "github-ednovas",
    "xget",
    "gh-release-public-eo-cf",
    "gh-release-public-eo",
];
const MAINLAND_RAW_PROXIES: [&str; 8] = [
    "cdn-gh-proxy-raw",
    "hk-gh-proxy-raw",
    "gh-catmak-raw",
    "ghfast-raw",
    "fastly-jsdelivr",
    "g-blfrp-raw",
    "gh-raw-public-eo-cf",
    "gh-raw-public-eo",
];

#[test]
fn bundled_typed_registry_and_plans_form_one_closed_snapshot() {
    let snapshot = NetworkPolicy::bundled().unwrap();
    assert_eq!(snapshot.plans.len(), 6);
    let groups = snapshot.bundled_proxy_groups().unwrap();
    for (entries, expected) in [
        (&groups.release_proxies, MAINLAND_RELEASE_PROXIES.as_slice()),
        (&groups.raw_proxies, MAINLAND_RAW_PROXIES.as_slice()),
    ] {
        assert_eq!(
            entries
                .iter()
                .map(|proxy| proxy.id.as_str())
                .collect::<Vec<_>>(),
            expected,
        );
    }
    assert_eq!(groups.avatar_proxies[0].id, "cors-isteed-avatar");
    for map_id in [
        "gh-release-qingyu-private-eo-cf",
        "gh-release-qingyu-private-eo",
    ] {
        let map = &snapshot.proxies[map_id];
        assert_eq!(map.access, Access::Private);
        assert_eq!(map.name, map_id);
    }
    let public = &snapshot.proxies["gh-release-public-eo-cf"];
    assert_eq!(public.access, Access::Public);
    assert_eq!(public.name, "gh-release-public-eo-cf");
    assert_eq!(public.template, "https://gh.ch3ng.top/{url_path}");
    for (plan_id, provider, prefix) in [
        ("github-global-mod", Provider::Github, "gh"),
        ("github-cn-mod", Provider::Github, "gh"),
        ("gitee-public-mod", Provider::Gitee, "gt"),
        ("gitcode-public-mod", Provider::Gitcode, "gc"),
    ] {
        let plan = snapshot.plan(plan_id, &provider).unwrap();
        let public_id = format!("{prefix}-api-public-eo-cf");
        assert_eq!(snapshot.proxies[&public_id].access, Access::Public);
        let api_route = plan.api.route.as_slice();
        let v5_route = if provider == Provider::Gitcode {
            api_route.strip_prefix(&[Step::WebApi]).unwrap()
        } else {
            api_route
        };
        let expected_api = if provider == Provider::Github {
            vec![
                Step::Official,
                proxy_step("gh-geekertao-top"),
                proxy_step(public_id.clone()),
                proxy_step(format!("{prefix}-api-public-eo")),
            ]
        } else {
            vec![
                Step::Official,
                proxy_step(public_id.clone()),
                proxy_step(format!("{prefix}-api-public-eo")),
            ]
        };
        assert_eq!(v5_route, expected_api, "{plan_id}");
        assert_eq!(plan.api.cache_seconds, Some(60), "{plan_id}");
        assert_eq!(plan.api.max_parallelism, 5);
        assert_eq!(plan.api.release_perpage, Some(30));
        assert!(!plan.api.race);
    }
    for id in ["github-global", "github-public", "github-public-map"] {
        assert!(snapshot.plan(id, &Provider::Gitee).is_err());
    }
    assert_eq!(
        url::Url::parse(&snapshot.proxies["gc-api-public-eo-cf"].template)
            .unwrap()
            .origin()
            .ascii_serialization(),
        "https://gcapi.ch3ng.top"
    );
}

#[test]
fn gitcode_webapi_is_default_only_for_public_api_routes_and_respects_explicit_v5() {
    let mut policy = NetworkPolicy::bundled().unwrap();
    let custom: NetworkPlanSelection =
        toml::from_str("mainland = { api = { route = [{ kind = 'official' }] } }").unwrap();
    assert_eq!(
        policy
            .resolve(&Provider::Gitcode, RepositoryKind::Mod, "cn", &custom)
            .unwrap()
            .api
            .route,
        [Step::Official]
    );
    let bundled_route = policy.plans["gitcode-public"].api.route.clone();
    let v5_route = bundled_route
        .strip_prefix(&[Step::WebApi])
        .unwrap_or(&bundled_route)
        .to_vec();
    let proxy_first = vec![proxy_step("gc-api-public-eo-cf"), Step::Official];
    for route in [bundled_route, v5_route, proxy_first] {
        let fallback = route.strip_prefix(&[Step::WebApi]).unwrap_or(&route);
        policy.plans.get_mut("gitcode-public").unwrap().api.route = route.clone();
        for region in ["cn", "global"] {
            for kind in [RepositoryKind::Mod, RepositoryKind::Map] {
                let plan = policy
                    .resolve(&Provider::Gitcode, kind, region, &Default::default())
                    .unwrap();
                assert_eq!(plan.api.route[0], Step::WebApi);
                assert_eq!(&plan.api.route[1..], fallback);
                assert_eq!(plan.release.route, [Step::Direct]);
            }
        }
    }
    let proxy_only = vec![proxy_step("gc-api-public-eo-cf")];
    policy.plans.get_mut("gitcode-public").unwrap().api.route = proxy_only.clone();
    let plan = policy
        .resolve(
            &Provider::Gitcode,
            RepositoryKind::Mod,
            "cn",
            &Default::default(),
        )
        .unwrap();
    assert_eq!(plan.api.route, proxy_only);

    policy.plans.get_mut("gitcode-public").unwrap().api.route = vec![Step::WebApi, Step::Official];
    assert_eq!(
        policy
            .resolve(
                &Provider::Gitcode,
                RepositoryKind::Map,
                "cn",
                &Default::default()
            )
            .unwrap()
            .api
            .route,
        [Step::WebApi, Step::Official]
    );

    let explicit: NetworkPlanSelection = toml::from_str(
        "mainland = { api = { route = [{ kind = 'webapi' }, { kind = 'official' }] } }",
    )
    .unwrap();
    let valid = policy
        .resolve(&Provider::Gitcode, RepositoryKind::Map, "cn", &explicit)
        .unwrap();
    assert_eq!(valid.api.route, [Step::WebApi, Step::Official]);
    assert!(
        policy
            .resolve(&Provider::Github, RepositoryKind::Map, "cn", &explicit)
            .is_err()
    );
    assert!(
        policy
            .resolve(&Provider::Gitee, RepositoryKind::Mod, "cn", &explicit)
            .is_err()
    );
    for invalid in ["private", "non-api", "non-first", "no-fallback"] {
        let mut plan = valid.clone();
        match invalid {
            "private" => plan.access = Access::Private,
            "non-api" => plan.release.route.insert(0, Step::WebApi),
            "non-first" => plan.api.route.swap(0, 1),
            "no-fallback" => plan.api.route.truncate(1),
            _ => unreachable!(),
        }
        assert!(validation::plan(&policy, &plan).is_err(), "{invalid}");
    }
}

#[test]
fn bundled_private_map_proxies_can_opt_into_cloudflare_preferred_ip() {
    let policy = NetworkPolicy::bundled().unwrap();
    for id in [
        "gh-api-qingyu-private-eo-cf",
        "gh-release-qingyu-private-eo-cf",
    ] {
        let proxy = &policy.proxies[id];
        assert_eq!(proxy.access, Access::Private, "{id}");
        assert!(proxy.use_cloudflare_preferred_ip, "{id}");
    }
}

#[test]
fn bundled_community_maps_use_private_edgeone_api_and_asset_routes() {
    let snapshot = NetworkPolicy::bundled().unwrap();
    let maps = crate::repository_sources::SourceLocation::parse("maps.toml").unwrap();
    let index: toml::Value = toml::from_str(maps.bundled_text().unwrap()).unwrap();
    let sources = index["map_sources"].as_array().unwrap();
    let community = sources
        .iter()
        .find(|source| source.get("id").and_then(toml::Value::as_str) == Some("community-maps"))
        .unwrap();
    assert_eq!(community["provider"].as_str(), Some("github"));
    assert_eq!(community["mode"].as_str(), Some("release-tags"));
    let selection: NetworkPlanSelection = community["network_plan"].clone().try_into().unwrap();
    for region in ["cn", "global"] {
        let plan = snapshot
            .resolve(&Provider::Github, RepositoryKind::Map, region, &selection)
            .unwrap();
        assert_eq!(
            plan.id,
            if region == "cn" {
                "qingyuqingxue-map-private-cn"
            } else {
                "qingyuqingxue-map-private-global"
            }
        );
        assert_eq!(plan.access, Access::Private);
        assert_eq!(plan.api.cache_seconds, Some(60));
        let order = if region == "cn" {
            [
                "eo-cf-vercel-custom",
                "eo-cf-vercel",
                "eo-cf-remon",
                "eo-cf",
                "eo",
                "cf",
            ]
        } else {
            [
                "eo",
                "eo-cf",
                "eo-cf-remon",
                "cf",
                "eo-cf-vercel",
                "eo-cf-vercel-custom",
            ]
        };
        let api_route = order
            .map(|suffix| proxy_step(format!("gh-api-qingyu-private-{suffix}")))
            .to_vec();
        assert_eq!(plan.api.release_perpage, Some(30));
        for (route, expected, threads, max_parallelism, race) in [
            (&plan.api, api_route, 1, 5, false),
            (
                &plan.release,
                vec![
                    proxy_step("gh-release-qingyu-private-eo"),
                    proxy_step("gh-release-qingyu-private-eo-cf"),
                ],
                16,
                2,
                true,
            ),
            (&plan.raw, vec![Step::Direct], 1, 1, false),
        ] {
            assert_eq!(route.route, expected, "{region}: {expected:?}");
            assert_eq!(route.max_parallelism, max_parallelism);
            assert_eq!(route.race, race);
            assert_eq!(route.download_threads(), threads);
        }
        let avatars = plan.avatars.as_ref().unwrap();
        assert_eq!(
            avatars.route,
            [
                Step::Direct,
                proxy_step("cdn-akaere-avatar"),
                proxy_step("cors-isteed-avatar"),
                proxy_step("ghp-keleyaa-avatar"),
                proxy_step("cdn-crashmc-avatar"),
            ]
        );
        assert_eq!(avatars.max_parallelism, 5);
    }
    assert!(sources.iter().all(|source| {
        source.get("url").and_then(toml::Value::as_str) != Some("maps/maps-qingyuqingxue.toml")
    }));
}

#[test]
fn api_options_can_be_overridden_without_changing_the_base_plan() {
    let (index, documents, plans) = fixture();
    let policy = NetworkPolicy::parse(&index, &documents, &plans).unwrap();
    let selection: NetworkPlanSelection = toml::from_str(
        "mainland = { id = 'test', api = { cache_seconds = 45, release_perpage = 10, max_parallelism = 2 } }",
    )
    .unwrap();
    let overridden = policy
        .resolve(&Provider::Github, RepositoryKind::Mod, "cn", &selection)
        .unwrap();
    assert_eq!(overridden.api.cache_seconds, Some(45));
    assert_eq!(overridden.api.release_perpage, Some(10));
    assert_eq!(overridden.api.max_parallelism, 2);
    assert_eq!(overridden.release.cache_seconds, None);
    let base = &policy.plans["test"].api;
    assert_eq!(base.cache_seconds, Some(60));
    assert_eq!(base.release_perpage, None);
    assert_eq!(base.max_parallelism, 1);
}

#[test]
fn cache_seconds_cannot_be_set_on_non_api_routes() {
    let (index, documents, plans) = fixture();
    let invalid = plans.replace(
        "[request_plans.release]\nroute = [{kind = \"direct\"}]\nmax_parallelism = 1",
        "[request_plans.release]\nroute = [{kind = \"direct\"}]\nmax_parallelism = 1\ncache_seconds = 45",
    );
    assert!(NetworkPolicy::parse(&index, &documents, &invalid).is_err());
}

#[test]
fn unknown_fields_versions_and_broken_document_closures_fail() {
    let (index, documents, plans) = fixture();
    assert!(NetworkPolicy::parse(&index, &documents, &plans).is_ok());
    for bad in [
        "",
        "<html>bad</html>",
        "schema_version = 2",
        "schema_version = 1\nunknown = 0",
    ] {
        assert!(NetworkPolicy::parse(bad, &documents, &plans).is_err());
    }
    assert!(NetworkPolicy::parse(&index, &BTreeMap::new(), &plans).is_err());
    let mut extra = documents.clone();
    extra.insert("proxies/other.toml".into(), "schema_version = 1".into());
    assert!(NetworkPolicy::parse(&index, &extra, &plans).is_err());
    assert!(
        NetworkPolicy::parse(&index, &documents, &(plans.clone() + "\nunknown = true")).is_err()
    );
    assert!(
        NetworkPolicy::parse(
            &index,
            &documents,
            &plans.replace("schema_version = 1", "schema_version = 2")
        )
        .is_err()
    );
}

#[test]
fn index_cannot_escape_trusted_configuration_root_or_execute_scripts() {
    for path in [
        "../api.toml",
        "proxies/../api.toml",
        "proxies//api.toml",
        "proxies/./api.toml",
        "proxies/%2e%2e/api.toml",
        "proxies/a.toml?x=1",
        "https://bad.example/a.toml",
        "C:\\api.toml",
        "proxies/a.user.js",
    ] {
        let index = format!("schema_version = 1\n[[proxy_sources]]\nid = 'test'\nurl = '{path}'");
        assert!(proxy_documents(&index).is_err(), "{path}");
    }
    let (index, _, _) = fixture();
    assert!(
        proxy_documents(&(index + "\n[[proxy_sources]]\nid = 'api'\nurl = 'proxies/api.toml'"))
            .is_err()
    );
}

#[test]
fn token_capabilities_and_template_authorities_are_not_source_controlled() {
    let (index, documents, plans) = fixture();
    let original = &documents["proxies/api.toml"];
    for (from, to) in [
        ("https://proxy.example", "http://proxy.example"),
        ("https://proxy.example", "https://user:pass@proxy.example"),
        ("https://proxy.example", "https://{owner}.example"),
        ("{url_path}", "{unknown}"),
        ("{url_path}", "{url_path}?token=secret"),
        ("{url_path}", "{url_path}#fragment"),
        ("matching_platform_token", "none"),
        ("matching_platform_token", "arbitrary_cookie"),
        ("intent = \"api\"", "intent = \"release\""),
    ] {
        let mut modified = documents.clone();
        modified.insert("proxies/api.toml".into(), original.replace(from, to));
        assert!(
            NetworkPolicy::parse(&index, &modified, &plans).is_err(),
            "{from} -> {to}"
        );
    }
}

#[test]
fn plan_references_enforce_provider_intent_access_and_concurrency() {
    let (index, documents, plans) = fixture();
    for (from, to) in [
        ("id = \"test-api\"", "id = \"missing\""),
        ("provider = \"github\"", "provider = \"gitee\""),
        ("access = \"public\"", "access = \"private\""),
        ("kind = \"official\"", "kind = \"direct\""),
        ("kind = \"direct\"", "kind = \"official\""),
        ("kind = \"direct\"", "kind = \"proxy\", id = \"test-api\""),
        ("max_parallelism = 1", "max_parallelism = 0"),
        ("max_parallelism = 1", "max_parallelism = 4"),
        ("max_parallelism = 1", "max_parallelism = 2\nrace = true"),
        ("kind = \"official\"", "kind = \"unknown\""),
        ("route = [{kind = \"direct\"}]", "route = []"),
        (
            "route = [{kind = \"direct\"}]",
            "route = [{kind = \"direct\"}, {kind = \"direct\"}]",
        ),
    ] {
        assert!(
            NetworkPolicy::parse(&index, &documents, &plans.replace(from, to)).is_err(),
            "{from} -> {to}"
        );
    }
    let mut disabled = documents.clone();
    *disabled.get_mut("proxies/api.toml").unwrap() += "enabled = false\n";
    assert!(NetworkPolicy::parse(&index, &disabled, &plans).is_err());
}

#[test]
fn empty_registry_and_plans_are_an_explicit_valid_clear() {
    let clear =
        NetworkPolicy::parse("schema_version = 1", &BTreeMap::new(), "schema_version = 1").unwrap();
    assert_eq!(clear, NetworkPolicy::default());
}

#[test]
fn duplicate_proxy_and_plan_ids_cannot_shadow_previous_definitions() {
    let (index, mut documents, plans) = fixture();
    let proxy = documents["proxies/api.toml"]
        .split_once("[[proxies]]")
        .unwrap()
        .1
        .to_owned();
    documents
        .get_mut("proxies/api.toml")
        .unwrap()
        .push_str(&format!("\n[[proxies]]{proxy}"));
    assert!(NetworkPolicy::parse(&index, &documents, &plans).is_err());
    let (index, documents, plans) = fixture();
    let duplicate = format!(
        "{plans}\n[[request_plans]]{}",
        plans.split_once("[[request_plans]]").unwrap().1
    );
    assert!(NetworkPolicy::parse(&index, &documents, &duplicate).is_err());
    assert!(proxy_documents(&" ".repeat(1024 * 1024 + 1)).is_err());
}

#[test]
fn defaults_are_selected_by_provider_kind_and_region() {
    let policy = NetworkPolicy::bundled().unwrap();
    for provider in [Provider::Github, Provider::Gitee, Provider::Gitcode] {
        for kind in [RepositoryKind::Mod, RepositoryKind::Map] {
            for region in ["cn", "global"] {
                let plan = policy
                    .resolve(&provider, kind, region, &NetworkPlanSelection::default())
                    .unwrap();
                assert_eq!(plan.provider, provider);
                assert!(plan.kinds.contains(&kind));
                let expected = match (provider.clone(), region) {
                    (Provider::Github, "cn") => "github-cn",
                    (Provider::Github, _) => "github-global",
                    (Provider::Gitee, _) => "gitee-public",
                    (Provider::Gitcode, _) => "gitcode-public",
                };
                assert_eq!(plan.id, expected);
                let (release, raw) = match expected {
                    "github-cn" => (
                        MAINLAND_RELEASE_PROXIES
                            .map(proxy_step)
                            .into_iter()
                            .chain([Step::Direct])
                            .collect::<Vec<_>>(),
                        MAINLAND_RAW_PROXIES
                            .map(proxy_step)
                            .into_iter()
                            .chain([Step::Direct])
                            .collect::<Vec<_>>(),
                    ),
                    "github-global" => (
                        vec![
                            Step::Direct,
                            proxy_step("gh-release-public-eo-cf"),
                            proxy_step("gh-release-public-eo"),
                        ],
                        vec![
                            Step::Direct,
                            proxy_step("gh-raw-public-eo-cf"),
                            proxy_step("gh-raw-public-eo"),
                        ],
                    ),
                    _ => (vec![Step::Direct], vec![Step::Direct]),
                };
                let threads = match expected {
                    "github-cn" | "github-global" => 16,
                    _ => 1,
                };
                for (route, steps) in [(&plan.release, release), (&plan.raw, raw)] {
                    assert_eq!(route.route, steps, "{expected}: {kind:?} / {region}");
                    assert!(!route.race);
                    assert_eq!(route.max_parallelism, 1);
                    assert_eq!(route.download_threads, Some(threads));
                    assert_eq!(route.download_threads(), threads);
                }
            }
        }
    }
}

#[test]
fn sparse_overrides_inherit_and_explicit_ids_reset_parent_overrides() {
    let (index, mut documents, plans) = fixture();
    documents.get_mut("proxies/api.toml").unwrap().push_str(
        r#"
[[proxies]]
id = "test-raw"
name = "Test raw"
provider = "github"
intent = "raw"
access = "public"
template = "https://raw-proxy.example/{url_path}"
token_transport = "none"
"#,
    );
    let policy = NetworkPolicy::parse(&index, &documents, &plans).unwrap();
    let parent: NetworkPlanSelection = toml::from_str(
        r#"
mainland = { id = "test", raw = { route = [{kind = "proxy", id = "test-raw"}], download_threads = 8 } }
international = "test"
"#,
    )
    .unwrap();
    let child: NetworkPlanSelection = toml::from_str(
        "mainland = { release = { download_threads = 4, race = false, max_parallelism = 1 } }",
    )
    .unwrap();
    let merged = child.inherit(&parent);
    let plan = policy
        .resolve(&Provider::Github, RepositoryKind::Mod, "cn", &merged)
        .unwrap();
    assert_eq!(plan.id, "test");
    assert_eq!(plan.raw.route, [proxy_step("test-raw")]);
    assert_eq!(plan.raw.download_threads(), 8);
    assert_eq!(plan.release.download_threads(), 4);
    let international = policy
        .resolve(&Provider::Github, RepositoryKind::Mod, "global", &merged)
        .unwrap();
    assert_eq!(international.id, "test");
    assert_eq!(international.raw.route, [Step::Direct]);
    assert_eq!(international.raw.download_threads(), 1);

    let fresh: NetworkPlanSelection = toml::from_str("mainland = 'test'").unwrap();
    let plan = policy
        .resolve(
            &Provider::Github,
            RepositoryKind::Mod,
            "cn",
            &fresh.inherit(&merged),
        )
        .unwrap();
    assert_eq!(plan.release.route, [Step::Direct]);
    assert_eq!(plan.release.download_threads(), 1);
    assert!(!plan.release.race);
    assert_eq!(plan.raw.route, [Step::Direct]);
    assert_eq!(plan.raw.download_threads(), 1);

    let route: NetworkPlanSelection =
        toml::from_str("mainland = { raw = { route = [{kind = 'direct'}] } }").unwrap();
    let plan = policy
        .resolve(
            &Provider::Github,
            RepositoryKind::Mod,
            "cn",
            &route.inherit(&parent),
        )
        .unwrap();
    assert_eq!(plan.raw.route, [Step::Direct]);
    assert_eq!(plan.raw.download_threads(), 8);
}

#[test]
fn race_thread_defaults_respect_explicit_limits_and_sequential_overrides() {
    let mut policy = NetworkPolicy::bundled().unwrap();
    let plan_id = policy
        .plan("github-cn", &Provider::Github)
        .unwrap()
        .id
        .clone();
    policy
        .plans
        .get_mut(&plan_id)
        .unwrap()
        .release
        .download_threads = None;
    for (overrides, expected) in [
        ("race = true, max_parallelism = 2", 4),
        ("race = true, max_parallelism = 2, download_threads = 1", 1),
        ("race = true, max_parallelism = 2, download_threads = 4", 4),
        ("race = true, max_parallelism = 3", 1),
        ("race = true, max_parallelism = 3, download_threads = 2", 2),
        (
            "race = true, max_parallelism = 2, download_threads = 32",
            32,
        ),
        ("race = false, max_parallelism = 1", 1),
        (
            "race = false, max_parallelism = 1, download_threads = 64",
            64,
        ),
    ] {
        let selection =
            toml::from_str(&format!("mainland = {{ release = {{ {overrides} }} }}")).unwrap();
        let plan = policy
            .resolve(&Provider::Github, RepositoryKind::Mod, "cn", &selection)
            .unwrap();
        assert_eq!(plan.release.download_threads(), expected, "{overrides}");
    }
}

#[test]
fn effective_overrides_reject_wrong_provider_kind_threads_and_proxy_intent() {
    let policy = NetworkPolicy::bundled().unwrap();
    for text in [
        "mainland = 'does-not-exist'",
        "mainland = 'gitcode-public'",
        "mainland = 'qingyuqingxue-map-cn'",
        "mainland = { release = { race = true, max_parallelism = 2, download_threads = 33 } }",
        "mainland = { release = { race = true, max_parallelism = 3, download_threads = 22 } }",
        "mainland = { release = { download_threads = 4294967295 } }",
        "mainland = { release = { download_threads = 0 } }",
        "mainland = { release = { download_threads = 65 } }",
        "mainland = { api = { download_threads = 2 } }",
        "mainland = { release = { route = [] } }",
        "mainland = { release = { route = [{kind = 'proxy', id = 'oc2ghapi-cf'}] } }",
        "mainland = { release = { race = false, max_parallelism = 2 } }",
    ] {
        let selection: NetworkPlanSelection = toml::from_str(text).unwrap();
        assert!(
            policy
                .resolve(&Provider::Github, RepositoryKind::Mod, "cn", &selection)
                .is_err(),
            "{text}"
        );
    }
    for text in [
        "public = 'github-public'",
        "mainland = { release = { threads = 8 } }",
    ] {
        assert!(toml::from_str::<NetworkPlanSelection>(text).is_err());
    }
}

#[test]
fn default_table_rejects_duplicate_keys_missing_ids_and_mismatched_kind() {
    let (index, documents, plans) = fixture();
    let valid = "\n[[default_plans]]\ntype = 'mod'\nprovider = 'github'\nmainland = 'test'\ninternational = 'test'\n";
    assert!(NetworkPolicy::parse(&index, &documents, &(plans.clone() + valid)).is_ok());
    for text in [
        plans.clone() + valid + valid,
        plans.clone() + &valid.replace("mainland = 'test'", "mainland = 'unknown'"),
        plans + &valid.replace("type = 'mod'", "type = 'map'"),
    ] {
        assert!(NetworkPolicy::parse(&index, &documents, &text).is_err());
    }
}

#[test]
fn shared_type_lists_cover_both_roles_and_legacy_scalar_types_still_work() {
    let (index, documents, plans) = fixture();
    let shared = plans.replace(
        "provider = \"github\"",
        "type = [\"mod\", \"map\"]\nprovider = \"github\"",
    ) + "\n[[default_plans]]\ntype = ['mod', 'map']\nprovider = 'github'\nmainland = 'test'\ninternational = 'test'\n";
    let policy = NetworkPolicy::parse(&index, &documents, &shared).unwrap();
    for kind in [RepositoryKind::Mod, RepositoryKind::Map] {
        let resolved = policy
            .resolve(
                &Provider::Github,
                kind,
                "global",
                &NetworkPlanSelection::default(),
            )
            .unwrap();
        assert_eq!(resolved.id, "test");
        assert_eq!(resolved.kinds, [RepositoryKind::Mod, RepositoryKind::Map]);
    }
    let scalar = shared
        .replace("[\"mod\", \"map\"]", "\"mod\"")
        .replace("['mod', 'map']", "'mod'");
    let policy = NetworkPolicy::parse(&index, &documents, &scalar).unwrap();
    assert_eq!(policy.plans["test"].kinds, [RepositoryKind::Mod]);
    assert!(
        policy
            .resolve(
                &Provider::Github,
                RepositoryKind::Map,
                "global",
                &NetworkPlanSelection::default()
            )
            .is_err()
    );
}

#[test]
fn shared_type_lists_reject_empty_duplicate_unknown_and_overlapping_defaults() {
    let (index, documents, plans) = fixture();
    let typed = plans.replace(
        "provider = \"github\"",
        "type = [\"mod\", \"map\"]\nprovider = \"github\"",
    );
    let default = "\n[[default_plans]]\ntype = ['mod', 'map']\nprovider = 'github'\nmainland = 'test'\ninternational = 'test'\n";
    for bad in ["[]", "['mod', 'mod']", "['mod', 'unknown']", "true"] {
        let bad_plan = typed.replace("[\"mod\", \"map\"]", bad);
        assert!(
            NetworkPolicy::parse(&index, &documents, &bad_plan).is_err(),
            "plan: {bad}"
        );
        let bad_default = default.replace("['mod', 'map']", bad);
        assert!(
            NetworkPolicy::parse(&index, &documents, &(typed.clone() + &bad_default)).is_err(),
            "default: {bad}"
        );
    }
    let overlapping = default.replace("['mod', 'map']", "'map'");
    assert!(
        NetworkPolicy::parse(
            &index,
            &documents,
            &(typed.clone() + default + &overlapping)
        )
        .is_err()
    );
    // A shared default must be supported by both referenced request plans.
    assert!(NetworkPolicy::parse(&index, &documents, &(plans + default)).is_err());
    // Two deliberately separate defaults with disjoint roles remain valid.
    let disjoint = default.replace("['mod', 'map']", "'mod'") + &overlapping;
    assert!(NetworkPolicy::parse(&index, &documents, &(typed + &disjoint)).is_ok());
}

#[test]
fn merged_builtin_plans_keep_legacy_references_without_duplicate_plans() {
    let policy = NetworkPolicy::bundled().unwrap();
    assert_eq!(policy.plans.len(), 6);
    for (provider, name, legacy) in [
        (Provider::Github, "github-global", "github-public"),
        (Provider::Github, "github-cn", "github-mainland"),
        (Provider::Gitee, "gitee-public", "gitee-public"),
        (Provider::Gitcode, "gitcode-public", "gitcode-public"),
    ] {
        let plan = policy.plan(name, &provider).unwrap();
        assert_eq!(plan.kinds, [RepositoryKind::Mod, RepositoryKind::Map]);
        for id in [name, legacy] {
            assert_eq!(policy.plan(id, &provider).unwrap(), plan);
            for kind in ["mod", "map"] {
                assert_eq!(
                    policy.plan(&format!("{id}-{kind}"), &provider).unwrap(),
                    plan
                );
            }
        }
    }
    let special = policy
        .plan("qingyuqingxue-map-cn", &Provider::Github)
        .unwrap();
    let legacy_special = policy
        .plan("qingyuqingxue-map-proxy-only", &Provider::Github)
        .unwrap();
    assert_eq!(legacy_special, special);
    assert_eq!(special.kinds, [RepositoryKind::Map]);
    let old_reference: NetworkPlanSelection = toml::from_str(
        "international = { id = 'github-public-map', release = { download_threads = 4, race = false, max_parallelism = 1 } }",
    )
    .unwrap();
    let resolved = policy
        .resolve(
            &Provider::Github,
            RepositoryKind::Map,
            "global",
            &old_reference,
        )
        .unwrap();
    assert_eq!(
        resolved.id,
        policy.plan("github-global", &Provider::Github).unwrap().id
    );
    assert_eq!(resolved.release.download_threads(), 4);
}

#[test]
fn explicit_api_routes_keep_published_proxy_ids_after_the_rename() {
    let policy = NetworkPolicy::bundled().unwrap();
    for (provider, prefix) in [
        (Provider::Github, "gh"),
        (Provider::Gitee, "gt"),
        (Provider::Gitcode, "gc"),
    ] {
        let current = format!("{prefix}-api-public-eo-cf");
        let published = format!("{prefix}-api-public-eo");
        let previous = format!("{prefix}api-public-eo");
        let aliases = [
            (current.clone(), current.clone()),
            (published.clone(), published),
            (previous, current.clone()),
            (format!("oc2{prefix}api-eo"), current.clone()),
            (format!("oc2{prefix}api-edgeone"), current.clone()),
            (format!("oc2{prefix}api-cf"), current.clone()),
            (format!("oc2{prefix}api-cloudflare"), current.clone()),
        ];
        for (id, expected) in aliases {
            let selection = toml::from_str(&format!(
                "mainland = {{ api = {{ route = [{{kind = 'proxy', id = '{id}'}}] }} }}"
            ))
            .unwrap();
            let plan = policy
                .resolve(&provider, RepositoryKind::Mod, "cn", &selection)
                .unwrap();
            assert_eq!(plan.api.route, [proxy_step(expected.as_str())], "{id}");
        }
    }
}

#[test]
fn explicit_route_overrides_accept_published_proxy_ids_after_the_rename() {
    let policy = NetworkPolicy::bundled().unwrap();
    let selection: NetworkPlanSelection = toml::from_str(
        "mainland = { release = { route = [{kind = 'proxy', id = 'oc2gh-release-public-edgeone'}] } }",
    )
    .unwrap();
    let plan = policy
        .resolve(&Provider::Github, RepositoryKind::Mod, "cn", &selection)
        .unwrap();
    assert_eq!(plan.release.route, [proxy_step("gh-release-public-eo-cf")]);
    let duplicate: NetworkPlanSelection = toml::from_str(
        "mainland = { release = { route = [{kind = 'proxy', id = 'gh-release-public-eo-cf'}, {kind = 'proxy', id = 'gh-release-public-eo-cf'}] } }",
    )
    .unwrap();
    assert!(
        policy
            .resolve(&Provider::Github, RepositoryKind::Mod, "cn", &duplicate)
            .is_err()
    );
}

#[test]
fn aliases_cannot_collide_with_plan_ids_or_each_other() {
    let (index, documents, plans) = fixture();
    for aliases in ["['test']", "['legacy', 'legacy']", "['bad/id']"] {
        let bad = plans.replace(
            "id = \"test\"",
            &format!("id = \"test\"\naliases = {aliases}"),
        );
        assert!(NetworkPolicy::parse(&index, &documents, &bad).is_err());
    }
    let second = plans
        .split_once("[[request_plans]]")
        .unwrap()
        .1
        .replace("id = \"test\"", "id = \"second\"\naliases = ['test']");
    assert!(
        NetworkPolicy::parse(
            &index,
            &documents,
            &format!("{plans}\n[[request_plans]]{second}")
        )
        .is_err()
    );
}
