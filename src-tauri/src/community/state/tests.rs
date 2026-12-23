use super::super::github::fetch_page;
use super::super::test_support::server;
use super::*;
use reqwest::Client;
use std::sync::atomic::Ordering;

pub(in crate::community) fn limits() -> SearchRateLimits {
    SearchRateLimits {
        interval: Duration::ZERO,
        ..Default::default()
    }
}

#[tokio::test]
async fn unavailable_api_responses_do_not_block_future_search_requests() {
    let (url, task) = server(vec![
        (403, "Retry-After: 120\r\n".into(), "{}".into()),
        (429, "Retry-After: 120\r\n".into(), "{}".into()),
        (200, String::new(), "{}".into()),
    ]);
    let client = Client::new();
    let mut limits = limits();
    for expected in ["403", "429"] {
        let error = fetch_page(&client, &url, None, "official", &mut limits)
            .await
            .unwrap_err();
        assert!(error.starts_with("community.searchHttpStatus"));
        assert!(error.contains(expected));
    }
    assert!(
        fetch_page(&client, &url, None, "official", &mut limits)
            .await
            .is_ok()
    );
    assert_eq!(task.join().unwrap().len(), 3);
}

#[tokio::test]
async fn provider_search_locks_cancellation_and_rate_budgets_are_independent() {
    let searches = CommunitySearch::default();
    let github = searches.for_provider(&Provider::Github);
    let gitee = searches.for_provider(&Provider::Gitee);
    let github_limits = github.limits.try_lock().unwrap();
    let gitee_limits = gitee.limits.try_lock().unwrap();
    assert_eq!(github_limits.interval, SEARCH_INTERVAL);
    assert_eq!(gitee_limits.interval, Duration::from_secs(1));
    github.cancelled.store(true, Ordering::Release);
    assert!(!gitee.cancelled.load(Ordering::Acquire));
    github.cancelled.store(false, Ordering::Release);
    gitee.cancelled.store(true, Ordering::Release);
    assert!(!github.cancelled.load(Ordering::Acquire));
}
