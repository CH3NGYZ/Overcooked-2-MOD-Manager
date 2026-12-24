use crate::http_diagnostics::HttpRequestExt;
use crate::network_policy::Intent;
use reqwest::{StatusCode, header};
use std::net::IpAddr;
use std::time::Duration;
use tokio::time::Instant;

const SAMPLE_BYTES: usize = 10 * 1024 * 1024;
const SAMPLE_END: usize = SAMPLE_BYTES - 1;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Measures throughput from request start until the byte cap or deadline.
/// The caller must supply a TLS-verifying, IP-pinned client with redirects disabled.
pub(super) async fn measure_for(
    client: &reqwest::Client,
    url: &url::Url,
    ip: IpAddr,
    intent: Intent,
) -> Result<u64, &'static str> {
    let started = Instant::now();
    let deadline = started + PROBE_TIMEOUT;
    let mut received = 0;
    let mut json = Vec::new();
    let elapsed = tokio::time::timeout_at(deadline, async {
        let mut request = client
            .get(url.clone())
            .header(header::ACCEPT_ENCODING, "identity");
        if intent == Intent::Api {
            request = request.header(header::ACCEPT, "application/vnd.github+json");
        } else {
            request = request.header(header::RANGE, format!("bytes=0-{SAMPLE_END}"));
        }
        let mut response = request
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
        let length = response.content_length();
        let expected = match (intent, response.status()) {
            (Intent::Release | Intent::Raw, StatusCode::PARTIAL_CONTENT) => {
                let expected = content_range_length(response.headers()).ok_or("range")?;
                if intent == Intent::Release && expected != SAMPLE_BYTES {
                    return Err("range");
                }
                if length.is_some_and(|length| length != expected as u64) {
                    return Err("length");
                }
                Some(expected as u64)
            }
            (Intent::Api | Intent::Raw, StatusCode::OK) => {
                if response
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/html"))
                {
                    return Err("content-type");
                }
                length
            }
            _ => return Err("status"),
        };
        if response
            .headers()
            .get_all(header::CONTENT_ENCODING)
            .iter()
            .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
        {
            return Err("encoding");
        }
        loop {
            let chunk = response.chunk().await;
            let now = Instant::now();
            if now >= deadline {
                return Err("timeout");
            }
            let Some(chunk) = chunk.map_err(|_| "body")? else {
                if expected.is_some_and(|length| length != received as u64) {
                    return Err("length");
                }
                return Ok(now - started);
            };
            let remaining = SAMPLE_BYTES - received;
            if chunk.len() > remaining
                && (intent != Intent::Raw || response.status() != StatusCode::OK)
            {
                return Err("length");
            }
            received += chunk.len().min(remaining);
            if expected.is_some_and(|length| length < received as u64) {
                return Err("length");
            }
            if intent == Intent::Api {
                json.extend_from_slice(&chunk);
            }
            if received == SAMPLE_BYTES || expected == Some(received as u64) {
                return Ok(now - started);
            }
        }
    })
    .await
    .unwrap_or(Err("timeout"));
    let elapsed = match elapsed {
        Err("timeout") if intent != Intent::Api && received > 0 => PROBE_TIMEOUT,
        other => other?,
    };
    if intent == Intent::Api
        && !serde_json::from_slice::<Vec<serde_json::Value>>(&json).is_ok_and(|items| {
            !items.is_empty() && items.iter().all(|item| item["tag_name"].is_string())
        })
    {
        return Err("json");
    }

    if received == 0 {
        return Err("timeout");
    }
    let bytes_per_second = received as u128 * 1_000_000_000 / elapsed.as_nanos().max(1);
    Ok((bytes_per_second as u64).max(1))
}

fn content_range_length(headers: &header::HeaderMap) -> Option<usize> {
    let values = headers.get_all(header::CONTENT_RANGE);
    let mut ranges = values.iter();
    let (end, total) = ranges
        .next()?
        .to_str()
        .ok()?
        .strip_prefix("bytes 0-")?
        .split_once('/')?;
    if ranges.next().is_some()
        || ![end, total]
            .iter()
            .all(|value| value.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let total = total.parse::<u64>().ok()?;
    let expected = total.min(SAMPLE_BYTES as u64) as usize;
    (end.parse::<usize>().ok()?.checked_add(1)? == expected).then_some(expected)
}

#[cfg(test)]
async fn measure(
    client: &reqwest::Client,
    url: &url::Url,
    ip: IpAddr,
) -> Result<u64, &'static str> {
    measure_for(client, url, ip, Intent::Release).await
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
        serve_for(listener, status, fields, body, Intent::Release).await
    }

    async fn serve_for(
        listener: TcpListener,
        status: &str,
        fields: &str,
        body: &[u8],
        intent: Intent,
    ) -> TcpStream {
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
        assert_eq!(
            request.contains("\r\nrange: bytes=0-10485759\r\n"),
            intent != Intent::Api
        );
        assert!(!request.contains("\r\nauthorization:"));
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
    async fn raw_accepts_small_files_and_api_only_accepts_a_real_release_list() {
        for (intent, status, content_type, range, body, valid) in [
            (
                Intent::Raw,
                "206 Partial Content",
                "application/octet-stream",
                "Content-Range: bytes 0-3/4\r\n",
                "MZ00",
                true,
            ),
            (
                Intent::Raw,
                "200 OK",
                "application/octet-stream",
                "",
                "MZ00",
                true,
            ),
            (
                Intent::Raw,
                "200 OK",
                "text/html;charset=utf-8",
                "",
                "<p>error</p>",
                false,
            ),
            (
                Intent::Api,
                "200 OK",
                "application/json",
                "",
                r#"[{"tag_name":"v1"}]"#,
                true,
            ),
            (
                Intent::Api,
                "200 OK",
                "application/json",
                "",
                r#"{"message":"rate limited"}"#,
                false,
            ),
        ] {
            let (listener, url) = listen().await;
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let fields = format!(
                "Content-Type: {content_type}\r\nContent-Length: {}\r\n{range}",
                body.len()
            );
            let (result, _) = tokio::time::timeout(FIXTURE_TIMEOUT, async {
                tokio::join!(
                    measure_for(&client, &url, LOOPBACK, intent),
                    serve_for(listener, status, &fields, body.as_bytes(), intent)
                )
            })
            .await
            .unwrap();
            assert_eq!(result.is_ok(), valid, "{intent:?} {result:?}");
        }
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
