use crate::app_state::AppState;
use crate::map_sources::progress::MapTreeProgress;
use std::future::Future;
use tauri::State;

#[tokio::test]
async fn ordinary_channel_declarations_refresh_new_and_rebound_ids_before_catalog_commit() {
    use crate::map_sources::progress::SourceObserver;
    use crate::models::MapRepositoryConfig;
    let directory = tempfile::tempdir().unwrap();
    let state = AppState::with_config(crate::config::ConfigService::for_test(
        directory.path().into(),
    ));
    let mut config = state.config.load().unwrap();
    let map = |id: &str, repository: &str| -> MapRepositoryConfig {
        let origin = crate::repository_sources::SourceLocation::parse("maps.toml").unwrap();
        let mut document = crate::map_sources::parse_document(
            &format!(
                r#"
[[maps]]
provider = 'github'
username = 'u'
repository = '{repository}'
level_set_name = '{id}'
author = 'A'
asset_rules = [{{ type = 'exact', value = 'map.zip' }}]
"#
            ),
            &origin,
            &Default::default(),
        )
        .unwrap();
        let mut map = document.maps.remove(0);
        map.id = id.into();
        map.source_id = Some("ordinary".into());
        map
    };
    let mut stale = map("rebound", "old");
    stale.releases_cached_at = Some(crate::release_cache::freshness::now_millis());
    stale.cached_releases = crate::releases::parse_release_json(
        &serde_json::json!([{"tag_name":"old", "assets":[]}]),
        &crate::models::Provider::Github,
    )
    .unwrap();
    config.map_repositories = vec![stale];
    state.config.save(&config).unwrap();
    let config = state.config.load().unwrap();
    let selection = state.config.data_selection();
    let observer = SourceObserver::with_registry(
        |_| {},
        state.map_source_registry.clone(),
        "test".into(),
        &config.region,
    )
    .with_catalog_releases(selection, Some("ordinary-pass"), None);
    let fresh = vec![map("new", "current"), map("rebound", "current")];
    observer.publish("ordinary", "ready", None, &fresh);
    let request = crate::releases::RepositoryRequest::from(&fresh[0]);
    let key = crate::releases::release_cache_key_for_test(&request, &config.region, None);
    let broken_pass = crate::release_cache::map_action_pass("ordinary-pass");
    assert_eq!(
        state
            .release_cache
            .list(key.clone(), Some(&broken_pass), true, || async {
                Err("fixture offline".into())
            })
            .await
            .err()
            .as_deref(),
        Some("fixture offline")
    );
    let failure = super::refresh_map_releases_inner(
        &state,
        fresh[0].id.clone(),
        Some(true),
        Some("ordinary-pass".into()),
    )
    .await;
    assert_eq!(failure.err().as_deref(), Some("fixture offline"));
    let mut failed_maps = fresh.clone();
    observer.merge_catalog_releases(&mut failed_maps);
    assert_eq!(
        failed_maps[0].last_error.as_deref(),
        Some("fixture offline")
    );
    assert!(failed_maps[0].cached_releases.is_empty());
    let held = state
        .map_source_registry
        .catalog_releases(selection, &config.region, Some("ordinary-pass"))
        .unwrap();
    drop(observer);
    assert!(held.map("new").is_none());
    let observer = SourceObserver::with_registry(
        |_| {},
        state.map_source_registry.clone(),
        "test".into(),
        &config.region,
    )
    .with_catalog_releases(selection, Some("retry-pass"), None);
    observer.publish("ordinary", "ready", None, &fresh);
    let retry_pass = crate::release_cache::map_action_pass("retry-pass");
    state
        .release_cache
        .list(key, Some(&retry_pass), true, || async {
            crate::releases::parse_release_json(&serde_json::json!([{
            "tag_name":"v2", "assets":[{"name":"map.zip", "size":1,
            "browser_download_url":"https://github.com/u/current/releases/download/v2/map.zip"}]
        }]), &crate::models::Provider::Github).map_err(|e|e.to_string())
        })
        .await
        .unwrap();
    for entry in &fresh {
        let info = super::refresh_map_releases_inner(
            &state,
            entry.id.clone(),
            Some(true),
            Some("retry-pass".into()),
        )
        .await
        .unwrap();
        assert_eq!(info.repository, "current");
        assert_eq!(info.latest_tag.as_deref(), Some("v2"));
        assert!(info.pending_catalog_commit);
    }
    let stored = state.config.load().unwrap();
    assert_eq!(stored.map_repositories.len(), 1);
    assert_eq!(stored.map_repositories[0].repository, "old");
    let mut committed = fresh.clone();
    observer.merge_catalog_releases(&mut committed);
    assert!(
        committed
            .iter()
            .all(|map| map.cached_releases[0].tag_name == "v2")
    );
    observer.publish("slow-sibling", "loading", None, &fresh);
    let mut merged = fresh.clone();
    observer.merge_catalog_releases(&mut merged);
    assert_eq!(
        merged[0].cached_releases[0].tag_name, "v2",
        "later source progress cannot roll back an early cache"
    );
    assert!(
        state
            .map_source_registry
            .catalog_releases(selection, &config.region, Some("other-pass"))
            .is_none()
    );
    assert!(
        state
            .map_source_registry
            .catalog_releases(
                (selection.0, selection.1 + 1),
                &config.region,
                Some("retry-pass")
            )
            .is_none()
    );
    assert!(
        state
            .map_source_registry
            .catalog_releases(selection, "another-region", Some("retry-pass"))
            .is_none()
    );
    let active = state
        .map_source_registry
        .catalog_releases(selection, &config.region, Some("retry-pass"))
        .unwrap();
    drop(observer);
    assert!(
        active.map("new").is_none(),
        "save/command failure revokes held snapshots"
    );
    assert!(active.store(&fresh[0], merged[0].clone()).is_err());
    assert_eq!(
        super::refresh_map_releases_inner(
            &state,
            "new".into(),
            Some(false),
            Some("ordinary-pass".into())
        )
        .await
        .err()
        .as_deref(),
        Some("mapSource.mapMissing")
    );
}

