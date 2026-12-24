//! Pause background probes only while a real file transfer owns the network.
use super::{Active, PROBE_PARALLELISM, Sample};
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
    measure: impl Fn(IpAddr) -> F,
) where
    F: Future<Output = Result<u64, &'static str>>,
{
    loop {
        let jobs: Vec<_> = {
            let state = state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .results
                .iter()
                .flatten()
                .filter_map(|(&ip, &sample)| (sample == Sample::Pending).then_some(ip))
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
        let probes = async {
            let mut probes = stream::iter(jobs)
                .map(|ip| {
                    let result = measure(ip);
                    async move { (ip, result.await) }
                })
                .buffer_unordered(PROBE_PARALLELISM);
            while let Some((ip, result)) = probes.next().await {
                log::info!("Cloudflare 优选测速：IP={}，结果={:?}", ip, result);
                let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                let samples = state.results.as_mut().unwrap();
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
