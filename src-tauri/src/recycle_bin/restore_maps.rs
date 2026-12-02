use super::{
    errors::{INVALID_RECORD, VERIFY_FILES, WRITE_RESTORED_FILE, io_error},
    file_io::matches_fingerprint,
    paths::{
        checked_path_for, existing_variants, file_key, is_link, manifest_path,
        validate_absolute_path_for,
    },
    payload::validate_payload,
    records::{RecordState, RecycleRecord, load_record},
};
use crate::{
    archive::InstallManifest,
    asset_bundle::LevelSetMetadata,
    file_check,
    file_metadata::FileIdentity,
    level_sets::{
        LEVEL_SET_PLUGIN_REGISTRY, checked_registered_plugins, disabled_root, locate_info_file,
        map_resources::MapResources, read_info_metadata, same_level_set, write_registered_plugins,
    },
    mod_changes::{
        mutations::{InstallBlock, InstallRecords},
        transaction::{
            self, FileChange, Fingerprint, Mutation, RootKind, StagedFile, StagedTree,
            TransactionPath, TransactionRoots, TreeChange,
        },
    },
    mods,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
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
    let with_ownership = !record.map_resources.is_empty() || !record.map_plugins.is_empty();
    let resource_paths: BTreeMap<_, _> = record
        .map_resources
        .iter()
        .map(|asset| (asset.path.as_str(), asset))
        .collect();
    let plugin_paths: BTreeSet<_> = record
        .map_plugins
        .iter()
        .map(|plugin| file_key(&plugin.dll))
        .collect();
    let mut map_roots = BTreeSet::new();
    let mut external = Vec::new();
    for file in &record.files {
        let path = Path::new(&file.relative);
        let root = path
            .ancestors()
            .skip(1)
            .filter(|path| transaction::is_map_tree_path(path))
            .last();
        let registered = resource_paths.contains_key(file.relative.as_str())
            || plugin_paths.contains(&file_key(&file.relative));
        if let Some(root) = root {
            if registered {
                return Err(INVALID_RECORD.into());
            }
            map_roots.insert(root);
        } else if !with_ownership {
            return Ok(false);
        } else if registered {
            external.push(file);
        } else {
            return Err(INVALID_RECORD.into());
        }
    }
    if with_ownership && map_roots.len() != 1 {
        return Err(INVALID_RECORD.into());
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
    if with_ownership {
        let [map] = restored.as_slice() else {
            return Err(INVALID_RECORD.into());
        };
        if record
            .map_resources
            .iter()
            .any(|asset| !asset.owner.matches_install(map))
            || record
                .map_plugins
                .iter()
                .any(|plugin| !plugin.owner.matches_install(map))
        {
            return Err(INVALID_RECORD.into());
        }
    }
    if !record.map_resources.is_empty() {
        let mut registry = MapResources::read(&roots)?;
        let mut claimed_paths: BTreeSet<_> = registry
            .entries
            .iter()
            .map(|asset| transaction::path_key(Path::new(&asset.path)))
            .collect();
        for asset in &record.map_resources {
            if !claimed_paths.insert(transaction::path_key(Path::new(&asset.path))) {
                return Err(file_check::report(
                    WRITE_RESTORED_FILE,
                    &game.join(&asset.path),
                    file_check::EXISTS,
                ));
            }
        }
        registry
            .entries
            .extend(record.map_resources.iter().cloned());
        mutations.push(registry.mutation(staged.path())?);
    }
    if !record.map_plugins.is_empty() {
        let path = checked_path_for(manifests_dir, LEVEL_SET_PLUGIN_REGISTRY, Some(VERIFY_FILES))?;
        let expected = Fingerprint::capture(&path)?;
        let mut registry = checked_registered_plugins(manifests_dir, true)?;
        if Fingerprint::capture(&path)? != expected {
            return Err(file_check::report(VERIFY_FILES, &path, file_check::CONTENT));
        }
        if let Some(existing) = registry
            .iter()
            .find(|entry| plugin_paths.contains(&file_key(&entry.dll)))
        {
            return Err(InstallBlock::PathCollision.report("map-plugin-restore", &existing.dll));
        }
        registry.extend(record.map_plugins.iter().cloned());
        write_registered_plugins(staged.path(), &registry)?;
        mutations.push(Mutation::File(FileChange {
            target: data_path(data_dir, &path)?,
            source: Some(StagedFile::capture(
                staged.path().join(LEVEL_SET_PLUGIN_REGISTRY),
            )?),
            expected,
            require_single_link: true,
        }));
    }
    for file in &external {
        let source = StagedFile::capture(checked_path_for(
            payload,
            &file.relative,
            Some(VERIFY_FILES),
        )?)?;
        if !fs::File::open(&source.path).is_ok_and(|opened| transaction::has_single_link(&opened)) {
            return Err(InstallBlock::AliasesOrLink.report("map-restore", &file.relative));
        }
        if let Some(asset) = resource_paths.get(file.relative.as_str())
            && !asset.matches(&source)?
        {
            return Err(file_check::report(
                VERIFY_FILES,
                &source.path,
                file_check::CONTENT,
            ));
        }
        mutations.push(Mutation::File(FileChange {
            target: TransactionPath {
                root: RootKind::Game,
                relative: file.relative.clone(),
            },
            source: Some(source),
            expected: Fingerprint::Missing,
            require_single_link: true,
        }));
    }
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
    let requires_closed_game = record
        .files
        .iter()
        .any(|file| mods::file_state::is_mod_file(Path::new(&file.relative)));
    let check_game = || {
        if requires_closed_game {
            crate::game::ensure_game_stopped(game)?;
        }
        Ok(())
    };
    let verify_restore = || {
        check_game()?;
        verify_source()?;
        check_duplicate_maps(game, &restored)?;
        if with_ownership {
            let records = InstallRecords::read_with_owner(&roots, &record.id, |manifest| {
                manifest.repository_id.clone()
            })?;
            for asset in &record.map_resources {
                asset.check_available(&records)?;
            }
            for plugin in &record.map_plugins {
                if records.portable_claims(&plugin.dll).next().is_some() {
                    return Err(
                        InstallBlock::PathCollision.report("map-plugin-restore", &plugin.dll)
                    );
                }
            }
            for file in &external {
                let canonical = mods::canonical_dll_name(&file.relative);
                if let Some(existing) =
                    existing_variants(game, &canonical, Some(WRITE_RESTORED_FILE))?.first()
                {
                    return Err(file_check::report(
                        WRITE_RESTORED_FILE,
                        &game.join(existing),
                        file_check::EXISTS,
                    ));
                }
            }
        }
        Ok(())
    };
    verify_restore()?;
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
    .apply_checked(|| false, verify_restore, check_game, |_| {})?;
    Ok(true)
}
