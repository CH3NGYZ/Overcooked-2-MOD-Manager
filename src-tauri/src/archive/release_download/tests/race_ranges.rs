use super::*;
use crate::download::planning::{classify_remote_url, plan_pasted_file};
use crate::models::RepositoryKind;
use reqwest::Url;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::time::Instant;

const PART: usize = 4 * 1024 * 1024;
const SIZE: usize = 4 * PART;

type Request = (usize, bool, Option<(usize, usize)>);

fn accept(listener: &TcpListener, deadline: Instant) -> (TcpStream, Request) {
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "fixture timed out waiting for a request"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(error) => panic!("{error}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut line = String::new();
    assert!(reader.read_line(&mut line).unwrap() > 0);
    let (method, path) = line.split_once(' ').unwrap();
    let head = method == "HEAD";
    let route = path
        .split_whitespace()
        .next()
        .unwrap()
        .trim_start_matches('/')
        .parse()
        .unwrap();
    let mut range = None;
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
            let (start, end) = value.trim().split_once('-').unwrap();
            range = Some((start.parse().unwrap(), end.parse().unwrap()));
        }
    }
    (socket, (route, head, range))
}

async fn download_with_two_ranged_routes(url: &str, region: &str, fail_first: bool) {
    let mut plan = plan_pasted_file(
        &Url::parse(url).unwrap(),
        classify_remote_url(url),
        RepositoryKind::Mod,
        region,
    )
    .unwrap();
    assert_eq!(plan.download_threads, crate::archive::MAX_SEGMENTS);
    assert_eq!(plan.execution.max_parallelism, 1);
    assert!(!plan.execution.race);
    // The opt-in race fixture uses two active routes and one reserve.
    assert!(plan.candidates.len() >= 3);
    plan.candidates.truncate(3);
    plan.execution = DownloadExecution {
        max_parallelism: 2,
        race: true,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let host = listener.local_addr().unwrap();
    for (index, candidate) in plan.candidates.iter_mut().enumerate() {
        candidate.url = format!("http://{host}/{index}");
    }
    let data: Vec<u8> = (0..SIZE).map(|i| (i % 251) as u8).collect();
    let expected_digest = crate::archive::sha256_reader(data.as_slice()).unwrap();
    let asset = ReleaseAsset {
        name: "test.dll".into(),
        size: SIZE as u64,
        download_count: None,
        download_url: url.into(),
        digest: Some(format!("sha256:{expected_digest}")),
        created_at: None,
    };
    let server = std::thread::spawn(move || {
        let mut held = [Vec::new(), Vec::new()];
        let deadline = Instant::now() + Duration::from_secs(12);
        // No segment body is sent until both routes have opened all four requests.
        while held.iter().map(Vec::len).sum::<usize>() < 8 {
            let (mut socket, (route, head, range)) = accept(&listener, deadline);
            assert!(route < 2, "reserve route started before a slot was free");
            match (head, range) {
                (false, Some((0, 0))) => write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 0-0/{SIZE}\r\nConnection: close\r\n\r\na").unwrap(),
                (false, Some((start, end))) => {
                    assert!(start < SIZE && start % PART == 0 && end == start + PART - 1);
                    held[route].push((start, socket));
                }
                _ => panic!("expected a range request"),
            }
        }
        for route in &mut held {
            route.sort_unstable_by_key(|(start, _)| *start);
            assert!(
                route
                    .iter()
                    .map(|(start, _)| *start)
                    .eq([0, PART, 2 * PART, 3 * PART])
            );
        }
        let [first, loser] = held;
        for (start, mut socket) in first {
            let end = start + PART - 1;
            write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: {PART}\r\nContent-Range: bytes {start}-{end}/{SIZE}\r\nConnection: close\r\n\r\n").unwrap();
            if fail_first && start == 0 {
                socket.write_all(&[1]).unwrap();
                socket.write_all(&data[1..=end]).unwrap();
            } else {
                socket.write_all(&data[start..=end]).unwrap();
            }
        }
        if fail_first {
            // The first route has the right size but a bad digest. The reserve
            // ignores Range and its full response is consumed without another GET.
            let (mut socket, request) = accept(&listener, deadline);
            assert_eq!(request, (2, false, Some((0, 0))));
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {SIZE}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            socket.write_all(&data).unwrap();
        }
        // Retain the unanswered sockets in the thread result until the download returns.
        loser
    });
    let dir = tempfile::tempdir().unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let network = NetworkConfig::default();
    let result = tokio::time::timeout(
        Duration::from_secs(16),
        download(
            &client,
            vec![asset],
            dir.path(),
            None,
            "2x4 fixture",
            None,
            &network,
            |_| {
                Ok(RepositoryDownloadPlan {
                    candidates: plan.candidates.clone(),
                    download_threads: 4,
                    execution: plan.execution,
                })
            },
        ),
    )
    .await;
    let _unanswered_ranges = server.join().unwrap();
    let output = result.unwrap().unwrap();
    assert_eq!(
        crate::archive::sha256_reader(std::fs::File::open(output.path()).unwrap()).unwrap(),
        expected_digest
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    drop(output);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn regional_github_defaults_only_start_the_next_route_after_failure() {
    const URL: &str = "https://github.com/example/mod/releases/download/v1/test.dll";
    for (region, winner) in [("cn", 0), ("cn", 2), ("global", 0), ("global", 1)] {
        let mut plan = plan_pasted_file(
            &Url::parse(URL).unwrap(),
            classify_remote_url(URL),
            RepositoryKind::Mod,
            region,
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let host = listener.local_addr().unwrap();
        for (index, candidate) in plan.candidates.iter_mut().enumerate() {
            candidate.url = format!("http://{host}/{index}");
        }
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(4);
            for index in 0..=winner {
                let (mut socket, request) = accept(&listener, deadline);
                assert_eq!(request, (index, false, None));
                // The next route must not send a request while this one is pending.
                std::thread::sleep(Duration::from_millis(40));
                assert_eq!(
                    listener.accept().unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
                if index == winner {
                    socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .unwrap();
                } else {
                    socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                }
            }
            listener
        });
        let dir = tempfile::tempdir().unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut file = asset("test.dll");
        file.size = 2;
        file.download_url = URL.into();
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            download(
                &client,
                vec![file],
                dir.path(),
                None,
                "sequential route fixture",
                None,
                &NetworkConfig::default(),
                |_| {
                    Ok(RepositoryDownloadPlan {
                        candidates: plan.candidates.clone(),
                        download_threads: plan.download_threads,
                        execution: plan.execution,
                    })
                },
            ),
        )
        .await;
        let listener = server.join().unwrap();
        assert_eq!(
            std::fs::read(output.unwrap().unwrap().path()).unwrap(),
            b"ok"
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[tokio::test]
async fn three_volumes_share_eight_live_requests_and_release_temps_on_drop() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let host = listener.local_addr().unwrap();
    let (checked, did_check) = tokio::sync::oneshot::channel();
    let server = std::thread::spawn(move || {
        let mut held = Vec::new();
        let mut files = std::collections::HashSet::new();
        let deadline = Instant::now() + Duration::from_secs(8);
        while held.len() < crate::archive::MAX_SEGMENTS as usize {
            let (mut socket, (file, head, range)) = accept(&listener, deadline);
            assert!(!head);
            if range == Some((0, 0)) {
                write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 0-0/{SIZE}\r\nConnection: close\r\n\r\nx").unwrap();
            } else {
                assert!(range.is_some());
                files.insert(file);
                held.push(socket);
            }
        }
        assert!(files.len() > 1);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        checked.send(()).unwrap();
        held
    });
    let dir = tempfile::tempdir().unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let network = NetworkConfig::default();
    let files = ["z01", "z02", "zip"]
        .into_iter()
        .enumerate()
        .map(|(i, extension)| {
            let mut file = asset(&format!("test.{extension}"));
            file.size = SIZE as u64;
            file.download_url = format!("http://{host}/{i}");
            file
        })
        .collect();
    tokio::select! {
        result = download(&client, files, dir.path(), None, "volume budget fixture", None, &network, |url| {
            Ok(RepositoryDownloadPlan {
                candidates: vec![DownloadCandidate {route: DownloadRoute::Direct, url: url.into(), identity: None}],
                download_threads: 4,
                execution: DownloadExecution {max_parallelism: 1, race: false},
            })
        }) => panic!("download should still be outstanding: {result:?}"),
        result = did_check => result.unwrap(),
    }
    let _held = server.join().unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn release_races_two_routes_of_four_ranges_and_keeps_only_the_winner() {
    download_with_two_ranged_routes(
        "https://github.com/example/mod/releases/download/v1/test.dll",
        "cn",
        false,
    )
    .await;
}

#[tokio::test]
async fn raw_replaces_an_invalid_racing_route_and_falls_back_to_streaming() {
    download_with_two_ranged_routes(
        "https://raw.githubusercontent.com/example/mod/main/test.dll",
        "global",
        true,
    )
    .await;
}
