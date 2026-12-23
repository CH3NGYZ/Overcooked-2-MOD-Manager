//! Compose final map contents once when the unique DIYLevel package moves.
//! All edits happen below the private plan stage; live endpoints remain trees.
use super::{
    application_progress::{ItemKey, OwnedMutation},
    inventory::{self, key},
    model::*,
    mutations,
    session::PlanSession,
    transaction::*,
};
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

mod bundled;
pub(super) use bundled::has_verified_bundled_map;
pub(crate) use bundled::{bundled_level_root, selected_bundled_level_root};
pub(super) use bundled::{framework_level_root, unique_framework_member};

pub(crate) struct Replacement {
    pub node_id: String,
    pub source: StagedTree,
    pub target_dir: String,
    pub previous: Option<(String, Fingerprint)>,
    pub member_prefix: String,
}

pub(crate) fn convert_staged_map_tree(root: &Path) -> Result<(), String> {
    use crate::asset_bundle::{Recompression, recompress};

    for entry in walkdir::WalkDir::new(root).follow_links(false) {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
        let mut magic = [0; 8];
        if file.read_exact(&mut magic).is_err() || &magic != b"UnityFS\0" {
            continue;
        }
        let target = Recompression::Lz4Hc3;
        if !recompress::needs_conversion(path, target).map_err(|error| error.to_string())? {
            continue;
        }
        let parent = path.parent().ok_or("map bundle has no parent directory")?;
        let permissions = file
            .metadata()
            .map_err(|error| error.to_string())?
            .permissions();
        drop(file);
        let mut output =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        if !recompress::convert_file(path, output.as_file_mut(), target, &|_, _| {}, &|| true)
            .map_err(|error| error.to_string())?
        {
            return Err("staged map conversion did not complete".into());
        }
        output
            .as_file()
            .set_permissions(permissions)
            .and_then(|()| output.as_file().sync_all())
            .map_err(|error| error.to_string())?;
        let staged = output.into_temp_path();
        crate::mod_changes::transaction::durable_rename(&staged, path, true)?;
    }
    Ok(())
}

pub(super) struct Composition {
    pub mutations: Vec<OwnedMutation>,
    pub handled_maps: BTreeSet<String>,
    pub from: String,
    pub to: String,
    pub map_paths: Vec<(String, String)>,
}

