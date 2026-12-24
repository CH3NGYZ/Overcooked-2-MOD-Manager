use super::*;

fn local_scheduler(window: Duration) -> Arc<Scheduler> {
    Arc::new(Scheduler {
        queue: Mutex::new(Queue::default()),
        shared: Arc::new(SharedAdmission::default()),
        window,
    })
}

#[tokio::test(start_paused = true)]
async fn full_window_queues_and_prioritizes_installed_across_domains() {
    let scheduler = local_scheduler(Duration::from_millis(80));
    for _ in 0..MAX_STARTS_PER_WINDOW {
        scheduler.acquire(String::new(), RequestScope::Other).await;
    }
    let started = Arc::new(Mutex::new(Vec::new()));
    let ordinary = {
        let s = scheduler.clone();
        let result = started.clone();
        tokio::spawn(async move {
            s.acquire("ordinary".into(), RequestScope::Other).await;
            result.lock().unwrap().push("ordinary");
            "ordinary"
        })
    };
    tokio::task::yield_now().await;
    installed().lock().unwrap().insert(
        "scheduler-test",
        ["bound-mod".into(), "bound-map".into()].into(),
    );
    let mut tasks = Vec::new();
    for key in ["bound-mod", "bound-map"] {
        let s = scheduler.clone();
        let result = started.clone();
        tasks.push(tokio::spawn(async move {
            s.acquire(key.into(), RequestScope::Other).await;
            result.lock().unwrap().push(key);
        }));
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!ordinary.is_finished());
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(ordinary.await.unwrap(), "ordinary");
    assert_eq!(
        *started.lock().unwrap(),
        vec!["bound-mod", "bound-map", "ordinary"]
    );
    installed().lock().unwrap().remove("scheduler-test");
    let q = scheduler.queue.lock().unwrap();
    assert!(q.waiting.is_empty());
    assert_eq!(q.started.len(), 3);
}

#[tokio::test]
async fn cancelled_waiters_are_removed_and_providers_have_independent_queues() {
    assert!(!Arc::ptr_eq(
        scheduler(&Provider::Github),
        scheduler(&Provider::Gitcode)
    ));
    let s = local_scheduler(Duration::from_millis(80));
    for _ in 0..MAX_STARTS_PER_WINDOW {
        s.acquire(String::new(), RequestScope::Other).await;
    }
    let task = {
        let s = s.clone();
        tokio::spawn(async move { s.acquire(String::new(), RequestScope::Other).await.0 })
    };
    tokio::task::yield_now().await;
    assert_eq!(s.queue.lock().unwrap().waiting.len(), 1);
    task.abort();
    let _ = task.await;
    assert!(s.queue.lock().unwrap().waiting.is_empty());
}

#[tokio::test(start_paused = true)]
async fn admits_ten_starts_per_rolling_second() {
    let s = local_scheduler(Duration::from_secs(1));
    let first = s.acquire(String::new(), RequestScope::Other).await.0;
    let stagger = Duration::from_millis(250);
    tokio::time::advance(stagger).await;
    for _ in 0..9 {
        assert_eq!(
            s.acquire(String::new(), RequestScope::Other).await.0,
            first + stagger,
        );
    }
    // The 11th start waits for the first slot; the 12th must wait for the later batch.
    assert_eq!(
        s.acquire(String::new(), RequestScope::Other).await.0,
        first + Duration::from_secs(1),
    );
    assert_eq!(
        s.acquire(String::new(), RequestScope::Other).await.0,
        first + Duration::from_secs(1) + stagger,
    );
}

#[tokio::test(start_paused = true)]
async fn delayed_observer_does_not_change_admission_times() {
    let s = local_scheduler(Duration::from_secs(1));
    let mut admitted = Vec::new();
    let mut observed = Vec::new();
    for i in 0..=MAX_STARTS_PER_WINDOW {
        admitted.push(s.acquire(String::new(), RequestScope::Other).await.0);
        if i == 0 {
            // Model descheduling between admission and the test's old sample.
            tokio::time::advance(Duration::from_millis(250)).await;
        }
        observed.push(Instant::now());
    }
    assert!(admitted[MAX_STARTS_PER_WINDOW].duration_since(admitted[0]) >= Duration::from_secs(1));
    // Sampling after acquire would falsely report a 750 ms admission window.
    assert_eq!(
        observed[MAX_STARTS_PER_WINDOW].duration_since(observed[0]),
        Duration::from_millis(750)
    );
}

#[test]
fn gitcode_web_and_v5_share_the_installed_repository_key() {
    let web = url::Url::parse(
        "https://web-api.gitcode.com/api/v2/projects/Owner%2FMap+Bundle&Tools/releases?page=1",
    )
    .unwrap();
    let v5 = url::Url::parse(
        "https://api.atomgit.com/api/v5/repos/Owner/Map+Bundle&Tools/releases?page=1",
    )
    .unwrap();
    let expected = repository_key(&Provider::Gitcode, "Owner", "Map+Bundle&Tools");
    assert_eq!(request_key(&Provider::Gitcode, &web), expected);
    assert_eq!(request_key(&Provider::Gitcode, &v5), expected);
}

