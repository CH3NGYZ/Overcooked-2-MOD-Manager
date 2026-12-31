//! 仓库级 Release 列表缓存。
//!
//! 一个仓库的 Release 列表现在会被好几处读：MOD 仓库本身、地图条目（同一个
//! 合集仓里每张图占一个 tag），以及「文档放进 Release 资产」时的 sha256 校验。
//! 各请求一次会把匿名额度（GitHub 只有 60 次/小时）当场用光，所以按仓库收敛成
//! 一次请求。
//!
//! 同一个 pass 中并发读取同一仓库只请求一次；成功完整快照按 API 计划和响应缓存
//! 头中的最晚有效截止时间复用。
//!
//! 只缓存成功结果：失败写进去会让下一次重试直接拿到同一个错误。

pub(crate) mod freshness;

use crate::models::ReleaseInfo;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 过期条目保留多久才真正清掉。
///
/// 过期的不会被命中，留一会儿只为日志与调试；超过这个时长的条目在下次写入时
/// 顺手清掉，避免长期驻留。
const STALE_RETENTION: Duration = Duration::from_secs(600);

struct Entry {
    fetched_at: Instant,
    fetched_wall_at: i64,
    expires_at: i64,
    releases: Arc<Vec<ReleaseInfo>>,
}

struct TagEntry {
    fetched_at: Instant,
    fetched_wall_at: i64,
    expires_at: i64,
    tags: Option<Arc<BTreeMap<String, Option<String>>>>,
}

#[derive(Default)]
pub struct RepoReleaseCache {
    entries: Mutex<HashMap<String, Entry>>,
    tag_entries: Mutex<HashMap<String, TagEntry>>,
    /// Ordinary passes share in-flight requests. Map actions can also reuse completed requests.
    inflight: Mutex<HashMap<(String, String), Inflight>>,
    /// Tags fetches share only while the underlying request is still running.
    tag_inflight: Mutex<HashMap<(String, Option<String>), TagInflight>>,
}

type FetchResult = Result<(Arc<Vec<ReleaseInfo>>, i64), String>;
pub(crate) type ReleasePageReader<'a> = dyn Fn(&[ReleaseInfo]) + Sync + 'a;
type PageSender = tokio::sync::watch::Sender<Option<Arc<Vec<ReleaseInfo>>>>;

#[derive(Clone)]
pub(crate) struct ReleasePages(PageSender);

impl ReleasePages {
    pub(crate) fn publish(&self, releases: &[ReleaseInfo]) {
        // Even when the first caller does not render progress, a subscriber
        // joining an in-flight request can immediately render the last page.
        self.0.send_replace(Some(Arc::new(releases.to_vec())));
    }

    async fn receive(
        &self,
        observer: &ReleasePageReader<'_>,
        work: impl Future<Output = FetchResult>,
    ) -> FetchResult {
        let mut pages = self.0.subscribe();
        if let Some(snapshot) = pages.borrow_and_update().as_ref() {
            observer(snapshot);
        }
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                Ok(()) = pages.changed() => {
                    if let Some(snapshot) = pages.borrow_and_update().as_ref() {
                        observer(snapshot);
                    }
                }
                result = &mut work => return result,
            }
        }
    }
}
pub(crate) type TagTimes = BTreeMap<String, Option<String>>;
pub(crate) type CachedTagTimes = (Option<Arc<TagTimes>>, i64);
type TagFetchResult = CachedTagTimes;

struct Inflight {
    result: Arc<tokio::sync::OnceCell<FetchResult>>,
    pages: ReleasePages,
    users: usize,
    retain_until: Option<Instant>,
}

struct InflightGuard<'a> {
    cache: &'a RepoReleaseCache,
    key: (String, String),
    result: Arc<tokio::sync::OnceCell<FetchResult>>,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        let mut inflight = self
            .cache
            .inflight
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(entry) = inflight
            .get_mut(&self.key)
            .filter(|entry| Arc::ptr_eq(&entry.result, &self.result))
        {
            entry.users -= 1;
            if entry.users == 0 && (entry.retain_until.is_none() || entry.result.get().is_none()) {
                inflight.remove(&self.key);
            }
        }
    }
}

