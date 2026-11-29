use super::{
    errors::{VERIFY_FILES, WRITE_RESTORED_FILE, io_error},
    file_io::matches_fingerprint,
    paths::{checked_path_for, is_link, manifest_path, validate_absolute_path_for},
    payload::validate_payload,
    records::{RecordState, RecycleRecord, load_record},
};
use crate::{
    archive::InstallManifest,
    asset_bundle::LevelSetMetadata,
    file_check,
    file_metadata::FileIdentity,
    level_sets::{disabled_root, locate_info_file, read_info_metadata, same_level_set},
    mod_changes::transaction::{
        self, FileChange, Fingerprint, Mutation, RootKind, StagedFile, StagedTree, TransactionPath,
        TransactionRoots, TreeChange,
    },
};
use std::{collections::BTreeSet, fs, path::Path};
use walkdir::WalkDir;

fn data_path(root: &Path, path: &Path) -> Result<TransactionPath, String> {
    let relative = path.strip_prefix(root).map_err(|_| "recycle.unsafePath")?;
    let relative = relative
        .to_str()
        .ok_or("recycle.unsafePath")?
        .replace('\\', "/");
    transaction::validate_relative(&relative)?;
    Ok(TransactionPath {
        root: RootKind::Data,
        relative,
    })
}

fn map_info(path: &Path, stage: &str) -> Result<Option<LevelSetMetadata>, String> {
    let Some(info) = locate_info_file(path) else {
        return Ok(None);
    };
    validate_absolute_path_for(&info, Some(stage))?;
    Ok(read_info_metadata(&info).ok())
}

fn check_map_container(container: &Path, restored: &[LevelSetMetadata]) -> Result<(), String> {
    let stage = WRITE_RESTORED_FILE;
    let read = |error| file_check::report_io(stage, container, error, file_check::READ);
    validate_absolute_path_for(container, Some(stage))?;
    let entries = match fs::read_dir(container) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(read(error)),
    };
    for entry in entries {
        let entry = entry.map_err(read)?;
        let metadata = entry.metadata().map_err(read)?;
        if metadata.is_dir() && !is_link(&metadata) {
            let path = entry.path();
            if map_info(&path, stage)?
                .is_some_and(|installed| restored.iter().any(|old| same_level_set(old, &installed)))
            {
                return Err(file_check::report(stage, &path, file_check::EXISTS));
            }
        }
    }
    Ok(())
}

fn check_duplicate_maps(game: &Path, restored: &[LevelSetMetadata]) -> Result<(), String> {
    if restored.is_empty() {
        return Ok(());
    }
    let stage = WRITE_RESTORED_FILE;
    check_map_container(&disabled_root(game), restored)?;
    let plugins = game.join(crate::mods::file_state::PLUGINS_DIR);
    validate_absolute_path_for(&plugins, Some(stage))?;
    if !plugins
        .try_exists()
        .map_err(|error| file_check::report_io(stage, &plugins, error, file_check::READ))?
    {
        return Ok(());
    }
    let is_levels = |path: &Path| {
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("levels"))
    };
    for entry in WalkDir::new(&plugins)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry.file_type().is_dir() && !entry.path().parent().is_some_and(is_levels)
        })
    {
        let entry = entry.map_err(|error| {
            let path = error.path().unwrap_or(&plugins);
            file_check::report(stage, path, file_check::READ)
        })?;
        if is_levels(entry.path()) {
            check_map_container(entry.path(), restored)?;
        }
    }
    Ok(())
}

