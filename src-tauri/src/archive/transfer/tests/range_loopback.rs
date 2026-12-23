use crate::archive::progress::{DownloadPhase, DownloadProgress, DownloadReporter};
use crate::archive::transfer::download_to_temp_with_threads_and_first_byte_timeout;
use reqwest::Client;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const MIB: usize = 1024 * 1024;
const BLOCK: usize = 4 * MIB;
const TOTAL: usize = 16 * MIB;
const PREFIX: usize = 256 * 1024;
const SPLIT: usize = PREFIX + (BLOCK - PREFIX) / 2;
const WATCHDOG: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(5);

fn loopback() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/asset", listener.local_addr().unwrap());
    (listener, url)
}

fn wait_for<T>(mut ready: impl FnMut() -> Option<T>, message: &str) -> T {
    let deadline = Instant::now() + WATCHDOG;
    loop {
        if let Some(result) = ready() {
            return result;
        }
        assert!(Instant::now() < deadline, "{message}");
        thread::sleep(POLL);
    }
}

fn accept(listener: &TcpListener) -> (TcpStream, Option<(usize, usize)>) {
    let mut socket = wait_for(
        || match listener.accept() {
            Ok((socket, _)) => Some(socket),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(error) => panic!("fixture accept: {error}"),
        },
        "fixture timed out waiting for a request",
    );
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(WATCHDOG)).unwrap();
    socket.set_write_timeout(Some(WATCHDOG)).unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, "GET /asset HTTP/1.1\r\n");
    let mut range = None;
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        if name.eq_ignore_ascii_case("range") {
            let (start, last) = value
                .trim()
                .strip_prefix("bytes=")
                .unwrap()
                .split_once('-')
                .unwrap();
            assert!(
                range
                    .replace((start.parse().unwrap(), last.parse::<usize>().unwrap() + 1))
                    .is_none()
            );
        }
    }
    (socket, range)
}

