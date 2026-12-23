use crate::{
    app_state::AppState,
    level_sets,
    models::{AppConfig, ModDownloadMode, ModRepositoryConfig, ReleaseInfo, ReplacedModRepository},
    releases::repository_cache_key,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    io::ErrorKind,
    path::Path,
    sync::OnceLock,
};

pub(crate) fn replan_scope(
    state: &AppState,
    root: &Path,
    config: &AppConfig,
) -> Result<String, String> {
    static KEY: OnceLock<uuid::Uuid> = OnceLock::new();
    let selection = state.config.data_selection();
    if selection.0 != config.data_provider {
        return Err("modChanges.targetChanged".into());
    }
    let mut hash = Sha256::new();
    hash.update(KEY.get_or_init(uuid::Uuid::new_v4).as_bytes());
    hash.update(selection.1.to_le_bytes());
    for path in [root, state.config.config_path().as_path()] {
        let bytes = path.as_os_str().as_encoded_bytes();
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    let mut settings = config.clone();
    for repository in &mut settings.repositories {
        repository.etag = None;
        repository.cached_releases.clear();
        repository.cached_releases_complete = false;
        repository.release_prerelease_metadata.clear();
        repository.releases_cached_at = None;
        repository.releases_cache_expires_at = None;
        repository.last_error = None;
    }
    for repository in &mut settings.map_repositories {
        repository.cached_releases.clear();
        repository.cached_level_names.clear();
        repository.releases_cached_at = None;
        repository.releases_cache_expires_at = None;
        repository.last_error = None;
    }
    settings.staged_release_cache.clear();
    hash.update(settings_bytes(&settings)?);
    Ok(format!("{:x}", hash.finalize()))
}

fn settings_bytes(config: &AppConfig) -> Result<Vec<u8>, String> {
    let replacements: Vec<(&str, &[ReplacedModRepository])> = config
        .repositories
        .iter()
        .filter(|repo| repo.replaces_revision.is_some() && !repo.replaces.is_empty())
        .map(|repo| (repo.id.as_str(), repo.replaces.as_slice()))
        .collect();
    serde_json::to_vec(&(config, replacements)).map_err(|_| "modChanges.targetChanged".into())
}

pub(crate) fn revision(
    state: &AppState,
    root: &Path,
    config: &AppConfig,
) -> Result<String, String> {
    let scope = replan_scope(state, root, config)?;
    revision_for_disk(config, disk_revision(state, root, &scope)?)
}

fn release_key(repository: &ModRepositoryConfig) -> String {
    repository_cache_key(
        repository.provider.clone(),
        &repository.username,
        &repository.repository,
    )
}

fn strip_download_counts(releases: &mut [ReleaseInfo]) {
    for asset in releases.iter_mut().flat_map(|release| &mut release.assets) {
        asset.download_count = None;
    }
}

pub(in crate::mod_changes) fn same_release_snapshot(
    before: &ReleaseInfo,
    after: &ReleaseInfo,
) -> Result<bool, String> {
    fn snapshot(release: &ReleaseInfo) -> Result<Vec<u8>, String> {
        let mut release = release.clone();
        strip_download_counts(std::slice::from_mut(&mut release));
        serde_json::to_vec(&release).map_err(|_| "modChanges.targetChanged".into())
    }
    Ok(snapshot(before)? == snapshot(after)?)
}

/// Keep cache availability and the ordering used to select exact prerelease
/// evidence across snapshots of one repository, not the wall-clock values.
fn normalize_cache_metadata(config: &mut AppConfig) {
    let mut clocks = HashMap::<String, BTreeSet<i64>>::new();
    for repository in &config.repositories {
        if repository.download_mode == ModDownloadMode::Release
            && let Some(time) = repository.releases_cached_at
        {
            clocks
                .entry(release_key(repository))
                .or_default()
                .insert(time);
        }
    }
    for snapshot in config.staged_release_cache.values() {
        if let (Some(key), Some(time)) = (&snapshot.repository_key, snapshot.cached_at) {
            clocks.entry(key.clone()).or_default().insert(time);
        }
    }
    let rank = |key: &str, time| {
        clocks
            .get(key)
            .map_or(0, |times| times.range(..time).count() as i64)
    };
    for repository in &mut config.repositories {
        let key = release_key(repository);
        repository.releases_cached_at = repository.releases_cached_at.map(|time| rank(&key, time));
        repository.etag = None;
        repository.last_error.iter_mut().for_each(String::clear);
        strip_download_counts(&mut repository.cached_releases);
    }
    for repository in &mut config.map_repositories {
        repository.releases_cached_at = repository.releases_cached_at.map(|_| 0);
        repository.last_error.iter_mut().for_each(String::clear);
        strip_download_counts(&mut repository.cached_releases);
    }
    for snapshot in config.staged_release_cache.values_mut() {
        snapshot.cached_at = snapshot.cached_at.map(|time| {
            snapshot
                .repository_key
                .as_deref()
                .map_or(0, |key| rank(key, time))
        });
        snapshot.last_error.iter_mut().for_each(String::clear);
        strip_download_counts(&mut snapshot.releases);
    }
}

pub(in crate::mod_changes) fn revision_for_disk(
    config: &AppConfig,
    disk: u64,
) -> Result<String, String> {
    let mut config = config.clone();
    normalize_cache_metadata(&mut config);
    let mut hash = DefaultHasher::new();
    disk.hash(&mut hash);
    settings_bytes(&config)?.hash(&mut hash);
    Ok(format!("{:016x}", hash.finish()))
}

pub(in crate::mod_changes) fn disk_revision(
    state: &AppState,
    root: &Path,
    scope: &str,
) -> Result<u64, String> {
    let mut hash = DefaultHasher::new();
    scope.hash(&mut hash);
    let plugins = root.join("BepInEx/plugins");
    for directory in [
        plugins.clone(),
        level_sets::disabled_root(root),
        state.config.manifests_dir(),
    ] {
        if !directory.exists() {
            continue;
        }
        let mut entries = Vec::new();
        for entry in walkdir::WalkDir::new(&directory).follow_links(false) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error)
                    if error
                        .io_error()
                        .is_some_and(|err| err.kind() == ErrorKind::NotFound)
                        && error
                            .path()
                            .is_some_and(|path| is_rotating_log(wloader_path(&plugins, path))) =>
                {
                    continue;
                }
                Err(error) => return Err(error.to_string()),
            };
            let runtime_path = wloader_path(&plugins, entry.path());
            // Windows directory enumeration may retain the parent's timestamp
            // from before its newest child was closed. Read current metadata by
            // path rather than hashing WalkDir's cached enumeration metadata.
            let meta = match std::fs::symlink_metadata(entry.path()) {
                Ok(meta) => meta,
                Err(error)
                    if error.kind() == ErrorKind::NotFound && is_rotating_log(runtime_path) =>
                {
                    continue;
                }
                Err(error) => return Err(error.to_string()),
            };
            if meta.file_type().is_symlink() {
                return Err("archive.pathEscape".into());
            }
            match runtime_path {
                Some(WLoaderPath::LogFile) if meta.is_file() => continue,
                Some(WLoaderPath::LogDirectory) if meta.is_dir() => continue,
                // Creating the log directory changes the plugin folder's timestamp.
                // Its path and type still identify the installed directory.
                Some(WLoaderPath::PluginDirectory) if meta.is_dir() => {
                    entries.push((entry.path().to_path_buf(), true, 0, None));
                }
                _ => entries.push((
                    entry.path().to_path_buf(),
                    meta.is_dir(),
                    meta.len(),
                    meta.modified().ok(),
                )),
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries.hash(&mut hash);
    }
    Ok(hash.finish())
}

