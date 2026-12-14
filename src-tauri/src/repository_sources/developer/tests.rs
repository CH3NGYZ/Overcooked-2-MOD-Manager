use super::*;
use crate::config::{
    ConfigService, default_config, source_repository_key, sync_developer_mod_sources,
};
use crate::repository_sources::{DEFAULT_INDEX_ID, SourceLocation, parse_document};

fn declaration() -> DeveloperSource {
    DeveloperSource {
        id: "dev-mod-test".into(),
        kind: "mod".into(),
        name: "Custom".into(),
        url: "https://example.org/mods.toml".into(),
        asset_base: String::new(),
        watch_directory: String::new(),
        enabled: true,
    }
}

fn enabled() -> AppConfig {
    let mut config = default_config();
    config.developer.enabled = true;
    config.developer.sources.push(declaration());
    sync_developer_mod_sources(&mut config);
    config
}

#[test]
fn rename_keeps_the_tree_but_disable_remove_and_change_url_purge_only_owned_data() {
    let mut config = enabled();
    let official = config.repository_sources[0].clone();
    let root = config.repository_sources[1].clone();
    let mut child = root.clone();
    child.id.push_str(".child");
    child.url = "https://example.org/child.toml".into();
    child.parent_id = Some(root.id.clone());
    config.repository_sources.push(child.clone());
    for id in [
        official.id.as_str(),
        root.id.as_str(),
        child.id.as_str(),
        "dev-mod-test.staged",
    ] {
        config
            .source_repository_ids
            .insert(source_repository_key(id, "repo"), id.into());
        config
            .staged_release_cache
            .insert(id.into(), Default::default());
    }
    config.repositories.push(
        serde_json::from_value(serde_json::json!({
            "id": "child-repo", "name": "Child", "provider": "github", "username": "example",
            "repository": "mod", "install_target": "BepInEx/plugins", "enabled": true,
            "builtin": false, "source_id": child.id
        }))
        .unwrap(),
    );
    config.developer.sources[0].name = "Renamed".into();
    assert!(sync(&mut config));
    assert!(!sync(&mut config));
    assert_eq!(config.repository_sources[1].nickname, "Renamed");
    assert_eq!(config.repositories.len(), 1);
    assert!(check_active(&config, &child).is_ok());
    for action in ["off", "disabled", "removed", "url"] {
        let mut snapshot = config.clone();
        match action {
            "off" => snapshot.developer.enabled = false,
            "disabled" => snapshot.developer.sources[0].enabled = false,
            "removed" => snapshot.developer.sources.clear(),
            _ => snapshot.developer.sources[0].url = "https://example.org/MODS.toml".into(),
        }
        assert!(check_active(&snapshot, &child).is_err());
        assert!(sync(&mut snapshot));
        assert!(snapshot.repositories.is_empty());
        assert_eq!(
            snapshot.repository_sources.len(),
            if action == "url" { 2 } else { 1 }
        );
        assert_eq!(snapshot.repository_sources[0], official);
        assert_eq!(snapshot.source_repository_ids.len(), 1);
        assert_eq!(snapshot.staged_release_cache.len(), 1);
        assert!(snapshot.staged_release_cache.contains_key(DEFAULT_INDEX_ID));
        if action == "off" {
            assert_eq!(snapshot.developer.sources, config.developer.sources);
            snapshot.developer.enabled = true;
            sync_developer_mod_sources(&mut snapshot);
            assert_eq!(snapshot.repository_sources[1].id, root.id);
        }
    }
}

#[test]
fn reserved_ids_and_unsafe_addresses_cannot_become_roots() {
    let mut config = enabled();
    let official = config.repository_sources[0].clone();
    for url in [
        "https://localhost/mods.toml",
        "https://127.0.0.1/mods.toml",
        "https://[::1]/mods.toml",
        "http://example.org/mods.toml",
        "https://user@example.org/mods.toml",
        "https://example.org/index.html",
        "https://example.org/mods.toml?key=x",
        "https://example.org/mods.toml#id",
        &official.url,
    ] {
        let mut source = declaration();
        source.url = url.into();
        assert!(validate(&source).is_err(), "{url}");
    }
    config.developer.sources[0].id = official.id.clone();
    sync_developer_mod_sources(&mut config);
    assert_eq!(config.repository_sources, [official]);
}

