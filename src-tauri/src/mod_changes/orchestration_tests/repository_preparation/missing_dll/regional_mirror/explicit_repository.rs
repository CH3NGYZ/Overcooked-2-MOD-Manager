use super::*;
use crate::config::{explicit_repository::selectable, mod_repository_is_available};
use crate::mod_changes::{candidates, install_notes};

fn grouped() -> RegionalFixture {
    let test = setup_mirrors();
    let service = &test.fixture.state.config;
    let mut config = service.load().unwrap();
    for repo in &mut config.repositories {
        repo.repository_group = Some("fixture-release".into());
        repo.note = "Review this release".into();
    }
    service
        .save_with_selection(&mut config, Some("global"), None)
        .unwrap();
    crate::repository_sources::replacements::authorize_child_sources(
        &mut config,
        crate::repository_sources::DEFAULT_INDEX_ID,
        &[SOURCE_ID.into()],
        service.data_selection().1,
    );
    service.save(&config).unwrap();
    test
}

fn selected(config: &AppConfig) -> &ModRepositoryConfig {
    config.repositories.iter().find(|r| r.id == CN_ID).unwrap()
}

#[test]
fn explicit_repository_only_relaxes_the_repository_region_for_a_matching_group() {
    let test = grouped();
    let config = test.fixture.state.config.load().unwrap();
    let target = selected(&config);
    assert!(!mod_repository_is_available(
        &config,
        target,
        &config.region
    ));
    assert!(selectable(&config, target));
    assert!(candidates::for_repository(target, None, false, &config).is_empty());
    assert_eq!(
        candidates::for_root_asset(target, None, &config, Some(ASSET)).len(),
        1
    );
    let wrong_platform = if cfg!(target_os = "macos") {
        "windows"
    } else {
        "macos"
    };
    for obstacle in [
        "no group",
        "different group",
        "different source",
        "different GUID",
        "different members",
        "different channel",
        "different directory",
        "disabled",
        "peer disabled",
        "platform",
        "peer platform",
        "ancestor",
        "mainland-only cross-region choice",
        "ambiguous ID",
    ] {
        let mut config = config.clone();
        let target = config
            .repositories
            .iter_mut()
            .find(|r| r.id == CN_ID)
            .unwrap();
        match obstacle {
            "no group" => target.repository_group = None,
            "different group" => target.repository_group = Some("other".into()),
            "different source" => {
                target.source_id = Some(crate::repository_sources::DEFAULT_INDEX_ID.into())
            }
            "different GUID" => target.plugin_guid = "com.example.other".into(),
            "different members" => target.bundled_plugin_guids.push("com.example.extra".into()),
            "different channel" => target.channel = Channel::Stable,
            "different directory" => target.install_target = "BepInEx/core".into(),
            "mainland-only cross-region choice" => target.cross_region_for = Some("cn".into()),
            "disabled" => target.enabled = false,
            "platform" => target.platform = Some(wrong_platform.into()),
            "peer disabled" => {
                config
                    .repositories
                    .iter_mut()
                    .find(|r| r.id == GLOBAL_ID)
                    .unwrap()
                    .enabled = false
            }
            "peer platform" => {
                config
                    .repositories
                    .iter_mut()
                    .find(|r| r.id == GLOBAL_ID)
                    .unwrap()
                    .platform = Some(wrong_platform.into())
            }
            "ancestor" => {
                config
                    .repository_sources
                    .iter_mut()
                    .find(|s| s.id == crate::repository_sources::DEFAULT_INDEX_ID)
                    .unwrap()
                    .region = Some("global".into())
            }
            "ambiguous ID" => {
                let copy = target.clone();
                config.repositories.push(copy);
            }
            _ => unreachable!(),
        }
        assert!(!selectable(&config, selected(&config)), "{obstacle}");
    }
}

