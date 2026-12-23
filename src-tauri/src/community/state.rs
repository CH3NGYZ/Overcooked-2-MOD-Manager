use crate::models::Provider;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use std::time::Instant;

const SEARCH_INTERVAL: Duration = Duration::from_millis(6100);

pub struct CommunitySearch {
    github: SearchState,
    gitee: SearchState,
    gitcode: SearchState,
}

impl Default for CommunitySearch {
    fn default() -> Self {
        Self {
            github: SearchState::new(Provider::Github),
            gitee: SearchState::new(Provider::Gitee),
            gitcode: SearchState::new(Provider::Gitcode),
        }
    }
}

impl CommunitySearch {
    pub(super) fn for_provider(&self, provider: &Provider) -> &SearchState {
        match provider {
            Provider::Github => &self.github,
            Provider::Gitee => &self.gitee,
            Provider::Gitcode => &self.gitcode,
        }
    }
}

pub(super) struct SearchState {
    pub(super) limits: tokio::sync::Mutex<SearchRateLimits>,
    pub(super) cancelled: AtomicBool,
}

impl SearchState {
    fn new(provider: Provider) -> Self {
        Self {
            limits: tokio::sync::Mutex::new(SearchRateLimits {
                interval: match provider {
                    Provider::Github => SEARCH_INTERVAL,
                    Provider::Gitee | Provider::Gitcode => Duration::from_secs(1),
                },
                provider,
                ..Default::default()
            }),
            cancelled: AtomicBool::new(false),
        }
    }
}

pub(crate) struct SearchRateLimits {
    provider: Provider,
    interval: Duration,
    last_request: HashMap<String, Instant>,
}

impl Default for SearchRateLimits {
    fn default() -> Self {
        Self {
            provider: Provider::Github,
            interval: SEARCH_INTERVAL,
            last_request: HashMap::new(),
        }
    }
}

impl SearchRateLimits {
    pub(crate) async fn before_request(&mut self, route: &str) {
        let now = Instant::now();
        let deadline = self
            .last_request
            .get(route)
            .map(|last| *last + self.interval)
            .unwrap_or(now);
        if deadline > now {
            log::info!(
                "社区搜索等待配额：平台={:?}，渠道={}，等待秒数={}",
                self.provider,
                route,
                deadline.duration_since(now).as_secs() + 1
            );
            tokio::time::sleep(deadline.duration_since(now)).await;
        }
        self.last_request.insert(route.into(), Instant::now());
    }
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
pub(super) mod tests;