fn assert_no_request(listener: &TcpListener) {
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn partial_headers(socket: &mut TcpStream, start: usize, end: usize, total: usize) {
    write!(
        socket,
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{total}\r\nConnection: close\r\n\r\n",
        end - start,
        end - 1,
    )
    .unwrap();
}

fn probe(listener: &TcpListener, data: &[u8]) {
    let (mut socket, range) = accept(listener);
    assert_eq!(range, Some((0, 1)));
    send_part(&mut socket, data, 0, 1);
}

fn blocks(listener: &TcpListener) -> [TcpStream; 2] {
    const SECOND_END: usize = 2 * BLOCK;
    let (first, a) = accept(listener);
    let (second, b) = accept(listener);
    match (a, b) {
        (Some((0, BLOCK)), Some((BLOCK, SECOND_END))) => [first, second],
        (Some((BLOCK, SECOND_END)), Some((0, BLOCK))) => [second, first],
        _ => panic!("expected both original blocks, got {a:?} and {b:?}"),
    }
}

fn send_part(socket: &mut TcpStream, data: &[u8], start: usize, end: usize) {
    partial_headers(socket, start, end, data.len());
    socket.write_all(&data[start..end]).unwrap();
}

// Keep the donor before its first byte while the other slot drains untouched blocks.
fn queue_to_last_block(listener: &TcpListener, mut fast: TcpStream, data: &[u8]) -> TcpStream {
    for start in (BLOCK..TOTAL - BLOCK).step_by(BLOCK) {
        send_part(&mut fast, data, start, start + BLOCK);
        drop(fast);
        let (next, range) = accept(listener);
        assert_eq!(range, Some((start + BLOCK, start + 2 * BLOCK)));
        fast = next;
    }
    fast
}

fn progress_at(reporter: &DownloadReporter, bytes: usize) -> DownloadProgress {
    wait_for(
        || {
            let progress = reporter.snapshot();
            (progress.downloaded == bytes as u64).then_some(progress)
        },
        &format!("fixture did not reach {bytes} reported bytes"),
    )
}

fn assert_partition(progress: &DownloadProgress) {
    let mut end = 0;
    let mut bytes = 0;
    for segment in &progress.segments {
        assert_eq!(segment.start, end, "gap or overlap: {progress:?}");
        assert!(segment.start < segment.end);
        assert!(segment.downloaded <= segment.end - segment.start);
        end = segment.end;
        bytes += segment.downloaded;
    }
    assert_eq!(Some(end), progress.total);
    assert_eq!(bytes, progress.downloaded);
}

fn payload() -> Vec<u8> {
    (0..TOTAL).map(|offset| (offset % 251) as u8).collect()
}

async fn download(url: &str, dir: &Path, reporter: &DownloadReporter) -> PathBuf {
    let client = Client::builder().no_proxy().build().unwrap();
    tokio::time::timeout(
        WATCHDOG,
        download_to_temp_with_threads_and_first_byte_timeout(
            &client,
            url,
            dir,
            "range fixture",
            reporter,
            2,
            None,
        ),
    )
    .await
    .expect("fixture transfer timed out")
    .expect("fixture transfer failed")
}

fn assert_output(path: &Path, expected: &[u8], reporter: &DownloadReporter) -> DownloadProgress {
    assert!(
        fs::read(path).unwrap() == expected,
        "downloaded bytes differ"
    );
    assert_eq!(reporter.transferred(), expected.len() as u64);
    let progress = reporter.snapshot();
    assert_eq!(progress.downloaded, expected.len() as u64);
    assert_eq!(progress.total, Some(expected.len() as u64));
    assert!(progress.finished);
    progress
}

#[tokio::test]
async fn slow_tail_requests_and_writes_suffix_without_draining_donor() {
    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range fixture"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let [mut donor, fast] = blocks(&listener);
        let mut last = queue_to_last_block(&listener, fast, &data);
        partial_headers(&mut donor, 0, BLOCK, TOTAL);
        donor.write_all(&data[..PREFIX]).unwrap();
        assert_partition(&progress_at(&observed, PREFIX + TOTAL - 2 * BLOCK));
        send_part(&mut last, &data, TOTAL - BLOCK, TOTAL);
        drop(last);

        let (mut helper, suffix) = accept(&listener);
        assert_eq!(suffix, Some((SPLIT, BLOCK)));
        send_part(&mut helper, &data, SPLIT, BLOCK);
        drop(helper);

        // The suffix must be credited while the donor is still paused at PREFIX.
        let progress = progress_at(&observed, PREFIX + TOTAL - SPLIT);
        assert_partition(&progress);
        let donor_part = &progress.segments[0];
        assert_eq!(
            (donor_part.end, donor_part.downloaded),
            (SPLIT as u64, PREFIX as u64)
        );
        assert!(donor_part.active);
        donor.write_all(&data[PREFIX..SPLIT]).unwrap();
        // No EOF or duplicate suffix can unblock the client before it returns.
        (listener, donor, data)
    });

    let path = download(&url, dir.path(), &reporter).await;
    let (listener, _donor, data) = server.join().unwrap();
    assert_no_request(&listener);
    let progress = assert_output(&path, &data, &reporter);
    assert_partition(&progress);
    assert!(progress.segments.iter().all(|segment| !segment.active));
    assert_eq!(reporter.stream_revision(), 0);
}

