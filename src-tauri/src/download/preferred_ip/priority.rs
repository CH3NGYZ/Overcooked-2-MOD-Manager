//! Pause background probes only while a real file transfer owns the network.
use super::{Active, Key, PROBE_PARALLELISM, Sample};
use futures_util::{StreamExt, stream};
use std::net::IpAddr;
use std::sync::{LazyLock, Mutex};
use tokio::sync::watch;

pub(super) static DOWNLOADS: LazyLock<watch::Sender<usize>> = LazyLock::new(|| watch::channel(0).0);

pub(crate) struct ForegroundDownload<'a>(&'a watch::Sender<usize>);

pub(crate) fn foreground_download() -> ForegroundDownload<'static> {
    ForegroundDownload::start(&DOWNLOADS)
}

impl<'a> ForegroundDownload<'a> {
    pub(super) fn start(downloads: &'a watch::Sender<usize>) -> Self {
        downloads.send_modify(|count| *count += 1);
        Self(downloads)
    }
}

impl Drop for ForegroundDownload<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

pub(super) async fn measure_pending<F>(
    state: &Mutex<Active>,
    mut downloads: watch::Receiver<usize>,
    measure: impl Fn(Key, IpAddr) -> F,
) where
    F: Future<Output = Result<u64, &'static str>>,
{
    loop {
        let mut jobs: Vec<_> = {
            let state = state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .results
                .iter()
                .flat_map(|results| results.iter())
                .flat_map(|(key, ips)| {
                    ips.iter()
                        .filter(|(_, sample)| **sample == Sample::Pending)
                        .enumerate()
                        .map(move |(index, (&ip, _))| (index, key.clone(), ip))
                })
                .collect()
        };
        if jobs.is_empty() {
            return;
        }
        // Do not take a foreground guard while waiting for preferred IPs: the
        // very probes a file needs would then be paused by its own wait.
        while *downloads.borrow_and_update() != 0 {
            if downloads.changed().await.is_err() {
                return;
            }
        }
        jobs.sort_unstable(); // Interleave groups so an early API winner can release the gate.
        let probes = async {
            let mut probes = stream::iter(jobs)
                .map(|(_, key, ip)| {
                    let result = measure(key.clone(), ip);
                    async move { (key, ip, result.await) }
                })
                .buffer_unordered(PROBE_PARALLELISM);
            while let Some((key, ip, result)) = probes.next().await {
                log::info!(
                    "代理优选测速：用途={:?}，主机={}，IP={}，结果={:?}",
                    key.0,
                    key.1.0,
                    ip,
                    result
                );
                let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                let samples = state.results.as_mut().unwrap().get_mut(&key).unwrap();
                samples.insert(ip, result.map_or(Sample::Failed, Sample::Speed));
                state.publish();
            }
        };
        tokio::select! {
            biased;
            // Dropping the in-flight probes releases their connections. Only
            // Pending samples are rebuilt on resume; failures are completed too.
            changed = downloads.changed() => if changed.is_err() { return; },
            () = probes => return,
        }
    }
}
