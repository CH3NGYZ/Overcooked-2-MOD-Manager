//! One sliding-window admission queue per provider, shared by all API callers.
//! Repository reads also need a provider slot and, for direct Cloudflare API
//! requests, the shared Cloudflare slot. Waiting is outside request timeouts.
use crate::http_diagnostics::BodyPreview;
use crate::models::{Provider, RepositoryKind};
use reqwest::StatusCode;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::Instant;

const MAX_STARTS_PER_WINDOW: usize = 10;

pub(crate) fn unavailable_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RequestScope {
    Other,
    RepositoryRead,
    CloudflareRead,
}

impl RequestScope {
    fn repository_read(url: &url::Url) -> Self {
        // Use the initial host, not a route label or a redirected response URL.
        let label = url
            .host_str()
            .and_then(|host| host.trim_end_matches('.').strip_suffix(".ch3ng.top"));
        if matches!(label, Some("oc2ghapi" | "oc2gtapi" | "oc2gcapi")) {
            Self::CloudflareRead
        } else {
            Self::RepositoryRead
        }
    }
}

#[derive(Default)]
struct Queue {
    next: u64,
    waiting: Vec<(u64, String, RequestScope, Option<RepositoryKind>)>,
    started: VecDeque<Instant>,
    read_in_flight: bool,
}

#[derive(Default)]
struct SharedAdmission {
    cloudflare_in_flight: Mutex<bool>,
    prefer_mods: std::sync::atomic::AtomicBool,
    changed: Notify,
}

impl SharedAdmission {
    fn set_prefer_mods(&self, prefer_mods: bool) {
        self.prefer_mods
            .store(prefer_mods, std::sync::atomic::Ordering::Relaxed);
        self.changed.notify_waiters();
    }

    fn preferred_kind(&self) -> RepositoryKind {
        if self.prefer_mods.load(std::sync::atomic::Ordering::Relaxed) {
            RepositoryKind::Mod
        } else {
            RepositoryKind::Map
        }
    }
}

#[tauri::command]
pub(crate) fn set_repository_api_focus(prefer_mods: bool) {
    shared_admission().set_prefer_mods(prefer_mods);
}

fn shared_admission() -> &'static Arc<SharedAdmission> {
    static ADMISSION: OnceLock<Arc<SharedAdmission>> = OnceLock::new();
    ADMISSION.get_or_init(Default::default)
}

struct Scheduler {
    queue: Mutex<Queue>,
    shared: Arc<SharedAdmission>,
    window: Duration,
}

fn installed() -> &'static Mutex<HashMap<&'static str, HashSet<String>>> {
    static KEYS: OnceLock<Mutex<HashMap<&'static str, HashSet<String>>>> = OnceLock::new();
    KEYS.get_or_init(Default::default)
}

pub(crate) fn set_installed(domain: &'static str, keys: impl IntoIterator<Item = String>) {
    installed()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(domain, keys.into_iter().collect());
    shared_admission().changed.notify_waiters();
}

pub(crate) fn repository_key(provider: &Provider, owner: &str, repo: &str) -> String {
    format!(
        "{provider:?}/{}/{}",
        owner.trim().to_lowercase(),
        repo.trim().to_lowercase()
    )
}

pub(crate) fn is_installed(provider: &Provider, owner: &str, repo: &str) -> bool {
    let key = repository_key(provider, owner, repo);
    installed()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .any(|set| set.contains(&key))
}

fn request_key(provider: &Provider, url: &url::Url) -> String {
    let parts: Vec<_> = url.path().split('/').collect();
    // Decode path escapes without treating a literal '+' or '&' as form syntax.
    let decode = |segment: &str| {
        let encoded = format!("value={}", segment.replace('&', "%26").replace('+', "%2B"));
        url::form_urlencoded::parse(encoded.as_bytes())
            .next()
            .unwrap()
            .1
            .into_owned()
    };
    if *provider == Provider::Gitcode
        && url.host_str() == Some("web-api.gitcode.com")
        && let ["", "api", "v2", "projects", coordinate, "releases"] = parts.as_slice()
        && let Some((owner, repo)) = decode(coordinate).split_once('/')
    {
        return repository_key(provider, owner, repo);
    }
    parts
        .windows(3)
        .find(|p| p[0] == "repos")
        .map(|p| repository_key(provider, &decode(p[1]), &decode(p[2])))
        .unwrap_or_default()
}

fn scheduler(provider: &Provider) -> &'static Arc<Scheduler> {
    static QUEUES: OnceLock<[Arc<Scheduler>; 3]> = OnceLock::new();
    &QUEUES.get_or_init(|| {
        std::array::from_fn(|_| {
            Arc::new(Scheduler {
                queue: Mutex::new(Queue::default()),
                shared: shared_admission().clone(),
                window: Duration::from_secs(1),
            })
        })
    })[match provider {
        Provider::Github => 0,
        Provider::Gitee => 1,
        Provider::Gitcode => 2,
    }]
}

struct Ticket<'a> {
    scheduler: &'a Scheduler,
    id: u64,
}
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.scheduler
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .waiting
            .retain(|(id, _, _, _)| *id != self.id);
        self.scheduler.shared.changed.notify_waiters();
    }
}

