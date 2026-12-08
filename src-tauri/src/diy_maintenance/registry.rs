use super::storage::LEVELS;
use crate::{
    file_check,
    level_sets::{LEVEL_SET_PLUGIN_REGISTRY, checked_registered_plugins},
    mod_changes::{
        diy_repair::staging::StagedInstall,
        level_trees::remapped_registry,
        mutations::{InstallBlock, data},
        transaction::{
            FileChange, Fingerprint, Mutation, StagedFile, TransactionRoots, copy_verified,
            path_key, validate_path, validate_relative,
        },
    },
    mods::{self, file_state::PLUGINS_DIR},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

const OWNER: &str = "map-registry";
const STAGED: &str = "modChanges.verifyStagedFile";
const BACKUP_WRITE: &str = "modChanges.writeInstallBackup";
const STAGED_WRITE: &str = "modChanges.writeInstallFile";

pub(super) fn mutation(
    roots: &TransactionRoots,
    old_levels: Option<&Path>,
    staged: &StagedInstall,
    backup: &Path,
) -> Result<Option<Mutation>, String> {
    let relative = format!("manifests/{LEVEL_SET_PLUGIN_REGISTRY}");
    let target = data(&relative);
    let path = target.resolve(roots)?;
    let unreadable = || InstallBlock::MapRecordsUnreadable.report(OWNER, &relative);
    let expected = Fingerprint::capture(&path).map_err(|_| unreadable())?;
    if expected == Fingerprint::Missing {
        return Ok(None);
    }
    let entries = checked_registered_plugins(path.parent().ok_or_else(unreadable)?, true)?;
    let mut mappings = Vec::new();
    if !entries.is_empty() {
        let final_paths = plugin_paths(&staged.game_root, &staged.game_root.join(PLUGINS_DIR))?;
        let old_paths = old_levels
            .map(|levels| plugin_paths(&roots.game_root, levels))
            .transpose()?
            .unwrap_or_default();
        let old_prefix = old_levels
            .map(|levels| relative_to(levels, &roots.game_root))
            .transpose()?;
        let final_prefix = relative_to(&staged.package_root.join(LEVELS), &staged.game_root)?;
        for entry in entries {
            validate_relative(&entry.dll).map_err(|_| unreadable())?;
            let key = mods::manifest_dll_key(&entry.dll);
            let suffix = old_prefix
                .as_deref()
                .and_then(|prefix| matching_suffix(&entry.dll, prefix));
            let destination = suffix.map(|suffix| format!("{final_prefix}/{suffix}"));
            let next = destination.as_deref().unwrap_or(&entry.dll);
            let next_key = mods::manifest_dll_key(next);
            if next_key != key && final_paths.contains_key(&key) {
                return Err(InstallBlock::PathCollision.report(OWNER, &entry.dll));
            }
            let old = suffix.and_then(|_| old_paths.get(&key));
            match (
                old.map(Vec::as_slice),
                final_paths.get(&next_key).map(Vec::as_slice),
            ) {
                (Some([source]), Some([restored])) if matching_plugin(source, restored)? => {
                    if next != entry.dll {
                        mappings.push((entry.dll.clone(), next.to_owned()));
                    }
                }
                (None, None) => (),
                _ => return Err(InstallBlock::PathCollision.report(OWNER, next)),
            }
        }
    }
    let rewritten = if mappings.is_empty() {
        None
    } else {
        remapped_registry(&path, "", "", &mappings, &BTreeSet::new())?
    };
    if Fingerprint::capture(&path)? != expected {
        return Err(InstallBlock::VerificationChanged.report(OWNER, &relative));
    }
    let Some(bytes) = rewritten else {
        return Ok(None);
    };
    if !fs::File::open(&path)
        .is_ok_and(|file| crate::mod_changes::transaction::has_single_link(&file))
    {
        return Err(InstallBlock::AliasesOrLink.report(OWNER, &relative));
    }
    let backup_path = backup.join(&relative);
    let backup_dir = backup_path.parent().ok_or("archive.pathEscape")?;
    validate_path(backup_dir)?;
    fs::create_dir_all(backup_dir).map_err(|error| {
        file_check::report_io(BACKUP_WRITE, backup_dir, error, file_check::WRITE)
    })?;
    copy_verified(&path, &backup_path, &expected, STAGED, BACKUP_WRITE, |_| {
        Ok(())
    })?;
    let staged_path = staged.manifests_dir.join(LEVEL_SET_PLUGIN_REGISTRY);
    validate_path(&staged_path)?;
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&staged_path)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|error| {
            file_check::report_io(STAGED_WRITE, &staged_path, error, file_check::WRITE)
        })?;
    Ok(Some(Mutation::File(FileChange {
        target,
        source: Some(StagedFile::capture(staged_path)?),
        expected,
        require_single_link: true,
    })))
}

fn matching_suffix<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path_key(Path::new(path))
        .starts_with(&(path_key(Path::new(prefix)) + "/"))
        .then(|| path.splitn(prefix.split('/').count() + 1, '/').last())
        .flatten()
}

fn relative_to(path: &Path, root: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .ok()
        .and_then(Path::to_str)
        .ok_or("archive.pathEscape")?
        .replace('\\', "/");
    validate_relative(&relative)?;
    Ok(relative)
}

fn plugin_paths(root: &Path, directory: &Path) -> Result<BTreeMap<String, Vec<PathBuf>>, String> {
    validate_path(directory)?;
    let mut paths = BTreeMap::<String, Vec<PathBuf>>::new();
    for entry in walkdir::WalkDir::new(directory)
        .follow_links(false)
        .follow_root_links(false)
    {
        let entry = entry.map_err(|error| {
            file_check::report(STAGED, error.path().unwrap_or(directory), file_check::READ)
        })?;
        if mods::file_state::is_mod_file(entry.path()) {
            let key = mods::manifest_dll_key(&relative_to(entry.path(), root)?);
            paths.entry(key).or_default().push(entry.into_path());
        }
    }
    Ok(paths)
}

fn matching_plugin(source: &Path, target: &Path) -> Result<bool, String> {
    let disabled = |path: &Path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("disabled"))
    };
    let before = Fingerprint::capture(source)?;
    let after = Fingerprint::capture(target)?;
    Ok(matches!(before, Fingerprint::File { .. })
        && disabled(source) == disabled(target)
        && before.same_content(&after))
}

#[cfg(test)]
mod tests;
