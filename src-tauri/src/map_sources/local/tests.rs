use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::Instant;

fn source(origin: &str) -> DeveloperSource {
    DeveloperSource {
        id: "dev-local-MixedCase".into(),
        kind: "local".into(),
        name: String::new(),
        url: format!("{origin}/hhm.txt"),
        asset_base: format!("{origin}/packs"),
        watch_directory: String::new(),
        enabled: true,
    }
}

#[test]
fn asset_watch_filters_directory_noise_before_batching() {
    use crate::directory_watch::RootScope;
    use notify::{Event, EventKind, event::*};
    use std::{fs, path::PathBuf};

    let temp = tempfile::tempdir().unwrap();
    let packs = temp.path().join("packs");
    let other = temp.path().join("other.zip");
    fs::create_dir(&packs).unwrap();
    fs::create_dir(&other).unwrap();
    let scopes = [packs.clone(), other.clone()].map(RootScope::for_directory);
    let keys = [
        ("A".into(), "hhm.txt".into()),
        ("B".into(), "other.txt".into()),
    ];
    let project = |mut event: Event| {
        watch::project_event(&mut event, &scopes, &keys);
        event.paths
    };
    for kind in [
        EventKind::Modify(ModifyKind::Any),
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::WriteTime)),
    ] {
        let noise = Event::new(kind)
            .add_path(temp.path().to_owned())
            .add_path(other.clone())
            .add_path(other.join("ignored.log"));
        assert!(project(noise.clone()).is_empty());
        assert_eq!(
            project(noise.add_path(packs.join("nested/map.ZIP"))),
            [PathBuf::from("A")]
        );
    }
    if !cfg!(windows) {
        let replay = Event::new(EventKind::Create(CreateKind::Folder)).add_path(other.clone());
        assert!(project(replay).is_empty());
    }
    let renamed = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
        .add_path(packs.join("stage.tmp"))
        .add_path(other.join("other.txt"));
    assert_eq!(project(renamed), [PathBuf::from("B")]);
    let removed = Event::new(EventKind::Remove(RemoveKind::Folder)).add_path(packs);
    assert_eq!(project(removed), [PathBuf::new(), PathBuf::from("A")]);
    let rescan = project(Event::new(EventKind::Other).set_flag(Flag::Rescan));
    assert!(rescan.contains(&PathBuf::new()));
    assert!(rescan.contains(&PathBuf::from("A")) && rescan.contains(&PathBuf::from("B")));
}

#[test]
fn asset_watch_reattaches_when_missing_directories_appear() {
    use crate::directory_watch::RootScope;
    use notify::{Event, EventKind, event::CreateKind};
    use std::{fs, path::PathBuf};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("pending/packs");
    for path in [root.parent().unwrap(), root.as_path()] {
        let scope = RootScope::for_directory(root.clone());
        assert_eq!(scope.guards().collect::<Vec<_>>(), [path.parent().unwrap()]);
        fs::create_dir(path).unwrap();
        let mut event = Event::new(EventKind::Create(CreateKind::Folder)).add_path(path.to_owned());
        assert!(watch::project_event(
            &mut event,
            &[scope],
            &[("A".into(), "hhm.txt".into())]
        ));
        assert_eq!(event.paths, [PathBuf::new(), PathBuf::from("A")]);
    }
}

#[tokio::test]
async fn developer_asset_watch_refreshes_only_affected_local_maps() {
    use crate::models::DeveloperSettings;
    use std::{fs, sync::mpsc};
    let temp = tempfile::tempdir().unwrap();
    let packs = temp.path().join("packs");
    let other = temp.path().join("other");
    fs::create_dir(&packs).unwrap();
    fs::create_dir(&other).unwrap();
    let (get, body) = note("asset_versions = [{ mapset_version = '2' }]");
    serve(
        vec![
            (get, body.into_bytes()),
            ("HEAD /packs/hhm_v2.zip", OK.as_bytes().to_vec()),
        ],
        "",
        async |mut entry| {
            entry.watch_directory = packs.to_string_lossy().into_owned();
            let mut second = entry.clone();
            second.id = "dev-local-other".into();
            second.watch_directory = other.to_string_lossy().into_owned();
            let mut settings = DeveloperSettings {
                enabled: true,
                sources: vec![entry.clone(), second],
            };
            let watcher = watch::AssetWatcher::default();
            let (tx, rx) = mpsc::channel();
            let sync = |settings: &DeveloperSettings| {
                let tx = tx.clone();
                watcher.watch(settings, move |ids, reattach| {
                    tx.send((ids, reattach)).unwrap()
                });
            };
            sync(&settings);
            let receive = || {
                let (ids, reattach) = rx.recv_timeout(Duration::from_secs(4)).unwrap();
                assert!(!reattach, "file changes must not restart the watcher");
                ids
            };
            fs::write(other.join("ignored.log"), b"log").unwrap();
            let file = packs.join("hhm_v2.zip");
            fs::write(&file, b"old").unwrap();
            fs::write(&file, b"new").unwrap();
            assert_eq!(receive(), [entry.id.clone()]);
            let maps = load(&entry).await.unwrap();
            assert_eq!(maps[0].cached_releases[0].tag_name, "2");
            fs::rename(&file, packs.join("stage.tmp")).unwrap();
            assert_eq!(receive(), [entry.id.clone()]);
            fs::write(packs.join("hhm.txt"), b"metadata").unwrap();
            assert_eq!(receive(), [entry.id.clone()]);
            fs::remove_file(packs.join("hhm.txt")).unwrap();
            assert_eq!(receive(), [entry.id.clone()]);
            settings.sources[0].enabled = false;
            sync(&settings);
            fs::write(&file, b"disabled").unwrap();
            fs::write(other.join("a.zip"), b"active").unwrap();
            assert_eq!(receive(), ["dev-local-other"]);
            settings.enabled = false;
            sync(&settings);
            fs::write(other.join("a.zip"), b"stopped").unwrap();
            assert!(rx.recv_timeout(Duration::from_millis(900)).is_err());
        },
    )
    .await;
}