#[test]
fn official_and_proxy_coordinates_share_installed_keys_including_unicode_paths() {
    for provider in [Provider::Github, Provider::Gitee, Provider::Gitcode] {
        let expected = repository_key(&provider, "维护者", "Map+Bundle&Tools");
        for address in [
            "https://api.example/repos/%E7%BB%B4%E6%8A%A4%E8%80%85/Map+Bundle&Tools/releases",
            "https://proxy.example/api/v5/repos/%E7%BB%B4%E6%8A%A4%E8%80%85/Map%2BBundle%26Tools/releases?page=1",
        ] {
            assert_eq!(
                request_key(&provider, &url::Url::parse(address).unwrap()),
                expected
            );
        }
    }
}

async fn assert_pending(mut future: std::pin::Pin<&mut impl std::future::Future>) {
    std::future::poll_fn(|context| {
        assert!(future.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn front_page_reorders_waiting_reads_without_preempting_in_flight() {
    let scheduler = local_scheduler(Duration::from_secs(1));
    let scope = RequestScope::RepositoryRead;
    for (switch_to_mods, expected) in [(false, RepositoryKind::Map), (true, RepositoryKind::Mod)] {
        let (_, active) = scheduler.acquire(String::new(), scope).await;
        let mut mods =
            Box::pin(scheduler.acquire_with_kind("mod".into(), scope, Some(RepositoryKind::Mod)));
        let mut maps =
            Box::pin(scheduler.acquire_with_kind("map".into(), scope, Some(RepositoryKind::Map)));
        assert_pending(mods.as_mut()).await;
        assert_pending(maps.as_mut()).await;
        scheduler.shared.set_prefer_mods(switch_to_mods);
        assert_pending(mods.as_mut()).await;
        assert_pending(maps.as_mut()).await;
        drop(active);
        let (preferred, waiting) = if expected == RepositoryKind::Mod {
            (mods.as_mut(), maps.as_mut())
        } else {
            (maps.as_mut(), mods.as_mut())
        };
        // Poll the background task first: it must yield to the foreground ticket.
        let mut waiting = waiting;
        assert_pending(waiting.as_mut()).await;
        let (_, slot) = preferred.await;
        assert_pending(waiting.as_mut()).await;
        drop(slot);
        drop(waiting.await);
    }
}

#[tokio::test(start_paused = true)]
async fn direct_cloudflare_read_slot_is_shared_across_providers_and_cancel_safe() {
    let github = local_scheduler(Duration::from_secs(1));
    let gitee = Scheduler {
        queue: Mutex::default(),
        shared: github.shared.clone(),
        window: github.window,
    };
    let scope = |address| RequestScope::repository_read(&url::Url::parse(address).unwrap());
    let gh_cf = scope("https://oc2ghapi.ch3ng.top/repos/a/b/releases");
    let gt_cf = scope("https://oc2gtapi.ch3ng.top/api/v5/repos/a/b/releases");
    let gc_cf = scope("https://oc2gcapi.ch3ng.top/api/v5/repos/a/b/releases");
    let edgeone = scope("https://oc2gtapi.5882778.xyz/api/v5/repos/a/b/releases");
    assert!(gh_cf == RequestScope::CloudflareRead);
    assert!(gt_cf == RequestScope::CloudflareRead);
    assert!(gc_cf == RequestScope::CloudflareRead);
    assert!(edgeone == RequestScope::RepositoryRead);
    assert!(
        scope("https://mirror.example/oc2ghapi.ch3ng.top/repos/a/b")
            == RequestScope::RepositoryRead
    );

    let (_, held) = github.acquire(String::new(), gh_cf).await;
    let mut cancelled = Box::pin(gitee.acquire(String::new(), gt_cf));
    assert_pending(cancelled.as_mut()).await;
    assert!(gitee.queue.lock().unwrap().started.is_empty());

    // A Cloudflare waiter must not occupy its provider slot or block other API callers.
    let deadline = Duration::from_millis(100);
    tokio::time::timeout(deadline, async {
        drop(gitee.acquire(String::new(), edgeone).await);
        drop(github.acquire(String::new(), RequestScope::Other).await);
    })
    .await
    .unwrap();
    drop(cancelled);
    assert!(gitee.queue.lock().unwrap().waiting.is_empty());

    let mut next = Box::pin(gitee.acquire(String::new(), gt_cf));
    assert_pending(next.as_mut()).await;
    drop(held);
    drop(tokio::time::timeout(deadline, next).await.unwrap());
}
