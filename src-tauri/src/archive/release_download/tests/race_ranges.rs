use super::*;
use crate::download::planning::{classify_remote_url, plan_pasted_file, plan_repository_download};
use crate::models::{NetworkPlanSelection, Provider, RepositoryKind};
use reqwest::Url;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::time::Instant;

const MIB: usize = 1024 * 1024;
const BLOCK: usize = 4 * MIB;
const SIZE: usize = 4 * BLOCK;

type Request = (usize, bool, Option<(usize, usize)>);

fn accept(listener: &TcpListener, deadline: Instant) -> (TcpStream, Request) {
    accept_until(listener, deadline, || false).unwrap()
}

fn accept_until(
    listener: &TcpListener,
    deadline: Instant,
    mut finished: impl FnMut() -> bool,
) -> Option<(TcpStream, Request)> {
    let mut socket = loop {
        if finished() {
            return None;
        }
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
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut line = String::new();
    assert!(read_line_until(&mut reader, &mut line, &mut finished)? > 0);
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
        assert!(read_line_until(&mut reader, &mut line, &mut finished)? > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
            let (start, end) = value.trim().split_once('-').unwrap();
            range = Some((start.parse().unwrap(), end.parse().unwrap()));
        }
    }
    Some((socket, (route, head, range)))
}

fn read_line_until(
    reader: &mut impl BufRead,
    line: &mut String,
    finished: &mut impl FnMut() -> bool,
) -> Option<usize> {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if finished() {
            return None;
        }
        match reader.read_line(line) {
            Ok(count) => return Some(count),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                assert!(
                    Instant::now() < deadline,
                    "fixture timed out reading request"
                );
            }
            Err(_) if finished() => return None,
            Err(error) => panic!("fixture request read: {error}"),
        }
    }
}

fn range_headers(
    socket: &mut TcpStream,
    total: usize,
    start: usize,
    end: usize,
) -> std::io::Result<()> {
    let length = end - start + 1;
    write!(
        socket,
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {length}\r\nContent-Range: bytes {start}-{end}/{total}\r\nConnection: close\r\n\r\n"
    )
}

fn write_part(
    socket: &mut TcpStream,
    data: &[u8],
    start: usize,
    end: usize,
) -> std::io::Result<()> {
    range_headers(socket, data.len(), start, end)?;
    socket.write_all(&data[start..=end])
}

fn send_part(socket: &mut TcpStream, data: &[u8], start: usize, end: usize) {
    write_part(socket, data, start, end).unwrap();
}

fn send_racing_part(socket: &mut TcpStream, data: &[u8], start: usize, end: usize) {
    // A helper can take over a suffix and close the original response early.
    if let Err(error) = write_part(socket, data, start, end) {
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
            ),
            "failed to send range {start}-{end}: {error}"
        );
    }
}