fn ordinary_map(id: &str) -> crate::models::MapRepositoryConfig {
    serde_json::from_value(serde_json::json!({
        "id": id, "source_id": "ordinary", "provider": "github",
        "username": "u", "repository": "cache-fixture", "enabled": true,
        "level_set_name": id, "author": "A",
        "asset_rules": [{"type": "exact", "value": "map.zip"}]
    }))
    .unwrap()
}

fn ordinary_releases(tag: &str) -> Vec<crate::models::ReleaseInfo> {
    crate::releases::parse_release_json(
        &serde_json::json!([{
            "tag_name": tag, "assets": [{"name": "map.zip", "size": 1,
            "browser_download_url": format!("https://github.com/u/cache-fixture/releases/download/{tag}/map.zip")}]
        }]),
        &crate::models::Provider::Github,
    )
    .unwrap()
}

#[tokio::test]
async fn ordinary_pending_cache_respects_binding_scope_and_revocation() {
    use crate::map_sources::progress::SourceObserver;
    let directory = tempfile::tempdir().unwrap();
    let state = AppState::with_config(crate::config::ConfigService::for_test(
        directory.path().into(),
    ));
    let mut config = state.config.load().unwrap();
    config.region = "global".into();
    let mut old = ordinary_map("cache-map");
    old.cached_releases = ordinary_releases("v1");
    old.releases_cached_at = Some(crate::release_cache::freshness::now_millis() - 1000);
    old.releases_cache_expires_at = Some(crate::release_cache::freshness::now_millis() + 60_000);
    config.map_repositories = vec![old.clone()];
    state.config.save(&config).unwrap();
    let selection = state.config.data_selection();
    let observer = SourceObserver::with_registry(
        |_| {},
        state.map_source_registry.clone(),
        "cache".into(),
        &config.region,
    )
    .with_catalog_releases(selection, Some("cache-pass"), Some("ordinary"));
    let mut declaration = ordinary_map("cache-map");
    declaration.name = "Renamed declaration".into();
    observer.publish("ordinary", "ready", None, &[declaration.clone()]);
    let request = crate::releases::RepositoryRequest::from(&declaration);
    let key = crate::releases::release_cache_key_for_test(&request, &config.region, None);
    let pass = crate::release_cache::map_action_pass("cache-pass");
    // A poisoned same-pass transport proves the valid persisted TTL avoids all fetches.
    state
        .release_cache
        .list(key, Some(&pass), true, || async {
            Err("unexpected fetch".into())
        })
        .await
        .unwrap_err();
    let info = super::refresh_map_releases_inner(
        &state,
        declaration.id.clone(),
        Some(false),
        Some("cache-pass".into()),
    )
    .await
    .unwrap();
    assert_eq!(info.latest_tag.as_deref(), Some("v1"));
    assert_eq!(info.name, "Renamed declaration");
    assert!(info.pending_catalog_commit);
    let catalog = state
        .map_source_registry
        .catalog_releases(selection, &config.region, Some("cache-pass"))
        .unwrap();
    assert!(
        state
            .map_source_registry
            .catalog_releases(selection, &config.region, Some("other-pass"))
            .is_none()
    );
    for variant in [
        "repository",
        "path",
        "region",
        "source-region",
        "source",
        "route",
    ] {
        let mut changed = declaration.clone();
        match variant {
            "repository" => changed.repository = "moved".into(),
            "path" => changed.asset_rules[0].value = "other/map.zip".into(),
            "region" => changed.region = Some("international".into()),
            "source-region" => changed.source_regions = Some(vec!["international".into()]),
            "source" => changed.source_id = Some("other-source".into()),
            "route" => {
                changed.network_plan =
                    serde_json::from_value(serde_json::json!({"international": "direct"})).unwrap()
            }
            _ => unreachable!(),
        }
        crate::map_sources::inherit_runtime_state(&mut changed, &old);
        assert!(changed.cached_releases.is_empty(), "{variant}");
        assert!(changed.releases_cached_at.is_none(), "{variant}");
        // Route validity is checked by network-policy tests; this fixture checks cache binding.
        if variant == "route" {
            continue;
        }
        observer.publish("ordinary", "ready", None, &[changed.clone()]);
        let pending = catalog.map(&changed.id);
        if variant == "source" {
            assert!(
                pending.is_none(),
                "single-source pass cannot take over another branch"
            );
            continue;
        }
        let (pending, false) = pending.unwrap() else {
            panic!("declaration must be pending")
        };
        let request = crate::releases::RepositoryRequest::from(&pending);
        let key = crate::releases::release_cache_key_for_test(&request, &config.region, None);
        state
            .release_cache
            .list(key, Some(&pass), true, || async {
                Err("unexpected fetch".into())
            })
            .await
            .unwrap_err();
        let result = super::refresh_map_releases_inner(
            &state,
            changed.id.clone(),
            Some(false),
            Some("cache-pass".into()),
        )
        .await;
        assert_eq!(
            result.err().as_deref(),
            Some("unexpected fetch"),
            "{variant} must not reuse the old TTL"
        );
    }
    let persisted = state.config.load().unwrap();
    assert_eq!(
        serde_json::to_value(&persisted.map_repositories).unwrap(),
        serde_json::to_value(&config.map_repositories).unwrap()
    );
    drop(observer);
    assert!(catalog.map(&declaration.id).is_none());
    assert!(catalog.store(&declaration, old.clone()).is_err());
    let restored = super::refresh_map_releases_inner(
        &state,
        old.id.clone(),
        Some(false),
        Some("cache-pass".into()),
    )
    .await
    .unwrap();
    assert!(!restored.pending_catalog_commit);
    assert_eq!(restored.latest_tag.as_deref(), Some("v1"));
}