#[tokio::test]
async fn explicit_repository_refresh_reads_only_the_requested_cache_without_rebinding() {
    use crate::mods::repository_releases::refresh;
    let mut test = grouped();
    test.install_previous_release();
    let state = &test.fixture.state;
    let mut config = state.config.load().unwrap();
    for repo in &mut config.repositories {
        repo.releases_cached_at = Some(crate::release_cache::freshness::now_millis());
    }
    state.config.save(&config).unwrap();
    let before = test.fingerprints();
    let snapshot = refresh(state, CN_ID.into(), false).await.unwrap();
    assert_eq!(snapshot.cached_releases[0].tag_name, TAG);
    assert!(
        refresh(state, GLOBAL_ID.into(), false)
            .await
            .unwrap()
            .cached_releases
            .is_empty()
    );
    for repo in &mut config.repositories {
        repo.repository_group = None;
    }
    state.config.save(&config).unwrap();
    assert!(
        matches!(refresh(state, CN_ID.into(), false).await, Err(error) if error == "source.repositoryUnavailableInRegion")
    );
    assert_eq!(test.server.request_count(), 0);
    assert_eq!(test.fingerprints(), before);
}

#[tokio::test]
async fn explicit_repository_switch_keeps_the_original_until_commit_and_rebinds_after_scan() {
    let mut test = grouped();
    test.install_previous_release();
    let state = &test.fixture.state;
    let before = test.fingerprints();
    let ready = test.ready_mirror().await;
    execution::cancel(state, &ready.plan_id).unwrap();
    assert_eq!(test.fingerprints(), before);
    let ready = test.ready_mirror().await;
    let mut session = take(&test.fixture, &ready);
    execution::commit(state, &mut session, |_| {}).unwrap();
    test.assert_new_install();
    let mut config = state.config.load().unwrap();
    assert_eq!(config.region, "global");
    let mut installed = mods::scan_mods_with_manifests(
        &test.fixture.game,
        &config,
        Some(&state.config.manifests_dir()),
    );
    assert_eq!(installed[0].repository_id.as_deref(), Some(CN_ID));
    let next = &mut config
        .repositories
        .iter_mut()
        .find(|r| r.id == CN_ID)
        .unwrap()
        .cached_releases[0];
    next.tag_name = "v3.0.0".into();
    next.version = Some("3.0.0".into());
    mods::rebind_installed_mods(&config, &mut installed);
    assert_eq!(installed[0].repository_ids, [CN_ID]);
    let updates = mods::status::collect_update_status(&config, &installed);
    assert!(
        updates
            .iter()
            .any(|u| u.repository_id == CN_ID && u.state == "update_available")
    );
    assert!(
        !updates
            .iter()
            .any(|u| u.repository_id == GLOBAL_ID && u.local_version.is_some())
    );
    config
        .repositories
        .iter_mut()
        .find(|r| r.id == CN_ID)
        .unwrap()
        .enabled = false;
    mods::rebind_installed_mods(&config, &mut installed);
    assert!(installed[0].repository_id.is_none());
    assert!(!installed[0].update_available);
}

#[tokio::test]
async fn explicit_official_switch_names_the_target_in_a_three_way_group() {
    let mut test = grouped();
    test.install_previous_release();
    let state = &test.fixture.state;
    let service = &state.config;
    let mut config = service.load().unwrap();
    for repo in &mut config.repositories {
        repo.cross_region_for = Some("cn".into());
    }
    let mut gitcode = selected(&config).clone();
    gitcode.id = uuid::Uuid::new_v4().to_string();
    gitcode.provider = Provider::Gitcode;
    gitcode.username = "MirrorOwner".into();
    gitcode.repository = "MirrorRepository".into();
    config.repositories.insert(0, gitcode);
    service
        .save_with_selection(&mut config, Some("cn"), None)
        .unwrap();
    crate::repository_sources::replacements::authorize_child_sources(
        &mut config,
        crate::repository_sources::DEFAULT_INDEX_ID,
        &[SOURCE_ID.into()],
        service.data_selection().1,
    );
    service.save(&config).unwrap();
    assert!(!crate::config::official_regional_mirror_target(
        &config,
        selected(&config)
    ));
    let ready = test.ready_mirror().await;
    let mut session = take(&test.fixture, &ready);
    execution::commit(state, &mut session, |_| {}).unwrap();
    test.assert_new_install();
}