struct TagInflight {
    result: Arc<tokio::sync::OnceCell<TagFetchResult>>,
    users: usize,
}

struct TagInflightGuard<'a> {
    cache: &'a RepoReleaseCache,
    key: (String, Option<String>),
    result: Arc<tokio::sync::OnceCell<TagFetchResult>>,
}

impl Drop for TagInflightGuard<'_> {
    fn drop(&mut self) {
        let mut inflight = self
            .cache
            .tag_inflight
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(entry) = inflight
            .get_mut(&self.key)
            .filter(|entry| Arc::ptr_eq(&entry.result, &self.result))
        {
            entry.users -= 1;
            if entry.users == 0 {
                inflight.remove(&self.key);
            }
        }
    }
}

const MAP_ACTION_PREFIX: &str = "map-action/";

pub(crate) fn map_action_pass(pass: &str) -> String {
    format!("{MAP_ACTION_PREFIX}{pass}")
}

impl RepoReleaseCache {
    #[cfg(test)]
    pub(crate) fn expire_for_test(&self, key: &str) {
        self.entries
            .lock()
            .unwrap()
            .get_mut(key)
            .unwrap()
            .expires_at = freshness::now_millis() - 1;
    }

    pub(crate) fn seed_tag_times(&self, key: String, tags: TagTimes) {
        if !tags.values().any(Option::is_some) {
            return;
        }
        let mut entries = self.tag_entries.lock().unwrap_or_else(|error| {
            log::warn!("Tags 缓存锁中毒，继续使用：{error}");
            error.into_inner()
        });
        let now = freshness::now_millis();
        let entry = entries.entry(key).or_insert_with(|| TagEntry {
            fetched_at: Instant::now(),
            fetched_wall_at: now,
            expires_at: now.saturating_sub(1),
            tags: None,
        });
        if entry.tags.is_none() {
            entry.tags = Some(Arc::new(tags));
            entry.fetched_at = Instant::now();
            entry.fetched_wall_at = now;
            entry.expires_at = now.saturating_sub(1);
        }
    }

    pub(crate) async fn tag_times_with_expiry<F, Fut>(
        &self,
        key: String,
        pass_id: Option<&str>,
        force: bool,
        retry_seconds: u32,
        fetch: F,
    ) -> CachedTagTimes
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(TagTimes, i64), String>>,
    {
        if let Some(hit) = self.tag_hit(&key, force) {
            return hit;
        }
        let previous = self.tag_snapshot(&key);
        let retry_at =
            freshness::now_millis().saturating_add(i64::from(retry_seconds).saturating_mul(1_000));
        let inflight_key = (key.clone(), pass_id.map(str::to_owned));
        let result_cell = {
            let mut inflight = self.tag_inflight.lock().unwrap_or_else(|error| {
                log::warn!("Tags 缓存锁中毒，继续使用：{error}");
                error.into_inner()
            });
            let entry = inflight
                .entry(inflight_key.clone())
                .or_insert_with(|| TagInflight {
                    result: Arc::new(tokio::sync::OnceCell::new()),
                    users: 0,
                });
            entry.users += 1;
            entry.result.clone()
        };
        let _guard = TagInflightGuard {
            cache: self,
            key: inflight_key.clone(),
            result: result_cell.clone(),
        };
        let completion_cell = result_cell.clone();
        result_cell
            .get_or_init(|| async {
                let fetched = self
                    .fetch_and_store_tags(&key, fetch, previous, retry_at)
                    .await;
                self.remove_tag_inflight(&inflight_key, &completion_cell);
                fetched
            })
            .await
            .clone()
    }

    fn remove_tag_inflight(
        &self,
        key: &(String, Option<String>),
        result: &Arc<tokio::sync::OnceCell<TagFetchResult>>,
    ) {
        let mut inflight = self
            .tag_inflight
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if inflight
            .get(key)
            .is_some_and(|entry| Arc::ptr_eq(&entry.result, result))
        {
            inflight.remove(key);
        }
    }

