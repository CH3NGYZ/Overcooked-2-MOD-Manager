//! Match map file conflicts and stage the approved removals with their recycle snapshot.
use super::{
    application_progress::{ItemKey, OwnedMutation},
    inventory,
    model::{EvaluationState, FileConflictEvaluation, Inventory},
    mutations::{self, InstallBlock, InstallRecords},
    session::PlanSession,
    transaction::*,
};
use crate::{
    file_metadata::FileIdentity,
    level_sets::map_resources::MapResources,
    models::{MapFileConflict, RepositoryRelation},
    mods::file_state::{PLUGINS_DIR, is_mod_file},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct FileConflictRemoval {
    pub node_id: String,
    pub path: String,
    #[serde(skip)]
    pub(super) expected: Fingerprint,
    #[serde(skip)]
    pub(super) identity: FileIdentity,
}

pub(crate) fn validate_rule(rule: &MapFileConflict) -> Result<String, String> {
    let name = rule.filename.trim();
    let path = rule.filepath.trim().replace('\\', "/");
    validate_relative(name)?;
    validate_relative(&path)?;
    if name.contains('/')
        || is_mod_file(Path::new(name))
        || !ordinary_path(&path)
        || (rule.hash.is_none() && !same_filename(&path, name))
        || rule.hash.as_deref().is_some_and(|hash| {
            let hash = hash.trim();
            hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    {
        return Err("recycle.unsafePath".into());
    }
    Ok(path)
}

fn same_filename(path: &str, name: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|file| inventory::key(file) == inventory::key(name))
}

fn ordinary_path(path: &str) -> bool {
    inventory::key(path) != inventory::key(PLUGINS_DIR)
        && mutations::within(path, PLUGINS_DIR)
        && !is_mod_file(Path::new(path))
        && !Path::new(path).ancestors().any(is_map_tree_path)
}

type Matches = Vec<(String, Fingerprint)>;

/// Reuse exact-path reads and a single plugin-tree hash scan for all map rules
/// checked in this evaluation or plan.
pub(super) struct Matcher {
    roots: TransactionRoots,
    files: BTreeMap<String, Result<Option<Fingerprint>, String>>,
    scan: Option<Result<Vec<String>, String>>,
}

impl Matcher {
    pub(super) fn new(game_root: &Path) -> Self {
        Self {
            roots: TransactionRoots {
                game_root: game_root.into(),
                data_root: game_root.into(),
            },
            files: BTreeMap::new(),
            scan: None,
        }
    }

    fn find(&mut self, rule: &MapFileConflict) -> Result<Matches, String> {
        let relative = validate_rule(rule)?;
        let exact = self.fingerprint(&relative)?;
        if let Some(hash) = rule.hash.as_deref().map(str::trim) {
            if let Some(fingerprint) = exact.as_ref().filter(|file| matches_hash(file, hash)) {
                return Ok(vec![(relative, fingerprint.clone())]);
            }
            if self.scan.is_none() {
                self.scan = Some(self.scan_plugins());
            }
            let paths = self
                .scan
                .as_ref()
                .expect("scan initialized")
                .as_ref()
                .map_err(Clone::clone)?;
            let matching = paths
                .iter()
                .filter_map(|path| {
                    let Ok(Some(fingerprint)) = self.files.get(path)? else {
                        return None;
                    };
                    matches_hash(fingerprint, hash).then(|| (path.clone(), fingerprint.clone()))
                })
                .collect::<Vec<_>>();
            if !matching.is_empty() {
                return Ok(matching);
            }
        }
        if let Some(fingerprint) = exact
            && same_filename(&relative, rule.filename.trim())
        {
            return Ok(vec![(relative, fingerprint)]);
        }
        Ok(Vec::new())
    }

    pub(super) fn fingerprint(&mut self, relative: &str) -> Result<Option<Fingerprint>, String> {
        self.files
            .entry(relative.to_owned())
            .or_insert_with(|| Self::read(&self.roots, relative))
            .clone()
    }

    fn read(roots: &TransactionRoots, relative: &str) -> Result<Option<Fingerprint>, String> {
        let path = mutations::game(relative).resolve(roots)?;
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(InstallBlock::Unreadable.report("map-file-conflict", relative)),
        }
        let fingerprint = Fingerprint::capture(&path)?;
        match fingerprint {
            Fingerprint::File { .. } => Ok(Some(fingerprint)),
            _ => Err("modChanges.targetChanged".into()),
        }
    }

    fn scan_plugins(&mut self) -> Result<Vec<String>, String> {
        let plugins = mutations::game(PLUGINS_DIR).resolve(&self.roots)?;
        match fs::symlink_metadata(&plugins) {
            Ok(metadata) if metadata.is_dir() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            _ => return Err("recycle.fileOperationFailed".into()),
        }
        let mut paths = Vec::new();
        let mut entries = walkdir::WalkDir::new(plugins)
            .sort_by_file_name()
            .follow_links(false)
            .follow_root_links(false)
            .into_iter();
        while let Some(entry) = entries.next() {
            let entry = entry.map_err(|_| "recycle.fileOperationFailed")?;
            let path = entry.path();
            let relative = inventory::relative(&self.roots.game_root, path)?;
            validate_relative(&relative)?;
            let metadata = fs::symlink_metadata(path).map_err(|_| "recycle.fileOperationFailed")?;
            if is_link(&metadata) || is_map_tree_path(Path::new(&relative)) {
                entries.skip_current_dir();
                continue;
            }
            if metadata.is_file()
                && ordinary_path(&relative)
                && self.fingerprint(&relative)?.is_some()
            {
                paths.push(relative);
            }
        }
        Ok(paths)
    }

    pub(super) fn evaluate(&mut self, rule: &MapFileConflict) -> FileConflictEvaluation {
        let (state, paths) = match self.find(rule) {
            Ok(files) if files.is_empty() => (EvaluationState::Satisfied, Vec::new()),
            Ok(files) => (
                EvaluationState::Conflict,
                files.into_iter().map(|(path, _)| path).collect(),
            ),
            Err(_) => (EvaluationState::Unknown, Vec::new()),
        };
        FileConflictEvaluation {
            rule: rule.clone(),
            state,
            paths,
        }
    }
}

pub(crate) fn filename_paths(relation: &RepositoryRelation) -> Result<Vec<String>, String> {
    use crate::models::RelationKind;
    let invalid = || "recycle.unsafePath".to_owned();
    let filename = relation.filename.as_deref().ok_or_else(invalid)?.trim();
    validate_relative(filename)?;
    if filename.contains(['/', '<', '>', '"', '|', '?', '*'])
        || !matches!(
            relation.kind,
            RelationKind::Requires | RelationKind::Conflicts
        )
        || (relation.optional && relation.kind != RelationKind::Requires)
        || relation.prerelease.is_some()
        || !crate::version_range::VersionRange::parse(&relation.version)
            .is_ok_and(|range| range.is_any())
    {
        return Err(invalid());
    }
    let locations = super::evaluate::conflict_locations(relation).ok_or_else(invalid)?;
    locations
        .into_iter()
        .map(|directory| {
            let path = format!("{directory}/{filename}");
            if !mutations::within(&path, PLUGINS_DIR)
                || Path::new(&path).ancestors().any(is_map_tree_path)
            {
                return Err(invalid());
            }
            Ok(path)
        })
        .collect()
}

pub(super) fn matches_hash(fingerprint: &Fingerprint, hash: &str) -> bool {
    matches!(fingerprint, Fingerprint::File { sha256, .. } if sha256.eq_ignore_ascii_case(hash))
}

pub(super) fn collect(
    session: &PlanSession,
    solved: &Inventory,
) -> Result<Vec<FileConflictRemoval>, String> {
    let mut seen = BTreeSet::new();
    let mut removals = Vec::new();
    let game = &session.trusted.game_root;
    let mut matcher = Matcher::new(game);
    let reachable = reachable_nodes(session, solved);
    let unbound = session.unbound_toggle_roots();
    for node in solved
        .nodes
        .iter()
        .filter(|node| node.enabled && reachable.contains(&node.id))
    {
        let Some(candidate) = node.current.as_ref() else {
            continue;
        };
        let Some(files) = session.trusted.files.get(&node.id) else {
            continue;
        };
        let rules = session
            .selected_map_batches(solved)
            .find_map(|batch| batch.file_conflicts.get(&candidate.id))
            .unwrap_or(&files.file_conflicts);
        let mut hits = Vec::new();
        for rule in rules {
            hits.extend(matcher.find(rule)?);
        }
        for owned in super::evaluate::scoped_relations(node, false).filter(|owned| {
            !unbound.contains(node.id.as_str())
                && owned.relation.kind == crate::models::RelationKind::Conflicts
                && owned.relation.filename.is_some()
        }) {
            for path in filename_paths(&owned.relation)? {
                if let Some(expected) = matcher.fingerprint(&path)?
                    && owned
                        .relation
                        .hash
                        .as_deref()
                        .is_none_or(|hash| matches_hash(&expected, hash))
                {
                    hits.push((path, expected));
                }
            }
        }
        for (path, expected) in hits {
            if !seen.insert(inventory::key(&path)) {
                continue;
            }
            let identity = FileIdentity::capture(&game.join(&path))
                .map_err(|_| InstallBlock::Unreadable.report(&node.id, &path))?
                .ok_or_else(|| InstallBlock::Missing.report(&node.id, &path))?;
            removals.push(FileConflictRemoval {
                node_id: node.id.clone(),
                path,
                expected,
                identity,
            });
        }
    }
    Ok(removals)
}

pub(super) fn reachable_nodes(session: &PlanSession, solved: &Inventory) -> BTreeSet<String> {
    let mut reachable = session
        .request
        .roots
        .iter()
        .map(|root| root.node_id.clone())
        .collect::<BTreeSet<_>>();
    reachable.extend(session.request.repair_dependencies_of.iter().cloned());
    for (before, after) in session.trusted.inventory.nodes.iter().zip(&solved.nodes) {
        if before.current.as_ref().map(|candidate| &candidate.id)
            != after.current.as_ref().map(|candidate| &candidate.id)
            || (!before.enabled && after.enabled)
        {
            reachable.insert(after.id.clone());
        }
    }
    let mut pending = reachable.iter().cloned().collect::<Vec<_>>();
    while let Some(id) = pending.pop() {
        let Some(owner) = solved.nodes.iter().find(|node| node.id == id) else {
            continue;
        };
        for owned in super::evaluate::scoped_relations(owner, false)
            .filter(|owned| super::evaluate::selected_requirement(solved, owner, owned))
        {
            for (index, provider) in super::evaluate::owned_targets(solved, owner, owned, true) {
                if super::evaluate::matches(&owned.relation, provider) == Some(true)
                    && reachable.insert(solved.nodes[index].id.clone())
                {
                    pending.push(solved.nodes[index].id.clone());
                }
            }
        }
    }
    reachable
}

pub(super) fn verify(
    roots: &TransactionRoots,
    session: &PlanSession,
    records: &InstallRecords,
) -> Result<(), String> {
    if session.plan.file_conflict_removals.is_empty() {
        return Ok(());
    }
    let solved = session.solved.as_ref().ok_or("modChanges.notPrepared")?;
    let protected_maps = mutations::map_roots(session, solved)?;
    let resources = MapResources::read(roots)?;
    let registered_plugins = if session
        .plan
        .file_conflict_removals
        .iter()
        .any(|removal| is_mod_file(Path::new(&removal.path)))
    {
        let manifests = mutations::data("manifests").resolve(roots)?;
        crate::level_sets::checked_registered_plugins(&manifests, true).map_err(|_| {
            InstallBlock::MapRecordsUnreadable.report(
                "map-file-conflict",
                crate::level_sets::LEVEL_SET_PLUGIN_REGISTRY,
            )
        })?
    } else {
        Vec::new()
    };
    for removal in &session.plan.file_conflict_removals {
        let relative = &removal.path;
        let node = &removal.node_id;
        if protected_maps
            .iter()
            .any(|map| mutations::paths_overlap(relative, map))
            || Path::new(relative)
                .ancestors()
                .skip(1)
                .any(is_map_tree_path)
        {
            return Err(InstallBlock::MapProtected.report(node, relative));
        }
        let canonical = crate::mods::canonical_dll_name(relative);
        if registered_plugins.iter().any(|plugin| {
            inventory::key(&crate::mods::canonical_dll_name(&plugin.dll))
                == inventory::key(&canonical)
        }) {
            return Err(InstallBlock::MapProtected.report(node, relative));
        }
        if records.claimed_files().any(|(path, _)| {
            mutations::paths_overlap(&canonical, &crate::mods::canonical_dll_name(path))
        }) || resources
            .entries
            .iter()
            .any(|entry| mutations::paths_overlap(relative, &entry.path))
        {
            return Err(InstallBlock::PathOwned.report(node, relative));
        }
        let path = mutations::game(relative).resolve(roots)?;
        let input =
            fs::File::open(&path).map_err(|_| InstallBlock::Unreadable.report(node, relative))?;
        if !has_single_link(&input) {
            return Err(InstallBlock::AliasesOrLink.report(node, relative));
        }
        if FileIdentity::from_file(&input).ok().as_ref() != Some(&removal.identity) {
            return Err("modChanges.targetChanged".into());
        }
    }
    Ok(())
}

pub(super) fn verify_current(
    roots: &TransactionRoots,
    session: &PlanSession,
) -> Result<(), String> {
    if session.plan.file_conflict_removals.is_empty() {
        return Ok(());
    }
    verify(roots, session, &InstallRecords::read(roots, session)?)
}

pub(super) fn exclude_retired(
    removals: &mut Vec<FileConflictRemoval>,
    retirements: &BTreeMap<String, Vec<inventory::RetiredModCopy>>,
) {
    // The same verified original needs one confirmation row and one journal write.
    removals.retain(|removal| {
        let key = inventory::key(&removal.path);
        !retirements.values().flatten().any(|copy| {
            copy.recycle
                && copy.fingerprint == removal.expected
                && inventory::key(&copy.dll_file) == key
                && copy.identities.iter().any(|(target, identity)| {
                    target.root == RootKind::Game
                        && inventory::key(&target.relative) == key
                        && *identity == removal.identity
                })
        })
    });
}

pub(super) fn verify_matches(session: &PlanSession, solved: &Inventory) -> Result<(), String> {
    // The inventory revision uses file metadata. A content-only change can
    // create a hash match and invalidate an approved path fallback.
    let mut current = collect(session, solved).map_err(|_| "modChanges.targetChanged")?;
    exclude_retired(&mut current, &session.plan.retired_mod_copies);
    if current != session.plan.file_conflict_removals {
        return Err("modChanges.targetChanged".into());
    }
    Ok(())
}

pub(super) fn stage(
    state: &crate::app_state::AppState,
    session: &PlanSession,
    roots: &TransactionRoots,
    changes: Vec<OwnedMutation>,
) -> Result<Vec<OwnedMutation>, String> {
    let removals = &session.plan.file_conflict_removals;
    if removals.is_empty() {
        return Ok(changes);
    }
    verify_current(roots, session)?;
    let recycle_root = inventory::relative(&roots.data_root, &state.config.mod_recycle_bin_dir())?;
    let mut batch = Vec::new();
    let mut snapshots = BTreeMap::<&str, Vec<StagedFile>>::new();
    for removal in removals {
        let target = mutations::game(&removal.path);
        let overlaps = |other: &TransactionPath| {
            other.root == RootKind::Game && mutations::paths_overlap(&removal.path, &other.relative)
        };
        if changes.iter().any(|change| match &change.mutation {
            Mutation::File(change) => overlaps(&change.target),
            Mutation::Tree(change) => overlaps(&change.target),
            Mutation::Move(change) => overlaps(&change.from) || overlaps(&change.to),
        }) {
            return Err(InstallBlock::PathCollision.report(&removal.node_id, &removal.path));
        }
        let path = target.resolve(roots)?;
        snapshots
            .entry(&removal.node_id)
            .or_default()
            .push(StagedFile {
                path,
                fingerprint: removal.expected.clone(),
            });
        batch.push(OwnedMutation::new(
            Mutation::File(FileChange {
                target,
                source: None,
                expected: removal.expected.clone(),
                require_single_link: true,
            }),
            [removal.item_key()],
        ));
    }
    let mut result = Vec::new();
    for (node_id, files) in snapshots {
        let name = mutations::node_label(&session.trusted, node_id).to_owned();
        let (id, folder) = crate::recycle_bin::stage_file_snapshot(
            &session.staging,
            &roots.game_root,
            name,
            &files,
            None,
        )?;
        result.push(OwnedMutation::new(
            Mutation::Tree(TreeChange {
                target: mutations::data(&format!("{recycle_root}/{id}")),
                source: Some(StagedTree::capture(folder)?),
                expected: Fingerprint::Missing,
            }),
            removals
                .iter()
                .filter(|removal| removal.node_id == node_id)
                .map(FileConflictRemoval::item_key),
        ));
    }
    result.extend(batch);
    result.extend(changes);
    Ok(result)
}

impl FileConflictRemoval {
    pub(super) fn item_key(&self) -> ItemKey {
        ItemKey::new(&self.node_id, Some(&self.path))
    }

    pub(super) fn original_file(&self) -> (TransactionPath, FileIdentity) {
        (mutations::game(&self.path), self.identity.clone())
    }
}
