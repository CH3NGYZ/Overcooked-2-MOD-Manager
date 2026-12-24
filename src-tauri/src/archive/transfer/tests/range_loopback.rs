use crate::archive::progress::{DownloadProgress, DownloadReporter};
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
const BLOCK: usize = 8 * MIB;
const TOTAL: usize = 16 * MIB;
const PREFIX: usize = 256 * 1024;
const SPLIT: usize = 2 * PREFIX + (BLOCK - 2 * PREFIX) / 2;
const WATCHDOG: Duration = Duration::from_secs(14);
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
    accept_with_if_range(listener, None)
}

fn accept_with_if_range(
    listener: &TcpListener,
    expected_if_range: Option<&str>,
) -> (TcpStream, Option<(usize, usize)>) {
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
    let mut if_range = None;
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
        } else if name.eq_ignore_ascii_case("if-range") {
            assert!(if_range.replace(value.trim().to_owned()).is_none());
        }
    }
    assert_eq!(if_range.as_deref(), expected_if_range);
    (socket, range)
}

fn assert_no_request(listener: &TcpListener) {
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn partial_headers(socket: &mut TcpStream, start: usize, end: usize, total: usize) {
    partial_headers_with_etag(socket, start, end, total, None);
}

fn partial_headers_with_etag(
    socket: &mut TcpStream,
    start: usize,
    end: usize,
    total: usize,
    etag: Option<&str>,
) {
    let validator = etag.map_or_else(String::new, |etag| format!("ETag: {etag}\r\n"));
    write!(
        socket,
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{total}\r\nConnection: close\r\n{validator}\r\n",
        end - start,
        end - 1,
    )
    .unwrap();
}

fn probe(listener: &TcpListener, data: &[u8]) {
    probe_with_etag(listener, data, None);
}

fn probe_with_etag(listener: &TcpListener, data: &[u8], etag: Option<&str>) {
    let (mut socket, range) = accept(listener);
    assert_eq!(range, Some((0, 1)));
    send_part_with_etag(&mut socket, data, 0, 1, etag);
}

fn blocks(listener: &TcpListener) -> [TcpStream; 2] {
    blocks_with_etag(listener, None)
}

fn blocks_with_etag(listener: &TcpListener, etag: Option<&str>) -> [TcpStream; 2] {
    const SECOND_END: usize = 2 * BLOCK;
    let (first, a) = accept_with_if_range(listener, etag);
    let (second, b) = accept_with_if_range(listener, etag);
    match (a, b) {
        (Some((0, BLOCK)), Some((BLOCK, SECOND_END))) => [first, second],
        (Some((BLOCK, SECOND_END)), Some((0, BLOCK))) => [second, first],
        _ => panic!("expected both original blocks, got {a:?} and {b:?}"),
    }
}

fn send_part(socket: &mut TcpStream, data: &[u8], start: usize, end: usize) {
    send_part_with_etag(socket, data, start, end, None);
}

fn send_part_with_etag(
    socket: &mut TcpStream,
    data: &[u8],
    start: usize,
    end: usize,
    etag: Option<&str>,
) {
    partial_headers_with_etag(socket, start, end, data.len(), etag);
    socket.write_all(&data[start..end]).unwrap();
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
    assert_eq!(reporter.transferred(), expected.len() as u64);
    assert_assembled(path, expected, reporter)
}

fn assert_assembled(path: &Path, expected: &[u8], reporter: &DownloadReporter) -> DownloadProgress {
    assert!(
        fs::read(path).unwrap() == expected,
        "downloaded bytes differ"
    );
    let progress = reporter.snapshot();
    assert_eq!(progress.downloaded, expected.len() as u64);
    assert_eq!(progress.total, Some(expected.len() as u64));
    assert!(progress.finished);
    progress
}

#[tokio::test]
async fn healthy_ranges_use_one_round_even_when_the_front_finishes_later() {
    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range fixture"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let [mut front, mut back] = blocks(&listener);
        partial_headers(&mut front, 0, BLOCK, TOTAL);
        front.write_all(&data[..PREFIX]).unwrap();
        send_part(&mut back, &data, BLOCK, TOTAL);
        drop(back);
        assert_partition(&progress_at(&observed, PREFIX + BLOCK));
        assert_no_request(&listener);
        front.write_all(&data[PREFIX..BLOCK]).unwrap();
        (listener, data)
    });
    let path = download(&url, dir.path(), &reporter).await;
    let (listener, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert_partition(&assert_output(&path, &data, &reporter));
}

