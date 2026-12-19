//! Filename relationships use exact file paths, including the final transaction image.
use super::{
    application_progress::OwnedMutation,
    evaluate::{matches, owned_targets, scoped_relations},
    inventory,
    map_file_conflicts::{self, FileConflictRemoval},
    model::*,
    mutations,
    session::{Payload, PlanSession},
    transaction::*,
};
use crate::models::{RelationKind, RepositoryRelation};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub(super) struct FileProbe {
    roots: TransactionRoots,
    live: BTreeMap<String, Result<bool, String>>,
    fingerprints: BTreeMap<PathBuf, Result<Fingerprint, String>>,
}

impl FileProbe {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            roots: TransactionRoots {
                game_root: root.into(),
                data_root: root.into(),
            },
            live: BTreeMap::new(),
            fingerprints: BTreeMap::new(),
        }
    }

    fn live(&mut self, path: &str, hash: Option<&str>) -> Result<bool, String> {
        if hash.is_some() {
            let path = mutations::game(path).resolve(&self.roots)?;
            return self.at(&path, hash);
        }
        self.live
            .entry(path.into())
            .or_insert_with(|| {
                let path = mutations::game(path).resolve(&self.roots)?;
                regular_file(&path)
            })
            .clone()
    }

    fn at(&mut self, path: &Path, hash: Option<&str>) -> Result<bool, String> {
        let Some(hash) = hash else {
            return regular_file(path);
        };
        match self.fingerprints.entry(path.into()).or_insert_with(|| {
            if regular_file(path)? {
                Fingerprint::capture(path)
            } else {
                Ok(Fingerprint::Missing)
            }
        }) {
            Ok(file) => Ok(map_file_conflicts::matches_hash(file, hash)),
            Err(error) => Err(error.clone()),
        }
    }
}

fn regular_file(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !is_link(&metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err("recycle.unsafePath".into()),
    }
}

fn outcome(
    relation: &RepositoryRelation,
    mut present: impl FnMut(&str, Option<&str>) -> Result<bool, String>,
) -> (EvaluationState, Vec<String>, &'static str) {
    let Ok(candidates) = map_file_conflicts::filename_paths(relation) else {
        return (
            EvaluationState::Unknown,
            Vec::new(),
            "relation_metadata_unknown",
        );
    };
    let mut paths = Vec::new();
    let mut unknown = false;
    for path in candidates {
        match present(&path, relation.hash.as_deref()) {
            Ok(true) => paths.push(path),
            Ok(false) => (),
            Err(_) => unknown = true,
        }
    }
    let (state, reason) = match (relation.kind, paths.is_empty(), unknown) {
        (RelationKind::Requires, _, _) if relation.optional => {
            (EvaluationState::Optional, "optional_requirement")
        }
        (RelationKind::Requires, false, _) | (RelationKind::Conflicts, true, false) => {
            (EvaluationState::Satisfied, "relation_satisfied")
        }
        (RelationKind::Conflicts, false, _) => {
            (EvaluationState::Conflict, "conflicting_file_present")
        }
        (_, _, true) => (EvaluationState::Unknown, "relation_metadata_unknown"),
        _ => (EvaluationState::Missing, "required_file_missing"),
    };
    (state, paths, reason)
}

fn update(
    row: &mut RelationEvaluation,
    present: impl FnMut(&str, Option<&str>) -> Result<bool, String>,
) {
    let (state, paths, reason) = outcome(&row.relation, present);
    row.state = state;
    row.paths = paths;
    row.reason = reason.into();
}

fn rows(evaluations: &mut [NodeEvaluation]) -> impl Iterator<Item = &mut RelationEvaluation> {
    evaluations
        .iter_mut()
        .flat_map(|node| node.runtime.iter_mut().chain(&mut node.readiness))
        .filter(|row| row.relation.filename.is_some())
}

pub(super) fn evaluate_live(evaluations: &mut [NodeEvaluation], root: &Path) {
    let mut probe = FileProbe::new(root);
    for row in rows(evaluations) {
        update(row, |path, hash| probe.live(path, hash));
    }
}

