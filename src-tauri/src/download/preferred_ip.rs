//! Shared Cloudflare edge benchmark. A DNS override never changes the request URL.
mod cloudflare;
mod priority;
mod probe;
pub(crate) use priority::foreground_download;
mod scores;
pub(crate) mod transfer;

use crate::config::ConfigService;
use crate::dns;
use cloudflare::Preference;
use futures_util::{StreamExt, stream};
use scores::{Results, Sample, Store};
use serde::Serialize;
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
const API_READY_SPEED: u64 = 100 * 1024;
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
    preference: Option<Preference>,
    results: Option<Results>,
    running: bool,
    generation: u64,
}

fn active() -> std::sync::MutexGuard<'static, Active> {
    ACTIVE.lock().unwrap_or_else(|error| error.into_inner())
}

impl Active {
    fn publish(&mut self) {
        self.generation += 1;
        STATUS.send_replace(self.status());
    }

    fn status(&self) -> Status {
        let mut status = Status {
            generation: self.generation,
            configured: self.preference.is_some(),
            can_restart: self.preference.is_some() && !dns::has_configured_proxy(),
            running: self.running,
            ..Status::default()
        };
        if let Some(samples) = &self.results {
            status.total = samples.len();
            for sample in samples.values() {
                match sample {
                    Sample::Pending => continue,
                    Sample::Failed => {}
                    Sample::Speed(speed) => status.speeds.push(*speed),
                }
                status.completed += 1;
            }
        }
        status
            .speeds
            .sort_unstable_by(|left, right| right.cmp(left));
        status.speeds.truncate(10);
        status
    }

    // None means wait; a ready empty list deliberately falls back to ordinary DNS.
    fn ranked(&self, api: bool) -> Option<Vec<IpAddr>> {
        let samples = self.results.as_ref()?;
        let mut rated: Vec<_> = samples
            .iter()
            .filter_map(|(ip, sample)| match sample {
                Sample::Speed(speed) => Some((std::cmp::Reverse(*speed), *ip)),
                _ => None,
            })
            .collect();
        let ready = if api {
            rated.iter().any(|(speed, _)| speed.0 >= API_READY_SPEED)
        } else {
            rated
                .iter()
                .filter(|(speed, _)| speed.0 > READY_SPEED)
                .count()
                >= READY_COUNT
        };
        if !ready && samples.values().any(|sample| *sample == Sample::Pending) {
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
    if active().preference.is_some() && !dns::has_configured_proxy() {
        RESTART.notify_one();
    }
}

async fn ranked_ips(url: &Url, proxy_id: &str, api: bool) -> Vec<IpAddr> {
    let Some(config) = CONFIG.get() else {
        return Vec::new();
    };
    let Some(origin) = cloudflare::origin(url) else {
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
                if !state
                    .preference
                    .as_ref()
                    .is_some_and(|preference| preference.allows(&origin, proxy_id, api))
                    || dns::has_configured_proxy()
                {
                    return Vec::new();
                }
                if let Some(ips) = state.ranked(api) {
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
                || !Preference::from_policy(&policy, &region)
                    .is_some_and(|preference| preference.allows(&origin, proxy_id, api))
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
    let (host, port) = cloudflare::origin(url).expect("preferred proxy HTTPS origin");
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
            let (preference, scope) = match config.published_proxy_policy() {
                Some((policy, region, published)) if published == revision => {
                    let (provider, current) = config.data_selection();
                    if current != revision {
                        continue;
                    }
                    let preference = Preference::from_policy(&policy, &region);
                    let scope = preference.as_ref().map(|value| {
                        scores::scope(provider, &region, value.sample.as_str(), &value.domains)
                    });
                    (preference, scope)
                }
                Some(_) => continue,
                None => (None, None),
            };
            let scope = scope.filter(|_| !explicit_proxy);
            if restart.take() == Some(revision)
                && let Some(scope) = &scope
            {
                store.remove(scope);
                let _ = store.save(&cache);
            }
            let cached = scope.as_deref().and_then(|scope| store.get(scope));
            let (results, delay) = cached.map_or((None, scores::LIFETIME), |(results, delay)| {
                (Some(results), delay)
            });
            let needs_probe = scope.is_some() && results.is_none();
            {
                let mut state = active();
                state.revision = Some(revision);
                state.preference = preference.clone();
                state.results = results;
                state.running = needs_probe;
                state.publish();
            }
            let round = async {
                if needs_probe && let (Some(preference), Some(scope)) = (preference, scope) {
                    let results = run_round(preference).await;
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

async fn resolve(domains: Vec<String>) -> Results {
    stream::iter(domains)
        .map(|host| async move {
            tokio::time::timeout(Duration::from_secs(2), dns::lookup(&host, 0))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default()
        })
        .buffer_unordered(PROBE_PARALLELISM)
        .flat_map(stream::iter)
        .map(|addr| addr.ip().to_canonical())
        .filter(|ip| std::future::ready(dns::is_public_ip(*ip)))
        .map(|ip| (ip, Sample::Pending))
        .collect()
        .await
}

async fn run_round(preference: Preference) -> Results {
    let results = resolve(preference.domains).await;
    {
        let mut state = active();
        state.results = Some(results);
        state.publish();
    }
    let url = &preference.sample;
    priority::measure_pending(&ACTIVE, priority::DOWNLOADS.subscribe(), |ip| async move {
        let client = pin(dns::client_builder(), url, ip)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "client")?;
        probe::measure(&client, url, ip).await
    })
    .await;
    active().results.clone().unwrap_or_default()
}

#[cfg(test)]
mod tests;
