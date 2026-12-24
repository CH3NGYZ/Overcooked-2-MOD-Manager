use crate::http_diagnostics::HttpRequestExt;
use reqwest::{StatusCode, header};
use std::net::IpAddr;
use std::time::Duration;
use tokio::time::Instant;

const SAMPLE_BYTES: usize = 10 * 1024 * 1024;
const SAMPLE_END: usize = SAMPLE_BYTES - 1;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Measures throughput from request start until the byte cap or deadline.
/// The caller must supply a TLS-verifying, IP-pinned client with redirects disabled.
pub(super) async fn measure(
    client: &reqwest::Client,
    url: &url::Url,
    ip: IpAddr,
) -> Result<u64, &'static str> {
    let started = Instant::now();
    let deadline = started + PROBE_TIMEOUT;
    let mut received = 0;
    let elapsed = tokio::time::timeout_at(deadline, async {
        let mut response = client
            .get(url.clone())
            .header(header::RANGE, format!("bytes=0-{SAMPLE_END}"))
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
        if response.status() != StatusCode::PARTIAL_CONTENT {
            return Err("status");
        }
        if !valid_content_range(response.headers()) {
            return Err("range");
        }
        if response
            .headers()
            .get_all(header::CONTENT_ENCODING)
            .iter()
            .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
        {
            return Err("encoding");
        }
        if response
            .content_length()
            .is_some_and(|length| length != SAMPLE_BYTES as u64)
        {
            return Err("length");
        }

        loop {
            let chunk = response.chunk().await;
            let now = Instant::now();
            // The body can become ready on the same poll as the timeout.
            if now >= deadline {
                return Ok(PROBE_TIMEOUT);
            }
            let chunk = chunk.map_err(|_| "body")?.ok_or("length")?;
            if chunk.len() > SAMPLE_BYTES - received {
                return Err("length");
            }
            received += chunk.len();
            if received == SAMPLE_BYTES {
                return Ok(now - started);
            }
        }
    })
    .await
    .unwrap_or(Ok(PROBE_TIMEOUT))?;

    if received == 0 {
        return Err("timeout");
    }
    let bytes_per_second = received as u128 * 1_000_000_000 / elapsed.as_nanos().max(1);
    Ok((bytes_per_second as u64).max(1))
}

