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
    assert_eq!(plan.download_threads, 4);
    assert_eq!(plan.execution.max_parallelism, 2);
    assert!(plan.execution.race);
    assert_eq!(plan.candidates[0].route, DownloadRoute::Proxy);
    assert_eq!(plan.candidates[1].route, DownloadRoute::Direct);
    plan.candidates.truncate(3);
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
                (true, None) => write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {SIZE}\r\nConnection: close\r\n\r\n").unwrap(),
                (false, Some((0, 0))) => write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 0-0/{SIZE}\r\nConnection: close\r\n\r\na").unwrap(),
                (false, Some((start, end))) => {
                    assert!(start < SIZE && start % PART == 0 && end == start + PART - 1);
                    held[route].push((start, socket));
                }
                _ => panic!("expected HEAD or a range request"),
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
            // The first route has the right size but a bad digest. The replacement ignores Range.
            for (expected, length) in [
                ((2, true, None), SIZE),
                ((2, false, Some((0, 0))), 0),
                ((2, false, None), SIZE),
            ] {
                let (mut socket, request) = accept(&listener, deadline);
                assert_eq!(request, expected);
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                if request == (2, false, None) {
                    socket.write_all(&data).unwrap();
                }
            }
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
                    download_threads: plan.download_threads,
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
