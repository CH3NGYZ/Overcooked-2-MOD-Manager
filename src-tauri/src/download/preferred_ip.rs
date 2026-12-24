//! Optional Release proxy endpoints. DNS overrides never change the HTTPS URL.
mod groups;
mod probe;
mod scores;
pub(crate) mod transfer;

use crate::config::ConfigService;
use crate::dns;
use futures_util::{StreamExt, stream};
use groups::{Group, Origin};
use scores::Scores;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Notify, watch};
use url::Url;

const EVENT: &str = "preferred-ip-status";
const REFRESH: Duration = Duration::from_secs(15 * 60);
const PROBE_PARALLELISM: usize = 5;
static ACTIVE: LazyLock<Mutex<Active>> = LazyLock::new(|| Mutex::new(Active::default()));
static STATUS: LazyLock<watch::Sender<Status>> =
    LazyLock::new(|| watch::channel(Status::default()).0);
static FOREGROUND: LazyLock<watch::Sender<usize>> = LazyLock::new(|| watch::channel(0).0);
static SAVE: Notify = Notify::const_new();
static RESTART: Notify = Notify::const_new();

type Groups = BTreeMap<Origin, Group>;
type Addresses = BTreeMap<Origin, BTreeSet<IpAddr>>;

#[derive(Clone, Default, Serialize)]
pub(crate) struct Status {
    generation: u64,
    configured: bool,
    #[serde(rename = "canRestart")]
    can_restart: bool,
    running: bool,
    completed: usize,
    total: usize,
    speeds: Vec<u64>,
}

#[derive(Default)]
struct Active {
    region: String,
    groups: Groups,
    addresses: Addresses,
    scores: Scores,
    running: bool,
    generation: u64,
}

fn active() -> std::sync::MutexGuard<'static, Active> {
    ACTIVE.lock().unwrap_or_else(|error| error.into_inner())
}

impl Active {
    fn publish(&mut self) {
        self.generation += 1;
        let mut status = Status {
            generation: self.generation,
            configured: !self.groups.is_empty(),
            can_restart: !self.groups.is_empty() && !dns::has_configured_proxy(),
            running: self.running,
            ..Status::default()
        };
        for (origin, addresses) in &self.addresses {
            status.total += addresses.len();
            for ip in addresses {
                if let Some(result) = self.scores.get(&self.region, origin, *ip) {
                    status.completed += 1;
                    status.speeds.extend(result);
                }
            }
        }
        status
            .speeds
            .sort_unstable_by(|left, right| right.cmp(left));
        status.speeds.truncate(3);
        STATUS.send_replace(status);
    }

    fn ranked(&self, origin: &Origin, proxy_id: &str) -> Vec<IpAddr> {
        if !self
            .groups
            .get(origin)
            .is_some_and(|group| group.ids.contains(proxy_id))
        {
            return Vec::new();
        }
        let mut rated: Vec<_> = self
            .addresses
            .get(origin)
            .into_iter()
            .flatten()
            .filter_map(|ip| {
                self.scores
                    .get(&self.region, origin, *ip)
                    .flatten()
                    .map(|speed| (std::cmp::Reverse(speed), *ip))
            })
            .collect();
        rated.sort_unstable();
        rated.into_iter().map(|(_, ip)| ip).collect()
    }

    fn record(&mut self, origin: &Origin, ip: IpAddr, speed: Option<u64>, transfer: bool) {
        self.scores
            .record(&self.region, origin, ip, speed, transfer);
        self.publish();
        SAVE.notify_one();
    }
}

#[tauri::command]
pub(crate) fn get_preferred_ip_status() -> Status {
    STATUS.borrow().clone()
}

#[tauri::command]
pub(crate) fn restart_preferred_ip_benchmark() {
    if !active().groups.is_empty() && !dns::has_configured_proxy() {
        RESTART.notify_one();
    }
}

pub(super) struct Foreground;

pub(super) fn foreground() -> Foreground {
    FOREGROUND.send_modify(|count| *count += 1);
    Foreground
}

impl Drop for Foreground {
    fn drop(&mut self) {
        FOREGROUND.send_modify(|count| *count -= 1);
    }
}

pub(super) fn ranked_ips(url: &Url, proxy_id: &str) -> Option<(String, Vec<IpAddr>)> {
    if dns::has_configured_proxy() {
        return None;
    }
    let origin = groups::origin(url)?;
    let state = active();
    let ranked = state.ranked(&origin, proxy_id);
    (!ranked.is_empty()).then(|| (state.region.clone(), ranked))
}

pub(super) fn record_transfer(
    url: &str,
    proxy_id: &str,
    region: &str,
    ip: IpAddr,
    bytes_per_second: u64,
) {
    let Some(origin) = Url::parse(url).ok().as_ref().and_then(groups::origin) else {
        return;
    };
    let mut state = active();
    if state.region == region
        && state
            .groups
            .get(&origin)
            .is_some_and(|group| group.ids.contains(proxy_id))
        && state
            .addresses
            .get(&origin)
            .is_some_and(|addresses| addresses.contains(&ip))
        && bytes_per_second > 0
    {
        log::info!(
            "Release 代理传输测速：主机={}，IP={}，速度={} B/s",
            origin.0,
            ip,
            bytes_per_second
        );
        state.record(&origin, ip, Some(bytes_per_second), true);
    }
}

pub(super) fn pin(
    builder: reqwest::ClientBuilder,
    url: &Url,
    ip: IpAddr,
) -> reqwest::ClientBuilder {
    let (host, port) = groups::origin(url).expect("preferred Release HTTPS origin");
    builder.resolve(&host, SocketAddr::new(ip, port))
}