pub(crate) struct ApiInFlight<'a> {
    scheduler: &'a Scheduler,
    scope: RequestScope,
}

impl Drop for ApiInFlight<'_> {
    fn drop(&mut self) {
        if self.scope == RequestScope::Other {
            return;
        }
        let mut queue = self
            .scheduler
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        queue.read_in_flight = false;
        if self.scope == RequestScope::CloudflareRead {
            *self
                .scheduler
                .shared
                .cloudflare_in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = false;
        }
        drop(queue);
        self.scheduler.shared.changed.notify_waiters();
    }
}

impl Scheduler {
    #[cfg(test)]
    async fn acquire(&self, key: String, scope: RequestScope) -> (Instant, ApiInFlight<'_>) {
        self.acquire_with_kind(key, scope, None).await
    }

    async fn acquire_with_kind(
        &self,
        key: String,
        scope: RequestScope,
        kind: Option<RepositoryKind>,
    ) -> (Instant, ApiInFlight<'_>) {
        let ticket = {
            let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.next += 1;
            let id = q.next;
            q.waiting.push((id, key, scope, kind));
            Ticket {
                scheduler: self,
                id,
            }
        };
        loop {
            // Register before inspecting the queue, avoiding lost wakeups.
            let notified = self.shared.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let wake = {
                let keys = installed().lock().unwrap_or_else(|e| e.into_inner());
                let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                while q
                    .started
                    .front()
                    .is_some_and(|at| now.duration_since(*at) >= self.window)
                {
                    q.started.pop_front();
                }
                // Admit and count a start only when all required slots are free.
                // A blocked read cannot reserve capacity or block eligible callers.
                let mut cloudflare = self
                    .shared
                    .cloudflare_in_flight
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let preferred = self.shared.preferred_kind();
                let first = q
                    .waiting
                    .iter()
                    .filter(|(_, _, scope, _)| match scope {
                        RequestScope::Other => true,
                        RequestScope::RepositoryRead => !q.read_in_flight,
                        RequestScope::CloudflareRead => !q.read_in_flight && !*cloudflare,
                    })
                    .min_by_key(|(id, key, _, kind)| {
                        (
                            kind.is_some_and(|kind| kind != preferred),
                            !keys.values().any(|set| set.contains(key)),
                            *id,
                        )
                    })
                    .map(|(id, _, _, _)| *id);
                if first == Some(ticket.id) && q.started.len() < MAX_STARTS_PER_WINDOW {
                    q.waiting.retain(|(id, _, _, _)| *id != ticket.id);
                    q.started.push_back(now);
                    if scope != RequestScope::Other {
                        q.read_in_flight = true;
                    }
                    if scope == RequestScope::CloudflareRead {
                        *cloudflare = true;
                    }
                    return (
                        now,
                        ApiInFlight {
                            scheduler: self,
                            scope,
                        },
                    );
                }
                q.started
                    .front()
                    .map(|at| *at + self.window)
                    .unwrap_or(now + self.window)
            };
            tokio::select! { _ = notified => {}, _ = tokio::time::sleep_until(wake) => {} }
        }
    }

    async fn dispatch(
        &self,
        provider: &Provider,
        builder: reqwest::RequestBuilder,
        repository_kind: Option<RepositoryKind>,
    ) -> Result<(ApiInFlight<'_>, reqwest::Response), reqwest::Error> {
        let (client, request) = builder.build_split();
        let request = request?;
        let scope = if repository_kind.is_some() {
            RequestScope::repository_read(request.url())
        } else {
            RequestScope::Other
        };
        let (_, in_flight) = self
            .acquire_with_kind(request_key(provider, request.url()), scope, repository_kind)
            .await;
        // Reads can switch routes or fail without waiting for an error body.
        let preview = if request.method() == reqwest::Method::GET {
            BodyPreview::SkipStatus(unavailable_status)
        } else {
            BodyPreview::Enabled
        };
        let response = crate::http_diagnostics::execute(client, request, preview).await?;
        Ok((in_flight, response))
    }
}

pub(crate) trait ApiRequestExt {
    async fn send_api(self, provider: Provider) -> Result<reqwest::Response, reqwest::Error>;
    /// Repository reads keep the returned guard until the response is consumed or dropped.
    async fn send_api_read(
        self,
        provider: Provider,
        kind: RepositoryKind,
    ) -> Result<(ApiInFlight<'static>, reqwest::Response), reqwest::Error>;
}

impl ApiRequestExt for reqwest::RequestBuilder {
    async fn send_api(self, provider: Provider) -> Result<reqwest::Response, reqwest::Error> {
        scheduler(&provider)
            .dispatch(&provider, self, None)
            .await
            .map(|(_, response)| response)
    }

    async fn send_api_read(
        self,
        provider: Provider,
        kind: RepositoryKind,
    ) -> Result<(ApiInFlight<'static>, reqwest::Response), reqwest::Error> {
        scheduler(&provider)
            .dispatch(&provider, self, Some(kind))
            .await
    }
}

#[cfg(test)]
mod tests;
