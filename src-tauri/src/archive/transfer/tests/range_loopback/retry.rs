use super::*;

#[tokio::test]
async fn invalid_resume_range_fails_closed_without_restarting_as_a_full_download() {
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

        assert_no_request(&listener);
        (listener, pending)
    });
    let client = Client::builder().no_proxy().build().unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        download_to_temp_with_threads_and_first_byte_timeout(
            &client,
            &url,
            dir.path(),
            "invalid resume",
            &reporter,
            2,
            None,
        ),
    )
    .await
    .expect("invalid Range must return an error, not send an unbounded full GET");
    assert_eq!(result.unwrap_err(), "download.badRangeResponse");
    let (listener, _pending) = server.join().unwrap();
    assert_no_request(&listener);
    assert_eq!(reporter.transferred(), PREFIX as u64);
    assert!(!reporter.snapshot().segments.is_empty());
}

#[tokio::test]
async fn disconnected_range_retries_ten_times_from_the_written_cursor_without_full_get() {
    let (listener, url) = loopback();
    let dir = tempfile::tempdir().unwrap();
    let reporter = Arc::new(DownloadReporter::new("range disconnect"));
    let observed = Arc::clone(&reporter);
    let server = thread::spawn(move || {
        let data = payload();
        probe(&listener, &data);
        let [mut front, mut peer] = blocks(&listener);
        partial_headers(&mut front, 0, BLOCK, TOTAL);
        front.write_all(&data[..PREFIX]).unwrap();
        assert_partition(&progress_at(&observed, PREFIX));
        drop(front);
        for attempt in 1..=10 {
            let (mut retry, range) = accept(&listener);
            assert_eq!(
                range,
                Some((PREFIX, BLOCK)),
                "retry {attempt} must not reset the file"
            );
            if attempt == 10 {
                send_part(&mut retry, &data, PREFIX, BLOCK);
            }
            // Closing before any headers reproduces a transport failure on just this Range.
        }
        send_part(&mut peer, &data, BLOCK, TOTAL);
        (listener, data)
    });
    let path = download(&url, dir.path(), &reporter).await;
    let (listener, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert_partition(&assert_output(&path, &data, &reporter));
    assert_eq!(reporter.transferred(), TOTAL as u64);
}

#[tokio::test]
async fn repeated_body_stalls_preserve_the_checkpoint_after_ten_retries() {
    let (listener, url) = loopback();
    let dir = resume_fixture_dir();
    let reporter = DownloadReporter::new("body stalls");
    let server = thread::spawn(move || {
        let data = payload();
        let etag = Some(REVISION_ONE);
        probe_with_etag(&listener, &data, etag);
        let [mut front, mut back] = blocks_with_etag(&listener, etag);
        partial_headers_with_etag(&mut front, 0, BLOCK, TOTAL, etag);
        front.write_all(&data[..PREFIX]).unwrap();
        send_part_with_etag(&mut back, &data, BLOCK, TOTAL, etag);
        drop(back);

        for cursor in PREFIX..PREFIX + 10 {
            let (mut retry, range) = accept_with_if_range(&listener, etag);
            assert_eq!(range, Some((cursor, BLOCK)));
            partial_headers_with_etag(&mut retry, cursor, BLOCK, TOTAL, etag);
            if cursor < PREFIX + 9 {
                retry.write_all(&data[cursor..cursor + 1]).unwrap();
            }
            front = retry; // Keep the latest body open until its read deadline.
        }
        (listener, front, data)
    });
    let client = Client::builder()
        .no_proxy()
        .read_timeout(Duration::from_millis(500))
        .build()
        .unwrap();
    let result = tokio::time::timeout(
        WATCHDOG,
        download_to_temp_with_threads_and_first_byte_timeout(
            &client,
            &url,
            dir.path(),
            "body stalls",
            &reporter,
            2,
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(result.unwrap_err(), "download.rangeStalled");
    assert_eq!(reporter.transferred(), (RETAINED + 9) as u64);
    let (listener, _last_body, data) = server.join().unwrap();
    assert_no_request(&listener);

    let server = thread::spawn(move || {
        let etag = Some(REVISION_ONE);
        probe_with_etag(&listener, &data, etag);
        let (mut missing, range) = accept_with_if_range(&listener, etag);
        assert_eq!(range, Some((PREFIX + 9, BLOCK)));
        send_part_with_etag(&mut missing, &data, PREFIX + 9, BLOCK, etag);
        (listener, data)
    });
    let resumed = DownloadReporter::new("resume after timeout");
    let path = download(&url, dir.path(), &resumed).await;
    let (listener, data) = server.join().unwrap();
    assert_no_request(&listener);
    assert_partition(&assert_assembled(&path, &data, &resumed));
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
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
