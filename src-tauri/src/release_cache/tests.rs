use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[tokio::test]
async fn bundle_cards_share_five_minutes_across_different_refresh_passes() {
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    let key = "gitcode:owner:bundle";
    let first = run(&cache, key, Some("source-tree"), &calls).await;
    cache
        .entries
        .lock()
        .unwrap()
        .get_mut(key)
        .unwrap()
        .expires_at = freshness::now_millis() + 1_000;
    let second = run(&cache, key, Some("card-a"), &calls).await;
    let third = run(&cache, key, Some("card-b"), &calls).await;
    assert!(Arc::ptr_eq(&first, &second));
    assert!(Arc::ptr_eq(&first, &third));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    cache.expire_for_test(key);
    let expired = run(&cache, key, Some("card-c"), &calls).await;
    assert!(!Arc::ptr_eq(&first, &expired));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

async fn run(
    cache: &RepoReleaseCache,
    key: &str,
    pass_id: Option<&str>,
    calls: &AtomicUsize,
) -> Arc<Vec<ReleaseInfo>> {
    cache
        .list(key.to_string(), pass_id, false, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn second_read_without_pass_reuses_the_ttl_entry() {
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    let first = run(&cache, "github:a:b", None, &calls).await;
    let second = run(&cache, "github:a:b", None, &calls).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(Arc::ptr_eq(&first, &second));
}

#[tokio::test]
async fn cache_uses_supplied_expiration_without_renewing_it_on_hits() {
    let cache = RepoReleaseCache::default();
    let expires_at = freshness::now_millis() + 30_000;
    let calls = AtomicUsize::new(0);
    let fetch = || async {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok((Vec::new(), expires_at))
    };
    let (_, cached_expiry) = cache
        .list_with_expiry("github:a:b".into(), None, false, fetch)
        .await
        .unwrap();
    assert_eq!(cached_expiry, expires_at);
    let (hit, hit_expiry) = cache
        .list_with_expiry("github:a:b".into(), None, false, || async {
            panic!("fresh cache must not call fetch")
        })
        .await
        .unwrap();
    assert_eq!(hit_expiry, expires_at);
    assert!(hit.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn same_pass_requests_once() {
    /*
     * 一次点击里「读源树（校验 TOML）→ 逐条刷 Release」会先后要同一份
     * 列表，必须是同一次 API 请求 —— 这是用户明确要求的「点一次只打一次」。
     */
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    let first = run(&cache, "github:a:b", Some("p1"), &calls).await;
    let second = run(&cache, "github:a:b", Some("p1"), &calls).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(Arc::ptr_eq(&first, &second));
}

#[tokio::test]
async fn cached_result_from_a_scan_is_reused_by_a_later_pass() {
    /*
     * 启动时没有 pass 的那次读取，与随后用户点刷新（新 pass）之间的间隔
     * 通常不到一秒：两次请求同一份刚拿到的列表没有信息增量，只会烧额度。
     */
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    run(&cache, "github:a:b", None, &calls).await;
    run(&cache, "github:a:b", Some("p1"), &calls).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn different_repositories_do_not_share_entries() {
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    run(&cache, "github:a:one", None, &calls).await;
    run(&cache, "github:a:two", None, &calls).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn failure_is_not_cached() {
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    let failed = cache
        .list("github:a:b".to_string(), None, false, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            // 故意用一个非 tag 的失败串：缓存只关心「失败就不写」，与用户可见文案无关
            Err("boom".to_string())
        })
        .await;
    assert!(failed.is_err());
    run(&cache, "github:a:b", None, &calls).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2, "失败不能挡住下一次重试");
}
#[tokio::test]
async fn failed_force_revokes_old_ttl_and_pass_hits_without_mutating_the_trusted_arc() {
    for retry_pass in [None, Some("old-pass"), Some("failed-pass")] {
        let cache = RepoReleaseCache::default();
        let calls = AtomicUsize::new(0);
        let key = "github:a:b";
        let release = |api| {
            serde_json::from_value(serde_json::json!({
                "tag_name": "v1.0.0-beta", "name": "", "body": "",
                "api_prerelease": api, "prerelease": api, "draft": false, "assets": []
            }))
            .unwrap()
        };
        let old = cache
            .list(key.into(), Some("old-pass"), false, || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(vec![release(true)])
            })
            .await
            .unwrap();
        let failed = cache
            .list(key.into(), Some("failed-pass"), true, || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err("offline".into())
            })
            .await;
        assert!(failed.is_err());
        let retry = cache
            .list(key.into(), retry_pass, false, || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(vec![release(false)])
            })
            .await
            .unwrap();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "retry pass: {retry_pass:?}"
        );
        assert!(!Arc::ptr_eq(&old, &retry));
        assert_eq!(retry[0].api_prerelease, Some(false));
        assert_eq!(
            old[0].api_prerelease,
            Some(true),
            "existing consumers retain their snapshot"
        );
    }
}

#[tokio::test]
async fn concurrent_forced_reads_with_the_same_pass_share_one_fetch() {
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    let read = || {
        cache.list_with_expiry("github:a:b".into(), Some("force-pass"), true, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok((Vec::new(), freshness::now_millis() + 30_000))
        })
    };
    let (first, second) = tokio::join!(read(), read());
    let first = first.unwrap().0;
    assert!(Arc::ptr_eq(&first, &second.unwrap().0));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let refreshed = read().await.unwrap().0;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(!Arc::ptr_eq(&first, &refreshed));
}

