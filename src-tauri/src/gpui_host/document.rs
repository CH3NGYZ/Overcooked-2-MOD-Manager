//! Images embedded in third-party Markdown are opt-in. They use a fresh
//! public connection, never repository credentials, cookies or local paths.
use crate::http_diagnostics::HttpRequestExt;
use reqwest::{Response, Url, header::LOCATION, redirect::Policy};
use std::time::Duration;

const MAX_BYTES: usize = 6 * 1024 * 1024;
const MAX_REDIRECTS: usize = 4;
const FAILED: &str = "tools.downloadFailed";

fn destination(url: &Url) -> Option<(&str, u16)> {
    let host = url.domain()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !host.contains('.')
        || host.ends_with('.')
        || [".local", ".internal", ".lan", ".localhost"]
            .iter()
            .any(|suffix| host.ends_with(suffix))
    {
        return None;
    }
    Some((host, url.port_or_known_default()?))
}

fn redirect(from: &Url, location: &str) -> Option<Url> {
    let next = from.join(location).ok()?;
    destination(&next)?;
    if from.scheme() == "https" && next.scheme() != "https" {
        return None;
    }
    Some(next)
}

async fn read(mut response: Response) -> Option<Vec<u8>> {
    if response.status() != reqwest::StatusCode::OK
        || response
            .content_length()
            .is_some_and(|n| n > MAX_BYTES as u64)
    {
        return None;
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_BYTES - data.len() {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    (!data.is_empty()).then_some(data)
}

async fn fetch(address: &str) -> Option<Vec<u8>> {
    let mut url = Url::parse(address).ok()?;
    for _ in 0..=MAX_REDIRECTS {
        let (host, port) = destination(&url)?;
        let addresses = crate::dns::lookup(host, port).await.ok()?;
        if addresses.is_empty() || !addresses.iter().all(|a| crate::dns::is_public_ip(a.ip())) {
            return None;
        }
        // Pin the exact answers checked above. Check every redirect from
        // scratch, including links to image CDNs on a different origin.
        let response = crate::dns::system_client_builder()
            .no_proxy()
            .redirect(Policy::none())
            .resolve_to_addrs(host, &addresses)
            .build()
            .ok()?
            .get(url.clone())
            .send_logged_metadata()
            .await
            .ok()?;
        if !response.status().is_redirection() {
            return read(response).await;
        }
        url = redirect(&url, response.headers().get(LOCATION)?.to_str().ok()?)?;
    }
    None
}

pub(super) async fn native_document_image(url: String) -> Result<tauri::ipc::Response, String> {
    let bytes = tokio::time::timeout(Duration::from_secs(15), fetch(&url))
        .await
        .ok()
        .flatten()
        .ok_or(FAILED)?;
    tauri::async_runtime::spawn_blocking(move || {
        oc2_native::document_image(&bytes)
            .map(tauri::ipc::Response::new)
            .ok_or_else(|| FAILED.to_string())
    })
    .await
    .map_err(|_| FAILED.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_local_images_and_invalid_redirects_before_dns() {
        let base = Url::parse("https://raw.example/diagrams/a.png").unwrap();
        assert_eq!(destination(&base), Some(("raw.example", 443)));
        assert_eq!(redirect(&base, "../b.png").unwrap().path(), "/b.png");
        for target in [
            "http://raw.example/a.png",
            "https://user:pass@raw.example/file",
            "http://127.0.0.1",
            "https://[::1]",
            "https://router.local/keys",
            "https://localhost/example",
            "https://a.example.org:9443",
            "//10.0.0.1/private",
            "file:///tmp/local",
            "data:text/plain,text",
        ] {
            assert!(redirect(&base, target).is_none(), "{target}");
        }
    }

    #[tokio::test]
    async fn require_an_entire_nonempty_image_within_the_limit() {
        fn response(status: u16, data: Vec<u8>) -> Response {
            http::Response::builder()
                .status(status)
                .body(data)
                .unwrap()
                .into()
        }
        assert_eq!(read(response(200, vec![1, 2])).await, Some(vec![1, 2]));
        assert!(read(response(206, vec![1])).await.is_none());
        assert!(read(response(200, vec![])).await.is_none());
        assert!(read(response(200, vec![0; MAX_BYTES + 1])).await.is_none());
        assert!(read(response(404, vec![1])).await.is_none());
    }
}