    fn tag_hit(&self, key: &str, force: bool) -> Option<CachedTagTimes> {
        let entries = self.tag_entries.lock().unwrap_or_else(|error| {
            log::warn!("Tags 缓存锁中毒，继续使用：{error}");
            error.into_inner()
        });
        let entry = entries.get(key)?;
        let now = freshness::now_millis();
        (!force && now >= entry.fetched_wall_at && now < entry.expires_at)
            .then(|| (entry.tags.clone(), entry.expires_at))
    }

    fn tag_snapshot(&self, key: &str) -> Option<CachedTagTimes> {
        self.tag_entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(key)
            .map(|entry| (entry.tags.clone(), entry.expires_at))
    }

    async fn fetch_and_store_tags<F, Fut>(
        &self,
        key: &str,
        fetch: F,
        previous: Option<CachedTagTimes>,
        retry_at: i64,
    ) -> CachedTagTimes
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(TagTimes, i64), String>>,
    {
        let (tags, expires_at) = match fetch().await {
            Ok((tags, expires_at)) => (Some(Arc::new(tags)), expires_at),
            Err(_) => previous
                .map(|(tags, _)| (tags, retry_at))
                .unwrap_or((None, retry_at)),
        };
        self.store_tags(key, tags.clone(), expires_at);
        (tags, expires_at)
    }

    fn store_tags(&self, key: &str, tags: Option<Arc<TagTimes>>, expires_at: i64) {
        let mut entries = self.tag_entries.lock().unwrap_or_else(|error| {
            log::warn!("Tags 缓存锁中毒，继续使用：{error}");
            error.into_inner()
        });
        entries.retain(|_, entry| {
            let ttl = entry
                .expires_at
                .saturating_sub(entry.fetched_wall_at)
                .max(0) as u64;
            entry.fetched_at.elapsed() < Duration::from_millis(ttl) + STALE_RETENTION
        });
        entries.insert(
            key.to_string(),
            TagEntry {
                fetched_at: Instant::now(),
                fetched_wall_at: freshness::now_millis(),
                expires_at,
                tags,
            },
        );
    }

    /// 测试适配器：为列表缓存提供旧版 5 分钟默认期限。
    ///
    /// `fetch` 是 `FnOnce`：命中时它根本不会被调用，闭包里准备的客户端与令牌
    /// 也就白准备了 —— 这正是我们要的。
    ///
    #[cfg(test)]
    pub async fn list<F, Fut>(
        &self,
        key: String,
        pass_id: Option<&str>,
        force: bool,
        fetch: F,
    ) -> Result<Arc<Vec<ReleaseInfo>>, String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Vec<ReleaseInfo>, String>>,
    {
        self.list_with_expiry(key, pass_id, force, || async {
            fetch().await.map(|releases| {
                (
                    releases,
                    freshness::now_millis() + freshness::RELEASE_CACHE_TTL_MS,
                )
            })
        })
        .await
        .map(|(releases, _)| releases)
    }

    #[cfg(test)]
    pub async fn list_with_expiry<F, Fut>(
        &self,
        key: String,
        pass_id: Option<&str>,
        force: bool,
        fetch: F,
    ) -> Result<(Arc<Vec<ReleaseInfo>>, i64), String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(Vec<ReleaseInfo>, i64), String>>,
    {
        self.list_with_pages(key, pass_id, force, None, |_| fetch())
            .await
    }