async fn download_with_two_ranged_routes(url: &str, region: &str, fail_first: bool) {
    let mut plan = plan_pasted_file(
        &Url::parse(url).unwrap(),
        classify_remote_url(url),
        RepositoryKind::Mod,
        region,
    )
    .unwrap();
    assert_eq!(plan.execution.max_parallelism, 1);
    assert!(!plan.execution.race);
    // The opt-in race fixture uses two active routes and one reserve.
    assert!(plan.candidates.len() >= 3);
    plan.candidates.truncate(3);
    if fail_first {
        plan.candidates.push(plan.candidates[2].clone());
    }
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
    let finished = Arc::new(AtomicBool::new(false));
    let download_finished = Arc::clone(&finished);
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
                    assert!(start < SIZE && start % BLOCK == 0 && end == start + BLOCK - 1);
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
                    .eq([0, BLOCK, 2 * BLOCK, 3 * BLOCK])
            );
        }
        let [first, mut loser] = held;
        let mut first_data = data.clone();
        if fail_first {
            first_data[0] = 1;
        }
        let tail_start = SIZE - 128 * 1024;
        for (start, mut socket) in first {
            let end = start + BLOCK - 1;
            if end == SIZE - 1 {
                // Truncate the last response to exercise additional requests on every runner.
                range_headers(&mut socket, SIZE, start, end).unwrap();
                socket.write_all(&first_data[start..tail_start]).unwrap();
            } else {
                send_racing_part(&mut socket, &first_data, start, end);
            }
        }

        let deadline = Instant::now() + Duration::from_secs(18);
        let mut requested_tail = false;
        let mut rejected_reserve = None;
        let mut fallback_blocks = [false; 4];
        while let Some((mut socket, (route, head, range))) =
            accept_until(&listener, deadline, || {
                download_finished.load(Ordering::Relaxed)
            })
        {
            let (start, end) = range.expect("race must stay in range mode");
            assert!(!head && start <= end && end < SIZE);
            match route {
                0 => {
                    requested_tail |= end == SIZE - 1 && start <= tail_start;
                    send_racing_part(&mut socket, &first_data, start, end);
                }
                1 => loser.push((start, socket)),
                2 if fail_first => {
                    assert_eq!((start, end), (0, 0));
                    assert!(rejected_reserve.is_none());
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {SIZE}\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                    // Keep the body pending so the next route must reject this response at its headers.
                    rejected_reserve = Some(socket);
                }
                3 if rejected_reserve.is_some() => {
                    let block = start / BLOCK;
                    if start == block * BLOCK && end == (block + 1) * BLOCK - 1 {
                        assert!(!fallback_blocks[block], "fallback block requested twice");
                        fallback_blocks[block] = true;
                    }
                    send_racing_part(&mut socket, &data, start, end);
                }
                _ => panic!("unexpected race request: route {route}, range {start}-{end}"),
            }
        }
        assert!(
            requested_tail,
            "the truncated response must request its remaining bytes"
        );
        if fail_first {
            assert!(fallback_blocks.into_iter().all(|seen| seen));
        }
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
    finished.store(true, Ordering::Relaxed);
    server.join().unwrap();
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
async fn map_release_uses_its_source_plan_for_all_initial_ranges() {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(
        "map/info",
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(&vec![77; MIB]).unwrap();
    let data = zip.finish().unwrap().into_inner();
    let size = data.len();
    let expected = data.clone();
    let threads = 64;
    let selection: NetworkPlanSelection = toml::from_str(&format!(
        "international.release = {{ download_threads = {threads}, route = [{{ kind = 'direct' }}], race = false, max_parallelism = 1 }}"
    ))
    .unwrap();
    let mut file = asset("map.zip");
    file.size = size as u64;
    file.download_url = "https://github.com/example/maps/releases/download/v1/map.zip".into();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/0", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(12);
        let (mut probe, request) = accept(&listener, deadline);
        assert_eq!(request, (0, false, Some((0, 0))));
        send_part(&mut probe, &data, 0, 0);
        drop(probe);
        let mut pending = (0..threads)
            .map(|_| accept(&listener, deadline))
            .collect::<Vec<_>>();
        pending.sort_unstable_by_key(|(_, (_, _, range))| *range);
        let block = size.div_ceil(threads);
        for (index, (mut socket, request)) in pending.into_iter().enumerate() {
            let start = index * block;
            let end = ((index + 1) * block).min(size) - 1;
            assert_eq!(request, (0, false, Some((start, end))));
            send_part(&mut socket, &data, start, end);
        }
        listener
    });
    let dir = tempfile::tempdir().unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let output = download(
        &client,
        vec![file],
        dir.path(),
        None,
        "map fixture",
        None,
        &NetworkConfig::default(),
        |asset_url| {
            let mut plan = plan_repository_download(
                &Provider::Github,
                RepositoryKind::Map,
                &selection,
                "global",
                asset_url,
                None,
                None,
                None,
            )?;
            assert_eq!(plan.candidates.len(), 1);
            plan.candidates[0].url.clone_from(&url);
            Ok(plan)
        },
    )
    .await
    .unwrap();
    let listener = server.join().unwrap();
    assert_eq!(std::fs::read(output.path()).unwrap(), expected);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn initial_ranges_fill_configured_slots_and_clamp_at_sixty_four() {
    const TOTAL: usize = MIB + 1;
    for (configured, slots) in [(16, 16_usize), (u32::MAX, 64)] {
        let block = TOTAL.div_ceil(slots);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/0", listener.local_addr().unwrap());
        let (checked, did_check) = tokio::sync::oneshot::channel();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(12);
            let (mut probe, request) = accept(&listener, deadline);
            assert_eq!(request, (0, false, Some((0, 0))));
            write!(probe, "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 0-0/{TOTAL}\r\nConnection: close\r\n\r\nx").unwrap();
            drop(probe);

            let mut first = (0..slots)
                .map(|_| accept(&listener, deadline))
                .collect::<Vec<_>>();
            first.sort_unstable_by_key(|(_, (_, _, range))| *range);
            for (index, (_, request)) in first.iter().enumerate() {
                assert_eq!(
                    *request,
                    (
                        0,
                        false,
                        Some((index * block, ((index + 1) * block).min(TOTAL) - 1))
                    )
                );
            }
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            checked.send(()).unwrap();
            first
        });
        let dir = tempfile::tempdir().unwrap();
        let reporter = crate::archive::DownloadReporter::new("range wave");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        tokio::select! {
            result = crate::archive::download_to_temp_with_threads_and_first_byte_timeout(
                &client, &url, dir.path(), "range wave", &reporter, configured, None,
            ) => panic!("download should still be outstanding: {result:?}"),
            result = did_check => result.unwrap(),
        }
        let _held = server.join().unwrap();
        assert_eq!(reporter.transferred(), 0);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[tokio::test]
