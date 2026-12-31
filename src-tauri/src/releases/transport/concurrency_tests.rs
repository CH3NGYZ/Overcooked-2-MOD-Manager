use super::super::test_support::{ApiTestServer, api_test_client};
use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

#[tokio::test]
async fn repository_read_starts_while_another_read_waits_for_its_body() {
    let fixture_timeout = Duration::from_secs(30);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/releases", listener.local_addr().unwrap());
    let (sent_headers, headers_received) = tokio::sync::oneshot::channel();
    let (keep_open, close_socket) = std::sync::mpsc::channel::<()>();
    let worker = std::thread::spawn(move || {
        let deadline = Instant::now() + fixture_timeout;
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "request did not reach fixture");
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => panic!("fixture accept failed: {error}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let mut buffer = [0; 1024];
            let count = socket.read(&mut buffer).unwrap();
            assert!(count > 0 && request.len() + count <= 8192);
            request.extend_from_slice(&buffer[..count]);
        }
        // No body bytes arrive until the test has cancelled this read.
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n")
            .unwrap();
        sent_headers.send(()).unwrap();
        let _ = close_socket.recv_timeout(fixture_timeout);
    });
    let first = tokio::spawn(async move {
        let target = RepositoryApiTarget::new(&url, &Provider::Gitcode, None);
        fetch_release_api_with_retries(&api_test_client(), target).await
    });
    tokio::time::timeout(fixture_timeout, headers_received)
        .await
        .unwrap()
        .unwrap();

    let next = ApiTestServer::new(vec![("200 OK", "[]")]);
    let client = api_test_client();
    let target = RepositoryApiTarget::new(&next.url, &Provider::Gitcode, None);
    let (releases, received, _) = tokio::time::timeout(
        Duration::from_secs(5),
        fetch_release_api_with_retries(&client, target),
    )
    .await
    .expect("the second read must complete while the first body is blocked")
    .unwrap();
    assert!(releases.is_empty());
    assert_eq!(received, 0);
    assert_eq!(next.requests().len(), 1);
    assert!(!first.is_finished());

    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    drop(keep_open);
    worker.join().unwrap();
}