#[test]
fn both_endpoints_are_loopback_only() {
    for origin in [
        "http://127.0.0.1",
        "https://[::1]:8443",
        "http://LOCALHOST:9000",
    ] {
        validate(&source(origin)).unwrap();
    }
    for invalid in [
        "file:///local",
        "https://127.0.0.2",
        "http://127.1",
        "http://2130706433",
        "http://localhost.example.org",
        "https://[::ffff:127.0.0.1]",
        "http://user@localhost",
        "http://@localhost",
        "http://localhost/path?query",
        "http://localhost/path#fragment",
    ] {
        let mut entry = source("http://localhost");
        entry.url = invalid.into();
        assert!(validate(&entry).is_err(), "{invalid}");
        let mut entry = source("http://localhost");
        entry.asset_base = invalid.into();
        assert!(validate(&entry).is_err(), "{invalid}");
    }
}

#[test]
fn asset_stays_in_one_path_segment() {
    let base = loopback("http://localhost/maps/").unwrap();
    for name in [
        "../v1.zip",
        "a\\v1.zip",
        "/v1.zip",
        "a:b.zip",
        "%2e%2e%2fv1.zip",
        "a\nv1.zip",
        "v1.dll",
    ] {
        assert!(asset_url(&base, name).is_err(), "{name}");
    }
    let url = asset_url(&base, "图 #1.zip").unwrap();
    assert_eq!(url.path(), "/maps/%E5%9B%BE%20%231.zip");
}

