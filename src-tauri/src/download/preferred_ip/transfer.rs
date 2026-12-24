//! Try ranked endpoints within one existing Release candidate, not as extra racers.
use super::{pin, ranked_ips, record_transfer};
#[cfg(test)]
use crate::archive;
use crate::archive::DownloadReporter;
use crate::download::DownloadCandidate;
use reqwest::{Client, Response};
use std::cell::Cell;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;
use tokio::time::Instant;
use url::{Origin, Url};

const MAX_ATTEMPTS: usize = 3;
const FIRST_BYTE_LIMIT: Duration = Duration::from_secs(2);
// Internal retry signal, consumed here before a candidate result reaches the UI.
pub(crate) const UNMATCHED_PEER: &str = "preferred_ip_peer_mismatch";

tokio::task_local! {
    static ATTEMPT: Attempt;
}

struct Attempt {
    origin: Origin,
    peer: SocketAddr,
    initial_deadline: Cell<Option<Instant>>,
    started: Cell<Option<Instant>>,
    accepted: Cell<bool>,
    proven: Cell<bool>,
}

impl Attempt {
    fn new(url: &Url, peer: SocketAddr) -> Self {
        Self {
            origin: url.origin(),
            peer,
            initial_deadline: Cell::new(None),
            started: Cell::new(None),
            accepted: Cell::new(false),
            proven: Cell::new(true),
        }
    }

    fn observe(&self, origin: Origin, peer: Option<SocketAddr>) -> Result<(), String> {
        if origin != self.origin
            || peer.is_none_or(|addr| {
                addr.port() != self.peer.port()
                    || addr.ip().to_canonical() != self.peer.ip().to_canonical()
            })
        {
            self.proven.set(false);
            if !self.accepted.get() {
                return Err(UNMATCHED_PEER.into());
            }
        }
        Ok(())
    }

    fn speed(&self, reporter: &DownloadReporter) -> Option<u64> {
        if !self.proven.get() || !self.accepted.get() {
            return None;
        }
        let bytes = reporter.transferred();
        let elapsed = reporter
            .transfer_end()?
            .checked_duration_since(self.started.get()?)?;
        let micros = elapsed.as_micros().max(1);
        (bytes > 0).then(|| (u128::from(bytes) * 1_000_000 / micros).min(u64::MAX.into()) as u64)
    }
}

pub(crate) struct TransferSample {
    region: String,
    ip: IpAddr,
    bytes_per_second: u64,
}

impl TransferSample {
    pub(crate) fn record(self, candidate: &DownloadCandidate) {
        if let Some(proxy_id) = candidate.public_route_id() {
            record_transfer(
                &candidate.url,
                proxy_id,
                &self.region,
                self.ip,
                self.bytes_per_second,
            );
        }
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
            let now = Instant::now();
            let deadline = now + timeout.unwrap_or(FIRST_BYTE_LIMIT).min(FIRST_BYTE_LIMIT);
            attempt.started.set(Some(now));
            attempt.initial_deadline.set(Some(deadline));
            Some(deadline)
        })
        .unwrap_or_else(|_| normal())
}

// Only actual asset responses can attest to the connection carrying payload.
// A later Range response may still be usable, but a mixed transfer cannot teach us.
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

pub(crate) async fn download<F>(
    candidate: &DownloadCandidate,
    ordinary: &Client,
    enabled: bool,
    reporter: &DownloadReporter,
    transfer: impl Fn(Client) -> F,
) -> Result<(PathBuf, Option<TransferSample>), String>
where
    F: Future<Output = Result<PathBuf, String>> + Send,
{
    if enabled
        && let Some(proxy_id) = candidate.public_route_id()
        && let Ok(url) = Url::parse(&candidate.url)
        && let Some(port) = url.port_or_known_default()
        && let Some((region, ips)) = ranked_ips(&url, proxy_id)
    {
        for ip in ips.into_iter().take(MAX_ATTEMPTS) {
            let builder = crate::releases::download_client_builder(FIRST_BYTE_LIMIT);
            let Ok(pinned) = pin(builder, &url, ip).build() else {
                break;
            };
            let (result, accepted, speed) = ATTEMPT
                .scope(Attempt::new(&url, SocketAddr::new(ip, port)), async {
                    let result = transfer(pinned).await;
                    let (accepted, speed) = ATTEMPT.with(|attempt| {
                        let speed = result.as_ref().ok().and_then(|_| attempt.speed(reporter));
                        (attempt.accepted.get(), speed)
                    });
                    (result, accepted, speed)
                })
                .await;
            match result {
                Ok(path) => {
                    return Ok((
                        path,
                        speed.map(|bytes_per_second| TransferSample {
                            region,
                            ip,
                            bytes_per_second,
                        }),
                    ));
                }
                Err(error) if error == "download.cancelled" || accepted => {
                    // Once the initial payload or a valid Range probe arrived, keep the
                    // ordinary range retries; do not start over on another endpoint.
                    return Err(error);
                }
                Err(error) if error == UNMATCHED_PEER => break,
                Err(_) => {}
            }
        }
    }
    transfer(ordinary.clone()).await.map(|path| (path, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_attempt() -> Attempt {
        let url = Url::parse("https://mirror.example:8443/path").unwrap();
        Attempt::new(&url, "192.0.2.1:8443".parse().unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn initial_requests_share_two_seconds_then_ranges_keep_their_own_limit() {
        ATTEMPT
            .scope(local_attempt(), async {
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
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn speed_uses_only_written_network_bytes_not_restored_progress() {
        let reporter = DownloadReporter::new("test");
        ATTEMPT
            .scope(local_attempt(), async {
                initial_deadline(None);
                accept_initial();
                tokio::time::advance(Duration::from_secs(2)).await;
                reporter.received(1024);
                // Persisted ranges still count toward the complete file, not the sample.
                archive::emit_progress(
                    &reporter,
                    "test",
                    8192,
                    Some(8192),
                    Duration::from_secs(2),
                    true,
                );
                assert_eq!(ATTEMPT.with(|attempt| attempt.speed(&reporter)), Some(512));
            })
            .await;
    }

    #[test]
    fn rejects_other_origin_peer_port_and_missing_peer() {
        let url = Url::parse("https://mirror.example:8443/path").unwrap();
        let peer = "192.0.2.1:8443".parse().unwrap();
        let other = Url::parse("https://cdn.example:8443/asset").unwrap();
        for (origin, addr) in [
            (other.origin(), Some(peer)),
            (url.origin(), Some("192.0.2.99:8443".parse().unwrap())),
            (url.origin(), Some("192.0.2.1:443".parse().unwrap())),
            (url.origin(), None),
        ] {
            let attempt = Attempt::new(&url, peer);
            assert_eq!(attempt.observe(origin, addr), Err(UNMATCHED_PEER.into()));
            assert!(!attempt.proven.get());
        }
        let attempt = Attempt::new(&url, peer);
        assert_eq!(attempt.observe(url.origin(), Some(peer)), Ok(()));
        assert!(attempt.proven.get());
        attempt.accepted.set(true);
        assert_eq!(attempt.observe(other.origin(), Some(peer)), Ok(()));
        assert!(!attempt.proven.get());
    }
}
