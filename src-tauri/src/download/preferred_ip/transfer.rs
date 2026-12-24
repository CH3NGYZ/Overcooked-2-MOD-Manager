//! Try ranked endpoints within one existing candidate, not as extra racers.
use super::{CONFIG, pin, ranked_ips};
use crate::download::DownloadCandidate;
use reqwest::{Client, Response};
use std::cell::Cell;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::time::Instant;
use url::{Origin, Url};

const MAX_ATTEMPTS: usize = 3;
const FIRST_BYTE_LIMIT: Duration = Duration::from_secs(2);
pub(crate) const UNMATCHED_PEER: &str = "preferred_ip_peer_mismatch";

tokio::task_local! { static ATTEMPT: Attempt; }

struct Attempt {
    origin: Origin,
    peer: SocketAddr,
    initial_deadline: Cell<Option<Instant>>,
    accepted: Cell<bool>,
}

fn matches_peer(
    origin: &Origin,
    peer: SocketAddr,
    actual: Origin,
    addr: Option<SocketAddr>,
) -> bool {
    *origin == actual
        && addr.is_some_and(|addr| {
            addr.port() == peer.port() && addr.ip().to_canonical() == peer.ip().to_canonical()
        })
}

impl Attempt {
    fn new(url: &Url, peer: SocketAddr) -> Self {
        Self {
            origin: url.origin(),
            peer,
            initial_deadline: Cell::new(None),
            accepted: Cell::new(false),
        }
    }

    fn observe(&self, origin: Origin, peer: Option<SocketAddr>) -> Result<(), String> {
        if !self.accepted.get() && !matches_peer(&self.origin, self.peer, origin, peer) {
            return Err(UNMATCHED_PEER.into());
        }
        Ok(())
    }
}

// Start after acquiring the existing request slot. An unsupported Range probe
// and its subsequent single-stream GET share this same initial deadline.
pub(crate) fn initial_deadline(timeout: Option<Duration>) -> Option<Instant> {
    let normal = || timeout.map(|wait| Instant::now() + wait);
    ATTEMPT
        .try_with(|attempt| {
            if attempt.accepted.get() {
                return normal();
            }
            if let Some(deadline) = attempt.initial_deadline.get() {
                return Some(deadline);
            }
            let deadline =
                Instant::now() + timeout.unwrap_or(FIRST_BYTE_LIMIT).min(FIRST_BYTE_LIMIT);
            attempt.initial_deadline.set(Some(deadline));
            Some(deadline)
        })
        .unwrap_or_else(|_| normal())
}

pub(crate) fn observe_response(response: &Response) -> Result<(), String> {
    if !response.status().is_success() {
        return Ok(());
    }
    ATTEMPT
        .try_with(|attempt| attempt.observe(response.url().origin(), response.remote_addr()))
        .unwrap_or(Ok(()))
}

pub(crate) fn accept_initial() {
    let _ = ATTEMPT.try_with(|attempt| attempt.accepted.set(true));
}

pub(crate) async fn download<T, F>(
    candidate: &DownloadCandidate,
    ordinary: &Client,
    enabled: bool,
    transfer: impl Fn(Client) -> F,
) -> Result<T, String>
where
    F: Future<Output = Result<T, String>> + Send,
{
    if enabled
        && let Some(proxy_id) = candidate.public_route_id()
        && let Ok(url) = Url::parse(&candidate.url)
        && let Some(port) = url.port_or_known_default()
    {
        for ip in ranked_ips(&url, proxy_id, false)
            .await
            .into_iter()
            .take(MAX_ATTEMPTS)
        {
            let builder = crate::releases::download_client_builder(FIRST_BYTE_LIMIT);
            let Ok(pinned) = pin(builder, &url, ip).build() else {
                break;
            };
            let (result, accepted) = ATTEMPT
                .scope(Attempt::new(&url, SocketAddr::new(ip, port)), async {
                    let result = transfer(pinned).await;
                    (result, ATTEMPT.with(|attempt| attempt.accepted.get()))
                })
                .await;
            match result {
                Ok(_) => return result,
                Err(error) if error == "download.cancelled" || accepted => return Err(error),
                Err(error) if error == UNMATCHED_PEER => break,
                Err(_) => {}
            }
        }
    }
    transfer(ordinary.clone()).await
}

pub(crate) async fn api_clients(url: &Url, proxy_id: &str) -> Vec<(IpAddr, Client)> {
    let Some(config) = CONFIG.get() else {
        return Vec::new();
    };
    let ips = ranked_ips(url, proxy_id, true).await;
    if ips.is_empty() {
        return Vec::new();
    }
    let timeout = config.network_snapshot().api_timeout();
    ips.into_iter()
        .take(MAX_ATTEMPTS)
        .filter_map(|ip| {
            let builder = crate::releases::api_client_builder(timeout)
                .connect_timeout(timeout.min(FIRST_BYTE_LIMIT));
            pin(builder, url, ip)
                .build()
                .ok()
                .map(|client| (ip, client))
        })
        .collect()
}

pub(crate) fn api_peer_matches(url: &Url, ip: IpAddr, response: &Response) -> bool {
    url.port_or_known_default().is_some_and(|port| {
        matches_peer(
            &url.origin(),
            SocketAddr::new(ip, port),
            response.url().origin(),
            response.remote_addr(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn initial_requests_share_two_seconds_then_ranges_keep_their_own_limit() {
        let url = Url::parse("https://mirror.example:8443/path").unwrap();
        ATTEMPT
            .scope(
                Attempt::new(&url, "192.0.2.1:8443".parse().unwrap()),
                async {
                    let normal = Some(Duration::from_secs(20));
                    let first = initial_deadline(normal).unwrap();
                    assert_eq!(first - Instant::now(), Duration::from_secs(2));
                    tokio::time::advance(Duration::from_secs(1)).await;
                    assert_eq!(initial_deadline(normal), Some(first));
                    accept_initial();
                    assert_eq!(
                        initial_deadline(normal).unwrap() - Instant::now(),
                        normal.unwrap()
                    );
                },
            )
            .await;
    }

    #[test]
    fn rejects_other_origin_peer_port_and_missing_peer_until_payload_is_accepted() {
        let url = Url::parse("https://mirror.example:8443/path").unwrap();
        let peer = "192.0.2.1:8443".parse().unwrap();
        let other = Url::parse("https://cdn.example:8443/asset").unwrap();
        let attempt = Attempt::new(&url, peer);
        for (origin, addr) in [
            (other.origin(), Some(peer)),
            (url.origin(), Some("192.0.2.99:8443".parse().unwrap())),
            (url.origin(), Some("192.0.2.1:443".parse().unwrap())),
            (url.origin(), None),
        ] {
            assert_eq!(attempt.observe(origin, addr), Err(UNMATCHED_PEER.into()));
        }
        assert_eq!(attempt.observe(url.origin(), Some(peer)), Ok(()));
        attempt.accepted.set(true);
        assert_eq!(attempt.observe(other.origin(), Some(peer)), Ok(()));
    }
}