async fn three_volumes_fill_each_configured_plan_and_reassemble_exact_bytes() {
    for (threads, parallelism, candidates, race) in [
        (32, 1, 2, false),
        (32, 2, 3, true),
        (32, 2, 1, true),
        (16, 3, 3, true),
    ] {
        let payload = (0..3_100_000).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        let parts = split_zip_parts_at(&[("map/info", &payload)], [0, 1_000_001, 2_000_002]);
        assert!(parts.iter().all(|part| part.len() > 1_000_000));
        let dir = TempDir::new();
        let paths = parts
            .iter()
            .enumerate()
            .map(|(index, bytes)| {
                let path = dir.0.join(format!("expected.{index}"));
                std::fs::write(&path, bytes).unwrap();
                path
            })
            .collect::<Vec<_>>();
        let expected_path = dir.0.join("expected.zip");
        super::super::super::split_zip::reassemble(&paths, &expected_path).unwrap();
        let expected = std::fs::read(&expected_path).unwrap();
        for path in paths.iter().chain(std::iter::once(&expected_path)) {
            std::fs::remove_file(path).unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let host = listener.local_addr().unwrap();
        let assets = parts
            .iter()
            .enumerate()
            .map(|(index, bytes)| {
                let mut file = asset(&format!("map.{index}"));
                file.size = bytes.len() as u64;
                file.digest = Some(format!("sha256:{:x}", Sha256::digest(bytes)));
                file.download_url = format!("http://{host}/{index}");
                file
            })
            .collect();
        let active_candidates = parallelism.min(candidates);
        let initial_requests = 3 * threads * active_candidates;
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(12);
            let mut held = Vec::new();
            let mut counts = vec![0; 3 * candidates];
            while held.len() < initial_requests {
                let (mut socket, (route, head, range)) = accept(&listener, deadline);
                assert!(!head);
                let volume = route / candidates;
                let candidate = route % candidates;
                assert!(candidate < active_candidates, "reserve candidate started");
                let (start, end) = range.expect("expected Range header");
                if (start, end) == (0, 0) {
                    send_part(&mut socket, &parts[volume], 0, 0);
                } else {
                    counts[route] += 1;
                    held.push((socket, volume, candidate, start, end));
                }
            }
            for volume in 0..3 {
                for candidate in 0..active_candidates {
                    assert_eq!(counts[volume * candidates + candidate], threads);
                }
            }
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            // Every configured initial socket stays open until all volumes and racers are ready.
            let mut losers = Vec::new();
            for (mut socket, volume, candidate, start, end) in held {
                if candidate == 0 {
                    send_part(&mut socket, &parts[volume], start, end);
                } else {
                    losers.push(socket);
                }
            }
            (listener, losers)
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(16),
            download(
                &client,
                assets,
                &dir.0,
                None,
                "volume budget fixture",
                None,
                &NetworkConfig::default(),
                |url| {
                    let volume = url.rsplit('/').next().unwrap().parse::<usize>().unwrap();
                    Ok(RepositoryDownloadPlan {
                        candidates: (0..candidates)
                            .map(|candidate| DownloadCandidate {
                                route: DownloadRoute::Direct,
                                url: format!("http://{host}/{}", volume * candidates + candidate),
                                identity: None,
                            })
                            .collect(),
                        download_threads: threads as u32,
                        execution: DownloadExecution {
                            max_parallelism: parallelism as u32,
                            race,
                        },
                    })
                },
            ),
        )
        .await;
        let (listener, _losers) = server.join().unwrap();
        let output = result.unwrap().unwrap();
        assert_eq!(std::fs::read(output.path()).unwrap(), expected);
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        drop(output);
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}

#[tokio::test]
async fn decimal_mb_boundary_respects_known_and_unknown_asset_sizes() {
    for size in [999_999_usize, 1_000_000, 1_000_001] {
        for known in [true, false] {
            let data = (0..size).map(|i| (i % 251) as u8).collect::<Vec<_>>();
            let expected = data.clone();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url = format!("http://{}/0", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(8);
                let (mut socket, request) = accept(&listener, deadline);
                if size <= 1_000_000 && known {
                    assert_eq!(
                        request,
                        (0, false, None),
                        "known small asset must omit Range"
                    );
                } else {
                    assert_eq!(request, (0, false, Some((0, 0))));
                    send_part(&mut socket, &data, 0, 0);
                    drop(socket);
                    if size > 1_000_000 {
                        let mut pending = (0..4)
                            .map(|_| accept(&listener, deadline))
                            .collect::<Vec<_>>();
                        pending.sort_unstable_by_key(|(_, (_, _, range))| *range);
                        let block = size.div_ceil(4);
                        for (index, (mut socket, request)) in pending.into_iter().enumerate() {
                            let start = index * block;
                            let end = ((index + 1) * block).min(size) - 1;
                            assert_eq!(request, (0, false, Some((start, end))));
                            send_part(&mut socket, &data, start, end);
                        }
                        return listener;
                    }
                    let (full, request) = accept(&listener, deadline);
                    assert_eq!(request, (0, false, None));
                    socket = full;
                }
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                socket.write_all(&data).unwrap();
                listener
            });
            let dir = TempDir::new();
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let mut file = asset("boundary.dll");
            file.size = if known { size as u64 } else { 0 };
            file.download_url = url;
            let result = tokio::time::timeout(
                Duration::from_secs(12),
                download(
                    &client,
                    vec![file],
                    &dir.0,
                    None,
                    "decimal MB fixture",
                    None,
                    &NetworkConfig::default(),
                    |url| {
                        Ok(RepositoryDownloadPlan {
                            candidates: vec![DownloadCandidate {
                                route: DownloadRoute::Direct,
                                url: url.into(),
                                identity: None,
                            }],
                            download_threads: 4,
                            execution: DownloadExecution {
                                max_parallelism: 1,
                                race: false,
                            },
                        })
                    },
                ),
            )
            .await;
            let listener = server.join().unwrap();
            let output = result.unwrap().unwrap();
            assert_eq!(std::fs::read(output.path()).unwrap(), expected);
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }
}

#[tokio::test]
async fn three_volumes_release_all_configured_requests_and_temps_on_drop() {
    const VOLUME_SIZE: usize = 32 * BLOCK;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let host = listener.local_addr().unwrap();
    let (checked, did_check) = tokio::sync::oneshot::channel();
    let server = std::thread::spawn(move || {
        let mut held = Vec::new();
        let mut files = std::collections::HashSet::new();
        let deadline = Instant::now() + Duration::from_secs(8);
        while held.len() < 96 {
            let (mut socket, (file, head, range)) = accept(&listener, deadline);
            assert!(!head);
            if range == Some((0, 0)) {
                write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 0-0/{VOLUME_SIZE}\r\nConnection: close\r\n\r\nx").unwrap();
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
            file.size = VOLUME_SIZE as u64;
            file.download_url = format!("http://{host}/{i}");
            file
        })
        .collect();
    tokio::select! {
        result = download(&client, files, dir.path(), None, "volume budget fixture", None, &network, |url| {
            Ok(RepositoryDownloadPlan {
                candidates: vec![DownloadCandidate {route: DownloadRoute::Direct, url: url.into(), identity: None}],
                download_threads: 32,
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
async fn raw_replaces_an_invalid_racing_route_without_leaving_range_mode() {
    download_with_two_ranged_routes(
        "https://raw.githubusercontent.com/example/mod/main/test.dll",
        "cn", // The mainland Raw plan has a third route for the reserve slot.
        true,
    )
    .await;
}
