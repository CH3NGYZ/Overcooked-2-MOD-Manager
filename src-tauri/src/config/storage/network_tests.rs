use super::*;

#[test]
fn old_config_gets_download_defaults_and_preserves_legacy_fields() {
    let root = tempfile::tempdir().unwrap();
    let mut value = toml::Value::try_from(default_config()).unwrap();
    let network = value.get_mut("network").unwrap().as_table_mut().unwrap();
    for field in ["api_timeout_seconds", "first_byte_timeout_seconds"] {
        network.remove(field);
    }
    network.insert("timeout_seconds".into(), 50.into());
    fs::write(
        root.path().join(CONFIG_FILE),
        toml::to_string(&value).unwrap(),
    )
    .unwrap();
    let service = ConfigService::open(root.path().into()).unwrap();
    let config = service.load().unwrap();
    assert_eq!(config.network.timeout_seconds, 50);
    assert_eq!(config.network.api_timeout_seconds, 10);
    assert_eq!(config.network.first_byte_timeout_seconds, 20);
}

#[test]
fn network_settings_survive_save_cache_public_projection_and_restart() {
    let root = tempfile::tempdir().unwrap();
    let service = ConfigService::open(root.path().into()).unwrap();
    let mut config = service.load().unwrap();
    let running_operation = config.network.clone();
    config.network.api_timeout_seconds = 5;
    config.network.first_byte_timeout_seconds = 30;
    config
        .network
        .apply_proxy_patch(None, Some("localhost:7890".into()))
        .unwrap();
    service.save(&config).unwrap();
    assert_eq!(service.load().unwrap().network, config.network);
    assert_eq!(service.network_snapshot(), config.network);
    assert_eq!(service.public_config(&config).network, config.network);
    let disk: AppConfig =
        toml::from_str(&fs::read_to_string(service.config_path()).unwrap()).unwrap();
    assert_eq!(disk.network, config.network);
    let restarted = ConfigService::open(root.path().into()).unwrap();
    assert_eq!(restarted.load().unwrap().network, config.network);
    assert_eq!(running_operation.api_timeout().as_secs(), 10);
    assert_eq!(running_operation.first_byte_timeout().as_secs(), 20);
}

#[test]
fn retired_preview_setting_is_ignored_without_losing_ordinary_settings() {
    const RETIRED: &str = "diychef_preview_concurrency";
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(CONFIG_FILE);
    let mut config = default_config();
    config.mod_metadata_concurrency = 2;
    config.map_info_concurrency = 3;
    config.map_compression_concurrency = 4;
    config.recycle_deleted_mods = false;
    config.network.api_timeout_seconds = 17;
    let mut old = toml::Value::try_from(config).unwrap();
    old.as_table_mut().unwrap().insert(RETIRED.into(), 7.into());
    fs::write(&path, toml::to_string(&old).unwrap()).unwrap();

    let service = ConfigService::open(root.path().into()).unwrap();
    let mut loaded = service.load().unwrap();
    assert_eq!(loaded.mod_metadata_concurrency, 2);
    assert_eq!(loaded.map_info_concurrency, 3);
    assert_eq!(loaded.map_compression_concurrency, 4);
    assert!(!loaded.recycle_deleted_mods);
    assert_eq!(loaded.network.api_timeout_seconds, 17);
    loaded.map_info_concurrency = 5;
    service.save(&loaded).unwrap();
    let saved: toml::Value = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(saved.get(RETIRED).is_none());

    drop(service);
    let restarted = ConfigService::open(root.path().into()).unwrap();
    let config = restarted.load().unwrap();
    assert_eq!(config.mod_metadata_concurrency, 2);
    assert_eq!(config.map_info_concurrency, 5);
    assert_eq!(config.map_compression_concurrency, 4);
    assert!(!config.recycle_deleted_mods);
    assert_eq!(config.network, loaded.network);
    let public = serde_json::to_value(restarted.public_config(&config)).unwrap();
    assert!(public.get(RETIRED).is_none());
    assert_eq!(public["map_info_concurrency"], 5);
    assert!(
        !restarted
            .export_bundle(&config, None)
            .unwrap()
            .contains(RETIRED)
    );
}

#[test]
fn invalid_download_settings_are_normalized_and_written_back_once() {
    let root = tempfile::tempdir().unwrap();
    let mut config = default_config();
    config.network.api_timeout_seconds = 31;
    config.network.first_byte_timeout_seconds = 0;
    fs::write(
        root.path().join(CONFIG_FILE),
        toml::to_string(&config).unwrap(),
    )
    .unwrap();
    let service = ConfigService::open(root.path().into()).unwrap();
    let network = service.load().unwrap().network;
    assert_eq!(network.api_timeout_seconds, 30);
    assert_eq!(network.first_byte_timeout_seconds, 5);
    let saved = fs::read(service.config_path()).unwrap();
    let restarted = ConfigService::open(root.path().into()).unwrap();
    assert_eq!(restarted.load().unwrap().network, network);
    assert_eq!(fs::read(service.config_path()).unwrap(), saved);
}

#[test]
fn unsafe_legacy_proxy_is_neither_projected_nor_retained_on_disk() {
    for enabled in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(CONFIG_FILE);
        let mut config = default_config();
        config.network.proxy_enabled = enabled;
        const SECRET: &str = "synthetic-pass";
        config.network.proxy_url = format!("http://fixture:{SECRET}@localhost:7890");
        fs::write(&path, toml::to_string(&config).unwrap()).unwrap();

        let service = ConfigService::open(root.path().into()).unwrap();
        // Projection also protects callers holding a stale, unsanitized snapshot.
        for network in [
            service.load().unwrap().network,
            service.public_config(&config).network,
        ] {
            assert!(!network.proxy_enabled);
            assert!(network.proxy_url.is_empty());
        }
        assert!(!fs::read_to_string(path).unwrap().contains(SECRET));
    }
}