pub(crate) fn start(app: AppHandle, config: ConfigService) {
    let mut updates = STATUS.subscribe();
    tauri::async_runtime::spawn(async move {
        while updates.changed().await.is_ok() {
            let status = updates.borrow_and_update().clone();
            let _ = app.emit(EVENT, status);
        }
    });
    // Old 256 KiB snapshots are not comparable to the timed 10 MiB probes.
    let cache = config.cache_dir().join("preferred-release-ips-v2.json");
    tauri::async_runtime::spawn(async move {
        let path = cache.clone();
        let saved = tokio::task::spawn_blocking(move || Scores::load(&path))
            .await
            .unwrap_or_default();
        active().scores = saved;
        tauri::async_runtime::spawn(async move {
            loop {
                SAVE.notified().await;
                let scores = active().scores.clone();
                let path = cache.clone();
                let _ = tokio::task::spawn_blocking(move || scores.save(&path)).await;
            }
        });
        let mut selection = config.data_selection_changes();
        let mut proxy = dns::network_proxy_changes();
        let mut restart = false;
        let mut previous_revision = None;
        loop {
            let revision = *selection.borrow_and_update();
            proxy.borrow_and_update();
            // Settings and startup already load the selected source through the shared gate.
            // A switch temporarily has no published policy; never measure the baked fallback.
            let (region, groups, benchmark_url) = match config.published_proxy_policy() {
                Some((policy, region, published)) if published == revision => {
                    let groups = groups::collect(&policy, &region);
                    let benchmark_url = policy
                        .release_benchmark
                        .as_ref()
                        .map(|asset| asset.url.clone());
                    (region, groups, benchmark_url)
                }
                Some(_) => continue,
                None => (String::new(), Groups::new(), None),
            };
            let new_selection = previous_revision.replace(revision) != Some(revision);
            let force = std::mem::take(&mut restart) && !new_selection;
            let running = !groups.is_empty() && !dns::has_configured_proxy();
            {
                let mut state = active();
                state.region = region;
                state.groups = groups.clone();
                state.running = running;
                let new_sample =
                    benchmark_url.is_some_and(|url| state.scores.select_benchmark_url(url));
                if new_sample {
                    SAVE.notify_one();
                }
                if new_selection || new_sample || force || !running {
                    state.addresses.clear();
                }
                state.publish();
            }
            let round = async {
                if running {
                    run_round(&groups, force).await;
                    {
                        let mut state = active();
                        state.running = false;
                        state.publish();
                    }
                }
                tokio::time::sleep(REFRESH).await;
            };
            tokio::select! {
                biased;
                changed = selection.changed() => if changed.is_err() { return; },
                changed = proxy.changed() => if changed.is_err() { return; },
                () = RESTART.notified() => restart = true,
                () = round => {},
            }
        }
    });
}

async fn resolve(groups: &Groups) -> Addresses {
    let domains: BTreeSet<_> = groups
        .values()
        .flat_map(|group| group.domains.iter().cloned())
        .collect();
    let resolved: BTreeMap<_, _> = stream::iter(domains)
        .map(|host| async move {
            let addresses =
                tokio::time::timeout(Duration::from_secs(2), dns::lookup(&host, 0)).await;
            let ips: Vec<_> = match addresses {
                Ok(Ok(addresses)) => addresses
                    .into_iter()
                    .map(|addr| addr.ip().to_canonical())
                    .filter(|ip| dns::is_public_ip(*ip))
                    .collect(),
                _ => Vec::new(),
            };
            if ips.is_empty() {
                log::info!("Release 代理优选域名无可用公网地址：{}", host);
            }
            (host, ips)
        })
        .buffer_unordered(4)
        .collect()
        .await;
    groups
        .iter()
        .map(|(origin, group)| {
            let ips = group
                .domains
                .iter()
                .flat_map(|host| &resolved[host])
                .copied()
                .collect();
            (origin.clone(), ips)
        })
        .collect()
}

async fn run_round(groups: &Groups, force: bool) {
    let addresses = resolve(groups).await;
    let jobs = {
        let mut state = active();
        if force {
            let region = state.region.clone();
            state.scores.clear_samples(&region, &addresses);
            SAVE.notify_one();
        }
        let mut jobs = Vec::new();
        for (origin, ips) in &addresses {
            for &ip in ips {
                if state.scores.get(&state.region, origin, ip).is_none() {
                    jobs.push((origin.clone(), groups[origin].sample.clone(), ip));
                }
            }
        }
        state.addresses = addresses;
        state.publish();
        jobs
    };
    let mut probes = stream::iter(jobs)
        .map(|(origin, url, ip)| async move { (origin, ip, measure_when_idle(&url, ip).await) })
        .buffer_unordered(PROBE_PARALLELISM);
    while let Some((origin, ip, result)) = probes.next().await {
        match result {
            Ok(speed) => log::info!(
                "Release 代理优选测速：主机={}，IP={}，速度={} B/s",
                origin.0,
                ip,
                speed
            ),
            Err(reason) => log::info!(
                "Release 代理优选测速失败：主机={}，IP={}，原因={}",
                origin.0,
                ip,
                reason
            ),
        }
        active().record(&origin, ip, result.ok(), false);
    }
}

async fn measure_when_idle(url: &Url, ip: IpAddr) -> Result<u64, &'static str> {
    let client = pin(dns::client_builder(), url, ip)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "client")?;
    let mut foreground = FOREGROUND.subscribe();
    loop {
        let _ = foreground.wait_for(|count| *count == 0).await;
        tokio::select! {
            biased;
            _ = foreground.wait_for(|count| *count > 0) => {},
            result = probe::measure(&client, url, ip) => return result,
        }
    }
}

#[cfg(test)]
mod tests;