// 每个响应对应一条预期请求。保留监听器检查是否有额外请求（例如跟随重定向）。
async fn run(
    responses: Vec<(&'static str, String)>,
    name: &str,
) -> Result<Vec<MapRepositoryConfig>, String> {
    serve(
        responses
            .into_iter()
            .map(|(request, body)| (request, body.into_bytes()))
            .collect(),
        name,
        |entry| async move { load(&entry).await },
    )
    .await
}

pub(crate) async fn serve<T>(
    responses: Vec<(&'static str, Vec<u8>)>,
    name: &str,
    task: impl AsyncFnOnce(DeveloperSource) -> T,
) -> T {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut entry = source(&format!(
        "http://localhost:{}",
        listener.local_addr().unwrap().port()
    ));
    entry.name = name.into();
    let server = std::thread::spawn(move || {
        for (request, response) in responses {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "missing request {request}");
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines();
            assert_eq!(
                lines.next().unwrap().unwrap(),
                format!("{request} HTTP/1.1")
            );
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            socket.write_all(b"HTTP/1.1 ").unwrap();
            socket.write_all(&response).unwrap();
        }
        listener
    });
    let result = task(entry).await;
    let listener = server.join().unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    result
}

fn note(fields: &str) -> (&'static str, String) {
    let body = format!(
        "Notes\n<!-- oc2-map\nlevel_set_name = 'Dinner'\nlevel_set_name_zh = '晚餐'\n{fields}\n-->"
    );
    (
        "GET /hhm.txt",
        format!(
            "200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

const OK: &str = "200 OK\r\nConnection: close\r\nContent-Length: 1234\r\n\r\n";
const REDIRECT: &str =
    "302 Found\r\nLocation: /other\r\nContent-Length: 10\r\nConnection: close\r\n\r\n";

#[tokio::test]
async fn uses_author_order_and_only_real_assets() {
    let maps = run(vec![
        note(r#"asset = 'my pack_v${version}.zip'
latest_mapset_version = '0.69'
latest_info_version = 'outdated'
asset_versions = [{ mapset_version = '0.69' }, { mapset_version = '2' }, { mapset_version = '0.7-fix', info_version = '42' }]
[[relations.default.rules]]
kind = 'requires'
guid = 'dev.gua.overcooked.diylevel'
version = '>=0.10.0'"#),
        ("HEAD /packs/my%20pack_v0.7-fix.zip", OK.into()),
        ("HEAD /packs/my%20pack_v2.zip", "404 Not Found\r\nContent-Length: 50\r\nConnection: close\r\n\r\n".into()),
        ("HEAD /packs/my%20pack_v0.69.zip", OK.into()),
    ], "  ").await.unwrap();
    assert_eq!(maps.len(), 1);
    let map = &maps[0];
    assert_eq!(map.source_id.as_deref(), Some("dev-local-MixedCase"));
    assert_eq!(map.source_name, "晚餐");
    assert_eq!(map.relations.len(), 1);
    assert_eq!(map.asset_versions.len(), 2);
    assert_eq!(map.asset_versions[1].info_version, "42");
    assert_eq!(map.cached_releases.len(), 2);
    assert_eq!(map.cached_releases[1].tag_name, "0.69");
    let latest = &map.cached_releases[0];
    assert_eq!(latest.tag_name, "0.7-fix");
    assert_eq!(latest.body, "Notes");
    assert_eq!(latest.assets[0].name, "my pack_v0.7-fix.zip");
    assert_eq!(latest.assets[0].size, 1234);
    assert!(
        latest.assets[0]
            .download_url
            .ends_with("/packs/my%20pack_v0.7-fix.zip")
    );
}

#[tokio::test]
async fn same_version_reinstall_downloads_the_overwritten_zip() {
    fn package(bytes: &[u8]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("Dinner/info", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
        zip.finish().unwrap().into_inner()
    }
    let packages = [package(b"test-a"), package(b"test-b")];
    assert_ne!(packages[0], packages[1]);
    assert_eq!(packages[0].len(), packages[1].len());
    let (request, metadata) = note("asset_versions = [{mapset_version = '1'}]");
    let headers = format!(
        "200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        packages[0].len()
    )
    .into_bytes();
    let mut replies = vec![
        (request, metadata.into_bytes()),
        ("HEAD /packs/hhm_v1.zip", headers.clone()),
    ];
    for package in &packages {
        replies.push((
            "GET /packs/hhm_v1.zip",
            [headers.as_slice(), package.as_slice()].concat(),
        ));
    }
    serve(replies, "Local", async move |entry| {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::app_state::AppState::with_config(
            crate::config::ConfigService::for_test(dir.path().into()),
        );
        let mut config = crate::config::default_config();
        config.developer.enabled = true;
        config.developer.sources.push(entry.clone());
        let map = load(&entry).await.unwrap().remove(0);
        let release = &map.cached_releases[0];
        for expected in packages {
            let download = crate::level_sets::staging::download_map_release(
                &state,
                &config,
                &map,
                release,
                &release.assets[0],
                None,
            )
            .await
            .unwrap();
            assert_eq!(std::fs::read(download.path()).unwrap(), expected);
        }
    })
    .await;
}

#[tokio::test]
async fn default_template_and_get_only_server() {
    let maps = run(
        vec![
            note("asset_versions = [{mapset_version = '1'}]"),
            (
                "HEAD /packs/hhm_v1.zip",
                "405 Method Not Allowed\r\nConnection: close\r\n\r\n".into(),
            ),
            (
                "GET /packs/hhm_v1.zip",
                "200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nzip".into(),
            ),
        ],
        "My source",
    )
    .await
    .unwrap();
    assert_eq!(maps[0].source_name, "My source");
    assert_eq!(maps[0].cached_releases[0].assets[0].size, 3);
}

#[tokio::test]
async fn redirects_and_missing_or_empty_latest_never_publish_a_release() {
    assert_eq!(
        run(vec![("GET /hhm.txt", REDIRECT.into())], "")
            .await
            .unwrap_err(),
        "direct.infoFailed"
    );
    for status in [
        REDIRECT,
        "404 Not Found\r\nContent-Length: 5\r\n\r\n",
        "200 OK\r\nContent-Length: 0\r\n\r\n",
    ] {
        let error = run(
            vec![
                note("asset_versions = [{mapset_version = '1'}, {mapset_version = '2'}]"),
                ("HEAD /packs/hhm_v2.zip", status.into()),
            ],
            "",
        )
        .await
        .unwrap_err();
        assert_eq!(error, "mapSource.latestVersionMissing?map=Dinner&version=2");
    }
}

#[tokio::test]
async fn invalid_or_oversized_declarations_fail_before_probing() {
    let many = format!(
        "asset_versions = [{}]",
        "{mapset_version = '1'},".repeat(MAX_VERSIONS + 1)
    );
    for fields in ["", "asset_versions = []", "asset_versions = [{}]", &many] {
        assert_eq!(run(vec![note(fields)], "").await.unwrap_err(), INVALID_NOTE);
    }
    let error = run(
        vec![note("asset_versions = [{mapset_version = '../bad'}]")],
        "",
    )
    .await
    .unwrap_err();
    assert_eq!(error, "source.fileNameUnsafe");
    let too_large = format!("200 OK\r\nContent-Length: {}\r\n\r\n", MAX_NOTE_BYTES + 1);
    assert_eq!(
        run(vec![("GET /hhm.txt", too_large)], "")
            .await
            .unwrap_err(),
        "source.documentTooLarge"
    );
}
