use super::*;

fn local_scheduler() -> Arc<Scheduler> {
    Arc::new(Scheduler {
        queue: Mutex::new(Queue::default()),
        shared: Arc::new(SharedAdmission::default()),
    })
}

#[tokio::test]
async fn admits_unlimited_other_api_requests_without_rate_gate() {
    let scheduler = local_scheduler();
    let mut guards = Vec::new();
    for _ in 0..32 {
        guards.push(
            scheduler
                .acquire(String::new(), RequestScope::Other)
                .await
                .1,
        );
    }
    assert!(scheduler.queue.lock().unwrap().waiting.is_empty());
}

#[tokio::test]
async fn repository_reads_can_race_without_a_shared_slot() {
    let scheduler = local_scheduler();
    let (_, held) = scheduler
        .acquire(String::new(), RequestScope::RepositoryRead)
        .await;
    let waiting = tokio::time::timeout(
        std::time::Duration::from_millis(100),
        scheduler.acquire("same-page-route".into(), RequestScope::RepositoryRead),
    )
    .await
    .unwrap();
    assert!(scheduler.queue.lock().unwrap().waiting.is_empty());
    drop(held);
    drop(waiting.1);
}

#[tokio::test]
async fn cloudflare_read_slot_is_shared_across_providers() {
    let github = local_scheduler();
    let gitee = Scheduler {
        queue: Mutex::default(),
        shared: github.shared.clone(),
    };
    let cf = RequestScope::repository_read(
        &url::Url::parse("https://oc2ghapi.ch3ng.top/repos/a/b/releases").unwrap(),
    );
    let (_, held) = github.acquire(String::new(), cf).await;
    let waiting = tokio::time::timeout(
        std::time::Duration::from_millis(20),
        gitee.acquire(String::new(), cf),
    )
    .await;
    let waiting = waiting.unwrap();
    assert!(gitee.queue.lock().unwrap().waiting.is_empty());
    drop(held);
    drop(waiting.1);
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