    pub(crate) async fn list_with_pages<F, Fut>(
        &self,
        key: String,
        pass_id: Option<&str>,
        force: bool,
        observer: Option<&ReleasePageReader<'_>>,
        fetch: F,
    ) -> FetchResult
    where
        F: FnOnce(ReleasePages) -> Fut,
        Fut: Future<Output = Result<(Vec<ReleaseInfo>, i64), String>>,
    {
        // A forced failure invalidates only the cache entry it began with.
        if let Some(hit) = self.hit(&key, force) {
            log::debug!("Release 列表命中仓库缓存：仓库={}", key);
            return Ok(hit);
        }
        let previous = if force { self.snapshot(&key) } else { None };
        let inflight_key = (key.clone(), pass_id.unwrap_or_default().to_owned());
        let (result_cell, pages) = {
            let mut inflight = self.inflight.lock().unwrap_or_else(|error| {
                log::warn!("Release 请求合并锁中毒，继续使用：{error}");
                error.into_inner()
            });
            let now = Instant::now();
            inflight.retain(|_, entry| {
                entry.users != 0 || entry.retain_until.is_some_and(|until| until > now)
            });
            let entry = inflight
                .entry(inflight_key.clone())
                .or_insert_with(|| Inflight {
                    result: Arc::new(tokio::sync::OnceCell::new()),
                    pages: ReleasePages(tokio::sync::watch::channel(None).0),
                    users: 0,
                    retain_until: inflight_key
                        .1
                        .starts_with(MAP_ACTION_PREFIX)
                        .then_some(now + STALE_RETENTION),
                });
            entry.users += 1;
            if let Some(until) = &mut entry.retain_until {
                *until = now + STALE_RETENTION;
            }
            (entry.result.clone(), entry.pages.clone())
        };
        let _guard = InflightGuard {
            cache: self,
            key: inflight_key,
            result: result_cell.clone(),
        };
        let work = async {
            result_cell
                .get_or_init(|| async {
                    pages.0.send_replace(None);
                    let result = self
                        .fetch_and_store(&key, || fetch(pages.clone()), previous)
                        .await;
                    pages.0.send_replace(None);
                    result
                })
                .await
                .clone()
        };
        if let Some(observer) = observer {
            pages.receive(observer, work).await
        } else {
            work.await
        }
    }

    async fn fetch_and_store<F, Fut>(
        &self,
        key: &str,
        fetch: F,
        previous: Option<Arc<Vec<ReleaseInfo>>>,
    ) -> FetchResult
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(Vec<ReleaseInfo>, i64), String>>,
    {
        let (releases, expires_at) = match fetch().await {
            Ok(result) => result,
            Err(error) => {
                if let Some(previous) = previous {
                    let mut entries = self
                        .entries
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if entries
                        .get(key)
                        .is_some_and(|entry| Arc::ptr_eq(&entry.releases, &previous))
                    {
                        entries.remove(key);
                    }
                }
                return Err(error);
            }
        };
        let releases = Arc::new(releases);
        self.store(key, releases.clone(), expires_at);
        Ok((releases, expires_at))
    }

    fn snapshot(&self, key: &str) -> Option<Arc<Vec<ReleaseInfo>>> {
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(key)
            .map(|entry| entry.releases.clone())
    }

    fn hit(&self, key: &str, force: bool) -> Option<(Arc<Vec<ReleaseInfo>>, i64)> {
        let entries = self.entries.lock().unwrap_or_else(|error| {
            log::warn!("Release 缓存锁中毒，继续使用：{error}");
            error.into_inner()
        });
        let entry = entries.get(key)?;
        (!force
            && freshness::now_millis() >= entry.fetched_wall_at
            && freshness::now_millis() < entry.expires_at)
            .then(|| (entry.releases.clone(), entry.expires_at))
    }

    fn store(&self, key: &str, releases: Arc<Vec<ReleaseInfo>>, expires_at: i64) {
        let mut entries = self.entries.lock().unwrap_or_else(|error| {
            log::warn!("Release 缓存锁中毒，继续使用：{error}");
            error.into_inner()
        });
        entries.retain(|_, entry| {
            let ttl = entry
                .expires_at
                .saturating_sub(entry.fetched_wall_at)
                .max(0) as u64;
            entry.fetched_at.elapsed() < Duration::from_millis(ttl) + STALE_RETENTION
        });
        entries.insert(
            key.to_string(),
            Entry {
                fetched_at: Instant::now(),
                fetched_wall_at: freshness::now_millis(),
                expires_at,
                releases,
            },
        );
    }
}

#[cfg(test)]
mod tests;