#[tokio::test]
async fn slow_tail_requests_and_writes_suffix_without_draining_donor() {
    const SECOND_SPLIT: usize = 2 * PREFIX + (SPLIT - 2 * PREFIX) / 2;
    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range fixture"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let [mut donor, mut fast] = blocks(&listener);
        partial_headers(&mut donor, 0, BLOCK, TOTAL);
        donor.write_all(&data[..PREFIX]).unwrap();
        assert_partition(&progress_at(&observed, PREFIX));
        thread::sleep(Duration::from_millis(1350));
        donor.write_all(&data[PREFIX..2 * PREFIX]).unwrap();
        assert_partition(&progress_at(&observed, 2 * PREFIX));
        send_part(&mut fast, &data, BLOCK, TOTAL);
        drop(fast);

        let (mut helper, suffix) = accept(&listener);
        assert_eq!(suffix, Some((SPLIT, BLOCK)));
        send_part(&mut helper, &data, SPLIT, BLOCK);
        drop(helper);

        // The first helper frees its slot while the donor still has enough to split again.
        let (mut second_helper, suffix) = accept(&listener);
        assert_eq!(suffix, Some((SECOND_SPLIT, SPLIT)));
        send_part(&mut second_helper, &data, SECOND_SPLIT, SPLIT);
        drop(second_helper);

        let progress = progress_at(&observed, 2 * PREFIX + TOTAL - SECOND_SPLIT);
        assert_partition(&progress);
        let donor_part = &progress.segments[0];
        assert_eq!(
            (donor_part.end, donor_part.downloaded),
            (SECOND_SPLIT as u64, (2 * PREFIX) as u64)
        );
        assert!(donor_part.active);
        donor.write_all(&data[2 * PREFIX..SECOND_SPLIT]).unwrap();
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
async fn idle_slots_split_two_slow_tails_without_gaps_or_extra_requests() {
    const WIDTH: usize = TOTAL / 4;
    const CUT: usize = PREFIX + (WIDTH - PREFIX) / 2;

    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range fixture"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let mut blocks = std::array::from_fn::<_, 4, _>(|_| accept(&listener));
        blocks.sort_unstable_by_key(|(_, range)| *range);
        let [mut front, mut back, mut fast_a, mut fast_b] = blocks;
        for (i, (_, range)) in [&front, &back, &fast_a, &fast_b].into_iter().enumerate() {
            assert_eq!(*range, Some((i * WIDTH, (i + 1) * WIDTH)));
        }
        partial_headers(&mut front.0, 0, WIDTH, TOTAL);
        partial_headers(&mut back.0, WIDTH, 2 * WIDTH, TOTAL);
        front.0.write_all(&data[..PREFIX]).unwrap();
        back.0.write_all(&data[WIDTH..WIDTH + PREFIX]).unwrap();
        send_part(&mut fast_a.0, &data, 2 * WIDTH, 3 * WIDTH);
        send_part(&mut fast_b.0, &data, 3 * WIDTH, TOTAL);
        drop((fast_a, fast_b));

        let mut helpers = [accept(&listener), accept(&listener)];
        helpers.sort_unstable_by_key(|(_, range)| *range);
        let [(mut a, a_range), (mut b, b_range)] = helpers;
        assert_eq!(a_range, Some((CUT, WIDTH)));
        assert_eq!(b_range, Some((WIDTH + CUT, 2 * WIDTH)));
        send_part(&mut a, &data, CUT, WIDTH);
        send_part(&mut b, &data, WIDTH + CUT, 2 * WIDTH);
        drop((a, b));

        assert_partition(&progress_at(&observed, TOTAL - 2 * (CUT - PREFIX)));
        front.0.write_all(&data[PREFIX..CUT]).unwrap();
        back.0
            .write_all(&data[WIDTH + PREFIX..WIDTH + CUT])
            .unwrap();
        (listener, front, back, data)
    });

    let client = Client::builder().no_proxy().build().unwrap();
    let path = tokio::time::timeout(
        WATCHDOG,
        download_to_temp_with_threads_and_first_byte_timeout(
            &client,
            &url,
            dir.path(),
            "range fixture",
            &reporter,
            16,
            None,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let (listener, _front, _back, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert_partition(&assert_output(&path, &data, &reporter));
    assert_eq!(reporter.stream_revision(), 0);
}

#[tokio::test]
async fn short_tail_takes_over_once_then_retries_only_after_stalling() {
    const TAIL_START: usize = BLOCK;
    const TAIL_END: usize = TOTAL;
    const TAKEOVER_START: usize = TAIL_END - 3 * PREFIX;
    const RETRY_START: usize = TAKEOVER_START + PREFIX;
    const RETRY_DELAY: Duration = Duration::from_secs(5);

    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range fixture"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let [mut peer, mut donor] = blocks(&listener);
        partial_headers(&mut donor, TAIL_START, TAIL_END, TAIL_END);
        donor.write_all(&data[TAIL_START..TAKEOVER_START]).unwrap();
        assert_partition(&progress_at(&observed, TAKEOVER_START - TAIL_START));
        let donor_prefix_sent = Instant::now();
        send_part(&mut peer, &data, 0, BLOCK);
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

        let [(mut retry_first, _), (mut retry_second, _)] = retries;
        send_part(&mut retry_first, &data, PREFIX, BLOCK);
        send_part(&mut retry_second, &data, BLOCK, TOTAL);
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
    use std::sync::atomic::AtomicBool;
    use std::task::Poll;
    use tokio::sync::{Semaphore, oneshot};

    for helper in [false, true] {
        let (listener, url) = loopback();
        let dir = tempfile::tempdir().unwrap();
        let reporter = Arc::new(DownloadReporter::new("slow tail comparison"));
        let observed = Arc::clone(&reporter);
        let budget = Semaphore::new(2);
        let (opened, opening) = oneshot::channel();
        let (reserved, ready) = oneshot::channel();
        let server = thread::spawn(move || {
            let data = payload();
            probe(&listener, &data);
            let [mut donor, mut fast] = blocks(&listener);
            partial_headers(&mut donor, 0, BLOCK, TOTAL);
            donor.write_all(&data[..PREFIX]).unwrap();
            opened.send(()).unwrap();
            ready.blocking_recv().unwrap();
            assert_partition(&progress_at(&observed, PREFIX));
            thread::sleep(Duration::from_millis(1350));
            donor.write_all(&data[PREFIX..2 * PREFIX]).unwrap();
            assert_partition(&progress_at(&observed, 2 * PREFIX));
            send_part(&mut fast, &data, BLOCK, TOTAL);
            drop(fast);
            if helper {
                let (mut tail, suffix) = accept(&listener);
                assert_eq!(suffix, Some((SPLIT, BLOCK)));
                donor.write_all(&data[2 * PREFIX..SPLIT]).unwrap();
                send_part(&mut tail, &data, SPLIT, BLOCK);
            } else {
                thread::sleep(Duration::from_millis(2400));
                assert_no_request(&listener);
                donor.write_all(&data[2 * PREFIX..BLOCK]).unwrap();
            }
            (donor, data)
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let takeover_used = AtomicBool::new(false);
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
                &client, &url, dir.path(), "slow tail comparison", &reporter, 2, None, Some(&budget), &takeover_used,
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

const REVISION_ONE: &str = "\"revision-one\"";
const RETAINED: usize = PREFIX + BLOCK;

fn resume_fixture_dir() -> tempfile::TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/verification");
    fs::create_dir_all(&root).unwrap();
    tempfile::Builder::new()
        .prefix("range-resume-")
        .tempdir_in(root)
        .unwrap()
}

async fn drop_tagged_download(
    listener: TcpListener,
    url: &str,
    dir: &Path,
) -> (TcpListener, Vec<u8>) {
    let reporter = DownloadReporter::new("range fixture");
    let server = thread::spawn(move || {
        let data = payload();
        let etag = Some(REVISION_ONE);
        probe_with_etag(&listener, &data, etag);
        let [mut front, mut back] = blocks_with_etag(&listener, etag);
        send_part_with_etag(&mut back, &data, BLOCK, TOTAL, etag);
        drop(back);
        partial_headers_with_etag(&mut front, 0, BLOCK, TOTAL, etag);
        front.write_all(&data[..PREFIX]).unwrap();
        // Keep the front response open so only dropping the future ends this attempt.
        (listener, front, data)
    });

    let mut parent = Box::pin(download(url, dir, &reporter));
    tokio::select! {
        _ = &mut parent => panic!("stalled tagged transfer unexpectedly completed"),
        ready = tokio::time::timeout(WATCHDOG, async {
            while reporter.transferred() != RETAINED as u64 {
                tokio::time::sleep(POLL).await;
            }
        }) => ready.expect("fixture did not write both disjoint intervals"),
    }
    drop(parent);
    assert!(
        fs::read_dir(dir).unwrap().next().is_some(),
        "strong ETag should retain local resume data"
    );
    let (listener, _front, data) = server.join().unwrap();
    assert_no_request(&listener);
    (listener, data)
}

#[tokio::test]
async fn dropping_tagged_download_resumes_only_the_missing_range() {
    let (listener, url) = loopback();
    let dir = resume_fixture_dir();
    let (listener, data) = drop_tagged_download(listener, &url, dir.path()).await;
    let reporter = DownloadReporter::new("range fixture");
    let server = thread::spawn(move || {
        let etag = Some(REVISION_ONE);
        probe_with_etag(&listener, &data, etag);
        let (mut missing, range) = accept_with_if_range(&listener, etag);
        assert_eq!(range, Some((PREFIX, BLOCK)));
        send_part_with_etag(&mut missing, &data, PREFIX, BLOCK, etag);
        (listener, data)
    });

    let path = download(&url, dir.path(), &reporter).await;
    let (listener, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert_partition(&assert_assembled(&path, &data, &reporter));
}

#[tokio::test]
async fn changed_etag_refetches_both_blocks_after_dropping_tagged_download() {
    let (listener, url) = loopback();
    let dir = resume_fixture_dir();
    let (listener, mut data) = drop_tagged_download(listener, &url, dir.path()).await;
    let reporter = DownloadReporter::new("range fixture");
    let server = thread::spawn(move || {
        let etag = Some("\"revision-two\"");
        for byte in &mut data {
            *byte = !*byte;
        }
        probe_with_etag(&listener, &data, etag);
        let [mut front, mut back] = blocks_with_etag(&listener, etag);
        send_part_with_etag(&mut front, &data, 0, BLOCK, etag);
        send_part_with_etag(&mut back, &data, BLOCK, TOTAL, etag);
        (listener, data)
    });

    let path = download(&url, dir.path(), &reporter).await;
    let (listener, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert_partition(&assert_output(&path, &data, &reporter));
}

#[tokio::test]
async fn one_slot_does_not_send_a_range_probe() {
    let (listener, url) = loopback();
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
    let client = Client::builder().no_proxy().build().unwrap();
    let path = tokio::time::timeout(
        WATCHDOG,
        download_to_temp_with_threads_and_first_byte_timeout(
            &client,
            &url,
            dir.path(),
            "single-flow fixture",
            &reporter,
            1,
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

#[tokio::test]
async fn valid_ranges_work_on_cloudflare_hosts_including_after_redirects() {
    for (host, redirect) in [
        ("gh.ch3ng.top", false),
        ("fixture.workers.dev", false),
        ("oc2gh.ch3ng.top", true),
    ] {
        let (listener, _) = loopback();
        let address = listener.local_addr().unwrap();
        let url = format!("http://{host}:{}/asset", address.port());
        let (entry, entry_url) = loopback();
        let redirect_url = url.clone();
        let dir = tempfile::tempdir().unwrap();
        let reporter = DownloadReporter::new("Cloudflare range fixture");
        let server = thread::spawn(move || {
            let data = payload();
            let redirect_request = || {
                let (mut socket, range) = accept(&entry);
                write!(socket, "HTTP/1.1 302 Found\r\nLocation: {redirect_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                range
            };
            if redirect {
                assert_eq!(redirect_request(), Some((0, 1)));
            }
            probe(&listener, &data);
            if redirect {
                for _ in 0..2 {
                    assert!(matches!(
                        redirect_request(),
                        Some((0, BLOCK) | (BLOCK, TOTAL))
                    ));
                }
            }
            let [mut front, mut back] = blocks(&listener);
            send_part(&mut front, &data, 0, BLOCK);
            send_part(&mut back, &data, BLOCK, TOTAL);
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
                if redirect { &entry_url } else { &url },
                dir.path(),
                "Cloudflare range fixture",
                &reporter,
                2,
                None,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let (listener, data) = server.join().unwrap();
        assert_no_request(&listener);
        assert_partition(&assert_output(&path, &data, &reporter));
    }
}

fn full_response(
    socket: &mut TcpStream,
    listener: &TcpListener,
    data: &[u8],
    reporter: &DownloadReporter,
) {
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        data.len()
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
    SmallAsset,
}

#[tokio::test]
async fn unsupported_probe_downloads_exactly_one_full_body_without_parallel_ranges() {
    for reply in [
        ProbeResponse::Full,
        ProbeResponse::WrongRange,
        ProbeResponse::TruncatedBody,
        ProbeResponse::SmallAsset,
    ] {
        let (listener, url) = loopback();
        let dir = tempfile::tempdir().unwrap();
        let reporter = Arc::new(DownloadReporter::new("range fixture"));
        let observed = Arc::clone(&reporter);
        let server = thread::spawn(move || {
            let mut data = payload();
            let (mut socket, range) = accept(&listener);
            assert_eq!(range, Some((0, 1)), "{reply:?}");
            match reply {
                ProbeResponse::Full => {}
                ProbeResponse::WrongRange => write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 1-1/{TOTAL}\r\nConnection: close\r\n\r\nx").unwrap(),
                ProbeResponse::TruncatedBody => partial_headers(&mut socket, 0, 1, TOTAL),
                ProbeResponse::SmallAsset => {
                    data.truncate(BLOCK);
                    send_part(&mut socket, &data, 0, 1);
                }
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
async fn invalid_resume_range_is_not_retried_or_mixed_with_the_full_download() {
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

        let (mut retry, range) = accept(&listener);
        assert_eq!(range, Some((PREFIX, BLOCK)));
        partial_headers(&mut retry, PREFIX + 1, BLOCK, TOTAL);
        drop(retry);

        let (mut full, range) = accept(&listener);
        assert_eq!(range, None);
        assert_eq!(observed.stream_revision(), 1);
        assert_eq!(observed.transferred(), 0);
        full_response(&mut full, &listener, &data, &observed);
        (listener, pending, data)
    });
    let path = download(&url, dir.path(), &reporter).await;
    let (listener, _pending, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert!(assert_output(&path, &data, &reporter).segments.is_empty());
}

#[tokio::test]
async fn interrupted_body_resumes_twice_from_last_written_byte_without_full_get() {
    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range fixture"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let [mut truncated, mut pending] = blocks(&listener);
        partial_headers(&mut truncated, 0, BLOCK, TOTAL);
        truncated.write_all(&data[..PREFIX]).unwrap();
        assert_partition(&progress_at(&observed, PREFIX));
        drop(truncated);

        let (mut retry, range) = accept(&listener);
        assert_eq!(range, Some((PREFIX, BLOCK)));
        // No Content-Length: a clean EOF is still premature for this Content-Range.
        write!(retry, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {PREFIX}-{}/{TOTAL}\r\nConnection: close\r\n\r\n", BLOCK - 1).unwrap();
        retry.write_all(&data[PREFIX..2 * PREFIX]).unwrap();
        assert_partition(&progress_at(&observed, 2 * PREFIX));
        drop(retry);

        let (mut retry, range) = accept(&listener);
        assert_eq!(range, Some((2 * PREFIX, BLOCK)));
        send_part(&mut retry, &data, 2 * PREFIX, BLOCK);
        drop(retry);
        send_part(&mut pending, &data, BLOCK, TOTAL);
        (listener, data)
    });
    let path = download(&url, dir.path(), &reporter).await;
    let (listener, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert_partition(&assert_output(&path, &data, &reporter));
    assert_eq!(reporter.stream_revision(), 0);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
