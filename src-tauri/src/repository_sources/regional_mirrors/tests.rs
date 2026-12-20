use super::*;
use crate::app_state::AppState;
use crate::config::{ConfigService, unique_mod_repository_by_id};
use crate::models::{Channel, DataProvider, ModRepositoryBundle};
use crate::repository_sources::{DEFAULT_INDEX_ID, apply::import_repository_source_into_config};

const SOURCE_ID: &str = "repositories-guojia99";
const GUID: &str = crate::mods::plugin_target::RUNTIME_WLOADER_GUID;
const TEXT: &str = include_str!("../../../resources/mods/mods-guojia99.toml");

async fn refresh(state: &AppState, source_id: &str) {
    let config = state.config.load().unwrap();
    let source = config
        .repository_sources
        .iter()
        .find(|source| source.id == source_id)
        .unwrap();
    let result = import_repository_source_into_config(
        state,
        source.id.clone(),
        source.url.clone(),
        false,
        false,
    )
    .await
    .unwrap();
    assert!(result.preview.unwrap().valid);
    assert!(result.access_error.is_none());
}

#[tokio::test]
async fn official_refresh_keeps_the_historical_wloader_github_id_and_gitee_pins() {
    let location = SourceLocation::parse("mods/mods-guojia99.toml").unwrap();
    let document =
        crate::repository_sources::parse_document(TEXT, &location, &Default::default()).unwrap();
    let mut old = document
        .repositories
        .into_iter()
        .find(|repo| repo.plugin_guid == GUID && repo.provider == Provider::Github)
        .unwrap();
    assert_eq!(old.region.as_deref(), Some("global"));
    old.region = None;
    old.repository_group = None;
    old.cross_region_for = None;

    let temp = tempfile::tempdir().unwrap();
    let state = AppState::with_config(ConfigService::for_test(temp.path().join("data")));
    state.config.select_data_provider(DataProvider::Builtin);
    refresh(&state, DEFAULT_INDEX_ID).await;
    let mut config = state.config.load().unwrap();
    let bundle = ModRepositoryBundle {
        format: "oc2modmanager-repositories".into(),
        schema_version: 1,
        exported_at: String::new(),
        repositories: vec![old],
        repository_sources: Vec::new(),
    };
    assert!(
        state
            .config
            .import_bundle(&mut config, &bundle, "overwrite")
            .valid
    );
    let old = config
        .repositories
        .iter_mut()
        .find(|repo| repo.plugin_guid == GUID)
        .unwrap();
    let old_id = old.id.clone();
    old.source_id = Some(SOURCE_ID.into());
    old.releases_cached_at = Some(1);
    old.release_prerelease_metadata
        .insert("v4.2.0".into(), false);
    state.config.save(&config).unwrap();

    refresh(&state, SOURCE_ID).await;
    let mut config = state.config.load().unwrap();
    let github = unique_mod_repository_by_id(&config, &old_id)
        .unwrap()
        .clone();
    let gitee = config
        .repositories
        .iter()
        .find(|repo| repo.plugin_guid == GUID && repo.provider == Provider::Gitee)
        .unwrap()
        .clone();
    assert_eq!(github.region.as_deref(), Some("global"));
    assert_eq!(gitee.region.as_deref(), Some("cn"));
    assert_eq!(github.releases_cached_at, Some(1));
    assert!(gitee.release_prerelease_metadata.is_empty());
    assert_eq!(github.bundled_plugin_guids, gitee.bundled_plugin_guids);
    assert_eq!(github.install_target, gitee.install_target);
    assert_eq!(github.asset_rules[0].value, "*.zip");
    assert_eq!(
        gitee.asset_rules[0].value,
        "OC2DIYLevelRuntimeWLoader_*.zip"
    );
    let github_binding = ModRepositoryBinding::from_release(&github, "v4.2.0").unwrap();
    let gitee_binding = ModRepositoryBinding::from_release(&gitee, "4.2.0").unwrap();

    let mirrors = || {
        config
            .repositories
            .iter()
            .filter(|repo| repo.plugin_guid == GUID)
    };
    if mirrors().any(|repo| repo.provider == Provider::Gitcode) {
        assert_eq!(
            mirrors()
                .map(|repo| repo.provider.clone())
                .collect::<Vec<_>>(),
            [Provider::Gitcode, Provider::Gitee, Provider::Github]
        );
        assert!(mirrors().all(|repo| repo.cross_region_for.as_deref() == Some("cn")));
        assert!(mirrors().all(|repo| repo.repository_group == github.repository_group));
    }
    // Check the legacy two-endpoint auto-pair separately. A three-way group
    // instead uses the exact endpoint selected in the install plan.
    config
        .repositories
        .retain(|repo| repo.plugin_guid != GUID || repo.provider != Provider::Gitcode);
    for (region, active, opposite, old) in [
        ("cn", &gitee, &github, &github_binding),
        ("global", &github, &gitee, &gitee_binding),
    ] {
        config.region = region.into();
        assert!(mod_repository_is_available(&config, active, region));
        assert!(!mod_repository_is_available(&config, opposite, region));
        assert!(official_regional_mirror_target(&config, active));
        assert!(regional_mirror_binding(&config, active, old));
        assert!(!regional_mirror_binding(&config, opposite, old));
    }

    config.region = "cn".into();
    let incorrect_channel = ModRepositoryBinding {
        channel: Channel::Beta,
        ..github_binding.clone()
    };
    assert!(!regional_mirror_binding(
        &config,
        &gitee,
        &incorrect_channel
    ));
    let unrelated_binding = ModRepositoryBinding {
        owner: "unrelated-owner".into(),
        ..github_binding.clone()
    };
    assert!(!regional_mirror_binding(
        &config,
        &gitee,
        &unrelated_binding
    ));

    let mut unrelated = github.clone();
    unrelated.source_id = None;
    unrelated.username = "unrelated-owner".into();
    config.region = "global".into();
    assert!(!official_regional_mirror_target(&config, &unrelated));
    config.region = "cn".into();
    for (tag, count) in [("3.10.2", 1), ("4.0.0", 3), ("4.2.0", 3)] {
        let pins = regional_mirror_digests(&gitee, tag).unwrap().unwrap();
        assert_eq!(pins.len(), count, "{tag}");
    }
    assert!(regional_mirror_digests(&github, "4.2.0").unwrap().is_none());
    let mut legacy = gitee.clone();
    legacy.release_asset_digests.clear();
    let pins = regional_mirror_digests(&legacy, "4.2.0").unwrap().unwrap();
    assert_eq!(pins.len(), 3);
    let mut tampered = gitee.clone();
    tampered
        .release_asset_digests
        .insert("4.2.0".into(), pins.clone());
    *tampered
        .release_asset_digests
        .get_mut("4.2.0")
        .unwrap()
        .values_mut()
        .next()
        .unwrap() = "0".repeat(64);
    assert!(regional_mirror_digests(&tampered, "4.2.0").is_err());

    // Both legacy flat entries and new groups work. No guessing between
    // independent declarations, even with a matching source and primary GUID.
    let mut paired = config.clone();
    for repo in &mut paired.repositories {
        if repo.plugin_guid == GUID {
            repo.repository_group = Some("fixture-pair".into());
        }
    }
    let target = unique_mod_repository_by_id(&paired, &gitee.id)
        .unwrap()
        .clone();
    assert!(regional_mirror_binding(&paired, &target, &github_binding));
    let mut duplicate = github.clone();
    duplicate.id = "duplicate".into();
    paired.repositories.push(duplicate);
    assert!(!regional_mirror_binding(&paired, &target, &github_binding));
    paired.repositories.pop();
    for group in [None, Some("different".into())] {
        paired
            .repositories
            .iter_mut()
            .find(|repo| repo.id == github.id)
            .unwrap()
            .repository_group = group;
        assert!(!regional_mirror_binding(&paired, &target, &github_binding));
    }
    for repo in &mut paired.repositories {
        repo.repository_group = None;
    }
    legacy.repository_group = None;
    assert!(regional_mirror_binding(&paired, &legacy, &github_binding));

    config.replacement_sources.clear();
    assert!(!official_regional_mirror_target(&config, &gitee));
    assert!(!regional_mirror_binding(&config, &gitee, &github_binding));
}
