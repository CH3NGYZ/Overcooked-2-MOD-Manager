use super::*;
use crate::models::Provider;
use crate::release_cache::RepoReleaseCache;
use crate::releases::parse_release_json;
use serde_json::json;
use tauri::ipc::InvokeError;
use tokio::sync::oneshot;

fn releases(tags: &[&str]) -> Vec<ReleaseInfo> {
    let rows: Vec<_> = tags.iter().map(|tag| json!({ "tag_name": tag })).collect();
    parse_release_json(&json!(rows), &Provider::Github).unwrap()
}

fn tags(rows: &[ReleaseInfo]) -> Vec<&str> {
    rows.iter().map(|row| row.tag_name.as_str()).collect()
}

#[test]
fn successful_window_replaces_only_its_page_until_a_terminal_page() {
    let histories = Histories::default();
    let previous = histories.begin("same-scope".into());
    let accept = |refresh: &HistoryRefresh, api, number, terminal, rows| {
        refresh
            .accept(
                api,
                &AcceptedPage {
                    number,
                    size: 2,
                    terminal,
                    releases: &releases(rows),
                },
            )
            .unwrap()
    };
    accept(
        &previous,
        ReleaseApi::Provider,
        1,
        false,
        &["old-front", "same"],
    );
    accept(
        &previous,
        ReleaseApi::Provider,
        2,
        false,
        &["tail", "older"],
    );
    accept(&previous, ReleaseApi::Provider, 3, true, &["last"]);
    let refresh = histories.begin("same-scope".into());
    assert_eq!(
        tags(refresh.initial()),
        ["old-front", "same", "tail", "older", "last"]
    );
    let kept = accept(&refresh, ReleaseApi::Provider, 1, false, &["new", "tail"]);
    assert_eq!(tags(&kept), ["new", "tail", "older", "last"]);
    let disappeared = accept(&refresh, ReleaseApi::Provider, 2, true, &[]);
    assert_eq!(tags(&disappeared), ["new", "tail"]);
    let late = releases(&["late"]);
    let older_pass_page = previous.update(
        ReleaseApi::Provider,
        AcceptedPage {
            number: 3,
            size: 2,
            terminal: true,
            releases: &late,
        },
        &late,
    );
    assert_eq!(older_pass_page.number, 3);
    assert_eq!(
        tags(&older_pass_page.history),
        ["late"],
        "the older pass still gets its own accepted page"
    );
    assert_eq!(
        tags(histories.begin("same-scope".into()).initial()),
        ["new", "tail"],
        "the older pass cannot change newer shared history"
    );
    assert!(
        histories
            .begin("different-scope".into())
            .initial()
            .is_empty()
    );
}

#[test]
fn changing_api_does_not_append_its_predecessors_tail() {
    let histories = Histories::default();
    let one = histories.begin("scope".into());
    one.accept(
        ReleaseApi::Provider,
        &AcceptedPage {
            number: 1,
            size: 2,
            terminal: false,
            releases: &releases(&["v5", "v5-tail"]),
        },
    );
    let two = histories.begin("scope".into());
    let web = two
        .accept(
            ReleaseApi::GitcodeWeb,
            &AcceptedPage {
                number: 1,
                size: 2,
                terminal: false,
                releases: &releases(&["web-a", "web-b"]),
            },
        )
        .unwrap();
    assert_eq!(tags(&web), ["web-a", "web-b"]);
    assert_eq!(
        tags(histories.begin("scope".into()).initial()),
        ["web-a", "web-b"]
    );
}

#[tokio::test]
async fn only_live_page_acceptance_prevents_first_page_failover() {
    let cache = RepoReleaseCache::default();
    for number in [0, 1] {
        let key = format!("repo-{number}");
        let error = cache
            .list_with_pages(key, None, true, Some("source"), None, |pages| async move {
                pages.send(ReleasePageUpdate {
                    number,
                    size: 100,
                    releases: Arc::default(),
                    history: Arc::new(releases(&["old"])),
                });
                Err("listing offline".into())
            })
            .await
            .unwrap_err();
        let expected = if number == 0 {
            json!({"message": "listing offline", "release_source_failed": true})
        } else {
            json!("listing offline")
        };
        assert_eq!(InvokeError::from(error).0, expected);
    }
}

#[tokio::test]
async fn every_page_reaches_observers_and_late_reader_never_inherits_failed_evidence() {
    let cache = RepoReleaseCache::default();
    let pass = crate::release_cache::map_action_pass("page fixture");
    let (observed, wait) = oneshot::channel();
    let signal = Mutex::new(Some(observed));
    let values = Mutex::new(Vec::new());
    let callback = |page: &ReleasePageUpdate| {
        values.lock().unwrap().push(page.number);
        if page.number == 1
            && let Some(send) = signal.lock().unwrap().take()
        {
            let _ = send.send(());
        }
    };
    let result = cache
        .list_with_pages(
            "repo".into(),
            Some(&pass),
            true,
            Some("source"),
            Some(&callback),
            |pages| async move {
                let first = Arc::new(releases(&["new"]));
                pages.send(ReleasePageUpdate {
                    number: 1,
                    size: 1,
                    releases: first.clone(),
                    history: first,
                });
                wait.await.unwrap();
                pages.send(ReleasePageUpdate {
                    number: 2,
                    size: 1,
                    releases: Arc::new(releases(&["new", "older"])),
                    history: Arc::new(releases(&["new", "older"])),
                });
                Err("third page failed".into())
            },
        )
        .await;
    assert_eq!(
        InvokeError::from(result.unwrap_err()).0,
        json!("third page failed")
    );
    assert_eq!(*values.lock().unwrap(), [1, 2]);
    let replay = Mutex::new(Vec::new());
    let late = |page: &ReleasePageUpdate| {
        assert_eq!(page.number, 0);
        assert!(page.releases.is_empty());
        replay
            .lock()
            .unwrap()
            .extend(tags(&page.history).into_iter().map(str::to_owned));
    };
    let err = cache
        .list_with_pages(
            "repo".into(),
            Some(&pass),
            true,
            Some("source"),
            Some(&late),
            |_| async { panic!("same action must not refetch") },
        )
        .await
        .unwrap_err();
    assert_eq!(InvokeError::from(err).0, json!("third page failed"));
    assert_eq!(*replay.lock().unwrap(), ["new", "older"]);
    let retry = cache
        .list_with_expiry("repo".into(), None, false, || async {
            Err("complete cache miss".into())
        })
        .await;
    assert_eq!(retry.unwrap_err(), "complete cache miss");
}