fn valid_content_range(headers: &header::HeaderMap) -> bool {
    let values = headers.get_all(header::CONTENT_RANGE);
    let mut ranges = values.iter();
    let prefix = format!("bytes 0-{SAMPLE_END}/");
    let total = ranges
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix(prefix.as_str()))
        .filter(|total| total.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|total| total.parse::<u64>().ok());
    ranges.next().is_none() && total.is_some_and(|total| total >= SAMPLE_BYTES as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    const CONTENT_RANGE: &str = "Content-Range: bytes 0-10485759/20971520\r\n";
    const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    const FIXTURE_TIMEOUT: Duration = Duration::from_secs(14);

    async fn listen() -> (TcpListener, url::Url) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let url = url::Url::parse(&format!("http://{address}/sample")).unwrap();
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
        assert!(request.starts_with("get /sample http/1.1\r\n"));
        assert!(request.contains("\r\nrange: bytes=0-10485759\r\n"));
        assert!(request.contains("\r\naccept-encoding: identity\r\n"));

        let head = format!("HTTP/1.1 {status}\r\n{fields}Connection: close\r\n\r\n");
        socket.write_all(head.as_bytes()).await.unwrap();
        let _ = socket.write_all(body).await;
        // Keep the connection open so rejected headers cannot rely on body EOF.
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
    async fn measures_an_exact_partial_response() {
        let fields = format!("{CONTENT_RANGE}Content-Length: 10485760\r\n");
        let body = vec![b'a'; SAMPLE_BYTES];
        for ip in [LOOPBACK, "::ffff:127.0.0.1".parse().unwrap()] {
            assert!(
                probe_response(ip, "206 Partial Content", &fields, &body)
                    .await
                    .unwrap()
                    > 0
            );
        }
    }

    #[tokio::test]
    async fn rejects_responses_from_another_peer() {
        let ip = "127.0.0.2".parse().unwrap();
        let fields = format!("{CONTENT_RANGE}Content-Length: 10485760\r\n");
        assert_eq!(
            probe_response(ip, "206 Partial Content", &fields, b"").await,
            Err("peer")
        );
    }

    #[tokio::test]
    async fn rejects_another_final_origin_even_with_the_same_peer_ip() {
        let (listener, url) = listen().await;
        let (other_listener, other_url) = listen().await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let redirect = format!("Location: {other_url}\r\nContent-Length: 0\r\n");
        let fields = format!("{CONTENT_RANGE}Content-Length: 10485760\r\n");
        let (result, _, _) = tokio::time::timeout(FIXTURE_TIMEOUT, async {
            tokio::join!(
                measure(&client, &url, LOOPBACK),
                serve(listener, "302 Found", &redirect, b""),
                serve(other_listener, "206 Partial Content", &fields, b""),
            )
        })
        .await
        .expect("loopback redirect and probe must finish");
        assert_eq!(result, Err("origin"));
    }

    #[tokio::test]
    async fn rejects_non_partial_statuses() {
        for (status, extra) in [
            ("200 OK", ""),
            ("302 Found", "Location: /unexpected\r\n"),
            ("500 Internal Server Error", ""),
        ] {
            let fields = format!("{extra}Content-Length: 10485760\r\n");
            assert_eq!(
                probe_response(LOOPBACK, status, &fields, b"").await,
                Err("status")
            );
        }
    }

    #[tokio::test]
    async fn rejects_invalid_or_repeated_content_range() {
        for value in [
            "bytes 1-10485760/20971520",
            "bytes 0-10485758/20971520",
            "bytes 0-10485759/10485759",
            "bytes 0-10485759/*",
            "bytes 0-10485759/+20971520",
            "bytes 0-10485759/20971520\r\nContent-Range: bytes 0-10485759/20971520",
        ] {
            let fields = format!("Content-Range: {value}\r\nContent-Length: 10485760\r\n");
            assert_eq!(
                probe_response(LOOPBACK, "206 Partial Content", &fields, b"").await,
                Err("range")
            );
        }
    }

    #[tokio::test]
    async fn rejects_non_identity_encoding_or_wrong_advertised_length() {
        for (extra, reason) in [
            (
                "Content-Encoding: gzip\r\nContent-Length: 10485760\r\n",
                "encoding",
            ),
            ("Content-Length: 10485761\r\n", "length"),
        ] {
            let fields = format!("{CONTENT_RANGE}{extra}");
            assert_eq!(
                probe_response(LOOPBACK, "206 Partial Content", &fields, b"").await,
                Err(reason)
            );
        }
    }

    #[tokio::test]
    async fn rejects_short_chunked_body_at_eof() {
        let fields = format!("{CONTENT_RANGE}Transfer-Encoding: chunked\r\n");
        let body = b"1\r\nx\r\n0\r\n\r\n";
        assert_eq!(
            probe_response(LOOPBACK, "206 Partial Content", &fields, body).await,
            Err("length")
        );
    }

    #[tokio::test]
    async fn stops_at_the_cap_without_waiting_for_chunked_eof() {
        let fields = format!("{CONTENT_RANGE}Transfer-Encoding: chunked\r\n");
        let mut body = format!("{SAMPLE_BYTES:x}\r\n").into_bytes();
        body.resize(body.len() + SAMPLE_BYTES, b'a');
        body.extend_from_slice(b"\r\n");
        let speed = tokio::time::timeout(
            Duration::from_secs(8),
            probe_response(LOOPBACK, "206 Partial Content", &fields, &body),
        )
        .await
        .expect("reaching the cap must finish before the deadline")
        .unwrap();
        assert!(speed > SAMPLE_BYTES as u64 / 10);
    }

    #[tokio::test]
    async fn scores_partial_body_at_ten_seconds_including_response_wait() {
        let (listener, url) = listen().await;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let fields = format!("{CONTENT_RANGE}Content-Length: 10485760\r\n");
        let started = Instant::now();
        let (result, _) = tokio::time::timeout(FIXTURE_TIMEOUT, async {
            tokio::join!(measure(&client, &url, LOOPBACK), async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let mut socket = serve(listener, "206 Partial Content", &fields, b"").await;
                tokio::time::sleep(Duration::from_secs(1)).await;
                socket.write_all(&[b'a'; 500]).await.unwrap();
                socket
            })
        })
        .await
        .expect("headers and first byte must share the request deadline");
        assert_eq!(result, Ok(50));
        assert!(started.elapsed() >= Duration::from_secs(10));
    }

    #[tokio::test]
    async fn times_out_at_ten_seconds_if_no_body_bytes_arrive() {
        let fields = format!("{CONTENT_RANGE}Content-Length: 10485760\r\n");
        let started = Instant::now();
        assert_eq!(
            probe_response(LOOPBACK, "206 Partial Content", &fields, b"").await,
            Err("timeout")
        );
        assert!(started.elapsed() >= Duration::from_secs(10));
    }
}