#[derive(Clone, Copy)]
enum WLoaderPath {
    PluginDirectory,
    LogDirectory,
    LogFile,
}

fn is_rotating_log(path: Option<WLoaderPath>) -> bool {
    matches!(path, Some(WLoaderPath::LogDirectory | WLoaderPath::LogFile))
}

// WLoader rotates these logs in the plugins tree while the game is running.
// Keep scanning their directories for DLLs, unrelated files, and links.
fn wloader_path(plugins: &Path, path: &Path) -> Option<WLoaderPath> {
    let mut components = path.strip_prefix(plugins).ok()?.iter();
    let plugin = components.next()?.to_str()?;
    if !plugin.eq_ignore_ascii_case("OC2DIYLevelRuntimeWLoader") {
        return None;
    }
    let Some(logs) = components.next() else {
        return Some(WLoaderPath::PluginDirectory);
    };
    if !logs.to_str()?.eq_ignore_ascii_case("logs") {
        return None;
    }
    let Some(batch) = components.next() else {
        return Some(WLoaderPath::LogDirectory);
    };
    let (date, time) = batch
        .to_str()?
        .strip_prefix("logs_info_")?
        .split_once('_')?;
    if date.len() != 8
        || time.len() != 6
        || !date.bytes().chain(time.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let Some(file) = components.next() else {
        return Some(WLoaderPath::LogDirectory);
    };
    let file = file.to_str()?;
    (components.next().is_none()
        && ["BepInExDebugLog.log", "player.log", "info.log"]
            .iter()
            .any(|name| file.eq_ignore_ascii_case(name)))
    .then_some(WLoaderPath::LogFile)
}