#[test]
fn child_ids_are_scoped_and_child_addresses_are_checked_after_resolution() {
    let source = declaration();
    let location = SourceLocation::parse(&source.url).unwrap();
    let text = format!(
        "[[mod_sources]]\nid={DEFAULT_INDEX_ID:?}\nnickname='Child'\nbuiltin=true\nurl='child.toml'"
    );
    let mut doc = parse_document(&text, &location, &Default::default()).unwrap();
    let mut second = doc.clone();
    prepare_document(&source.id, &mut doc).unwrap();
    prepare_document(&source.id, &mut second).unwrap();
    let child = &doc.repository_sources[0];
    assert_eq!(root_id(&child.id), source.id);
    assert_eq!(child.id, second.repository_sources[0].id);
    assert_eq!(child.builtin, Some(false));
    assert_eq!(child.url, "https://example.org/child.toml");
    second.repository_sources[0].url = "http://example.org/other.toml".into();
    assert!(prepare_document(&source.id, &mut second).is_err());
}

#[test]
fn reject_bundled_and_live_duplicates_preserve_channels_and_prioritize_late_official_entry() {
    let mut config = enabled();
    let root = declaration();
    let bundled = super::super::bundled_repository_configs().pop().unwrap();
    let mut custom = bundled.clone();
    custom.username = "developer-test-owner".into();
    custom.channel = crate::models::Channel::Stable;
    let mut duplicate = custom.clone();
    duplicate.username.make_ascii_uppercase();
    let mut beta = custom.clone();
    beta.channel = crate::models::Channel::Beta;
    let mut repos = vec![bundled, custom.clone(), duplicate, beta];
    filter_repositories(&config, &root.id, &mut repos);
    assert_eq!(repos.len(), 2);
    config.repositories.push(
        serde_json::from_value(serde_json::json!({
            "id": "live", "name": "Live", "provider": custom.provider, "username": custom.username,
            "repository": custom.repository, "install_target": "BepInEx/plugins", "enabled": true,
            "builtin": false, "source_id": root.id
        }))
        .unwrap(),
    );
    filter_repositories(&config, "dev-mod-second", &mut repos);
    assert!(repos.is_empty());
    yield_to_existing_sources(&mut config, &[custom]);
    assert!(config.repositories.is_empty());
}

#[test]
fn regular_import_does_not_restore_developer_data_outside_the_declaration() {
    let config = enabled();
    let mut item = super::super::bundled_repository_configs().pop().unwrap();
    item.source_id = Some(declaration().id);
    let mut bundle = crate::models::ModRepositoryBundle {
        format: "oc2-mod-repository-bundle".into(),
        schema_version: 1,
        exported_at: String::new(),
        repositories: vec![item],
        repository_sources: config.repository_sources,
    };
    exclude_managed_imports(&mut bundle);
    assert_eq!(bundle.repository_sources.len(), 1);
    assert_eq!(bundle.repository_sources[0].id, DEFAULT_INDEX_ID);
    assert!(bundle.repositories.is_empty());
}

#[tokio::test]
async fn disabled_probe_and_refresh_refuse_even_stale_cached_roots() {
    let temp = tempfile::tempdir().unwrap();
    let state =
        crate::app_state::AppState::with_config(ConfigService::for_test(temp.path().into()));
    let mut config = enabled();
    config.developer.enabled = false;
    state.config.save(&config).unwrap();
    let file = state.config.config_path();
    let before = std::fs::read(&file).unwrap();
    let source = declaration();
    assert_eq!(
        super::probe(&state, &source).await.unwrap_err(),
        "source.sourceMissing"
    );
    assert!(
        super::super::apply::import_repository_source_into_config(
            &state, source.id, source.url, false, false
        )
        .await
        .is_err()
    );
    assert_eq!(std::fs::read(&file).unwrap(), before);

    config.developer.enabled = true;
    config.developer.sources[0].enabled = false;
    state.config.save(&config).unwrap();
    let before = std::fs::read(&file).unwrap();
    assert_eq!(
        super::probe(&state, &declaration()).await.unwrap_err(),
        "source.sourceMissing"
    );
    assert_eq!(std::fs::read(file).unwrap(), before);
}
