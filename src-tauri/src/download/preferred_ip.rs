//! Per-origin proxy benchmarks. A DNS override never changes the request URL.
mod groups;
mod probe;
mod scores;
pub(crate) mod transfer;

use crate::config::ConfigService;
use crate::dns;
use crate::network_policy::Intent;
use futures_util::{StreamExt, stream};
use groups::{Groups, Key};
use scores::{Results, Sample, Store};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Notify, watch};
use url::Url;

const EVENT: &str = "preferred-ip-status";
const PROBE_PARALLELISM: usize = 10;
const READY_COUNT: usize = 5;
const READY_SPEED: u64 = 50 * 1024;
static CONFIG: OnceLock<ConfigService> = OnceLock::new();
static ACTIVE: LazyLock<Mutex<Active>> = LazyLock::new(|| Mutex::new(Active::default()));
static STATUS: LazyLock<watch::Sender<Status>> =
    LazyLock::new(|| watch::channel(Status::default()).0);
static RESTART: Notify = Notify::const_new();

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
    revision: Option<u64>,
    groups: Groups,
    results: Option<Results>,
    running: bool,
    generation: u64,
}

fn active() -> std::sync::MutexGuard<'static, Active> {
    ACTIVE.lock().unwrap_or_else(|error| error.into_inner())
}

fn matching_key<'a>(
    groups: &'a Groups,
    origin: &groups::Origin,
    proxy_id: Option<&str>,
) -> Option<&'a Key> {
    groups.iter().find_map(|(key, group)| {
        (&key.1 == origin
            && match proxy_id {
                Some(id) => {
                    matches!(key.0, Intent::Release | Intent::Raw) && group.ids.contains(id)
                }
                None => key.0 == Intent::Api,
            })
        .then_some(key)
    })
}

impl Active {
    fn publish(&mut self) {
        self.generation += 1;
        STATUS.send_replace(self.status());
    }

    fn status(&self) -> Status {
        let mut status = Status {
            generation: self.generation,
            configured: !self.groups.is_empty(),
            can_restart: !self.groups.is_empty() && !dns::has_configured_proxy(),
            running: self.running,
            ..Status::default()
        };
        let mut progress = BTreeMap::new();
        for samples in self.results.iter().flat_map(BTreeMap::values) {
            for (&ip, &sample) in samples {
                // Shared addresses enter the dialog once, but must finish each applicable probe.
                let completed = sample != Sample::Pending;
                progress
                    .entry(ip)
                    .and_modify(|done| *done &= completed)
                    .or_insert(completed);
                if let Sample::Speed(speed) = sample {
                    status.speeds.push(speed);
                }
            }
        }
        status.total = progress.len();
        status.completed = progress.values().filter(|&&done| done).count();
        status
            .speeds
            .sort_unstable_by(|left, right| right.cmp(left));
        status.speeds.truncate(10);
        status
    }