#[tokio::test]
async fn ordinary_inflight_and_queued_requests_use_committed_persistent_entries() {
    use crate::map_sources::progress::SourceObserver;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(AppState::with_config(
        crate::config::ConfigService::for_test(directory.path().into()),
    ));
    let mut config = state.config.load().unwrap();
    let maps: Vec<_> = (0..5)
        .map(|index| ordinary_map(&format!("queued-{index}")))
        .collect();
    config.map_repositories = maps.clone();
    state.config.save(&config).unwrap();
    let selection = state.config.data_selection();
    let observer = SourceObserver::with_registry(
        |_| {},
        state.map_source_registry.clone(),
        "queued".into(),
        &config.region,
    )
    .with_catalog_releases(selection, Some("queued-pass"), None);
    observer.publish("ordinary", "ready", None, &maps);
    let held = state
        .map_source_registry
        .catalog_releases(selection, &config.region, Some("queued-pass"))
        .unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let count = Arc::new(AtomicUsize::new(0));
    let transport = {
        let state = state.clone();
        let entered = entered.clone();
        let release = release.clone();
        let count = count.clone();
        let key = crate::releases::release_cache_key_for_test(
            &crate::releases::RepositoryRequest::from(&maps[0]),
            &config.region,
            None,
        );
        tokio::spawn(async move {
            let pass = crate::release_cache::map_action_pass("queued-pass");
            state
                .release_cache
                .list(key, Some(&pass), true, || async {
                    count.fetch_add(1, Ordering::SeqCst);
                    entered.notify_one();
                    release.notified().await;
                    Ok(ordinary_releases("v2"))
                })
                .await
                .unwrap();
        })
    };
    entered.notified().await;
    let mut inflight = Vec::new();
    for map in &maps[..4] {
        let mut request = Box::pin(super::refresh_map_releases_inner(
            &state,
            map.id.clone(),
            Some(true),
            Some("queued-pass".into()),
        ));
        std::future::poll_fn(|cx| {
            assert!(request.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        inflight.push(request);
    }
    {
        let _guard = state.operation.lock().unwrap();
        let mut committed = maps.clone();
        observer.merge_catalog_releases(&mut committed);
        for map in &mut committed {
            map.cached_releases = ordinary_releases("v3");
            map.releases_cached_at = Some(crate::release_cache::freshness::now_millis() - 1000);
            map.releases_cache_expires_at =
                Some(crate::release_cache::freshness::now_millis() + 60_000);
        }
        crate::map_sources::replace_maps_keeping_runtime_state(&mut config, committed);
        state.config.save(&config).unwrap();
        observer.finish(super::catalog_info(config.clone()));
    }
    assert!(held.map(&maps[4].id).unwrap().1);
    let queued = super::refresh_map_releases_inner(
        &state,
        maps[4].id.clone(),
        Some(false),
        Some("queued-pass".into()),
    )
    .await
    .unwrap();
    assert_eq!(queued.latest_tag.as_deref(), Some("v3"));
    assert!(!queued.pending_catalog_commit);
    release.notify_one();
    transport.await.unwrap();
    drop(observer);
    for request in inflight {
        let info = request.await.unwrap();
        assert_eq!(info.latest_tag.as_deref(), Some("v2"));
        assert!(!info.pending_catalog_commit);
    }
    let mut latest = state.config.load().unwrap();
    latest.map_repositories[4].last_error = Some("newer persisted error".into());
    state.config.save(&latest).unwrap();
    let queued = super::refresh_map_releases_inner(
        &state,
        maps[4].id.clone(),
        Some(true),
        Some("queued-pass".into()),
    )
    .await
    .unwrap();
    assert_eq!(queued.latest_tag.as_deref(), Some("v2"));
    assert!(!queued.pending_catalog_commit);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(
        state
            .config
            .load()
            .unwrap()
            .map_repositories
            .iter()
            .all(|map| map.last_error.is_none() && map.cached_releases[0].tag_name == "v2")
    );
}

#[tokio::test]
async fn ordinary_map_page_is_visible_before_completion_and_claim_tracks_final_asset() {
    use crate::map_sources::progress::MapReleaseClaim;
    use std::sync::Mutex;
    use std::task::Poll;
    use tokio::sync::oneshot;

    for changed in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let state =
            AppState::with_config(crate::config::ConfigService::for_test(root.path().into()));
        let mut config = state.config.load().unwrap();
        config.region = "global".into();
        let mut map = ordinary_map("progressive-map");
        map.relations_declared = true;
        config.map_repositories = vec![map.clone()];
        state.config.save(&config).unwrap();
        let selection = state.config.data_selection();
        let key = crate::releases::release_cache_key_for_test(
            &crate::releases::RepositoryRequest::from(&map),
            &config.region,
            None,
        );
        let pass = crate::release_cache::map_action_pass("progressive");
        let (finish, continuation) = oneshot::channel();
        let mut transport = Box::pin(state.release_cache.list_with_pages(
            key,
            Some(&pass),
            true,
            None,
            |pages| async move {
                pages.publish(&ordinary_releases("v2"));
                continuation.await.unwrap();
                let mut full = ordinary_releases("v2");
                if changed {
                    full[0].assets[0].size += 1;
                }
                full.extend(ordinary_releases("v1"));
                Ok((full, crate::release_cache::freshness::now_millis() + 60_000))
            },
        ));
        std::future::poll_fn(|cx| {
            assert!(transport.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        let delivered = Mutex::new(Vec::new());
        let observe = |page| delivered.lock().unwrap().push(page);
        let mut command = Box::pin(super::refresh_map_releases_progress(
            &state,
            map.id.clone(),
            Some(true),
            Some("progressive".into()),
            Some(&observe),
        ));
        std::future::poll_fn(|cx| {
            assert!(command.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        {
            let pages = delivered.lock().unwrap();
            assert_eq!(pages.len(), 1);
            assert!(pages[0].pending_catalog_commit);
            assert_eq!(pages[0].preview_installable_tags, ["v2"]);
            assert_eq!(pages[0].cached_release_count, 1);
        }
        assert!(
            state.config.load().unwrap().map_repositories[0]
                .cached_releases
                .is_empty()
        );
        let claim = {
            let (map, ticket) = state
                .map_source_registry
                .installation_preview(selection, &config.region, &map.id)
                .unwrap();
            MapReleaseClaim {
                selection,
                region: config.region.clone(),
                release: map.cached_releases[0].clone(),
                asset: map.cached_releases[0].assets[0].clone(),
                map,
                preview: Some(ticket),
                anchor: None,
            }
        };
        assert!(claim.verify(&state).is_ok());
        finish.send(()).unwrap();
        transport.await.unwrap();
        let final_result = command.await.unwrap();
        assert!(!final_result.pending_catalog_commit);
        assert_eq!(final_result.cached_release_count, 2);
        assert_eq!(claim.verify(&state).is_ok(), !changed);
    }
}

#[test]
fn only_explicit_cross_region_candidates_are_marked_on_the_wire() {
    let mut config = crate::config::default_config();
    config.region = "cn".into();
    config.map_repositories = [("cn", "home"), ("global", "mirror")]
        .into_iter()
        .map(|(region, id)| {
            serde_json::from_value(serde_json::json!({
                "id": id, "source_id": id, "region": region, "mapid": "winter.01", "author": "A",
                "username": "u", "repository": id, "level_set_name": "Winter",
                "asset_rules": [{"type":"exact", "value": "winter.zip"}]
            }))
            .unwrap()
        })
        .collect();
    let maps = serde_json::to_value(super::catalog_info(config)).unwrap();
    assert_eq!(maps.as_array().unwrap().len(), 2);
    assert!(maps[0].get("region_alternative").is_none());
    assert_eq!(maps[1]["region_alternative"], true);
}

#[test]
fn refresh_map_sources_task_fits_the_windows_ipc_stack_budget() {
    // Inspect the real command type without invoking it or constructing State.
    // Release IPC passes this type through several by-value dispatch layers on
    // the Windows main thread, whose default reserved stack is only 1 MiB.
    fn check<F: Future<Output = Result<MapTreeProgress, String>> + Send>(
        _: impl FnOnce(
            State<'static, AppState>,
            Option<String>,
            Option<bool>,
            Option<String>,
            tauri::ipc::Channel<MapTreeProgress>,
        ) -> F,
    ) {
        let bytes = std::mem::size_of::<F>();
        assert!(
            bytes <= 64 * 1024,
            "refresh_map_sources task is {bytes} bytes"
        );
    }
    check(super::refresh_map_sources);
}