pub(super) fn compose(
    session: &PlanSession,
    roots: &TransactionRoots,
    replacements: &[Replacement],
) -> Result<Option<Composition>, String> {
    let solved = session.solved.as_ref().ok_or("modChanges.notPrepared")?;
    let Some((framework, _)) = mutations::final_framework_package(solved)? else {
        return Ok(None);
    };
    let package =
        mutations::physical_package(session, solved)?.ok_or("modChanges.targetChanged")?;
    let to = format!("{package}/levels");
    let from = session
        .trusted
        .level_roots
        .package_root()
        .map(|old| inventory::relative(&roots.game_root, old).map(|old| format!("{old}/levels")))
        .transpose()?
        .unwrap_or_else(|| to.clone());
    let same_root = key(&from) == key(&to);
    if same_root {
        return bundled::compose_missing_maps(session, roots, replacements, &to);
    }
    if mutations::paths_overlap(&from, &to) {
        return Err(
            mutations::InstallBlock::PathCollision.report(framework, &format!("{from}\n{to}"))
        );
    }
    let old = mutations::game(&from).resolve(roots)?;
    let before = map_tree_fingerprint(roots, &from, framework)?;
    if Fingerprint::capture(&mutations::game(&to).resolve(roots)?)? != Fingerprint::Missing {
        return Err(mutations::report_install_block(
            "archive.targetExists",
            framework,
            &[("path", &to)],
        ));
    }
    let stage = session
        .staging
        .join(format!("levels-{}", uuid::Uuid::new_v4()));
    if !stage.is_absolute()
        || !stage.starts_with(&session.staging)
        || stage.starts_with(&roots.game_root)
    {
        return Err("archive.pathEscape".into());
    }
    match before {
        Fingerprint::Directory { .. } => {
            stage_tree(&old, &stage, &before)?;
        }
        Fingerprint::Missing => fs::create_dir(&stage).map_err(|error| error.to_string())?,
        _ => unreachable!(),
    }
    let permissions = fs::metadata(&stage)
        .map_err(|error| error.to_string())?
        .permissions();
    writable(&stage)?;
    let mut result = Composition {
        mutations: vec![],
        handled_maps: BTreeSet::new(),
        from,
        to,
        map_paths: final_map_paths(session, roots)?,
    };
    let mut targets = BTreeSet::new();
    let mut old_tree_items = BTreeSet::from([ItemKey::new(framework, None)]);
    let mut new_tree_items = old_tree_items.clone();
    for node in solved
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Map && node.current.is_some())
    {
        result.handled_maps.insert(node.id.clone());
        let replacement = replacements
            .iter()
            .find(|replacement| replacement.node_id == node.id);
        let original = session
            .trusted
            .inventory
            .nodes
            .iter()
            .find(|old| old.id == node.id);
        let files = session
            .trusted
            .files
            .get(&node.id)
            .ok_or("modChanges.targetChanged")?;
        let changed = original.is_none_or(|original| {
            original.enabled != node.enabled || original.current != node.current
        });
        if replacement.is_none() && !changed {
            continue;
        }
        let current = node.current.as_ref().ok_or("modChanges.targetChanged")?;
        let mut items = BTreeSet::from([ItemKey::new(&node.id, None)]);
        if let Some(before) = original.and_then(|old| old.current.as_ref()) {
            for member in &current.provides {
                if let Some(key) = member.member_key.as_deref()
                    && before.provides.iter().any(|old| {
                        old.member_key.as_deref() == Some(key) && old.enabled != member.enabled
                    })
                {
                    items.insert(ItemKey::new(&node.id, Some(key)));
                }
            }
        }
        let name = replacement
            .map(|replacement| replacement.target_dir.as_str())
            .or(files.summary.map_dir_name.as_deref())
            .ok_or_else(|| {
                mutations::report_install_block(
                    "modChanges.installTargetOwnershipUnverified",
                    &node.id,
                    &[("name", &files.summary.label)],
                )
            })?;
        if name.is_empty() || name.contains(['/', '\\']) {
            return Err("archive.pathEscape".into());
        }
        let pinned = replacement.and_then(|replacement| replacement.previous.as_ref());
        let previous = pinned
            .map(|(path, _)| path.as_str())
            .or(files.map_path.as_deref());
        let target = if node.enabled {
            format!("{}/{name}", result.to)
        } else {
            inventory::relative(
                &roots.game_root,
                &crate::level_sets::disabled_root(&roots.game_root).join(name),
            )?
        };
        let target_in_tree = mutations::within(&target, &result.to);
        let old_in_tree =
            previous.is_some_and(|previous| mutations::within(previous, &result.from));
        if old_in_tree {
            old_tree_items.extend(items.iter().cloned());
        }
        if target_in_tree {
            new_tree_items.extend(items.iter().cloned());
        }
        let old_staged = previous
            .filter(|_| old_in_tree)
            .map(|previous| child(&stage, previous, &result.from))
            .transpose()?;
        if let (Some(staged), Some((_, expected))) = (&old_staged, pinned)
            && Fingerprint::capture(staged)? != *expected
        {
            return Err("modChanges.targetChanged".into());
        }
        let source = replacement
            .map(|replacement| replacement.source.path.clone())
            .or_else(|| old_staged.clone())
            .or_else(|| previous.map(|previous| roots.game_root.join(previous)))
            .ok_or("modChanges.targetChanged")?;
        let destination = if target_in_tree {
            child(&stage, &target, &result.to)?
        } else {
            session
                .staging
                .join(format!("map-{}", uuid::Uuid::new_v4()))
        };
        let same_existing = old_staged
            .as_ref()
            .is_some_and(|old| key(&old.to_string_lossy()) == key(&destination.to_string_lossy()));
        if replacement.is_some() || !same_existing {
            if Fingerprint::capture(&destination)? != Fingerprint::Missing {
                if !same_existing {
                    return Err(mutations::report_install_block(
                        "archive.targetExists",
                        &node.id,
                        &[("path", &target)],
                    ));
                }
                remove_private(&session.staging, &destination)?;
            }
            let fingerprint = match replacement {
                Some(replacement) => replacement.source.fingerprint.clone(),
                None => Fingerprint::capture(&source)?,
            };
            stage_tree(&source, &destination, &fingerprint)?;
        }
        if let Some(previous) = previous {
            if replacement.is_some()
                && let Some(old) = old_staged.as_ref().filter(|old| **old != destination)
            {
                remove_private(&session.staging, old)?;
            }
            if replacement.is_none() && old_in_tree && !same_existing {
                remove_private(&session.staging, old_staged.as_ref().unwrap())?;
            }
            if !old_in_tree && key(previous) != key(&target) {
                push_tree_with_expected(
                    &mut result.mutations,
                    &mut targets,
                    roots,
                    previous,
                    None,
                    pinned.map(|(_, expected)| expected.clone()),
                    items.iter().cloned(),
                )?;
            }
        }
        let prefix = replacement
            .map(|replacement| replacement.member_prefix.as_str())
            .or(previous)
            .ok_or("modChanges.targetChanged")?;
        set_members(&destination, prefix, current)?;
        if !target_in_tree {
            let physical = mutations::game(&target).resolve(roots)?;
            let expected = Fingerprint::capture(&physical)?;
            if expected != Fingerprint::Missing
                && previous.is_none_or(|previous| key(previous) != key(&target))
            {
                return Err(mutations::report_install_block(
                    "archive.targetExists",
                    &node.id,
                    &[("path", &target)],
                ));
            }
            if let Some((_, expected_old)) = pinned
                && previous.is_some_and(|previous| key(previous) == key(&target))
                && expected != *expected_old
            {
                return Err("modChanges.targetChanged".into());
            }
            push_tree_with_expected(
                &mut result.mutations,
                &mut targets,
                roots,
                &target,
                Some(StagedTree::capture(destination)?),
                Some(expected),
                items,
            )?;
        }
    }
    bundled::merge_missing_maps(session, roots, &stage, &result.to)?;
    fs::set_permissions(&stage, permissions).map_err(|error| error.to_string())?;
    if before != Fingerprint::Missing {
        // A new tree without a switched-off map must still follow removal of
        // its old tree, even when that removal includes the requested target.
        new_tree_items.extend(old_tree_items.iter().cloned());
        push_tree_with_expected(
            &mut result.mutations,
            &mut targets,
            roots,
            &result.from,
            None,
            Some(before),
            old_tree_items,
        )?;
    }
    push_tree_with_expected(
        &mut result.mutations,
        &mut targets,
        roots,
        &result.to,
        Some(StagedTree::capture(stage)?),
        Some(Fingerprint::Missing),
        new_tree_items,
    )?;
    Ok(Some(result))
}

