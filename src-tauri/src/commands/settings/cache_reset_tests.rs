use super::*;
use crate::config::ConfigService;
use std::fs;

#[test]
fn cache_reset_preserves_all_compression_materials_and_resets_release_completeness() {
    let temporary = tempfile::tempdir().unwrap();
    let state = AppState::with_config(ConfigService::for_test(temporary.path().join("data")));
    let mut config = crate::config::default_config();
    let mut repository = crate::community::repository_from_coordinates(
        &crate::models::Provider::Github,
        "Fixture",
        "cache-reset",
        "",
        "",
    )
    .unwrap();
    repository.cached_releases_complete = true;
    repository.releases_cached_at = Some(123);
    repository.etag = Some("fixture-etag".into());
    repository.last_error = Some("fixture error".into());
    config.repositories = vec![repository];
    config.ui_zoom = 1.5;
    state.config.save(&config).unwrap();
    let cache = state.config.cache_dir();
    let work = cache.join("level-compression/in-flight");
    fs::create_dir_all(&work).unwrap();
    for name in ["original-bundle", "converted-bundle", "source.txt"] {
        fs::write(work.join(name), name.as_bytes()).unwrap();
    }
    fs::create_dir_all(cache.join("ordinary/nested")).unwrap();
    fs::write(cache.join("ordinary/nested/stale"), b"stale").unwrap();
    fs::write(cache.join("stale-download"), b"stale").unwrap();
    let release_assets = cache.join("release-assets");
    let release_version = release_assets.join("repository/version");
    fs::create_dir_all(&release_version).unwrap();
    fs::write(release_version.join("Download.asset"), b"cached release").unwrap();

    assert!(reset_ui_in(&state).unwrap().ok);

    for name in ["original-bundle", "converted-bundle", "source.txt"] {
        assert_eq!(fs::read(work.join(name)).unwrap(), name.as_bytes());
    }
    assert!(!cache.join("ordinary").exists());
    assert!(!cache.join("stale-download").exists());
    assert!(!release_assets.exists());
    let config = state.config.load_or_default();
    assert_eq!(config.ui_zoom, crate::config::default_ui_zoom());
    let repository = &config.repositories[0];
    assert!(repository.cached_releases.is_empty());
    assert!(!repository.cached_releases_complete);
    assert!(repository.releases_cached_at.is_none());
    assert!(repository.etag.is_none());
    assert!(repository.last_error.is_none());
}

#[test]
fn cache_reset_continues_after_a_known_automatic_recovery_failure() {
    use crate::mod_changes::transaction::{
        self, FileChange, Fingerprint, Mutation, RootKind, StagedFile, TransactionPath,
        TransactionRoots,
    };

    let temporary = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temporary.path()).unwrap();
    let data = root.join("data");
    let game = root.join("game");
    let target = game.join("BepInEx/plugins/fixture.dll");
    fs::create_dir_all(game.join("BepInEx/core")).unwrap();
    fs::create_dir_all(game.join("BepInEx/plugins")).unwrap();
    fs::write(game.join("BepInEx/core/BepInEx.dll"), b"loader").unwrap();
    fs::write(&target, b"installed").unwrap();
    let state = AppState::with_config(ConfigService::for_test(data.clone()));
    let mut config = crate::config::default_config();
    config.game.path = game.to_string_lossy().into_owned();
    config.ui_zoom = 1.5;
    state.config.save(&config).unwrap();
    let cache = state.config.cache_dir();
    fs::create_dir_all(&cache).unwrap();
    let cached = cache.join("pending-data.download");
    fs::write(&cached, b"pending data").unwrap();
    let source = data.join("replacement.dll");
    fs::write(&source, b"replacement").unwrap();
    let transaction_root = state.config.mod_change_transactions_dir();
    let pending = transaction::prepare(
        &transaction_root,
        &TransactionRoots {
            game_root: game,
            data_root: data,
        },
        vec![Mutation::File(FileChange {
            target: TransactionPath {
                root: RootKind::Game,
                relative: "BepInEx/plugins/fixture.dll".into(),
            },
            source: Some(StagedFile::capture(source).unwrap()),
            expected: Fingerprint::capture(&target).unwrap(),
            require_single_link: false,
        })],
    )
    .unwrap();
    drop(pending);
    let directory = fs::read_dir(&transaction_root)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let journal_path = directory.join("journal.json");
    let mut journal: serde_json::Value =
        serde_json::from_slice(&fs::read(&journal_path).unwrap()).unwrap();
    journal["state"] = "applying".into();
    journal["records"][0]["phase"] = "applied".into();
    fs::write(&journal_path, serde_json::to_vec(&journal).unwrap()).unwrap();
    fs::write(&target, b"external edit").unwrap();

    assert!(reset_ui_in(&state).unwrap().ok);

    assert!(!cached.exists());
    assert_eq!(fs::read(&target).unwrap(), b"external edit");
    assert_eq!(
        state.config.load().unwrap().ui_zoom,
        crate::config::default_ui_zoom()
    );
    assert!(journal_path.exists());
    assert!(directory.join("before/0").is_file());
    assert!(directory.join("after/0").is_file());
}

#[cfg(windows)]
#[test]
fn cache_reset_does_not_follow_a_junction_to_compression_recovery() {
    let temporary = tempfile::tempdir().unwrap();
    let cache = temporary.path().join("cache");
    let work = cache.join("level-compression").join("recovery");
    fs::create_dir_all(&work).unwrap();
    let backup = work.join("original-bundle");
    fs::write(&backup, b"only recovery copy").unwrap();
    let alias = cache.join("cache-alias");
    let result = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&alias)
        .arg(&work)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );

    clear_resettable_cache(&cache).unwrap();

    assert_eq!(fs::read(&backup).unwrap(), b"only recovery copy");
    fs::remove_dir(alias).unwrap();
}
