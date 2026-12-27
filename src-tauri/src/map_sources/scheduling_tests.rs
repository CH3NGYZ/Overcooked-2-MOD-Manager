use super::*;
use crate::map_sources::progress::{MapTreeProgress, SourceObserver};
use crate::models::Provider;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[tokio::test]
async fn fast_document_is_published_before_an_earlier_slow_document() {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = SourceLocation::parse(&format!(
        "http://{}/root.toml",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let (unblock, blocked) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut slow = None;
        let mut fast = false;
        for _ in 0..3 {
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "missing document request"
                        );
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            loop {
                let mut header = String::new();
                assert!(reader.read_line(&mut header).unwrap() > 0);
                if header == "\r\n" {
                    break;
                }
            }
            let body = match request.split_whitespace().nth(1).unwrap() {
                "/root.toml" => {
                    "[[map_sources]]\nid='slow-doc'\nurl='slow.toml'\n[[map_sources]]\nid='fast-doc'\nurl='fast.toml'\n"
                }
                "/slow.toml" => {
                    assert!(slow.replace(socket).is_none());
                    continue;
                }
                "/fast.toml" => {
                    assert!(!fast);
                    fast = true;
                    "[[maps]]\nlevel_set_name='Fast'\nusername='u'\nrepository='r'\nasset_rules=[{type='glob',value='*.zip'}]\n"
                }
                path => panic!("unexpected request {path}"),
            };
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
        blocked.recv_timeout(Duration::from_secs(10)).unwrap();
        let body = "[[maps]]\nlevel_set_name='Slow'\nusername='u'\nrepository='r'\nasset_rules=[{type='glob',value='*.zip'}]\n";
        write!(
            slow.unwrap(),
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let (published, mut events) = tokio::sync::mpsc::unbounded_channel();
    let observer = SourceObserver::new("global", move |event| {
        if event
            .maps
            .iter()
            .any(|map| map.source_id.as_deref() == Some("fast-doc"))
        {
            let _ = published.send(event);
        }
    });
    let config = crate::config::default_config();
    let cache = crate::release_cache::RepoReleaseCache::default();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let ctx = MapSourceContext {
        observer: Some(&observer),
        cache: &cache,
        client: &client,
        config: &config,
        github_token: None,
        gitee_token: None,
        gitcode_token: None,
        pass_id: None,
        force: false,
        previous: &[],
    };
    let label = SourceLabel {
        id: "root".into(),
        ..Default::default()
    };
    let root = SourceNode {
        id: label.id.clone(),
        parent_id: None,
        label: String::new(),
        label_i18n: Default::default(),
        note_i18n: Default::default(),
        url: origin.address(),
        status: "pending".into(),
        error: None,
    };
    observer.register(SourceTarget {
        sequence: 0,
        node: root.clone(),
        origin: origin.clone(),
        label: label.clone(),
        builtin: false,
        depth: 0,
        declaration: None,
    });
    observer.declare(root);
    let mut visited = HashSet::new();
    let mut maps = Vec::new();
    {
        let load = load_document_and_releases(
            origin,
            &label,
            None,
            false,
            "global",
            0,
            &mut visited,
            &mut maps,
            &ctx,
            false,
        );
        tokio::pin!(load);
        tokio::select! {
            result = &mut load => panic!("tree completed before slow response: {result:?}"),
            event = tokio::time::timeout(Duration::from_secs(5), events.recv()) => {
                let event = event.expect("slow document blocked the fast map").unwrap();
                assert_eq!(event.nodes.iter().map(|node| (node.id.as_str(), node.status.as_str())).collect::<Vec<_>>(), [("root", "ready"), ("slow-doc", "loading"), ("fast-doc", "ready")]);
                assert_eq!(event.maps.len(), 1);
            }
        }
        unblock.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), &mut load)
            .await
            .unwrap()
            .unwrap();
    }
    server.join().unwrap();
    assert_eq!(
        maps.iter()
            .map(|map| map.source_id.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["slow-doc", "fast-doc"]
    );
}

fn release(name: &str) -> Vec<crate::models::ReleaseInfo> {
    serde_json::from_value(serde_json::json!([{
        "tag_name": name, "name": name, "prerelease": false, "draft": false,
        "body": format!("<!-- oc2-map\nlevel_set_name = '{name}'\nauthor = 'A'\n-->"),
        "assets": [{"name": format!("{name}_v2.0.zip"), "size": 1,
            "download_url": "https://example.invalid/map.zip"}]
    }]))
    .unwrap()
}

fn target(id: &str, provider: Provider, observer: &SourceObserver) -> SourceTarget {
    let declaration = serde_json::from_value(serde_json::json!({
        "id": id, "mode": "release-tags", "provider": provider,
        "username": "scheduling-fixture", "repository": id,
    }))
    .unwrap();
    let label = SourceLabel::default().child(&declaration);
    let node = SourceNode {
        id: id.into(),
        parent_id: None,
        label: id.into(),
        label_i18n: Default::default(),
        note_i18n: Default::default(),
        url: String::new(),
        status: "pending".into(),
        error: None,
    };
    let target = SourceTarget {
        node: node.clone(),
        sequence: 0,
        origin: SourceLocation::parse("maps.toml").unwrap(),
        label,
        builtin: false,
        depth: 1,
        declaration: Some(declaration),
    };
    observer.register(target.clone());
    observer.declare(node);
    target
}

fn key(target: &SourceTarget, config: &crate::models::AppConfig) -> String {
    let request =
        super::super::release_tags::declaration_request(target.declaration.as_ref().unwrap());
    crate::releases::release_cache_key_for_test(&request, &config.region, None)
}

#[tokio::test]
async fn slow_release_sources_do_not_block_a_known_version_on_another_provider() {
    let events = Arc::new(Mutex::new(Vec::<MapTreeProgress>::new()));
    let capture = events.clone();
    let (published, mut received) = tokio::sync::mpsc::unbounded_channel();
    let observer = SourceObserver::new("global", move |event| {
        if event
            .maps
            .iter()
            .any(|map| map.source_id.as_deref() == Some("fast"))
        {
            let _ = published.send(());
        }
        capture.lock().unwrap().push(event);
    });
    // More blocked sources than one provider's worker limit must leave the
    // other provider eligible. The cache producer is the controlled API seam.
    let mut targets = (0..5)
        .map(|i| target(&format!("slow-{i}"), Provider::Github, &observer))
        .collect::<Vec<_>>();
    let fast = target("fast", Provider::Gitcode, &observer);
    let config = crate::config::default_config();
    let cache = crate::release_cache::RepoReleaseCache::default();
    cache
        .list(key(&fast, &config), None, false, || async {
            Ok(release("fast"))
        })
        .await
        .unwrap();
    let (release_slow, _) = tokio::sync::watch::channel(false);
    let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
    let producers = targets
        .iter()
        .map(|target| {
            let key = key(target, &config);
            let mut wait = release_slow.subscribe();
            let started = started.clone();
            let cache = &cache;
            async move {
                cache
                    .list(key, Some("schedule-test"), false, || async {
                        started.send(()).unwrap();
                        wait.changed().await.unwrap();
                        Ok(Vec::new())
                    })
                    .await
                    .unwrap();
            }
        })
        .collect::<Vec<_>>();
    targets.push(fast);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let ctx = MapSourceContext {
        observer: Some(&observer),
        cache: &cache,
        client: &client,
        config: &config,
        github_token: None,
        gitee_token: None,
        gitcode_token: None,
        pass_id: Some("schedule-test"),
        force: false,
        previous: &[],
    };
    let producers = async {
        futures_util::future::join_all(producers).await;
    };
    let check = async {
        for _ in 0..5 {
            starts.recv().await.unwrap();
        }
        let mut collected = Vec::new();
        {
            let load = load_deferred(targets, &mut collected, &ctx, "global");
            tokio::pin!(load);
            tokio::select! {
                _ = &mut load => panic!("slow sources completed before release"),
                result = tokio::time::timeout(Duration::from_secs(3), received.recv()) => {
                    result.expect("known version was blocked by unfinished sources").unwrap();
                }
            }
            {
                let events = events.lock().unwrap();
                let fast = events
                    .last()
                    .unwrap()
                    .maps
                    .iter()
                    .find(|map| map.source_id.as_deref() == Some("fast"))
                    .unwrap();
                assert_eq!(fast.latest_tag.as_deref(), Some("2.0"));
                assert!(
                    !events
                        .last()
                        .unwrap()
                        .nodes
                        .iter()
                        .any(|node| node.id.starts_with("slow-") && node.status == "ready")
                );
            }
            release_slow.send(true).unwrap();
            tokio::time::timeout(Duration::from_secs(3), &mut load)
                .await
                .unwrap();
        }
        collected
    };
    let (_, collected) = tokio::join!(producers, check);
    assert_eq!(collected.len(), 1);
    assert_eq!(collected[0].source_id.as_deref(), Some("fast"));
    assert!(
        events
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .maps
            .iter()
            .any(|map| map.source_id.as_deref() == Some("fast"))
    );
}

#[tokio::test]
async fn declared_release_version_is_published_while_a_document_is_waiting() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = SourceLocation::parse(&format!(
        "http://{}/root.toml",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let (release_document, wait) = std::sync::mpsc::channel();
    let (requested, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let server = std::thread::spawn(move || {
        for index in 0..2 {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(std::time::Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            while !bytes.ends_with(b"\r\n\r\n") {
                let mut buf = [0; 1024];
                let count = socket.read(&mut buf).unwrap();
                assert!(count > 0 && bytes.len() < 8192);
                bytes.extend_from_slice(&buf[..count]);
            }
            let body = if index == 0 {
                // The slow document is declared first to catch the document barrier.
                "[[map_sources]]
id='slow-doc'
url='slow.toml'
[[map_sources]]
id='fast'
mode='release-tags'
provider='gitcode'
username='scheduling-fixture'
repository='fast'
"
            } else {
                requested.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                ""
            };
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let (published, mut versions) = tokio::sync::mpsc::unbounded_channel();
    let observer = SourceObserver::new("global", move |event| {
        if event
            .maps
            .iter()
            .any(|map| map.latest_tag.as_deref() == Some("2.0"))
        {
            let _ = published.send(event);
        }
    });
    let fast = target("fast", Provider::Gitcode, &observer);
    let config = crate::config::default_config();
    let cache = crate::release_cache::RepoReleaseCache::default();
    cache
        .list(key(&fast, &config), None, false, || async {
            Ok(release("fast"))
        })
        .await
        .unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let ctx = MapSourceContext {
        observer: Some(&observer),
        cache: &cache,
        client: &client,
        config: &config,
        github_token: None,
        gitee_token: None,
        gitcode_token: None,
        pass_id: None,
        force: false,
        previous: &[],
    };
    let mut maps = Vec::new();
    let mut visited = HashSet::new();
    let label = SourceLabel {
        id: "root".into(),
        ..Default::default()
    };
    {
        let load = load_document_and_releases(
            origin,
            &label,
            None,
            false,
            "global",
            0,
            &mut visited,
            &mut maps,
            &ctx,
            false,
        );
        fn assert_send<T: Send>(_: &T) {}
        assert_send(&load);
        tokio::pin!(load);
        let probe = async {
            requests.recv().await.unwrap();
            let event = versions.recv().await.unwrap();
            assert_eq!(
                event
                    .nodes
                    .iter()
                    .find(|node| node.id == "slow-doc")
                    .unwrap()
                    .status,
                "loading"
            );
        };
        tokio::pin!(probe);
        tokio::select! {
            result = &mut load => panic!("tree completed before document release: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(5), &mut probe) => {
                release_document.send(()).unwrap();
                result.expect("document blocked a declared version");
            }
        }
        tokio::time::timeout(Duration::from_secs(5), &mut load)
            .await
            .unwrap()
            .unwrap();
    }
    server.join().unwrap();
    assert_eq!(maps.len(), 1);
}
