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
async fn official_refresh_projects_one_wloader_per_region_and_keeps_the_historical_github_id() {
    #[derive(Deserialize)]
    struct LegacyDocument {
        repositories: Vec<ModRepositoryExport>,
    }

    let old = toml::from_str::<LegacyDocument>(TEXT)
        .unwrap()
        .repositories
        .into_iter()
        .filter(|repo| repo.plugin_guid == GUID)
        .collect::<Vec<_>>();
    let [old] = old.as_slice() else {
        panic!("old parsers must see only the GitHub entry");
    };
    assert_eq!(old.region.as_deref(), Some(""));
    assert_eq!(old.provider, Provider::Github);

    let temp = tempfile::tempdir().unwrap();
    let state = AppState::with_config(ConfigService::for_test(temp.path().join("data")));
    state.config.select_data_provider(DataProvider::Builtin);
    refresh(&state, DEFAULT_INDEX_ID).await;
    let mut config = state.config.load().unwrap();
    let bundle = ModRepositoryBundle {
        format: "oc2modmanager-repositories".into(),
        schema_version: 1,
        exported_at: String::new(),
        repositories: vec![old.clone()],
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
    let pins = regional_mirror_digests(&gitee, "4.2.0").unwrap().unwrap();
    assert_eq!(pins.len(), 3);
    assert!(regional_mirror_digests(&github, "4.2.0").unwrap().is_none());

    config.replacement_sources.clear();
    assert!(!official_regional_mirror_target(&config, &gitee));
    assert!(!regional_mirror_binding(&config, &gitee, &github_binding));
}

#[test]
fn source_parser_rejects_mirrors_with_an_unrecognized_region_or_invalid_digest() {
    let location = SourceLocation::parse(WLOADER_SOURCE).unwrap();
    for incorrect in [
        TEXT.replacen(
            "mirror_primary_region = \"global\"",
            "mirror_primary_region = \"unknown\"",
            1,
        ),
        TEXT.replacen("region = \"cn\"", "region = \"global\"", 1),
        TEXT.replacen(
            "01bbb2afc6bf03c792a26b7739b7ea7da229d33e006ee3b37cdf2d4eba4c34de",
            "incorrect",
            1,
        ),
    ] {
        assert!(
            crate::repository_sources::parse_document(&incorrect, &location, &Default::default())
                .is_err()
        );
    }
}