pub(super) fn restore_complete(
    record: &RecycleRecord,
    directory: &Path,
    payload: &Path,
    game: &Path,
    manifests_dir: &Path,
    plans: &[(InstallManifest, Option<Vec<u8>>)],
) -> Result<bool, String> {
    if record.package_id.is_some() || record.state != RecordState::Ready || record.files.is_empty()
    {
        return Ok(false);
    }
    let mut map_roots = BTreeSet::new();
    for file in &record.files {
        let Some(root) = Path::new(&file.relative)
            .ancestors()
            .skip(1)
            .filter(|path| transaction::is_map_tree_path(path))
            .last()
        else {
            return Ok(false);
        };
        map_roots.insert(root);
    }
    let data_dir = directory
        .parent()
        .and_then(Path::parent)
        .ok_or("recycle.unsafePath")?;
    let roots = TransactionRoots {
        game_root: game.to_path_buf(),
        data_root: data_dir.to_path_buf(),
    };
    let record_expected = Fingerprint::capture(directory)?;
    let original_record = serde_json::to_vec(record).map_err(io_error)?;
    let verify_source = || {
        if Fingerprint::capture(directory)? != record_expected
            || serde_json::to_vec(&load_record(directory, &record.id)?).map_err(io_error)?
                != original_record
        {
            return Err(file_check::report(
                VERIFY_FILES,
                directory,
                file_check::CONTENT,
            ));
        }
        Ok(())
    };
    validate_payload(payload, record)?;
    let mut mutations = Vec::new();
    let mut restored = Vec::new();
    for map_root in map_roots {
        let relative = map_root
            .to_str()
            .ok_or("recycle.unsafePath")?
            .replace('\\', "/");
        let path = checked_path_for(game, &relative, Some(WRITE_RESTORED_FILE))?;
        if Fingerprint::capture(&path)? != Fingerprint::Missing {
            return Err(file_check::report(
                WRITE_RESTORED_FILE,
                &path,
                file_check::EXISTS,
            ));
        }
        let source = checked_path_for(payload, &relative, Some(VERIFY_FILES))?;
        if let Some(info) = map_info(&source, VERIFY_FILES)? {
            restored.push(info);
        }
        mutations.push(Mutation::Tree(TreeChange {
            target: TransactionPath {
                root: RootKind::Game,
                relative,
            },
            source: Some(StagedTree::capture(source)?),
            expected: Fingerprint::Missing,
        }));
    }
    for file in &record.files {
        let source = checked_path_for(payload, &file.relative, Some(VERIFY_FILES))?;
        if !matches_fingerprint(&source, file, Some(VERIFY_FILES))? {
            return Err(file_check::report(
                VERIFY_FILES,
                &source,
                file_check::CONTENT,
            ));
        }
    }
    let staged = tempfile::tempdir_in(&roots.data_root).map_err(io_error)?;
    let mut guarded = Vec::new();
    for (index, (manifest, previous)) in plans.iter().enumerate() {
        let path = manifest_path(manifests_dir, &manifest.repository_id)?;
        let target = data_path(data_dir, &path)?;
        let expected = Fingerprint::capture(&path)?;
        let current = super::file_io::read_bounded(&path);
        match previous {
            Some(previous) if current.as_ref().is_ok_and(|current| current == previous) => {
                let identity = FileIdentity::capture(&path)
                    .map_err(io_error)?
                    .ok_or("recycle.invalidRecord")?;
                guarded.push((target.clone(), identity));
            }
            None if expected == Fingerprint::Missing => (),
            _ => {
                return Err(file_check::report(
                    WRITE_RESTORED_FILE,
                    &path,
                    file_check::CONTENT,
                ));
            }
        }
        let staged_path = staged.path().join(format!("manifest-{index}.toml"));
        fs::write(
            &staged_path,
            toml::to_string_pretty(manifest).map_err(io_error)?,
        )
        .map_err(io_error)?;
        mutations.push(Mutation::File(FileChange {
            target,
            source: Some(StagedFile::capture(staged_path)?),
            expected,
            require_single_link: true,
        }));
    }
    verify_source()?;
    check_duplicate_maps(game, &restored)?;
    mutations.push(Mutation::Tree(TreeChange {
        target: data_path(data_dir, directory)?,
        source: None,
        expected: record_expected.clone(),
    }));
    transaction::prepare_for_operation(
        &roots.data_root.join(transaction::DIRECTORY_NAME),
        &roots,
        mutations,
        Some(&record.id),
        guarded,
    )?
    .apply_checked(
        || false,
        || {
            verify_source()?;
            check_duplicate_maps(game, &restored)
        },
        || Ok(()),
        |_| {},
    )?;
    Ok(true)
}
