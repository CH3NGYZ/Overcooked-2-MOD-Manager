use super::progress::SourceObserver;
use super::{MapSourceContext, document::parse_document, release_tags::load_release_tag_maps};
use super::{releases::fetch_map_release_data, state::SourceLabel};
use crate::models::Provider;
use crate::repository_sources::SourceLocation;
use std::io::{Read, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

fn response(version: u32) -> String {
    let mut releases = (0..2).map(|i| serde_json::json!({
        "tag_name": format!("map{i}"),
        "body": format!("Updated {version}\n<!-- oc2-map\nlevel_set_name = 'Map{i}'\nauthor = 'A'\nasset = 'map{i}_v${{version}}.zip'\n[[asset_versions]]\nmapset_version = '{version}.0'\ninfo_version = '{version}.1'\n-->"),
        "assets": [{"name": format!("map{i}_v{version}.0.zip"), "type":"attach", "size":1,
            "browser_download_url":format!("https://gitcode.com/u/b/releases/download/map{i}/map{i}_v{version}.0.zip")}]
    })).collect::<Vec<_>>();
    releases.push(serde_json::json!({
        "tag_name":"map-excluded",
        "body":"<!-- oc2-map\nlevel_set_name = ' Map excluded '\nlevel_set_name_zh = '无可下载包'\nauthor = ' Author '\nasset = 'map.zip'\n-->",
        "assets":[]
    }));
    releases.push(serde_json::json!({
        "tag_name":"regular-release", "body":"No map declaration", "assets":[]
    }));
    serde_json::to_string(&releases).unwrap()
}

#[tokio::test]
async fn source_cards_and_checks_share_bundle_http_snapshot_and_reparse_current_note() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let stopped = Arc::new(AtomicBool::new(false));
    let seen = requests.clone();
    let stop = stopped.clone();
    let server = std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            socket
                .set_write_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut bytes = Vec::new();
            while !bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                let mut buf = [0; 1024];
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
            }
            let version = {
                let mut seen = seen.lock().unwrap();
                seen.push(String::from_utf8(bytes).unwrap());
                seen.len() as u32
            };
            let body = response(version);
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let outcome = async {
        let origin = SourceLocation::parse("maps.toml").unwrap();
        let document = parse_document(
            r#"
[[map_sources]]
id='bundle'
mode='release-tags'
provider='gitcode'
username='u'
repository='b'
"#,
            &origin,
            &Default::default(),
        )
        .unwrap();
        let declaration = &document.map_sources[0];
        let mut label = SourceLabel::default().child(declaration);
        label.note_i18n.insert("en".into(), "Source only".into());
        label.regions.push("cn".into());
        let cache = crate::release_cache::RepoReleaseCache::default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let config = crate::config::default_config();
        let observer = SourceObserver::new("global", |_| {});
        let ctx = MapSourceContext {
            observer: Some(&observer),
            cache: &cache,
            client: &client,
            config: &config,
            github_token: None,
            gitee_token: None,
            gitcode_token: None,
            pass_id: Some("source"),
            force: false,
            previous: &[],
        };
        acquire(&ctx, address).await;
        let maps = load_release_tag_maps(declaration, &label, false, &origin, &ctx)
            .await
            .unwrap();
        assert_eq!(maps.len(), 2);
        assert!(maps.iter().all(|map| map.release_derived));
        let settled = observer.finish(maps.iter().map(super::view::map_to_info).collect());
        assert_eq!(settled.maps.len(), 2);
        assert_eq!(
            serde_json::to_value(settled.excluded_map_identities).unwrap(),
            serde_json::json!([{"source_id":"bundle", "level_set_name":"Map excluded",
                "level_set_name_zh":"无可下载包", "author":"Author"}])
        );
        let started = std::time::Instant::now();
        for (map, pass) in maps.iter().zip(["card-a", "card-b"]) {
            let ctx = MapSourceContext {
                pass_id: Some(pass),
                ..ctx
            };
            let fresh = fetch_map_release_data(&ctx, map).await.unwrap();
            assert_eq!(fresh.cached_releases[0].tag_name, "1.0");
            assert_eq!(fresh.source_note_i18n, map.source_note_i18n);
            assert_eq!(fresh.source_regions, map.source_regions);
        }
        assert_eq!(
            requests.lock().unwrap().len(),
            1,
            "source then cards must not request HTTP again"
        );
        println!(
            "bundle cache: two cards elapsed_ms={}",
            started.elapsed().as_millis()
        );
        let ctx = MapSourceContext {
            pass_id: Some("full-force"),
            force: true,
            ..ctx
        };
        acquire(&ctx, address).await;
        let ctx = MapSourceContext {
            force: false,
            ..ctx
        };
        let first_forced = load_release_tag_maps(declaration, &label, false, &origin, &ctx)
            .await
            .unwrap();
        let same_pass = fetch_map_release_data(&ctx, &maps[0]).await.unwrap();
        assert_eq!(
            requests.lock().unwrap().len(),
            2,
            "overlapping pass shares fetch"
        );
        assert_eq!(same_pass.latest_mapset_version.as_deref(), Some("2.0"));
        assert_eq!(same_pass.latest_info_version.as_deref(), Some("2.1"));
        assert_eq!(same_pass.cached_releases[0].tag_name, "2.0");
        assert_eq!(first_forced[0].cached_releases[0].tag_name, "2.0");
        let forced_ctx = MapSourceContext { force: true, ..ctx };
        acquire(&forced_ctx, address).await;
        assert_eq!(
            requests.lock().unwrap().len(),
            3,
            "completed force fetches again"
        );
        let forced_ctx = MapSourceContext {
            force: false,
            ..forced_ctx
        };
        let second_forced = load_release_tag_maps(declaration, &label, false, &origin, &forced_ctx)
            .await
            .unwrap();
        assert_eq!(requests.lock().unwrap().len(), 3);
        assert_eq!(second_forced[0].cached_releases[0].tag_name, "3.0");
        let fresh = load_release_tag_maps(declaration, &label, false, &origin, &forced_ctx)
            .await
            .unwrap();
        assert_eq!(requests.lock().unwrap().len(), 3);
        assert_eq!(fresh[0].cached_releases[0].tag_name, "3.0");
        let same_pass = fetch_map_release_data(&ctx, &maps[0]).await.unwrap();
        assert_eq!(same_pass.latest_mapset_version.as_deref(), Some("3.0"));
        assert_eq!(same_pass.latest_info_version.as_deref(), Some("3.1"));
        assert_eq!(same_pass.cached_releases[0].tag_name, "3.0");
        let ctx = MapSourceContext {
            pass_id: Some("later-card"),
            force: false,
            ..ctx
        };
        assert_eq!(
            fetch_map_release_data(&ctx, &maps[1])
                .await
                .unwrap()
                .latest_mapset_version
                .as_deref(),
            Some("3.0")
        );
        assert_eq!(requests.lock().unwrap().len(), 3);
        cache.expire_for_test(&fixture_cache_key(&ctx));
        acquire(&ctx, address).await;
        let expired = fetch_map_release_data(&ctx, &maps[0]).await.unwrap();
        assert_eq!(requests.lock().unwrap().len(), 4);
        assert_eq!(expired.latest_mapset_version.as_deref(), Some("4.0"));
        let cached = load_release_tag_maps(declaration, &label, false, &origin, &ctx)
            .await
            .unwrap();
        assert_eq!(cached[0].latest_mapset_version.as_deref(), Some("4.0"));
        assert_eq!(requests.lock().unwrap().len(), 4);
    }
    .await;
    stopped.store(true, Ordering::Relaxed);
    server.join().unwrap();
    outcome
}

// Replace only the external API boundary with loopback HTTP. Source/card
// consumers below still execute the real cache, note parser and projections.
async fn acquire(ctx: &MapSourceContext<'_>, address: std::net::SocketAddr) {
    ctx.cache
        .list(fixture_cache_key(ctx), ctx.pass_id, ctx.force, || async {
            let value = ctx
                .client
                .get(format!("http://{address}/releases"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            crate::releases::parse_release_json(&value, &Provider::Gitcode)
                .map_err(|error| error.to_string())
        })
        .await
        .unwrap();
}

fn fixture_cache_key(ctx: &MapSourceContext<'_>) -> String {
    let repo = crate::releases::RepositoryRequest {
        id: "bundle".into(),
        provider: Provider::Gitcode,
        username: "u".into(),
        repository: "b".into(),
        kind: crate::models::RepositoryKind::Map,
        network_plan: Default::default(),
        source_id: None,
    };
    crate::releases::release_cache_key_for_test(&repo, &ctx.config.region, None)
}