fn child(root: &Path, path: &str, prefix: &str) -> Result<PathBuf, String> {
    if !mutations::within(path, prefix) || path.len() <= prefix.len() {
        return Err("archive.pathEscape".into());
    }
    Ok(root.join(&path[prefix.len() + 1..]))
}

fn writable(path: &Path) -> Result<(), String> {
    let mut permissions = fs::metadata(path)
        .map_err(|error| error.to_string())?
        .permissions();
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions).map_err(|error| error.to_string())
}

pub(super) fn stage_with_member_states(
    source: StagedTree,
    destination: PathBuf,
    prefix: &str,
    candidate: &Candidate,
) -> Result<StagedTree, String> {
    if member_renames(&source.path, prefix, candidate)?.is_empty() {
        return Ok(source);
    }
    stage_tree(&source.path, &destination, &source.fingerprint)?;
    set_members(&destination, prefix, candidate)?;
    StagedTree::capture(destination)
}

fn member_renames(
    root: &Path,
    prefix: &str,
    candidate: &Candidate,
) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let mut renames = Vec::new();
    for member in &candidate.provides {
        let key = member.member_key.as_deref().ok_or_else(|| {
            mutations::report_install_block(
                "modChanges.installTargetOwnershipUnverified",
                &candidate.id,
                &[("name", prefix)],
            )
        })?;
        let active_member = crate::mods::canonical_dll_name(key);
        let canonical = child(root, &active_member, prefix)?;
        let disabled = PathBuf::from(crate::mods::disabled_dll_file(&canonical.to_string_lossy()));
        let (from, to) = match (canonical.is_file(), disabled.is_file()) {
            (true, false) if !member.enabled => (canonical, disabled),
            (false, true) if member.enabled => (disabled, canonical),
            (true, false) | (false, true) => continue,
            (true, true) => {
                return Err(mutations::InstallBlock::report_both_states(
                    &candidate.id,
                    &active_member,
                    &crate::mods::disabled_dll_file(&active_member),
                ));
            }
            (false, false) => {
                return Err(mutations::InstallBlock::Missing.report(&candidate.id, key));
            }
        };
        renames.push((from, to));
    }
    Ok(renames)
}