#[tokio::test]
async fn short_tail_takes_over_once_then_retries_only_after_stalling() {
    const TAIL_START: usize = 3 * BLOCK;
    const TAIL_END: usize = TAIL_START + MIB;
    const TAKEOVER_START: usize = TAIL_START + PREFIX;
    const RETRY_START: usize = TAKEOVER_START + PREFIX;
    const RETRY_DELAY: Duration = Duration::from_secs(5);

    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range fixture"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let mut data = payload();
        data.truncate(TAIL_END);
        probe(&listener, &data);
        let [mut first, mut second] = blocks(&listener);
        send_part(&mut first, &data, 0, BLOCK);
        drop(first);
        let (mut peer, range) = accept(&listener);
        assert_eq!(range, Some((2 * BLOCK, TAIL_START)));
        send_part(&mut second, &data, BLOCK, 2 * BLOCK);
        drop(second);
        let (mut donor, range) = accept(&listener);
        assert_eq!(range, Some((TAIL_START, TAIL_END)));

        partial_headers(&mut donor, TAIL_START, TAIL_END, TAIL_END);
        let donor_prefix_sent = Instant::now();
        donor.write_all(&data[TAIL_START..TAKEOVER_START]).unwrap();
        assert_partition(&progress_at(&observed, 2 * BLOCK + PREFIX));
        send_part(&mut peer, &data, 2 * BLOCK, TAIL_START);
        drop(peer);

        let (mut takeover, range) = accept(&listener);
        assert_eq!(range, Some((TAKEOVER_START, TAIL_END)));
        assert!(
            donor_prefix_sent.elapsed() < RETRY_DELAY,
            "expected takeover before the donor's retry deadline"
        );
        partial_headers(&mut takeover, TAKEOVER_START, TAIL_END, TAIL_END);
        let takeover_prefix_sent = Instant::now();
        takeover
            .write_all(&data[TAKEOVER_START..RETRY_START])
            .unwrap();

        let (mut retry, range) = accept(&listener);
        assert!(
            takeover_prefix_sent.elapsed() >= RETRY_DELAY,
            "a second short-tail GET arrived before five seconds of stalling"
        );
        assert_eq!(range, Some((RETRY_START, TAIL_END)));
        assert_partition(&progress_at(&observed, RETRY_START));
        send_part(&mut retry, &data, RETRY_START, TAIL_END);
        // Only the retry can complete the transfer; neither paused response sends EOF.
        (listener, donor, takeover, data)
    });

    let path = download(&url, dir.path(), &reporter).await;
    let (listener, _donor, _takeover, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert_partition(&assert_output(&path, &data, &reporter));
    assert_eq!(reporter.stream_revision(), 0);
}

#[tokio::test]
async fn two_stalled_ranges_retry_in_place_without_losing_downloaded_bytes() {
    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range fixture"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let [mut first, second] = blocks(&listener);
        partial_headers(&mut first, 0, BLOCK, TOTAL);
        first.write_all(&data[..PREFIX]).unwrap();

        // Keep both original sockets open: one stalls in the body, the other before headers.
        let mut retries = [accept(&listener), accept(&listener)];
        retries.sort_unstable_by_key(|(_, range)| *range);
        assert_eq!(retries[0].1, Some((PREFIX, BLOCK)));
        assert_eq!(retries[1].1, Some((BLOCK, 2 * BLOCK)));
        let progress = progress_at(&observed, PREFIX);
        assert_partition(&progress);
        assert_eq!(progress.segments[0].downloaded, PREFIX as u64);
        drop((first, second));

        // Keep the other socket before its first byte while filling each free slot.
        // This test is about retry offsets, not the independently tested idle split.
        let [(mut retry_first, _), (mut retry_second, _)] = retries;
        send_part(&mut retry_first, &data, PREFIX, BLOCK);
        let (mut third, range) = accept(&listener);
        assert_eq!(range, Some((2 * BLOCK, 3 * BLOCK)));
        send_part(&mut retry_second, &data, BLOCK, 2 * BLOCK);
        let (mut fourth, range) = accept(&listener);
        assert_eq!(range, Some((3 * BLOCK, TOTAL)));

        partial_headers(&mut third, 2 * BLOCK, 3 * BLOCK, TOTAL);
        partial_headers(&mut fourth, 3 * BLOCK, TOTAL, TOTAL);
        third.write_all(&data[2 * BLOCK..3 * BLOCK - MIB]).unwrap();
        fourth.write_all(&data[3 * BLOCK..TOTAL - MIB]).unwrap();
        assert_partition(&progress_at(&observed, TOTAL - 2 * MIB));
        third.write_all(&data[3 * BLOCK - MIB..3 * BLOCK]).unwrap();
        fourth.write_all(&data[TOTAL - MIB..TOTAL]).unwrap();
        (listener, data)
    });

    let path = download(&url, dir.path(), &reporter).await;
    let (listener, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert_partition(&assert_output(&path, &data, &reporter));
    assert_eq!(reporter.stream_revision(), 0);
}