#[test]
fn repository_cache_key_normalizes_case() {
    assert_eq!(
        crate::releases::repository_cache_key(
            crate::models::Provider::Github,
            " CH3NGYZ ",
            "Overcooked-2-MOD-Manager-Repos"
        ),
        crate::releases::repository_cache_key(
            crate::models::Provider::Github,
            "ch3ngyz",
            "overcooked-2-mod-manager-repos"
        )
    );
}

#[test]
fn repository_cache_key_separates_providers() {
    assert_ne!(
        crate::releases::repository_cache_key(crate::models::Provider::Github, "a", "b"),
        crate::releases::repository_cache_key(crate::models::Provider::Gitee, "a", "b")
    );
}

#[tokio::test]
async fn forced_refresh_replaces_old_snapshot_and_keeps_same_pass_single_flight() {
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    let key = "gitcode:a:b".to_string();
    let old = run(&cache, &key, Some("old-pass"), &calls).await;
    let read = || {
        cache.list_with_expiry(key.clone(), Some("new-pass"), true, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok((Vec::new(), freshness::now_millis() + 30_000))
        })
    };
    let (first, concurrent) = tokio::join!(read(), read());
    let first = first.unwrap().0;
    assert!(
        !Arc::ptr_eq(&old, &first),
        "force must discard the previous TTL snapshot"
    );
    assert!(Arc::ptr_eq(&first, &concurrent.unwrap().0));
    let later = run(&cache, &key, None, &calls).await;
    assert!(
        Arc::ptr_eq(&first, &later),
        "ordinary reads must see the replacement"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn forced_refresh_without_pass_never_reuses_ttl() {
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    for _ in 0..2 {
        cache
            .list("github:a:b".into(), None, true, || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            })
            .await
            .unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn persisted_tag_times_seed_a_failed_first_lookup_without_guessing_legacy_dates() {
    let cache = RepoReleaseCache::default();
    let key = "tags:gitcode:owner:repo".to_string();
    cache.seed_tag_times(
        key.clone(),
        BTreeMap::from([(
            "raw-tag".to_string(),
            Some("2026-12-01T00:00:00Z".to_string()),
        )]),
    );
    let (times, _) = cache
        .tag_times_with_expiry(key.clone(), Some("pass"), true, 30, || async {
            Err("offline".to_string())
        })
        .await;
    assert_eq!(
        times.unwrap().get("raw-tag").unwrap().as_deref(),
        Some("2026-12-01T00:00:00Z")
    );
    let refreshed = cache
        .tag_times_with_expiry(key.clone(), Some("tag-without-date"), true, 30, || async {
            Ok((
                BTreeMap::from([("raw-tag".to_string(), None)]),
                freshness::now_millis() + 30_000,
            ))
        })
        .await
        .0
        .unwrap();
    assert_eq!(refreshed.get("raw-tag"), Some(&None));

    let unknown = RepoReleaseCache::default();
    let (times, _) = unknown
        .tag_times_with_expiry(key, Some("pass"), true, 30, || async {
            Err("offline".to_string())
        })
        .await;
    assert!(times.is_none());
}

#[tokio::test]
async fn concurrent_tag_lookups_without_pass_share_only_overlapping_fetches() {
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    let read = || {
        cache.tag_times_with_expiry("tags:gitcode:owner:repo".into(), None, true, 30, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok((
                BTreeMap::from([("v1".into(), None)]),
                freshness::now_millis() + 30_000,
            ))
        })
    };
    let (first, second) = tokio::join!(read(), read());
    let first = first.0.unwrap();
    assert!(Arc::ptr_eq(&first, &second.0.unwrap()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let forced_again = read().await.0.unwrap();
    assert!(!Arc::ptr_eq(&first, &forced_again));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn tags_are_cached_separately_and_failure_keeps_the_last_known_times() {
    let cache = RepoReleaseCache::default();
    let calls = AtomicUsize::new(0);
    let key = "tags:gitee:owner:repo".to_string();
    let first = cache
        .tag_times_with_expiry(key.clone(), Some("first-pass"), false, 30, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok((
                BTreeMap::from([(
                    "v1.0.0".to_string(),
                    Some("2026-12-01T00:00:00Z".to_string()),
                )]),
                freshness::now_millis() + 30_000,
            ))
        })
        .await
        .0
        .unwrap();
    let reused = cache
        .tag_times_with_expiry(key.clone(), Some("later-pass"), false, 30, || async {
            panic!("fresh Tags cache must not fetch")
        })
        .await
        .0
        .unwrap();
    assert!(Arc::ptr_eq(&first, &reused));

    let (after_failure, expires_at) = cache
        .tag_times_with_expiry(key.clone(), Some("force-pass"), true, 30, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("offline".to_string())
        })
        .await;
    assert!(Arc::ptr_eq(&first, &after_failure.unwrap()));
    assert!(expires_at > freshness::now_millis());
    let retained = cache
        .tag_times_with_expiry(key, Some("retry-pass"), false, 30, || async {
            panic!("the failed refresh should retain the previous Tags snapshot briefly")
        })
        .await
        .0
        .unwrap();
    assert_eq!(
        retained.get("v1.0.0").unwrap().as_deref(),
        Some("2026-12-01T00:00:00Z")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
