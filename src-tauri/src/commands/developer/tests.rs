use super::*;

fn draft() -> DeveloperSource {
    DeveloperSource {
        id: String::new(),
        kind: "local".into(),
        name: "  Test  ".into(),
        url: "http://127.0.0.1/hhm.txt".into(),
        asset_base: "http://127.0.0.1/hhm/".into(),
        watch_directory: String::new(),
        enabled: true,
    }
}

#[test]
fn developer_sources_are_opt_in_and_stable_across_toggles() {
    let mut config = crate::config::default_config();
    assert!(!config.developer.enabled);
    assert!(change(&mut config, Some(draft()), None).is_err());
    config.developer.enabled = true;
    change(&mut config, Some(draft()), None).unwrap();
    let mut source = config.developer.sources[0].clone();
    assert!(source.id.starts_with("dev-local-"));
    assert_eq!(source.name, "Test");
    assert_eq!(
        change(&mut config, Some(draft()), None).unwrap_err(),
        "source.addressExists"
    );
    let map: MapRepositoryConfig = serde_json::from_value(serde_json::json!({
        "id":"test-map", "level_set_name":"hhm", "enabled":true,
        "source_id":source.id,"username":"test","repository":"test"
    }))
    .unwrap();
    config.map_repositories.push(map);
    assert!(
        !map_sources::available_maps(&config, &config.region)
            .iter()
            .any(|map| map.source_id.as_deref() == Some(&source.id))
    );
    config.developer.enabled = false;
    sync_sources(&mut config);
    assert!(
        !config
            .map_repositories
            .iter()
            .any(|map| map.source_id.as_deref() == Some(&source.id))
    );
    assert!(config.developer.active(&source.id).is_none());
    let text = toml::to_string(&config).unwrap();
    let mut config: AppConfig = toml::from_str(&text).unwrap();
    config.developer.enabled = true;
    assert_eq!(config.developer.active(&source.id), Some(&source));
    source.enabled = false;
    change(&mut config, Some(source.clone()), None).unwrap();
    assert!(config.developer.active(&source.id).is_none());
    change(&mut config, None, Some(source.id)).unwrap();
    assert!(config.developer.sources.is_empty());
}

#[test]
fn developer_watch_folder_is_optional_local_and_can_be_disabled_offline() {
    let mut config = crate::config::default_config();
    config.developer.enabled = true;
    let mut entry = draft();
    let old = toml::to_string(&entry).unwrap();
    assert!(!old.contains("watch_directory"));
    assert_eq!(toml::from_str::<DeveloperSource>(&old).unwrap(), entry);
    entry.watch_directory = "relative/path".into();
    assert_eq!(
        normalize(&config, entry.clone()).unwrap_err(),
        "source.invalidWatchDirectory"
    );
    let dir = tempfile::tempdir().unwrap();
    entry.watch_directory = dir.path().to_string_lossy().into_owned();
    change(&mut config, Some(entry), None).unwrap();
    let mut saved = config.developer.sources[0].clone();
    assert_eq!(saved.watch_directory, dir.path().to_string_lossy());
    drop(dir);
    saved.enabled = false;
    change(&mut config, Some(saved), None).unwrap();
}

#[test]
fn developer_commands_reject_unknown_ids_and_invalid_addresses() {
    let mut config = crate::config::default_config();
    config.developer.enabled = true;
    let mut spoof = draft();
    spoof.id = "official-map-index".into();
    assert!(change(&mut config, Some(spoof), None).is_err());
    let mut invalid = draft();
    invalid.url = "file:///hhm.txt".into();
    assert!(change(&mut config, Some(invalid), None).is_err());
    assert!(config.developer.sources.is_empty());
}

#[test]
fn local_download_stays_in_the_configured_directory() {
    use crate::download::planning::local_map_download;
    let base = "http://127.0.0.1:8080/hhm";
    let plan = local_map_download(base, "http://127.0.0.1:8080/hhm/hhm_v1.zip").unwrap();
    assert_eq!(plan.candidates.len(), 1);
    assert!(!plan.execution.race);
    for url in [
        "http://127.0.0.1:8081/hhm/a.zip",
        "http://127.0.0.1:8080/hhm/../a.zip",
        "http://127.0.0.1:8080/hhmx/a.zip",
    ] {
        assert!(local_map_download(base, url).is_err());
    }
}