#[tokio::test]
async fn explicit_repository_first_install_uses_its_note_and_not_the_default_inventory() {
    let test = grouped();
    fs::remove_file(test.manifest(GLOBAL_ID)).unwrap();
    test.fixture.wait_for_external_edit();
    let state = &test.fixture.state;
    assert_eq!(
        install_notes::preview(state, CN_ID).unwrap().unwrap().id,
        CN_ID
    );
    let cached = inventory::cached(state).unwrap();
    assert!(!cached.files.contains_key(&format!("mod:{CN_ID}")));
    let ready = test.ready_mirror().await;
    assert_eq!(ready.install_notes.len(), 1);
    assert_eq!(ready.install_notes[0].id, CN_ID);
    assert!(
        !inventory::cached(state)
            .unwrap()
            .files
            .contains_key(&format!("mod:{CN_ID}"))
    );
    let mut session = take(&test.fixture, &ready);
    execution::commit(state, &mut session, |_| {}).unwrap();
    test.assert_new_install();
}

#[test]
fn explicit_repository_requires_an_exact_root_and_never_supplies_an_unselected_dependency() {
    let test = grouped();
    fs::remove_file(test.manifest(GLOBAL_ID)).unwrap();
    test.fixture.wait_for_external_edit();
    let state = &test.fixture.state;
    let mut config = state.config.load().unwrap();
    let root = repository(
        "Parent",
        "com.example.parent",
        &["2.0.0"],
        vec![requires(GUID, ">=2.0.0")],
    );
    config.repositories.push(root);
    state.config.save(&config).unwrap();
    let before = test.fingerprints();
    let mut selection = request("Parent", Some(TAG), true);
    let plan = planning::create(state, selection.clone()).unwrap();
    assert_ne!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    assert!(plan.result.actions.is_empty());
    execution::cancel(state, &plan.plan_id).unwrap();
    selection
        .roots
        .extend(request(CN_ID, Some(TAG), true).roots);
    assert!(
        matches!(planning::create(state, selection), Err(error) if error == "source.repositoryUnavailableForInstall")
    );
    assert_eq!(test.server.request_count(), 0);
    assert_eq!(test.fingerprints(), before);
}

#[tokio::test]
async fn explicit_repository_failed_download_preserves_the_installed_binding() {
    let mut test = grouped();
    test.install_previous_release();
    let state = &test.fixture.state;
    let mut config = state.config.load().unwrap();
    let target = config
        .repositories
        .iter_mut()
        .find(|r| r.id == CN_ID)
        .unwrap();
    target.cached_releases[0].assets[0].digest = Some(format!("sha256:{}", "0".repeat(64)));
    state.config.save(&config).unwrap();
    let before = test.fingerprints();
    let outcome = test.prepare(None).await.unwrap();
    assert_eq!(outcome.progress.stage, PreparationStage::Failed);
    assert!(outcome.error.is_some());
    assert!(outcome.plan.is_none());
    assert_eq!(test.fingerprints(), before);
    assert!(test.manifest(GLOBAL_ID).is_file());
    assert!(!test.manifest(CN_ID).exists());
}

#[tokio::test]
async fn explicit_repository_revalidates_group_before_commit() {
    let mut test = grouped();
    test.install_previous_release();
    let before = test.fingerprints();
    let ready = test.ready_mirror().await;
    let mut session = take(&test.fixture, &ready);
    let state = &test.fixture.state;
    let mut config = state.config.load().unwrap();
    config
        .repositories
        .iter_mut()
        .find(|r| r.id == GLOBAL_ID)
        .unwrap()
        .repository_group = None;
    state.config.save(&config).unwrap();
    execution::commit(state, &mut session, |_| {}).unwrap_err();
    assert_eq!(test.fingerprints(), before);
    assert!(test.manifest(GLOBAL_ID).is_file());
    assert!(!test.manifest(CN_ID).exists());
}
