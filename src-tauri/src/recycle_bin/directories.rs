//! Directory callers share the same file journal and manifest transaction.
use super::{
    errors::io_error,
    file_io::write_atomic,
    manifests::original_manifest,
    paths::{checked_path, file_key, normalize_relative, record_directory},
    records::{RecordState, RecycleRecord, StagedFile, load_record, save_record},
};
#[cfg(test)]
use super::{
    manifests::{all_active_manifests, read_active_manifest},
    paths::is_link,
    records::RelatedManifest,
    staging::stage_with_related_manifests,
};
#[cfg(test)]
use crate::models::ModRecycleEntry;
use crate::{
    archive::InstallManifest,
    level_sets::{RegisteredLevelSetPlugin, map_resources::MapResource},
    mod_changes::transaction::{
        Fingerprint, StagedFile as TransactionFile, copy_verified, stage_tree_with_fingerprints,
    },
};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

#[cfg(test)]
fn directory_files(game: &Path, relative: &str) -> Result<Vec<String>, String> {
    let directory = checked_path(game, relative)?;
    if !directory.is_dir() {
        return Err("mods.fileMissing".into());
    }
    let mut files = vec![];
    for entry in walkdir::WalkDir::new(&directory).follow_links(false) {
        let entry = entry.map_err(io_error)?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(io_error)?;
        if is_link(&metadata) || (!metadata.is_file() && !metadata.is_dir()) {
            return Err("recycle.unsafePath".into());
        }
        if metadata.is_file() {
            let name = entry
                .path()
                .strip_prefix(game)
                .map_err(|_| "archive.pathEscape")?
                .to_string_lossy()
                .replace('\\', "/");
            checked_path(game, &name)?;
            files.push(name);
        }
    }
    files.sort();
    Ok(files)
}

pub(crate) fn stage_directory_snapshot(
    private: &Path,
    game: &Path,
    relative: &str,
    name: String,
    expected: &Fingerprint,
    extra: &[TransactionFile],
    map_resources: &[MapResource],
    plugins: &[RegisteredLevelSetPlugin],
) -> Result<(String, PathBuf), String> {
    let id = uuid::Uuid::new_v4().to_string();
    let record_dir = record_directory(private, &id)?;
    let payload = record_dir.join("files");
    let source = checked_path(game, relative)?;
    let target = checked_path(&payload, relative)?;
    fs::create_dir(&record_dir).map_err(io_error)?;
    fs::create_dir_all(target.parent().ok_or("recycle.unsafePath")?).map_err(io_error)?;
    let mut files = Vec::new();
    stage_tree_with_fingerprints(&source, &target, expected, &mut |path, fingerprint| {
        let Fingerprint::File { size, sha256, .. } = fingerprint else {
            return Err(super::errors::INVALID_RECORD.into());
        };
        let relative = path
            .strip_prefix(&payload)
            .map_err(|_| "archive.pathEscape")?
            .to_string_lossy()
            .replace('\\', "/");
        checked_path(&payload, &relative)?;
        files.push(StagedFile {
            relative,
            size: *size,
            sha256: sha256.clone(),
        });
        Ok(())
    })?;
    files.sort_by(|left, right| left.relative.cmp(&right.relative));
    append_snapshot_files(&payload, game, Some(relative), &mut files, extra)?;
    finish_snapshot(
        id,
        record_dir,
        game,
        name,
        files,
        Snapshot::Map(map_resources, plugins),
    )
}

pub(crate) fn stage_file_snapshot(
    private: &Path,
    game: &Path,
    name: String,
    extra: &[TransactionFile],
    manifest: Option<&InstallManifest>,
) -> Result<(String, PathBuf), String> {
    let id = uuid::Uuid::new_v4().to_string();
    let record_dir = record_directory(private, &id)?;
    fs::create_dir(&record_dir).map_err(io_error)?;
    let mut files = Vec::new();
    append_snapshot_files(&record_dir.join("files"), game, None, &mut files, extra)?;
    let manifest = manifest.filter(|manifest| {
        super::paths::valid_package_id(&manifest.repository_id)
            && manifest
                .files
                .iter()
                .all(|path| normalize_relative(path).is_ok())
    });
    finish_snapshot(id, record_dir, game, name, files, Snapshot::Files(manifest))
}