/// Unverified releases can still contain a required asset. Keep the selected
/// branch eligible for download and resolve the exact file endpoints after staging.
pub(super) fn planned_evaluations(
    session: &PlanSession,
    solved: &Inventory,
    evaluations: &mut [NodeEvaluation],
    removals: &[FileConflictRemoval],
) -> Vec<Diagnostic> {
    if rows(evaluations).next().is_none() {
        return Vec::new();
    }
    let relevant = relevant_nodes(session, solved);
    let unbound = session.unbound_toggle_roots();
    let mut removed = removals
        .iter()
        .map(|removal| inventory::key(&removal.path))
        .collect::<BTreeSet<_>>();
    let mut pending = false;
    let mut staged = BTreeMap::new();
    let mut probe = FileProbe::new(&session.trusted.game_root);
    for (original, node) in session.trusted.inventory.nodes.iter().zip(&solved.nodes) {
        let Some(candidate) = &node.current else {
            continue;
        };
        pending |= candidate.verification_pending;
        if let Some(payload) = Payload::verified(
            &session.verified_payloads,
            &session.payloads,
            &node.id,
            &candidate.id,
        ) {
            for source in &payload.files {
                let path = if crate::mods::file_state::is_mod_file(Path::new(source)) {
                    let canonical = crate::mods::canonical_dll_name(source);
                    let key = inventory::key(&canonical);
                    let enabled = candidate
                        .provides
                        .iter()
                        .find(|member| member.member_key.as_deref() == Some(&key))
                        .is_some_and(|member| node.enabled && member.enabled);
                    dll_path(canonical, enabled)
                } else {
                    source.clone()
                };
                staged.insert(inventory::key(&path), payload.stage_root.join(source));
            }
        } else if let Some(previous) = original
            .current
            .as_ref()
            .filter(|previous| previous.id == candidate.id)
            && let Some(files) = session.trusted.files.get(&node.id)
        {
            for physical in &files.summary.members {
                let enabled = |node: &ChangeNode, candidate: &Candidate| {
                    candidate
                        .provides
                        .iter()
                        .find(|member| member.member_key.as_deref() == Some(&physical.key))
                        .map(|member| node.enabled && member.enabled)
                };
                let Some((before, after)) =
                    enabled(original, previous).zip(enabled(node, candidate))
                else {
                    continue;
                };
                if before != after {
                    let canonical = crate::mods::canonical_dll_name(&physical.dll_file);
                    let from = dll_path(canonical.clone(), before);
                    removed.insert(inventory::key(&from));
                    if probe.live(&from, None) == Ok(true)
                        && let Ok(source) = mutations::game(&from).resolve(&probe.roots)
                    {
                        staged.insert(inventory::key(&dll_path(canonical, after)), source);
                    }
                }
            }
        }
    }
    for batch in session.selected_map_batches(solved) {
        staged.extend(
            batch
                .extra_files
                .iter()
                .map(|path| (inventory::key(path), batch.stage_root.join(path))),
        );
        staged.extend(
            batch
                .projected_external_files(solved)
                .map(|(path, source)| (inventory::key(&path), source)),
        );
    }
    let mut blockers = Vec::new();
    for row in rows(evaluations) {
        let prior = outcome(&row.relation, |path, hash| probe.live(path, hash)).0;
        update(row, |path, hash| {
            let key = inventory::key(path);
            if let Some(source) = staged.get(&key) {
                if hash.is_some() {
                    probe.at(source, hash)
                } else {
                    Ok(true)
                }
            } else if removed.contains(&key) {
                Ok(false)
            } else {
                probe.live(path, hash)
            }
        });
        if pending && row.state == EvaluationState::Missing {
            row.state = EvaluationState::Unknown;
            row.reason = "candidate_relations_unknown".into();
            continue;
        }
        if checked_scope(session, row)
            && row.state.is_issue()
            && (prior == EvaluationState::Satisfied
                || (relevant.contains(&row.owner_id) && !unbound.contains(row.owner_id.as_str())))
        {
            blockers.push(Diagnostic {
                code: row.reason.clone(),
                owner_id: Some(row.owner_id.clone()),
                target_guid: None,
                message: problem_message(&row.relation, &row.paths, &row.reason),
                incomplete: row.state == EvaluationState::Unknown,
                traces: vec![vec![DiagnosticStep {
                    owner_id: row.owner_id.clone(),
                    owner_version: None,
                    relation: Some(row.relation.clone()),
                    targets: Vec::new(),
                    state: row.state.clone(),
                    reason: row.reason.clone(),
                }]],
                traces_truncated: false,
            });
        }
    }
    if let Some(blocker) = removed_guid_dependency(session, solved, removals) {
        blockers.push(blocker);
    }
    blockers
}

fn removed_guid_dependency(
    session: &PlanSession,
    solved: &Inventory,
    removals: &[FileConflictRemoval],
) -> Option<Diagnostic> {
    let removed = removals
        .iter()
        .filter(|file| file.path.to_ascii_lowercase().ends_with(".dll"))
        .map(|file| (inventory::key(&file.path), file.path.as_str()))
        .collect::<BTreeMap<_, _>>();
    if removed.is_empty() {
        return None;
    }
    for node in &solved.nodes {
        let readiness =
            !node.enabled && session.request.repair_dependencies_of.as_deref() == Some(&node.id);
        for owned in scoped_relations(node, readiness).filter(|owned| {
            owned.relation.kind == RelationKind::Requires
                && !owned.relation.optional
                && !owned.relation.guid.is_empty()
        }) {
            let mut removed_provider = None;
            let keeps_provider = super::evaluate::alternatives(node, owned).any(|rule| {
                owned_targets(solved, node, rule, true)
                    .into_iter()
                    .any(|(_, member)| {
                        let matched = matches(&rule.relation, member);
                        if let Some(path) =
                            member.member_key.as_ref().and_then(|key| removed.get(key))
                        {
                            if matched != Some(false) {
                                removed_provider = Some(*path);
                            }
                            false
                        } else {
                            matched == Some(true)
                        }
                    })
            });
            if let Some(path) = removed_provider.filter(|_| !keeps_provider) {
                let name = mutations::node_label(&session.trusted, &node.id);
                return Some(Diagnostic {
                    code: "required_plugin_missing".into(),
                    owner_id: Some(node.id.clone()),
                    target_guid: None,
                    message: crate::locale_tag::with_params(
                        "modChanges.conflictingFileRequired",
                        &[("file", path), ("name", name)],
                    ),
                    incomplete: false,
                    traces: Vec::new(),
                    traces_truncated: false,
                });
            }
        }
    }
    None
}