#[tokio::test]
#[ignore = "timed comparison of the same two-request slow tail with and without a helper slot"]
async fn profile_slow_tail_with_and_without_helper() {
    use crate::archive::transfer::download_with_budget;
    use std::future::{Future, poll_fn};
    use std::task::Poll;
    use tokio::sync::{Semaphore, oneshot};

    for helper in [false, true] {
        let (listener, url) = loopback();
        let dir = tempfile::tempdir().unwrap();
        let reporter = DownloadReporter::new("slow tail comparison");
        let budget = Semaphore::new(2);
        let (opened, opening) = oneshot::channel();
        let (reserved, ready) = oneshot::channel();
        let server = thread::spawn(move || {
            let data = payload();
            probe(&listener, &data);
            let [mut donor, fast] = blocks(&listener);
            let mut last = queue_to_last_block(&listener, fast, &data);
            partial_headers(&mut donor, 0, BLOCK, TOTAL);
            donor.write_all(&data[..PREFIX]).unwrap();
            opened.send(()).unwrap();
            ready.blocking_recv().unwrap();
            send_part(&mut last, &data, TOTAL - BLOCK, TOTAL);
            drop(last);
            if helper {
                let (mut tail, suffix) = accept(&listener);
                assert_eq!(suffix, Some((SPLIT, BLOCK)));
                send_part(&mut tail, &data, SPLIT, BLOCK);
                donor.write_all(&data[PREFIX..SPLIT]).unwrap();
            } else {
                thread::sleep(Duration::from_millis(2400));
                assert_no_request(&listener);
                donor.write_all(&data[PREFIX..BLOCK]).unwrap();
            }
            (donor, data)
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let started = Instant::now();
        let hold = async {
            opening.await.unwrap();
            if !helper {
                // Both ordinary requests are already open. Reserve the first idle slot,
                // simulating the unchanged scheduler that can't give it to the tail.
                let mut queued = std::pin::pin!(budget.acquire());
                poll_fn(|cx| {
                    assert!(queued.as_mut().poll(cx).is_pending());
                    Poll::Ready(())
                })
                .await;
                reserved.send(()).unwrap();
                let _hold = queued.await.unwrap();
                std::future::pending::<()>().await;
            } else {
                reserved.send(()).unwrap();
                std::future::pending::<()>().await;
            }
        };
        let path = tokio::select! {
            _ = hold => unreachable!(),
            result = tokio::time::timeout(WATCHDOG, download_with_budget(
                &client, &url, dir.path(), "slow tail comparison", &reporter, 2, None, Some(&budget),
            )) => result.unwrap().unwrap(),
        };
        let elapsed_ms = started.elapsed().as_millis();
        let (_donor, data) = server.join().unwrap();
        assert_output(&path, &data, &reporter);
        println!("slow_tail helper={helper} elapsed_ms={elapsed_ms} bytes={TOTAL}");
    }
}

#[tokio::test]
async fn dropping_parent_during_stalled_range_removes_temp_file() {
    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = DownloadReporter::new("range fixture");
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let [mut stalled, peer] = blocks(&listener);
        partial_headers(&mut stalled, 0, BLOCK, TOTAL);
        stalled.write_all(&data[..PREFIX]).unwrap();
        (listener, stalled, peer)
    });

    let mut parent = Box::pin(download(&url, dir.path(), &reporter));
    tokio::select! {
        path = &mut parent => panic!("stalled transfer unexpectedly completed: {path:?}"),
        ready = tokio::time::timeout(WATCHDOG, async {
            while reporter.transferred() != PREFIX as u64 {
                tokio::time::sleep(POLL).await;
            }
        }) => ready.expect("fixture did not write the range prefix"),
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    drop(parent);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    let (listener, _stalled, _peer) = server.join().unwrap();
    assert_no_request(&listener);
}

#[tokio::test]
async fn one_slot_and_direct_cloudflare_do_not_send_a_range_probe() {
    for (host, threads) in [("127.0.0.1", 1), ("oc2gh.ch3ng.top", 64)] {
        assert_single_flow(host, threads).await;
    }
}

async fn assert_single_flow(host: &str, threads: u32) {
    let (listener, _) = loopback();
    let address = listener.local_addr().unwrap();
    let url = format!("http://{host}:{}/asset", address.port());
    let dir = tempfile::tempdir().unwrap();
    let reporter = DownloadReporter::new("single-flow fixture");
    let server = thread::spawn(move || {
        let data = payload();
        let (mut socket, range) = accept(&listener);
        assert!(range.is_none());
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {TOTAL}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        socket.write_all(&data).unwrap();
        (listener, data)
    });
    let client = Client::builder()
        .no_proxy()
        .resolve(host, address)
        .build()
        .unwrap();
    let path = tokio::time::timeout(
        WATCHDOG,
        download_to_temp_with_threads_and_first_byte_timeout(
            &client,
            &url,
            dir.path(),
            "single-flow fixture",
            &reporter,
            threads,
            None,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let (listener, data) = server.join().unwrap();
    assert!(assert_output(&path, &data, &reporter).segments.is_empty());
    assert_no_request(&listener);
}

fn full_response(
    socket: &mut TcpStream,
    listener: &TcpListener,
    data: &[u8],
    reporter: &DownloadReporter,
) {
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Length: {TOTAL}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    socket.write_all(&data[..PREFIX]).unwrap();
    assert!(progress_at(reporter, PREFIX).segments.is_empty());
    assert_no_request(listener);
    socket.write_all(&data[PREFIX..]).unwrap();
}

#[derive(Clone, Copy, Debug)]
enum ProbeResponse {
    Full,
    WrongRange,
    TruncatedBody,
}

#[tokio::test]
async fn unsupported_probe_downloads_exactly_one_full_body_without_parallel_ranges() {
    for reply in [
        ProbeResponse::Full,
        ProbeResponse::WrongRange,
        ProbeResponse::TruncatedBody,
    ] {
        let (listener, url) = loopback();
        let dir = tempfile::tempdir().unwrap();
        let reporter = Arc::new(DownloadReporter::new("range fixture"));
        let observed = Arc::clone(&reporter);
        let server = thread::spawn(move || {
            let data = payload();
            let (mut socket, range) = accept(&listener);
            assert_eq!(range, Some((0, 1)), "{reply:?}");
            match reply {
                ProbeResponse::Full => {}
                ProbeResponse::WrongRange => write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 1-1/{TOTAL}\r\nConnection: close\r\n\r\nx").unwrap(),
                ProbeResponse::TruncatedBody => partial_headers(&mut socket, 0, 1, TOTAL),
            }
            if !matches!(reply, ProbeResponse::Full) {
                drop(socket);
                let (full, range) = accept(&listener);
                assert_eq!(range, None, "{reply:?}");
                socket = full;
            }
            full_response(&mut socket, &listener, &data, &observed);
            (listener, data)
        });
        let path = download(&url, dir.path(), &reporter).await;
        let (listener, data) = server.join().unwrap();
        assert_no_request(&listener);
        assert!(assert_output(&path, &data, &reporter).segments.is_empty());
        assert_eq!(reporter.stream_revision(), 0, "{reply:?}");
    }
}

#[tokio::test]
async fn truncated_block_falls_back_and_resets_effective_progress() {
    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range fixture"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let [mut truncated, pending] = blocks(&listener);
        partial_headers(&mut truncated, 0, BLOCK, TOTAL);
        truncated.write_all(&vec![0xff; PREFIX]).unwrap();
        assert_partition(&progress_at(&observed, PREFIX));
        drop(truncated);

        let (mut full, range) = accept(&listener);
        assert_eq!(range, None);
        assert_eq!(observed.stream_revision(), 1);
        assert_eq!(observed.transferred(), 0);
        let reset = observed.snapshot();
        assert_eq!(reset.phase, DownloadPhase::Connecting);
        assert_eq!(reset.downloaded, 0);
        assert!(reset.segments.is_empty());
        full_response(&mut full, &listener, &data, &observed);
        (listener, pending, data)
    });
    let path = download(&url, dir.path(), &reporter).await;
    let (listener, _pending, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert!(assert_output(&path, &data, &reporter).segments.is_empty());
    assert_eq!(reporter.stream_revision(), 1);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
