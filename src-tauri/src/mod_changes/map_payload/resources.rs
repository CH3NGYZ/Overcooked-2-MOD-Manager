use super::{
    output::{game, reserve},
    *,
};
use crate::level_sets::map_resources::{MapResource, MapResources};
use crate::mod_changes::{
    application_progress::{ItemKey, OwnedMutation},
    mutations::InstallRecords,
    transaction::path_key,
};
use std::fs::File;

pub(super) fn exclusive_owner(
    source: &Path,
    sets: &[level_sets::ImportedLevelSet],
) -> Result<Option<level_sets::LevelSetPluginOwner>, String> {
    let [map] = sets else { return Ok(None) };
    if map.layout != crate::models::LevelSetLayout::Bepinex {
        return Ok(None);
    }
    let mut archive =
        zip::ZipArchive::new(fs::File::open(source).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    let levels = format!(
        "{}/levels/",
        path_key(Path::new(crate::framework::DIYLEVEL_DIR))
    );
    let owner_directory = path_key(Path::new(&map.dir_name));
    for index in 0..archive.len() {
        let entry = archive
            .by_index_raw(index)
            .map_err(|error| error.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|error| error.to_string())?;
        let path = path_key(Path::new(name.as_ref()));
        if path
            .strip_prefix(&levels)
            .and_then(|inside_levels| inside_levels.split_once('/'))
            .is_some_and(|(directory, _)| directory != owner_directory)
        {
            return Ok(None);
        }
    }
    Ok(Some(level_sets::LevelSetPluginOwner::from_metadata(
        &map.metadata,
    )))
}

#[derive(Default)]
pub(super) struct PreviousResources {
    pub files: Vec<StagedFile>,
    pub entries: Vec<MapResource>,
    pub plugins: Vec<level_sets::RegisteredLevelSetPlugin>,
}

#[derive(Default)]
pub(super) struct ResourceChanges {
    pub previous: BTreeMap<String, PreviousResources>,
    pub writes: Vec<OwnedMutation>,
    pub retired_plugins: BTreeSet<String>,
}

pub(super) fn prepare(
    batches: &[&MapBatch],
    roots: &TransactionRoots,
    session: &PlanSession,
    records: &InstallRecords,
    targets: &mut BTreeSet<String>,
) -> Result<ResourceChanges, String> {
    let replacements = batches
        .iter()
        .flat_map(|batch| &batch.maps)
        .filter(|map| map.old_path.is_some())
        .collect::<Vec<_>>();
    if replacements.is_empty() && batches.iter().all(|batch| batch.extra_files.is_empty()) {
        return Ok(ResourceChanges::default());
    }
    let mut ledger = MapResources::read(roots)?;
    let mut changes = ResourceChanges::default();
    let mut registered = BTreeMap::new();
    let mut retiring = BTreeMap::new();
    let mut dropped = BTreeSet::new();
    for (index, entry) in ledger.entries.iter().enumerate() {
        let compared_path = path_key(Path::new(&entry.path));
        registered.insert(compared_path.clone(), index);
        let Some(map) = replacements
            .iter()
            .find(|map| belongs_to(entry, map, session))
        else {
            continue;
        };
        entry.check_available(records)?;
        if let Some(source) = entry.current(roots)? {
            let exact_drop_replacement = batches.iter().any(|batch| {
                batch.local_drop
                    && batch
                        .maps
                        .iter()
                        .any(|candidate| candidate.node_id == map.node_id)
                    && batch.exclusive_resource_owner.is_some()
                    && batch
                        .extra_files
                        .iter()
                        .any(|path| path_key(Path::new(path)) == compared_path)
            });
            if !exact_drop_replacement {
                let snapshot = changes.previous.entry(map.node_id.clone()).or_default();
                snapshot.files.push(source.clone());
                snapshot.entries.push(entry.clone());
            }
            retiring.insert(compared_path, (&map.node_id, index, source.fingerprint));
            dropped.insert(index);
        }
    }

    prepare_plugins(
        batches,
        roots,
        session,
        records,
        &replacements,
        targets,
        &mut changes,
    )?;

    let mut added = Vec::new();
    for (batch, relative) in batches
        .iter()
        .flat_map(|&batch| batch.extra_files.iter().map(move |file| (batch, file)))
    {
        let exclusive = batch
            .exclusive_resource_owner
            .as_ref()
            .zip(batch.maps.first());
        let compared_path = path_key(Path::new(relative));
        let prior = registered
            .get(&compared_path)
            .map(|&index| (index, &ledger.entries[index]));
        if let Some((index, entry)) = prior {
            if !exclusive
                .is_some_and(|(_, map)| map.old_path.is_some() && belongs_to(entry, map, session))
            {
                return Err(InstallBlock::MapProtected.report("map-import", relative));
            }
            entry.check_available(records)?;
            dropped.insert(index);
        }
        let target = game(prior.map_or(relative.as_str(), |(_, entry)| entry.path.as_str()));
        let local_exact = batch.local_drop && exclusive.is_some();
        let expected = if let Some((_, _, fingerprint)) = retiring.remove(&compared_path) {
            fingerprint
        } else {
            let existing = Fingerprint::capture(&target.resolve(roots)?)?;
            if existing != Fingerprint::Missing
                && !(local_exact && matches!(existing, Fingerprint::File { .. }))
            {
                return Err(occupied_target(&existing).report("map-import", &target.relative));
            }
            existing
        };
        if local_exact && expected != Fingerprint::Missing {
            crate::mod_changes::drop_overwrite::check_regular(roots, &target, "map-import")?;
        }
        let source = StagedFile::capture(batch.stage_root.join(relative))?;
        let item = if let Some((owner, map)) = exclusive {
            let entry = MapResource::capture(target.relative.clone(), owner.clone(), &source)?;
            entry.check_available(records)?;
            added.push(entry);
            Some(ItemKey::new(&map.node_id, None))
        } else {
            None
        };
        reserve(targets, &target, "map-import")?;
        if local_exact && expected == source.fingerprint {
            continue;
        }
        changes.writes.push(OwnedMutation::new(
            Mutation::File(FileChange {
                target,
                source: Some(source),
                expected,
                require_single_link: exclusive.is_some(),
            }),
            item,
        ));
    }
    for (owner, index, expected) in retiring.into_values() {
        let target = game(&ledger.entries[index].path);
        reserve(targets, &target, owner)?;
        changes.writes.push(OwnedMutation::for_node(
            Mutation::File(FileChange {
                target,
                source: None,
                expected,
                require_single_link: true,
            }),
            owner,
        ));
    }
    if !dropped.is_empty() || !added.is_empty() {
        ledger.entries = ledger
            .entries
            .into_iter()
            .enumerate()
            .filter_map(|(index, entry)| (!dropped.contains(&index)).then_some(entry))
            .chain(added)
            .collect();
        changes
            .writes
            .push(OwnedMutation::new(ledger.mutation(&session.staging)?, None));
    }
    Ok(changes)
}

fn prepare_plugins(
    batches: &[&MapBatch],
    roots: &TransactionRoots,
    session: &PlanSession,
    records: &InstallRecords,
    replacements: &[&StagedMap],
    targets: &mut BTreeSet<String>,
    changes: &mut ResourceChanges,
) -> Result<(), String> {
    for plugin in &batches[0].previous_plugins {
        let Some(map) = replacements.iter().find(|map| {
            session
                .trusted
                .files
                .get(&map.node_id)
                .and_then(|files| files.map_metadata.as_ref())
                .is_some_and(|metadata| plugin.owner.matches_install(metadata))
        }) else {
            continue;
        };
        let target_key = path_key(Path::new(&crate::mods::canonical_dll_name(&plugin.dll)));
        let replacement = batches
            .iter()
            .flat_map(|batch| batch.external.iter().map(|external| (*batch, external)))
            .find(|(_, external)| {
                session
                    .trusted
                    .files
                    .get(&external.node_id)
                    .and_then(|files| files.summary.bundle_parent_node_id.as_deref())
                    == Some(map.node_id.as_str())
                    && path_key(Path::new(&crate::mods::canonical_dll_name(
                        &external.target,
                    ))) == target_key
            });
        let current = match installed_plugin(roots, &plugin.dll)? {
            InstalledPlugin::Missing => None,
            InstalledPlugin::UnsafeLink(path) => {
                return Err(InstallBlock::AliasesOrLink.report(&map.node_id, &path));
            }
            InstalledPlugin::Present(path, file) => Some((path, file)),
        };
        let Some((path, file)) = current else {
            if replacement.is_none() {
                changes
                    .retired_plugins
                    .insert(crate::mods::manifest_dll_key(&plugin.dll));
            }
            continue;
        };
        let claimed_elsewhere = records
            .claimed_files()
            .any(|(claimed, _)| paths_overlap(claimed, &plugin.dll));
        if claimed_elsewhere {
            return Err(InstallBlock::PathOwned.report(&map.node_id, &path));
        }

        if let Some((batch, external)) = replacement {
            let canonical = crate::mods::canonical_dll_name(&external.target);
            let solved = session.solved.as_ref().ok_or("modChanges.notPrepared")?;
            let target = if output::external_enabled(solved, external)? {
                canonical
            } else {
                crate::mods::disabled_dll_file(&canonical)
            };
            if !batch.local_drop || key(&target) != key(&path) {
                let previous = changes.previous.entry(map.node_id.clone()).or_default();
                previous.files.push(file);
                previous.plugins.push(plugin.clone());
            }
        } else {
            let target = game(&path);
            reserve(targets, &target, &map.node_id)?;
            changes.writes.push(OwnedMutation::new(
                Mutation::File(FileChange {
                    target,
                    source: None,
                    expected: file.fingerprint.clone(),
                    require_single_link: true,
                }),
                Some(ItemKey::new(&map.node_id, None)),
            ));
            let previous = changes.previous.entry(map.node_id.clone()).or_default();
            previous.files.push(file);
            previous.plugins.push(plugin.clone());
            changes
                .retired_plugins
                .insert(crate::mods::manifest_dll_key(&plugin.dll));
        }
    }
    Ok(())
}

enum InstalledPlugin {
    Missing,
    UnsafeLink(String),
    Present(String, StagedFile),
}

fn installed_plugin(roots: &TransactionRoots, dll: &str) -> Result<InstalledPlugin, String> {
    let active = crate::mods::canonical_dll_name(dll);
    let disabled = crate::mods::disabled_dll_file(&active);
    let mut files = Vec::new();
    for relative in [&active, &disabled] {
        let target = game(relative);
        let path = target.resolve(roots)?;
        match Fingerprint::capture(&path)? {
            Fingerprint::Missing => (),
            Fingerprint::File { .. } => files.push((relative.clone(), path)),
            Fingerprint::Directory { .. } => {
                return Err(InstallBlock::Directory.report("map-import", relative));
            }
        }
    }
    if files.len() > 1 {
        return Err(InstallBlock::report_both_states(
            "map-import",
            &active,
            &disabled,
        ));
    }
    let Some((relative, path)) = files.pop() else {
        return Ok(InstalledPlugin::Missing);
    };
    let fingerprint = Fingerprint::capture(&path)?;
    let file =
        File::open(&path).map_err(|_| InstallBlock::Unreadable.report("map-import", &relative))?;
    let staged = StagedFile { path, fingerprint };
    if crate::mod_changes::transaction::has_single_link(&file) {
        Ok(InstalledPlugin::Present(relative, staged))
    } else {
        Ok(InstalledPlugin::UnsafeLink(relative))
    }
}

fn paths_overlap(left: &str, right: &str) -> bool {
    let left = crate::mods::manifest_dll_key(left);
    let right = crate::mods::manifest_dll_key(right);
    left == right
        || left
            .strip_prefix(&right)
            .is_some_and(|suffix| suffix.starts_with('/'))
        || right
            .strip_prefix(&left)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn belongs_to(entry: &MapResource, map: &StagedMap, session: &PlanSession) -> bool {
    session
        .trusted
        .files
        .get(&map.node_id)
        .and_then(|files| files.map_metadata.as_ref())
        .is_some_and(|metadata| entry.owner.matches_install(metadata))
}