fn problem_message(relation: &RepositoryRelation, paths: &[String], reason: &str) -> String {
    let path = paths
        .first()
        .map(String::as_str)
        .unwrap_or_else(|| relation.target_name());
    let tag = match reason {
        "required_file_missing" => "modChanges.requiredFileMissing",
        "conflicting_file_present" => "modChanges.conflictingFilePresent",
        _ => "modChanges.fileRelationUnknown",
    };
    crate::locale_tag::with_params(tag, &[("file", path)])
}

fn dll_path(canonical: String, enabled: bool) -> String {
    if enabled {
        canonical
    } else {
        crate::mods::disabled_dll_file(&canonical)
    }
}

fn relevant_nodes(session: &PlanSession, solved: &Inventory) -> BTreeSet<String> {
    let mut relevant = map_file_conflicts::reachable_nodes(session, solved);
    for (old, new) in session.trusted.inventory.nodes.iter().zip(&solved.nodes) {
        if old.enabled != new.enabled || old.current != new.current {
            relevant.insert(new.id.clone());
        }
    }
    relevant
}

fn checked_scope(session: &PlanSession, row: &RelationEvaluation) -> bool {
    row.scope == RelationScope::Runtime
        || (row.relation.kind == RelationKind::Requires
            && session.request.repair_dependencies_of.as_deref() == Some(row.owner_id.as_str()))
}

fn changed_path(path: &str, target: &TransactionPath) -> bool {
    target.root == RootKind::Game && mutations::within(path, &target.relative)
}

fn descendant(source: &Path, path: &str, target: &TransactionPath) -> std::path::PathBuf {
    let prefix_depth = target.relative.split('/').count();
    source.join(
        path.split('/')
            .skip(prefix_depth)
            .collect::<std::path::PathBuf>(),
    )
}

fn after(
    probe: &mut FileProbe,
    path: &str,
    hash: Option<&str>,
    changes: &[OwnedMutation],
) -> Result<bool, String> {
    for change in changes.iter().rev() {
        match &change.mutation {
            Mutation::File(change) if changed_path(path, &change.target) => {
                return Ok(
                    inventory::key(path) == inventory::key(&change.target.relative)
                        && change.source.as_ref().is_some_and(|source| {
                            hash.is_none_or(|hash| {
                                map_file_conflicts::matches_hash(&source.fingerprint, hash)
                            })
                        }),
                );
            }
            Mutation::Tree(change) if changed_path(path, &change.target) => {
                return change.source.as_ref().map_or(Ok(false), |source| {
                    probe.at(&descendant(&source.path, path, &change.target), hash)
                });
            }
            Mutation::Move(change) if changed_path(path, &change.to) => {
                return probe.at(
                    &descendant(&change.from.resolve(&probe.roots)?, path, &change.to),
                    hash,
                );
            }
            Mutation::Move(change) if changed_path(path, &change.from) => return Ok(false),
            _ => (),
        }
    }
    probe.live(path, hash)
}

/// Verify the confirmed projection before writes and the actual paths before commit.
pub(super) fn verify(
    session: &PlanSession,
    solved: &Inventory,
    changes: &[OwnedMutation],
) -> Result<(), String> {
    let mut probe = FileProbe::new(&session.trusted.game_root);
    let relevant = relevant_nodes(session, solved);
    let unbound = session.unbound_toggle_roots();
    for row in session
        .plan
        .result
        .evaluations
        .iter()
        .flat_map(|node| node.runtime.iter().chain(&node.readiness))
        .filter(|row| {
            row.relation.filename.is_some()
                && !row.relation.optional
                && checked_scope(session, row)
                && (row.state == EvaluationState::Satisfied
                    || (relevant.contains(&row.owner_id)
                        && !unbound.contains(row.owner_id.as_str())))
        })
    {
        let (state, paths, reason) = outcome(&row.relation, |path, hash| {
            after(&mut probe, path, hash, changes)
        });
        if state.is_issue() {
            return Err(problem_message(&row.relation, &paths, reason));
        }
    }
    Ok(())
}
