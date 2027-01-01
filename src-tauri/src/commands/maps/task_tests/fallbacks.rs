use super::{AppState, Future, InvokeError, ordinary_map, ordinary_releases, scoped_map_cache};

#[tokio::test]
async fn map_fallback_proof_uses_saved_candidates_across_catalog_waves() {
    use crate::map_sources::progress::SourceObserver;
    use std::{task::Poll, time::Duration};

    tokio::time::timeout(Duration::from_secs(5), async {
        for timing in ["direct", "pending", "after-commit"] {
            let root = tempfile::tempdir().unwrap();
            let state =
                AppState::with_config(crate::config::ConfigService::for_test(root.path().into()));
            let mut config = state.config.load().unwrap();
            config.region = "global".into();
            let mut home = ordinary_map("home");
            home.mapid = Some("fixture-winter".into());
            home.level_set_name = "Winter".into();
            home.source_regions = Some(Vec::new());
            let mut local = home.clone();
            local.id = "z-local".into();
            local.repository = "local-mirror".into();
            let mut regional = home.clone();
            regional.id = "a-regional".into();
            regional.repository = "regional-mirror".into();
            regional.source_regions = Some(vec!["cn".into()]);
            let maps = vec![home.clone(), local.clone(), regional.clone()];
            config.map_repositories = if timing == "direct" {
                maps.clone()
            } else {
                Vec::new()
            };
            state.config.save(&config).unwrap();
            let mut config = state.config.load().unwrap();
            let selection = state.config.data_selection();
            let observer = (timing != "direct").then(|| {
                let observer = SourceObserver::with_registry(
                    |_| {},
                    state.map_source_registry.clone(),
                    timing.into(),
                    &config.region,
                )
                .with_catalog_releases(selection, Some(timing), None)
                .with_release_fallbacks(selection, Some(timing));
                observer.publish("ordinary", "loading", None, std::slice::from_ref(&home));
                observer
            });
            let key = crate::releases::release_cache_key_for_test(
                &crate::releases::RepositoryRequest::from(&home),
                &config.region,
                None,
            );
            let pass = crate::release_cache::map_action_pass(timing);
            let display =
                crate::release_cache::release_display_scope(config.data_provider, &config.region);
            let (finish, wait) = tokio::sync::oneshot::channel();
            let mut transport = Box::pin(scoped_map_cache(
                &state.release_cache,
                &display,
                key,
                &pass,
                async {
                    wait.await.unwrap();
                    Err("fixture offline".into())
                },
            ));
            std::future::poll_fn(|cx| {
                assert!(transport.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            let mut refresh = Box::pin(super::super::refresh_map_releases_inner(
                &state,
                home.id.clone(),
                Some(true),
                Some(timing.into()),
            ));
            std::future::poll_fn(|cx| {
                assert!(refresh.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            let finish_failure = async {
                finish.send(()).unwrap();
                transport.await.unwrap_err();
                InvokeError::from(refresh.await.unwrap_err()).0
            };
            let mut finish_failure = Box::pin(finish_failure);
            let check_cards =
                |cards: &[crate::models::MapInfo]| {
                    assert_eq!(
                        cards.iter().map(|map| map.id.as_str()).collect::<Vec<_>>(),
                        ["z-local", "a-regional"]
                    );
                    assert!(cards[1].region_alternative);
                    assert!(
                        cards.iter().all(|map| map.release_history_only
                            && map.preview_installable_tags.is_empty())
                    );
                };
            if timing == "pending" {
                let error = finish_failure.as_mut().await;
                assert_eq!(
                    error,
                    serde_json::json!({"message": "fixture offline", "release_source_failed": true})
                );
                assert!(state.config.load().unwrap().map_repositories.is_empty());
                let scope = state
                    .map_source_registry
                    .release_fallbacks(selection, &config.region, Some(timing), false, false)
                    .unwrap();
                assert!(scope.check(&config, &home.id, &local).is_err());
            }
            if let Some(observer) = observer {
                observer.publish("ordinary", "ready", None, &maps);
                config.map_repositories = maps;
                observer.merge_catalog_releases(&mut config.map_repositories);
                state.config.save(&config).unwrap();
                let fallbacks = observer.commit_release_fallbacks(&config);
                observer.finish(super::super::catalog_info(config.clone()));
                if timing == "pending" {
                    assert_eq!(fallbacks.len(), 1);
                    let proof = &fallbacks[0];
                    assert_eq!(proof.source_id, "ordinary");
                    assert_eq!(proof.map_id, "home");
                    assert!(proof.anchor.release_history_only);
                    assert_eq!(proof.candidate_ids, ["z-local", "a-regional"]);
                    check_cards(&proof.candidates);
                } else {
                    assert!(fallbacks.is_empty());
                }
                // Keep the catalog alive while a held request observes the commit.
                if timing == "after-commit" {
                    let error = finish_failure.as_mut().await;
                    assert_eq!(error["release_source_failed"], true);
                    check_cards(
                        &serde_json::from_value::<Vec<_>>(error["map_candidates"].clone()).unwrap(),
                    );
                }
            } else {
                let error = finish_failure.as_mut().await;
                assert_eq!(error["release_source_failed"], true);
                check_cards(
                    &serde_json::from_value::<Vec<_>>(error["map_candidates"].clone()).unwrap(),
                );
            }
            let saved = state.config.load().unwrap();
            assert_eq!(
                saved.map_repositories[0].last_error.as_deref(),
                Some("fixture offline")
            );
            let scope = state
                .map_source_registry
                .release_fallbacks(selection, &saved.region, Some(timing), false, false)
                .unwrap();
            assert!(scope.check(&saved, &home.id, &regional).is_ok());
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fallback_pages_surface_only_live_browse_evidence_while_scope_is_current() {
    use std::{
        sync::{Arc, Mutex},
        task::Poll,
        time::Duration,
    };

    tokio::time::timeout(Duration::from_secs(5), async {
        for mode in ["live", "revoked", "failed"] {
            let root = tempfile::tempdir().unwrap();
            let state = AppState::with_config(crate::config::ConfigService::for_test(root.path().into()));
            let mut config = state.config.load().unwrap();
            config.region = "global".into();
            let mut anchor = ordinary_map("anchor");
            anchor.source_regions = Some(Vec::new());
            anchor.mapid = Some("fixture-winter".into());
            anchor.last_error = Some("primary offline".into());
            let mut alternate = anchor.clone();
            alternate.id = "alternate".into();
            alternate.source_regions = Some(vec!["cn".into()]);
            alternate.last_error = None;
            alternate.relations_declared = true;
            config.map_repositories = vec![anchor.clone(), alternate.clone()];
            state.config.save(&config).unwrap();
            let config = state.config.load().unwrap();
            let selection = state.config.data_selection();
            let scope = state.map_source_registry.release_fallbacks(selection, &config.region, Some(mode), false, true).unwrap();
            assert_eq!(scope.remember_card(&config, &config, &anchor).len(), 1);
            assert!(crate::map_sources::alternatives::discovery_anchor(&config, &alternate.id).is_err());
            let key = crate::releases::release_cache_key_for_test(
                &crate::releases::RepositoryRequest::from(&alternate), &config.region, None,
            );
            let pass = crate::release_cache::map_action_pass(mode);
            let display = crate::release_cache::release_display_scope(config.data_provider, &config.region);
            let (start, wait) = tokio::sync::oneshot::channel();
            let (finish, continuation) = tokio::sync::oneshot::channel();
            let mut transport = Box::pin(state.release_cache.list_with_pages(key, Some(&pass), true, Some(&display), None, |pages| async move {
                pages.send(crate::release_cache::ReleasePageUpdate {
                    number: 0, size: 0, releases: Arc::default(), history: Arc::new(ordinary_releases("old")),
                });
                wait.await.unwrap();
                if mode == "failed" {
                    return Err("alternate offline".into());
                }
                let live = Arc::new(ordinary_releases("current"));
                pages.send(crate::release_cache::ReleasePageUpdate {
                    number: 1, size: 1, releases: live, history: Arc::new(ordinary_releases("current")),
                });
                continuation.await.unwrap();
                Ok((ordinary_releases("current"), crate::release_cache::freshness::now_millis() + 60_000))
            }));
            std::future::poll_fn(|cx| {
                assert!(transport.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            }).await;
            let delivered = Mutex::new(Vec::new());
            let observe = |page| delivered.lock().unwrap().push(page);
            let mut refresh = Box::pin(super::super::refresh_map_releases_progress(
                &state, alternate.id.clone(), Some(true), Some(mode.into()), Some(anchor.id.clone()), Some(&observe),
            ));
            std::future::poll_fn(|cx| {
                assert!(refresh.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            }).await;
            assert!(delivered.lock().unwrap().is_empty(), "replay is not a live page");
            if mode == "revoked" {
                state.map_source_registry.release_fallbacks(selection, &config.region, Some("new-catalog"), true, true).unwrap();
            }
            start.send(()).unwrap();
            if mode == "failed" {
                transport.await.unwrap_err();
                assert_eq!(InvokeError::from(refresh.await.unwrap_err()).0,
                    serde_json::json!({"message": "alternate offline", "release_source_failed": true}));
                assert!(delivered.lock().unwrap().is_empty());
                continue;
            }
            std::future::poll_fn(|cx| {
                assert!(transport.as_mut().poll(cx).is_pending());
                assert!(refresh.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            }).await;
            {
                let pages = delivered.lock().unwrap();
                assert_eq!(pages.len(), usize::from(mode == "live"));
                if let Some(page) = pages.first() {
                    assert!(page.history.is_none());
                    let info = page.map.as_ref().unwrap();
                    assert_eq!(info.latest_tag.as_deref(), Some("current"));
                    assert!(info.release_history_only && info.region_alternative);
                    assert!(info.preview_installable_tags.is_empty() && !info.pending_catalog_commit);
                }
            }
            assert!(state.map_source_registry.installation_preview(selection, &config.region, &alternate.id).is_none());
            finish.send(()).unwrap();
            transport.await.unwrap();
            let result = refresh.await;
            let saved = state.config.load().unwrap();
            assert!(super::super::same_declaration(&alternate, &saved.map_repositories[1]));
            if mode == "revoked" {
                assert_eq!(result.unwrap_err().to_string(), "source.repositoryConfigChanged");
                assert!(saved.map_repositories[1].cached_releases.is_empty());
            } else {
                assert!(result.unwrap().release_history_only);
                assert_eq!(saved.map_repositories[1].cached_releases[0].tag_name, "current");
            }
        }
    }).await.unwrap();
}
