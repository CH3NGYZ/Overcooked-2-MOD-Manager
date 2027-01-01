use super::{
    output::{game, reserve},
    *,
};
use crate::level_sets::map_resources::{MapResource, MapResources};
use crate::mod_changes::{
    application_progress::{ItemKey, OwnedMutation},
    mutations::{InstallRecords, data, generated},
    session::UntrackedOverwrite,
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
    mod_writes: &mut [OwnedMutation],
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
    let game_root = fs::canonicalize(&roots.game_root).map_err(|error| error.to_string())?;
    let mut incoming = BTreeMap::new();
    for (batch, relative) in batches
        .iter()
        .flat_map(|&batch| batch.extra_files.iter().map(move |file| (batch, file)))
    {
        let target = game(relative).resolve(roots)?;
        let resolved = crate::game::resolve_existing_ancestor(&target)?;
        let actual = super::relative(&game_root, &resolved)?;
        if crate::mods::file_state::is_mod_file(Path::new(&actual))
            || Path::new(&actual).ancestors().skip(1).any(is_map_tree_path)
        {
            return Err(InstallBlock::MapProtected.report("map-import", &actual));
        }
        if incoming
            .insert(path_key(&resolved), (batch, relative, actual))
            .is_some()
        {
            return Err(InstallBlock::PathCollision.report("map-import", relative));
        }
    }
    let mut changes = ResourceChanges::default();
    let mut previous_owners = BTreeMap::new();
    let mut retiring = Vec::new();
    let mut dropped = BTreeSet::new();
    for (index, entry) in ledger.entries.iter().enumerate() {
        let owner = replacements
            .iter()
            .find(|map| belongs_to(entry, map, session));
        let location = claim_location(&game_root, &entry.path);
        if incoming.contains_key(&location) {
            dropped.insert(index);
            if let Some(map) = owner {
                previous_owners.insert(location, (map, &entry.owner));
            }
        } else if let Some(map) = owner {
            entry.check_available(records)?;
            if let Some(source) = entry.current(roots)? {
                let snapshot = changes.previous.entry(map.node_id.clone()).or_default();
                snapshot.files.push(source.clone());
                snapshot.entries.push(entry.clone());
                retiring.push((&map.node_id, index, source.fingerprint));
                dropped.insert(index);
            }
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

    if !incoming.is_empty() {
        detach_manifest_claims(
            roots,
            session,
            records,
            mod_writes,
            &mut changes.writes,
            |path| incoming.contains_key(&claim_location(&game_root, path)),
        )?;
    }
    let mut added = Vec::new();
    for (location, (batch, relative, actual)) in incoming {
        let map = batch.maps.first().ok_or("modChanges.targetChanged")?;
        let owner = &map.node_id;
        let target = game(&actual);
        let live = target.resolve(roots)?;
        let expected = Fingerprint::capture(&live)?;
        match &expected {
            Fingerprint::Missing => (),
            Fingerprint::Directory { .. } => {
                return Err(InstallBlock::Directory.report(owner, &actual));
            }
            Fingerprint::File { .. } => {
                let file = File::open(&live)
                    .map_err(|_| InstallBlock::Unreadable.report(owner, &actual))?;
                if !has_single_link(&file) {
                    return Err(InstallBlock::AliasesOrLink.report(owner, &actual));
                }
                let original = StagedFile {
                    path: live,
                    fingerprint: expected.clone(),
                };
                if let Some((old, old_owner)) = previous_owners.get(&location) {
                    let snapshot = changes.previous.entry(old.node_id.clone()).or_default();
                    snapshot.entries.push(MapResource::capture(
                        actual.clone(),
                        (*old_owner).clone(),
                        &original,
                    )?);
                    snapshot.files.push(original.clone());
                }
                let backup = data(&format!(
                    "{}{actual}",
                    resource_backup_prefix(session.operation_id())
                ));
                reserve(targets, &backup, owner)?;
                changes.writes.push(OwnedMutation::for_node(
                    Mutation::File(FileChange {
                        target: backup,
                        source: Some(original),
                        expected: Fingerprint::Missing,
                        require_single_link: false,
                    }),
                    owner,
                ));
            }
        }
        let source = StagedFile::capture(batch.stage_root.join(relative))?;
        if let Some(resource_owner) = &batch.exclusive_resource_owner {
            added.push(MapResource::capture(
                actual,
                resource_owner.clone(),
                &source,
            )?);
        }
        reserve(targets, &target, owner)?;
        changes.writes.push(OwnedMutation::for_node(
            Mutation::File(FileChange {
                target,
                source: Some(source),
                expected,
                require_single_link: true,
            }),
            owner,
        ));
    }
    for (owner, index, expected) in retiring {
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

fn claim_location(game_root: &Path, relative: &str) -> String {
    let relative = relative.replace('\\', "/");
    if validate_relative(&relative).is_err() {
        return String::new();
    }
    let path = game_root.join(relative);
    path_key(&crate::game::resolve_existing_ancestor(&path).unwrap_or(path))
}

pub(in crate::mod_changes) fn resource_backup_prefix(operation: &str) -> String {
    format!("backups/map-reinstall/{operation}/resources/")
}

pub(in crate::mod_changes) fn overwrite_reviews<'a>(
    changes: &'a [OwnedMutation],
    operation: &str,
) -> impl Iterator<Item = UntrackedOverwrite> + use<'a> {
    let prefix = resource_backup_prefix(operation);
    changes.iter().filter_map(move |owned| {
        let Mutation::File(change) = &owned.mutation else {
            return None;
        };
        if change.target.root != RootKind::Data {
            return None;
        }
        Some(UntrackedOverwrite {
            node_id: owned.items.first()?.node_id.clone(),
            path: change.target.relative.strip_prefix(&prefix)?.to_owned(),
            unverified_source: false,
            backup_path: Some(change.target.relative.clone()),
        })
    })
}

fn detach_manifest_claims(
    roots: &TransactionRoots,
    session: &PlanSession,
    records: &InstallRecords,
    mod_writes: &mut [OwnedMutation],
    resource_writes: &mut Vec<OwnedMutation>,
    transferred: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let trim = |manifest: &mut archive::InstallManifest| {
        let before = manifest.files.len();
        manifest.files.retain(|file| !transferred(file));
        if manifest.files.len() == before {
            return Ok(None);
        }
        manifest
            .installed_dll_versions
            .retain(|file, _| !transferred(file));
        let text = toml::to_string_pretty(manifest).map_err(|error| error.to_string())?;
        Ok::<_, String>(Some(StagedFile::capture(generated(
            session,
            "manifest",
            text.as_bytes(),
        )?)?))
    };
    // A MOD can update its manifest in this same plan. Trim the final copy
    // rather than publishing a second, competing write to its manifest.
    let mut pending = BTreeSet::new();
    for owned in mod_writes {
        let Mutation::File(change) = &mut owned.mutation else {
            continue;
        };
        let path = &change.target.relative;
        if change.target.root != RootKind::Data
            || !path.starts_with("manifests/")
            || !Path::new(path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        {
            continue;
        }
        pending.insert(key(path));
        if let Some(source) = &change.source {
            let text = fs::read_to_string(&source.path).map_err(|error| error.to_string())?;
            if Fingerprint::capture(&source.path)? != source.fingerprint {
                return Err("modChanges.payloadChanged".into());
            }
            let mut manifest = toml::from_str(&text).map_err(|error| error.to_string())?;
            if let Some(source) = trim(&mut manifest)? {
                change.source = Some(source);
            }
        }
    }
    for record in records
        .iter()
        .filter(|record| !pending.contains(&key(&record.relative)))
    {
        if let Some(source) = trim(&mut record.manifest.clone())? {
            resource_writes.push(OwnedMutation::new(
                Mutation::File(FileChange {
                    target: data(&record.relative),
                    source: Some(source),
                    expected: record.verified_stamp(roots, &record.owner)?,
                    require_single_link: true,
                }),
                None,
            ));
        }
    }
    Ok(())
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
            .flat_map(|batch| &batch.external)
            .find(|external| {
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

        if replacement.is_some() {
            let previous = changes.previous.entry(map.node_id.clone()).or_default();
            previous.files.push(file);
            previous.plugins.push(plugin.clone());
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