    // None means wait; a ready empty list deliberately falls back to ordinary DNS.
    fn ranked(&self, key: &Key) -> Option<Vec<IpAddr>> {
        let samples = self.results.as_ref()?.get(key)?;
        let mut rated: Vec<_> = samples
            .iter()
            .filter_map(|(ip, sample)| match sample {
                Sample::Speed(speed) => Some((std::cmp::Reverse(*speed), *ip)),
                _ => None,
            })
            .collect();
        if rated
            .iter()
            .filter(|(speed, _)| speed.0 > READY_SPEED)
            .count()
            < READY_COUNT
            && samples.values().any(|sample| *sample == Sample::Pending)
        {
            return None;
        }
        rated.sort_unstable();
        Some(rated.into_iter().map(|(_, ip)| ip).collect())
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

async fn ranked_ips(url: &Url, proxy_id: Option<&str>) -> Vec<IpAddr> {
    let Some(config) = CONFIG.get() else {
        return Vec::new();
    };
    let Some(origin) = groups::origin(url) else {
        return Vec::new();
    };
    let mut updates = STATUS.subscribe();
    let mut selection = config.data_selection_changes();
    let mut proxy = dns::network_proxy_changes();
    let revision = *selection.borrow_and_update();
    if dns::has_configured_proxy() {
        return Vec::new();
    }
    loop {
        // A request can see the new source policy before the benchmark worker sees its revision.
        let worker_caught_up = {
            let state = active();
            if state.revision == Some(revision) {
                let Some(key) = matching_key(&state.groups, &origin, proxy_id) else {
                    return Vec::new();
                };
                if dns::has_configured_proxy() {
                    return Vec::new();
                }
                if let Some(ips) = state.ranked(key) {
                    return ips;
                }
                if !state.running {
                    return Vec::new();
                }
                true
            } else {
                false
            }
        };
        if !worker_caught_up {
            let Some((policy, region, published)) = config.published_proxy_policy() else {
                return Vec::new();
            };
            if published != revision
                || matching_key(&groups::collect(&policy, &region), &origin, proxy_id).is_none()
            {
                return Vec::new();
            }
        }
        tokio::select! {
            biased;
            _ = selection.changed() => return Vec::new(),
            _ = proxy.changed() => return Vec::new(),
            change = updates.changed() => if change.is_err() { return Vec::new(); },
        }
    }
}

pub(super) fn pin(
    builder: reqwest::ClientBuilder,
    url: &Url,
    ip: IpAddr,
) -> reqwest::ClientBuilder {
    let (host, port) = groups::origin(url).expect("preferred proxy HTTPS origin");
    builder.resolve(&host, SocketAddr::new(ip, port))
}

pub(crate) fn start(app: AppHandle, config: ConfigService) {
    if CONFIG.set(config.clone()).is_err() {
        return;
    }
    let mut updates = STATUS.subscribe();
    tauri::async_runtime::spawn(async move {
        while updates.changed().await.is_ok() {
            let status = updates.borrow_and_update().clone();
            let _ = app.emit(EVENT, status);
        }
    });
    tauri::async_runtime::spawn(async move {
        let cache = config
            .config_path()
            .with_file_name("preferred-proxy-ips.json");
        let path = cache.clone();
        let mut store = tokio::task::spawn_blocking(move || Store::load(&path))
            .await
            .unwrap_or_default();
        let mut selection = config.data_selection_changes();
        let mut proxy = dns::network_proxy_changes();
        let mut restart = None;
        loop {
            let revision = *selection.borrow_and_update();
            let explicit_proxy = proxy.borrow_and_update().is_some();
            let (groups, scope) = match config.published_proxy_policy() {
                Some((policy, region, published)) if published == revision => {
                    let (provider, current) = config.data_selection();
                    if current != revision {
                        continue;
                    }
                    let groups = groups::collect(&policy, &region);
                    let scope = scores::scope(provider, &region, &groups);
                    (groups, scope)
                }
                Some(_) => continue,
                None => (Groups::new(), String::new()),
            };
            let can_run = !groups.is_empty() && !explicit_proxy;
            if restart.take() == Some(revision) && can_run {
                store.remove(&scope);
                let _ = store.save(&cache);
            }
            let cached = can_run.then(|| store.get(&scope, &groups)).flatten();
            let (results, delay) = cached.map_or((None, scores::LIFETIME), |(results, delay)| {
                (Some(results), delay)
            });
            let needs_probe = can_run && results.is_none();
            {
                let mut state = active();
                state.revision = Some(revision);
                state.groups = groups.clone();
                state.results = results;
                state.running = needs_probe;
                state.publish();
            }
            let round = async {
                if needs_probe {
                    let results = run_round(&groups).await;
                    {
                        let mut state = active();
                        state.running = false;
                        state.publish();
                    }
                    store.record(scope, results);
                    if let Err(error) = store.save(&cache) {
                        log::warn!("保存代理测速缓存失败：{}", error.kind());
                    }
                }
                tokio::time::sleep(delay).await;
            };
            tokio::select! {
                biased;
                changed = selection.changed() => if changed.is_err() { return; },
                changed = proxy.changed() => if changed.is_err() { return; },
                () = RESTART.notified() => restart = Some(revision),
                () = round => {},
            }
        }
    });
}

async fn resolve(groups: &Groups) -> Results {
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
            (host, ips)
        })
        .buffer_unordered(PROBE_PARALLELISM)
        .collect()
        .await;
    groups
        .iter()
        .map(|(key, group)| {
            let ips = group
                .domains
                .iter()
                .flat_map(|host| &resolved[host])
                .map(|ip| (*ip, Sample::Pending))
                .collect();
            (key.clone(), ips)
        })
        .collect()
}

async fn run_round(groups: &Groups) -> Results {
    let results = resolve(groups).await;
    // Interleave origins so one large DNS answer does not delay a small API group.
    let mut jobs: Vec<_> = results
        .iter()
        .flat_map(|(key, ips)| {
            ips.keys()
                .enumerate()
                .map(move |(index, ip)| (index, key.clone(), *ip))
        })
        .collect();
    jobs.sort_unstable();
    {
        let mut state = active();
        state.results = Some(results);
        state.publish();
    }
    let mut probes = stream::iter(jobs)
        .map(|(_, key, ip)| async move {
            let url = &groups[&key].sample;
            let result = match pin(dns::client_builder(), url, ip)
                .redirect(reqwest::redirect::Policy::none())
                .build()
            {
                Ok(client) => probe::measure_for(&client, url, ip, key.0).await,
                Err(_) => Err("client"),
            };
            (key, ip, result)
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
        let mut state = active();
        let samples = state.results.as_mut().unwrap().get_mut(&key).unwrap();
        samples.insert(ip, result.map_or(Sample::Failed, Sample::Speed));
        state.publish();
    }
    active().results.clone().unwrap_or_default()
}

#[cfg(test)]
mod tests;