pub(crate) fn set_members(root: &Path, prefix: &str, candidate: &Candidate) -> Result<(), String> {
    let renames = member_renames(root, prefix, candidate)?;
    if renames.is_empty() {
        return Ok(());
    }
    let permissions = fs::metadata(root)
        .map_err(|error| error.to_string())?
        .permissions();
    writable(root)?;
    for (from, to) in renames {
        Fingerprint::capture(&from)?;
        Fingerprint::capture(&to)?;
        let parent = from.parent().ok_or("archive.pathEscape")?;
        let prior = fs::metadata(parent)
            .map_err(|error| error.to_string())?
            .permissions();
        writable(parent)?;
        let renamed = fs::rename(&from, &to).map_err(|error| error.to_string());
        fs::set_permissions(parent, prior).map_err(|error| error.to_string())?;
        renamed?;
    }
    fs::set_permissions(root, permissions).map_err(|error| error.to_string())
}

fn remove_private(root: &Path, path: &Path) -> Result<(), String> {
    if path == root || !path.starts_with(root) {
        return Err("archive.pathEscape".into());
    }
    if Fingerprint::capture(path)? == Fingerprint::Missing {
        return Err("modChanges.targetChanged".into());
    }
    // Directory readonly flags can deny child removal on supported filesystems.
    // This is a private copy; the live tree remains untouched and retains its modes.
    for entry in walkdir::WalkDir::new(path).follow_links(false) {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_symlink() {
            return Err("archive.pathEscape".into());
        }
        if entry.file_type().is_dir() {
            crate::archive::clear_readonly(entry.path())?;
        }
    }
    for entry in walkdir::WalkDir::new(path)
        .follow_links(false)
        .contents_first(true)
    {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_symlink() {
            return Err("archive.pathEscape".into());
        }
        crate::archive::clear_readonly(entry.path())?;
        if entry.file_type().is_dir() {
            fs::remove_dir(entry.path())
        } else {
            fs::remove_file(entry.path())
        }
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(super) fn map_destination(
    game_root: &Path,
    name: &str,
    enabled: bool,
    package: Option<&str>,
) -> Result<String, String> {
    if name.is_empty() || name.contains(['/', '\\']) {
        return Err("archive.pathEscape".into());
    }
    if enabled {
        let package = package.ok_or("framework.diyLevelMissing")?;
        Ok(format!("{package}/levels/{name}"))
    } else {
        inventory::relative(
            game_root,
            &crate::level_sets::disabled_root(game_root).join(name),
        )
    }
}

/// Map ownership paths are rewritten by the same final physical projection for
/// imports and ordinary toggles. A disabled owner can retain internal DLL rows.
pub(crate) fn final_map_paths(
    session: &PlanSession,
    roots: &TransactionRoots,
) -> Result<Vec<(String, String)>, String> {
    let solved = session.solved.as_ref().ok_or("modChanges.notPrepared")?;
    let package = mutations::physical_package(session, solved)?;
    let mut result = Vec::new();
    for node in solved
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Map && node.current.is_some())
    {
        let files = session
            .trusted
            .files
            .get(&node.id)
            .ok_or("modChanges.targetChanged")?;
        let name = session
            .selected_map_batches(solved)
            .find_map(|batch| batch.target_directory(&node.id))
            .or(files.summary.map_dir_name.as_deref())
            .ok_or_else(|| {
                mutations::report_install_block(
                    "modChanges.installTargetOwnershipUnverified",
                    &node.id,
                    &[("name", &files.summary.label)],
                )
            })?;
        let target = map_destination(&roots.game_root, name, node.enabled, package.as_deref())?;
        if let Some(old) = files.map_path.as_ref() {
            result.push((old.clone(), target.clone()));
        }
        // Imported internal registry paths can still use the private installer's package/name.
        result.extend(
            session
                .selected_map_batches(solved)
                .flat_map(|batch| batch.registry_paths(&node.id, &target)),
        );
    }
    Ok(result)
}

pub(super) fn map_tree_fingerprint(
    roots: &TransactionRoots,
    relative: &str,
    owner: &str,
) -> Result<Fingerprint, String> {
    let expected = Fingerprint::capture(&mutations::game(relative).resolve(roots)?)?;
    if matches!(expected, Fingerprint::File { .. }) {
        return Err(mutations::report_install_block(
            "levelSet.mapDirectoryRequired",
            owner,
            &[("path", relative)],
        ));
    }
    Ok(expected)
}

pub(super) fn push_tree(
    result: &mut Vec<OwnedMutation>,
    targets: &mut BTreeSet<String>,
    roots: &TransactionRoots,
    path: &str,
    source: Option<StagedTree>,
    items: impl IntoIterator<Item = ItemKey>,
) -> Result<(), String> {
    push_tree_with_expected(result, targets, roots, path, source, None, items)
}

fn push_tree_with_expected(
    result: &mut Vec<OwnedMutation>,
    targets: &mut BTreeSet<String>,
    roots: &TransactionRoots,
    path: &str,
    source: Option<StagedTree>,
    expected: Option<Fingerprint>,
    items: impl IntoIterator<Item = ItemKey>,
) -> Result<(), String> {
    if targets
        .iter()
        .any(|old| mutations::paths_overlap(old, path))
    {
        return Err(mutations::InstallBlock::PathCollision.report("map-tree", path));
    }
    targets.insert(key(path));
    let target = mutations::game(path);
    let expected = match expected {
        Some(expected) => expected,
        None => map_tree_fingerprint(roots, path, "map-tree")?,
    };
    if matches!(expected, Fingerprint::File { .. }) {
        return Err(mutations::report_install_block(
            "levelSet.mapDirectoryRequired",
            "map-tree",
            &[("path", path)],
        ));
    }
    if expected == Fingerprint::Missing && source.is_none() {
        return Err(mutations::InstallBlock::Missing.report("map-tree", path));
    }
    result.push(OwnedMutation::new(
        Mutation::Tree(TreeChange {
            target,
            source,
            expected,
        }),
        items,
    ));
    Ok(())
}

pub(crate) fn remapped_registry(
    path: &Path,
    from: &str,
    to: &str,
    map_paths: &[(String, String)],
    retired_plugins: &BTreeSet<String>,
) -> Result<Option<Vec<u8>>, String> {
    let registry_name = format!(
        "manifests/{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("level-set-plugins.json")
    );
    let unreadable =
        || mutations::InstallBlock::MapRecordsUnreadable.report("map-registry", &registry_name);
    if Fingerprint::capture(path).map_err(|_| unreadable())? == Fingerprint::Missing {
        return Ok(None);
    }
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(path).map_err(|_| unreadable())?)
            .map_err(|_| unreadable())?;
    if value
        .get("version")
        .and_then(|value| value.as_u64())
        .is_none_or(|version| version > 1)
    {
        return Err(unreadable());
    }
    let entries = value
        .get_mut("entries")
        .and_then(|value| value.as_array_mut())
        .ok_or_else(unreadable)?;
    let mut targets = BTreeSet::new();
    let mut changed = false;
    let mut retained = Vec::with_capacity(entries.len());
    for mut entry in std::mem::take(entries) {
        let old = entry
            .get("dll")
            .and_then(|value| value.as_str())
            .and_then(crate::level_sets::normalize_registered_dll)
            .ok_or_else(unreadable)?;
        if retired_plugins.contains(&crate::mods::manifest_dll_key(&old)) {
            changed = true;
            continue;
        }
        let mapping = map_paths
            .iter()
            .filter(|(previous, _)| mutations::within(&old, previous))
            .max_by_key(|(previous, _)| previous.len());
        let next = if let Some((previous, target)) = mapping {
            changed |= key(previous) != key(target);
            format!("{target}{}", &old[previous.len()..])
        } else if !from.is_empty() && mutations::within(&old, from) {
            changed = true;
            format!("{to}{}", &old[from.len()..])
        } else {
            old
        };
        if !targets.insert(crate::mods::manifest_dll_key(&next)) {
            return Err(mutations::InstallBlock::PathCollision.report("map-registry", &next));
        }
        entry["dll"] = next.into();
        retained.push(entry);
    }
    *entries = retained;
    changed
        .then(|| serde_json::to_vec_pretty(&value).map_err(|error| error.to_string()))
        .transpose()
}