fn append_snapshot_files(
    payload: &Path,
    game: &Path,
    tree: Option<&str>,
    files: &mut Vec<StagedFile>,
    extra: &[TransactionFile],
) -> Result<(), String> {
    let mut staged_paths: HashSet<_> = files.iter().map(|file| file_key(&file.relative)).collect();
    let map_prefix = tree.map(|relative| format!("{}/", file_key(relative)));
    for file in extra {
        let relative = file
            .path
            .strip_prefix(game)
            .ok()
            .and_then(Path::to_str)
            .ok_or(super::errors::UNSAFE_PATH)?
            .replace('\\', "/");
        let source = checked_path(game, &relative)?;
        let target = checked_path(payload, &relative)?;
        let key = file_key(&relative);
        if map_prefix
            .as_ref()
            .is_some_and(|prefix| key.starts_with(prefix))
            || !staged_paths.insert(key)
        {
            return Err(super::errors::INVALID_RECORD.into());
        }
        let Fingerprint::File { size, sha256, .. } = &file.fingerprint else {
            return Err(super::errors::INVALID_RECORD.into());
        };
        fs::create_dir_all(target.parent().ok_or(super::errors::UNSAFE_PATH)?).map_err(io_error)?;
        copy_verified(
            &source,
            &target,
            &file.fingerprint,
            super::errors::VERIFY_FILES,
            "modChanges.writeInstallFile",
            |_| Ok(()),
        )?;
        files.push(StagedFile {
            relative,
            size: *size,
            sha256: sha256.clone(),
        });
    }
    Ok(())
}

enum Snapshot<'a> {
    Map(&'a [MapResource], &'a [RegisteredLevelSetPlugin]),
    Files(Option<&'a InstallManifest>),
}

fn finish_snapshot(
    id: String,
    record_dir: PathBuf,
    game: &Path,
    name: String,
    files: Vec<StagedFile>,
    snapshot: Snapshot<'_>,
) -> Result<(String, PathBuf), String> {
    if files.is_empty() {
        return Err(super::errors::NO_FILES.into());
    }
    let mut record = RecycleRecord {
        id: id.clone(),
        name,
        name_i18n: Default::default(),
        deleted_at: chrono::Utc::now().to_rfc3339(),
        game_path: fs::canonicalize(game)
            .map_err(io_error)?
            .to_string_lossy()
            .into_owned(),
        package_id: None,
        release_tag: None,
        removed_manifest_files: Vec::new(),
        related_manifests: Vec::new(),
        map_resources: Vec::new(),
        map_plugins: Vec::new(),
        files,
        state: RecordState::Ready,
        legacy_archive: false,
    };
    match snapshot {
        Snapshot::Map(resources, plugins) => {
            record.map_resources = resources.to_vec();
            record.map_plugins = plugins.to_vec();
        }
        Snapshot::Files(Some(manifest)) => {
            let keys: HashSet<_> = record
                .files
                .iter()
                .map(|file| file_key(&file.relative))
                .collect();
            record.package_id = Some(manifest.repository_id.clone());
            record.release_tag = Some(manifest.release_tag.clone());
            record.name_i18n.clone_from(&manifest.package_name_i18n);
            record.removed_manifest_files = manifest
                .files
                .iter()
                .filter(|relative| keys.contains(&file_key(relative)))
                .map(|relative| normalize_relative(relative))
                .collect::<Result<_, _>>()?;
            let manifest_path = checked_path(&record_dir, "manifest.toml")?;
            let text = toml::to_string_pretty(manifest).map_err(io_error)?;
            write_atomic(&manifest_path, text.as_bytes())?;
        }
        Snapshot::Files(None) => {}
    }
    save_record(&record_dir, &record)?;
    let verified = load_record(&record_dir, &id)?;
    original_manifest(&record_dir, &verified)?;
    Ok((id, record_dir))
}

#[cfg(test)]
pub(crate) fn recycle_directories(
    root: &Path,
    manifests: &Path,
    game: &Path,
    directories: &[String],
    name: String,
) -> Result<ModRecycleEntry, String> {
    let files = directories
        .iter()
        .map(|directory| directory_files(game, directory))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    if files.is_empty() {
        return Err(super::errors::NO_FILES.into());
    }
    let actual = files
        .iter()
        .map(|file| file_key(file))
        .collect::<std::collections::HashSet<_>>();
    let mut related = vec![];
    for manifest in all_active_manifests(manifests)? {
        let removed = manifest
            .files
            .iter()
            .filter(|file| {
                actual.contains(&file_key(file))
                    && directories.iter().any(|directory| {
                        file.replace('\\', "/")
                            .to_lowercase()
                            .starts_with(&format!("{}/", directory.to_lowercase()))
                    })
            })
            .cloned()
            .collect::<Vec<_>>();
        if !removed.is_empty() {
            let (_, bytes) = read_active_manifest(manifests, &manifest.repository_id)?
                .ok_or("recycle.invalidRecord")?;
            related.push(RelatedManifest {
                package_id: manifest.repository_id,
                original: String::from_utf8(bytes).map_err(|_| "recycle.invalidRecord")?,
                removed_files: removed,
            });
        }
    }
    let result = stage_with_related_manifests(
        root,
        manifests,
        game,
        name,
        None,
        None,
        vec![],
        files,
        None,
        related,
        &mut || Ok(()),
    )?;
    for directory in directories {
        let Ok(directory) = checked_path(game, directory) else {
            continue;
        };
        for entry in walkdir::WalkDir::new(directory)
            .contents_first(true)
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            if entry.file_type().is_dir() {
                let _ = fs::remove_dir(entry.path());
            }
        }
    }
    Ok(result)
}
