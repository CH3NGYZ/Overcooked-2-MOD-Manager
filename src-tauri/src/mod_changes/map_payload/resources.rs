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
}

#[derive(Default)]
pub(super) struct ResourceChanges {
    pub previous: BTreeMap<String, PreviousResources>,
    pub writes: Vec<OwnedMutation>,
}

pub(super) fn prepare(
    batch: &MapBatch,
    roots: &TransactionRoots,
    session: &PlanSession,
    records: &InstallRecords,
    targets: &mut BTreeSet<String>,
) -> Result<ResourceChanges, String> {
    let replacements = batch
        .maps
        .iter()
        .filter(|map| map.old_path.is_some())
        .collect::<Vec<_>>();
    if replacements.is_empty() && batch.extra_files.is_empty() {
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
        if entry.check_available(records).is_err() {
            continue;
        }
        if let Some(source) = entry.current(roots)? {
            let snapshot = changes.previous.entry(map.node_id.clone()).or_default();
            snapshot.files.push(source.clone());
            snapshot.entries.push(entry.clone());
            retiring.insert(compared_path, (&map.node_id, index, source.fingerprint));
            dropped.insert(index);
        }
    }

    let exclusive = batch
        .exclusive_resource_owner
        .as_ref()
        .zip(batch.maps.first());
    let mut added = Vec::new();
    for relative in &batch.extra_files {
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
        let expected = if let Some((_, _, fingerprint)) = retiring.remove(&compared_path) {
            fingerprint
        } else {
            let existing = Fingerprint::capture(&target.resolve(roots)?)?;
            if existing != Fingerprint::Missing {
                return Err(occupied_target(&existing).report("map-import", &target.relative));
            }
            Fingerprint::Missing
        };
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

fn belongs_to(entry: &MapResource, map: &StagedMap, session: &PlanSession) -> bool {
    session
        .trusted
        .files
        .get(&map.node_id)
        .and_then(|files| files.map_metadata.as_ref())
        .is_some_and(|metadata| entry.owner.matches_install(metadata))
}
