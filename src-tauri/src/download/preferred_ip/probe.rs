use crate::http_diagnostics::HttpRequestExt;
use reqwest::{StatusCode, header};
use std::net::IpAddr;
use std::time::Duration;
use tokio::time::Instant;

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Measure the edge, not the business proxy. The caller pins the connection IP,
/// keeps HTTPS verification on the sample host and disables redirects.
pub(super) async fn measure(
    client: &reqwest::Client,
    url: &url::Url,
    ip: IpAddr,
) -> Result<u64, &'static str> {
    let started = Instant::now();
    let mut received = 0;
    let result = tokio::time::timeout_at(started + PROBE_TIMEOUT, async {
        let mut response = client
            .get(url.clone())
            .header(header::ACCEPT_ENCODING, "identity")
            .send_logged_metadata()
            .await
            .map_err(|_| "request")?;
        if response.url().origin() != url.origin() {
            return Err("origin");
        }
        if response.remote_addr().is_none_or(|peer| {
            Some(peer.port()) != url.port_or_known_default()
                || peer.ip().to_canonical() != ip.to_canonical()
        }) {
            return Err("peer");
        }
        if response.status() != StatusCode::OK {
            return Err("status");
        }
        if response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                let mime = value.split(';').next().unwrap_or_default().trim();
                ["text/html", "application/json", "application/xhtml+xml"]
                    .iter()
                    .any(|kind| mime.eq_ignore_ascii_case(kind))
            })
        {
            return Err("content-type");
        }
        if response
            .headers()
            .get_all(header::CONTENT_ENCODING)
            .iter()
            .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
        {
            return Err("encoding");
        }
        let length = response.content_length();
        if length == Some(0) {
            return Err("length");
        }
        while let Some(chunk) = response.chunk().await.map_err(|_| "body")? {
            received += chunk.len() as u64;
        }
        if length.is_some_and(|length| received != length) {
            return Err("length");
        }
        Ok(started.elapsed())
    })
    .await;
    let elapsed = match result {
        Ok(result) => result?,
        Err(_) if received > 0 => PROBE_TIMEOUT,
        Err(_) => return Err("timeout"),
    };
    if received == 0 {
        return Err("length");
    }
    let bytes_per_second = received as u128 * 1_000_000_000 / elapsed.as_nanos().max(1);
    Ok((bytes_per_second as u64).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    const FIXTURE_TIMEOUT: Duration = Duration::from_secs(14);
    const FIXTURE_SAMPLE_BYTES: usize = 20 * 1024 * 1024;

    async fn listen() -> (TcpListener, url::Url) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let url = url::Url::parse(&format!(
            "http://{address}/sample?bytes={FIXTURE_SAMPLE_BYTES}"
        ))
        .unwrap();
        (listener, url)
    }

    async fn serve(listener: TcpListener, status: &str, fields: &str, body: &[u8]) -> TcpStream {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            assert!(request.len() < 8192);
            let mut byte = [0];
            socket.read_exact(&mut byte).await.unwrap();
            request.push(byte[0]);
        }
        let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
        assert!(request.starts_with(&format!(
            "get /sample?bytes={FIXTURE_SAMPLE_BYTES} http/1.1\r\n"
        )));
        assert!(!request.contains("\r\nrange:"));
        assert!(!request.contains("\r\nauthorization:"));
        assert!(request.contains("\r\naccept-encoding: identity\r\n"));
        let head = format!("HTTP/1.1 {status}\r\n{fields}Connection: close\r\n\r\n");
        socket.write_all(head.as_bytes()).await.unwrap();
        let _ = socket.write_all(body).await;
        // Probe should finish while server holds the socket open.
        socket
    }

    async fn probe_response(
        ip: IpAddr,
        status: &str,
        fields: &str,
        body: &[u8],
    ) -> Result<u64, &'static str> {
        let (listener, url) = listen().await;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let (result, _) = tokio::time::timeout(FIXTURE_TIMEOUT, async {
            tokio::join!(
                measure(&client, &url, ip),
                serve(listener, status, fields, body)
            )
        })
        .await
        .expect("loopback probe and fixture must finish");
        result
    }

    #[tokio::test]
    async fn measures_the_configured_download_without_waiting_for_socket_close() {
        for (ip, length) in [
            (LOOPBACK, FIXTURE_SAMPLE_BYTES),
            ("::ffff:127.0.0.1".parse().unwrap(), 4),
        ] {
            let fields =
                format!("Content-Length: {length}\r\nContent-Type: application/octet-stream\r\n");
            let speed = probe_response(ip, "200 OK", &fields, &vec![b'a'; length])
                .await
                .unwrap();
            assert!(speed > length as u64 / PROBE_TIMEOUT.as_secs());
        }
    }

    #[tokio::test]
    async fn does_not_accept_a_sample_truncated_after_the_old_one_mib_cutoff() {
        let (listener, url) = listen().await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let fields = format!("Content-Length: {FIXTURE_SAMPLE_BYTES}\r\n");
        let partial = vec![b'a'; 2 * 1024 * 1024];
        let (result, ()) = tokio::time::timeout(FIXTURE_TIMEOUT, async {
            tokio::join!(measure(&client, &url, LOOPBACK), async {
                drop(serve(listener, "200 OK", &fields, &partial).await);
            })
        })
        .await
        .expect("truncated sample fixture must finish");
        assert!(matches!(result, Err("body" | "length")), "{result:?}");
    }

    #[tokio::test]
    async fn rejects_responses_from_another_peer() {
        let ip = "127.0.0.2".parse().unwrap();
        assert_eq!(
            probe_response(ip, "200 OK", "Content-Length: 0\r\n", b"").await,
            Err("peer")
        );
    }

    #[tokio::test]
    async fn rejects_another_final_origin_even_with_the_same_peer_ip() {
        let (listener, url) = listen().await;
        let (other_listener, other_url) = listen().await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let redirect = format!("Location: {other_url}\r\nContent-Length: 0\r\n");
        let (result, _, _) = tokio::time::timeout(FIXTURE_TIMEOUT, async {
            tokio::join!(
                measure(&client, &url, LOOPBACK),
                serve(listener, "302 Found", &redirect, b""),
                serve(other_listener, "200 OK", "Content-Length: 0\r\n", b""),
            )
        })
        .await
        .expect("loopback redirect and probe must finish");
        assert_eq!(result, Err("origin"));
    }

    #[tokio::test]
    async fn rejects_unusable_responses_without_consuming_error_bodies() {
        for (status, headers, reason) in [
            ("206 Partial Content", "", "status"),
            ("302 Found", "Location: /unexpected\r\n", "status"),
            ("403 Forbidden", "", "status"),
            (
                "200 OK",
                "Content-Type: text/html;charset=utf-8\r\n",
                "content-type",
            ),
            (
                "200 OK",
                "Content-Type: application/json\r\n",
                "content-type",
            ),
            ("200 OK", "Content-Encoding: gzip\r\n", "encoding"),
        ] {
            let fields = format!("Content-Length: {FIXTURE_SAMPLE_BYTES}\r\n{headers}");
            assert_eq!(
                probe_response(LOOPBACK, status, &fields, b"").await,
                Err(reason)
            );
        }
        assert_eq!(
            probe_response(LOOPBACK, "200 OK", "Content-Length: 0\r\n", b"").await,
            Err("length")
        );
    }
}
