use super::model::*;
use crate::models::RelationKind;

mod group_members;

pub(super) const DUPLICATE_ENABLED_PROVIDERS: &str = "duplicate_enabled_providers";

pub(crate) fn same_guid(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

pub(super) fn matches_location(
    relation: &crate::models::RepositoryRelation,
    plugin: &ProvidedPlugin,
) -> Option<bool> {
    if relation.location.is_none()
        && (relation.kind != RelationKind::Conflicts || relation.map_id.is_some())
    {
        return Some(true);
    }
    let path = plugin.member_key.as_deref()?;
    let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
    matches_directory(relation, parent)
}

pub(super) fn matches_directory(
    relation: &crate::models::RepositoryRelation,
    parent: &str,
) -> Option<bool> {
    if relation.location.is_none() {
        return Some(super::mutations::within(
            parent,
            crate::models::DEFAULT_CONFLICT_LOCATION,
        ));
    }
    Some(conflict_locations(relation)?.iter().any(|location| {
        crate::mod_changes::inventory::key(parent) == crate::mod_changes::inventory::key(location)
    }))
}

pub(super) fn conflict_locations(
    relation: &crate::models::RepositoryRelation,
) -> Option<Vec<String>> {
    match &relation.location {
        Some(locations) => crate::models::normalize_conflict_locations(locations),
        None => Some(vec![crate::models::DEFAULT_CONFLICT_LOCATION.to_owned()]),
    }
}

/// None is unknown metadata/syntax; never turn it into a known incompatibility.
pub(crate) fn matches(
    relation: &crate::models::RepositoryRelation,
    plugin: &ProvidedPlugin,
) -> Option<bool> {
    let location_matches = matches_location(relation, plugin);
    if location_matches == Some(false) {
        return Some(false);
    }
    if relation.prerelease.is_some() && plugin.prerelease.is_none() && plugin.version.is_none() {
        return None;
    }
    if relation.prerelease.is_some_and(|wanted| {
        crate::releases::resolve_prerelease(plugin.prerelease, false, plugin.version.as_deref())
            != wanted
    }) {
        return Some(false);
    }
    let range = crate::version_range::VersionRange::parse(&relation.version).ok()?;
    if range.clauses().is_empty() {
        return location_matches;
    }
    let version = plugin.version.as_deref()?;
    if crate::releases::compare_release_versions(version, version).is_none() {
        return None;
    }
    if range
        .clauses()
        .iter()
        .any(|clause| crate::releases::compare_release_versions(version, &clause.version).is_none())
    {
        return None;
    }
    if !range.matches(version, crate::releases::compare_release_versions) {
        return Some(false);
    }
    location_matches
}

pub(super) fn incompatible(kind: RelationKind, matched: Option<bool>) -> bool {
    matches!(
        (kind, matched),
        (RelationKind::Conflicts, Some(true)) | (RelationKind::Compatible, Some(false))
    )
}

pub(crate) fn relation_active(
    candidate: &Candidate,
    owned: &OwnedRelation,
    readiness: bool,
) -> bool {
    if readiness {
        return true;
    }
    if let Some(member) = &owned.owner_member_key {
        return candidate
            .provides
            .iter()
            .any(|plugin| plugin.member_key.as_ref() == Some(member) && plugin.enabled);
    }
    owned.owner_guid.as_deref().is_none_or(|guid| {
        candidate
            .provides
            .iter()
            .any(|plugin| same_guid(&plugin.guid, guid) && plugin.enabled)
    })
}

pub(crate) fn targets<'a>(
    inventory: &'a Inventory,
    guid: &str,
    enabled_only: bool,
) -> Vec<(usize, &'a ProvidedPlugin)> {
    inventory
        .nodes
        .iter()
        .enumerate()
        .flat_map(|(index, node)| {
            node.current.iter().flat_map(move |candidate| {
                candidate.provides.iter().filter_map(move |plugin| {
                    (same_guid(&plugin.guid, guid)
                        && (!enabled_only || (node.enabled && plugin.enabled)))
                        .then_some((index, plugin))
                })
            })
        })
        .collect()
}

pub(crate) fn relation_targets<'a>(
    inventory: &'a Inventory,
    relation: &'a crate::models::RepositoryRelation,
    enabled_only: bool,
) -> Vec<(usize, &'a ProvidedPlugin)> {
    inventory
        .nodes
        .iter()
        .enumerate()
        .flat_map(|(index, node)| {
            node.current.iter().flat_map(move |candidate| {
                candidate_targets(candidate, relation).filter_map(move |plugin| {
                    (!enabled_only || (node.enabled && plugin.enabled)).then_some((index, plugin))
                })
            })
        })
        .collect()
}

pub(crate) fn owned_targets<'a>(
    inventory: &'a Inventory,
    owner: &ChangeNode,
    owned: &'a OwnedRelation,
    enabled_only: bool,
) -> Vec<(usize, &'a ProvidedPlugin)> {
    let relation = &owned.relation;
    let conflicts_with_self = |index: usize, plugin: &ProvidedPlugin| {
        if relation.kind != RelationKind::Conflicts || !std::ptr::eq(&inventory.nodes[index], owner)
        {
            return false;
        }
        let Some(candidate) = owner.current.as_ref() else {
            return false;
        };
        if let Some(member) = &owned.owner_member_key {
            let emitters = candidate
                .provides
                .iter()
                .filter(|plugin| plugin.member_key.as_ref() == Some(member))
                .collect::<Vec<_>>();
            return emitters.len() == 1 && std::ptr::eq(emitters[0], plugin);
        }
        let Some(guid) = &owned.owner_guid else {
            return false;
        };
        let emitters = candidate
            .provides
            .iter()
            .filter(|member| same_guid(&member.guid, guid))
            .collect::<Vec<_>>();
        emitters.len() == 1 && std::ptr::eq(emitters[0], plugin)
    };
    let mut targets = Vec::new();
    for (index, node) in inventory.nodes.iter().enumerate() {
        if let Some(candidate) = &node.current {
            for plugin in candidate_targets(candidate, relation) {
                if (relation.map_id.is_none() || !std::ptr::eq(node, owner))
                    && (!enabled_only || (node.enabled && plugin.enabled))
                    && (relation.location.is_none()
                        || matches_location(relation, plugin) != Some(false))
                    && !conflicts_with_self(index, plugin)
                {
                    targets.push((index, plugin));
                }
            }
        }
    }
    targets
}

pub(super) fn candidate_targets<'a>(
    candidate: &'a Candidate,
    relation: &'a crate::models::RepositoryRelation,
) -> impl Iterator<Item = &'a ProvidedPlugin> {
    candidate
        .map_identity
        .iter()
        .filter(|_| {
            candidate
                .mapid
                .as_deref()
                .zip(relation.map_id.as_deref())
                .is_some_and(|(mapid, target)| same_guid(mapid, target))
        })
        .chain(candidate.provides.iter().filter(|plugin| {
            relation.map_id.is_none()
                && relation.filename.is_none()
                && !relation.guid.is_empty()
                && same_guid(&plugin.guid, &relation.guid)
        }))
}

/// See whether deactivating one physical DLL would remove a required provider.
/// The normal evaluator reports multiple enabled providers as ambiguous. For
/// cleanup, a remaining compatible provider is enough to show no edge was lost.
pub(crate) fn dependent_after_member_removal(
    inventory: &mut Inventory,
    member_key: &str,
    guid: &str,
) -> Result<Option<String>, String> {
    let removed = inventory
        .nodes
        .iter_mut()
        .find_map(|node| {
            if !node.enabled {
                return None;
            }
            let current = node.current.as_mut()?;
            let plugin = current.provides.iter_mut().find(|plugin| {
                plugin.enabled
                    && plugin.member_key.as_deref() == Some(member_key)
                    && same_guid(&plugin.guid, guid)
            })?;
            plugin.enabled = false;
            Some(plugin.clone())
        })
        .ok_or("modChanges.targetChanged")?;
    Ok(inventory
        .nodes
        .iter()
        .filter(|node| node.enabled)
        .find_map(|node| {
            let current = node.current.as_ref()?;
            current
                .relations
                .iter()
                .any(|owned| {
                    let edge = &owned.relation;
                    edge.kind == RelationKind::Requires
                        && !edge.optional
                        && same_guid(&edge.guid, guid)
                        && relation_active(current, owned, false)
                        && matches(edge, &removed) != Some(false)
                        && !alternatives(node, owned).any(|member| {
                            targets(inventory, &member.relation.guid, true)
                                .into_iter()
                                .any(|(_, peer)| matches(&member.relation, peer) == Some(true))
                        })
                })
                .then(|| node.id.clone())
        }))
}

/// Group names belong to the declaring package member, not to the whole inventory.
fn same_group(a: &OwnedRelation, b: &OwnedRelation) -> bool {
    !a.relation.group.is_empty()
        && a.relation.group == b.relation.group
        && a.owner_guid == b.owner_guid
        && a.owner_member_key == b.owner_member_key
}

pub(super) fn alternatives<'a>(
    node: &'a ChangeNode,
    owned: &'a OwnedRelation,
) -> impl Iterator<Item = &'a OwnedRelation> {
    std::iter::once(owned).chain(
        node.current
            .iter()
            .filter(move |_| !owned.relation.group.is_empty())
            .flat_map(|c| &c.relations)
            .filter(move |other| same_group(owned, other) && *other != owned),
    )
}

/// Keep the first declaration's position; the projected rule is the actual provider.
pub(super) fn representatives(
    node: &ChangeNode,
    readiness: bool,
) -> impl Iterator<Item = &OwnedRelation> {
    let mut seen = std::collections::BTreeSet::new();
    scoped_relations(node, readiness).filter(move |owned| {
        owned.relation.group.is_empty()
            || seen.insert((
                &owned.owner_member_key,
                &owned.owner_guid,
                &owned.relation.group,
            ))
    })
}

/// Use the same provider in the transaction closure and the file-conflict check.
pub(super) fn selected_requirement(
    inventory: &Inventory,
    owner: &ChangeNode,
    owned: &OwnedRelation,
) -> bool {
    owned.relation.kind == RelationKind::Requires
        && !owned.relation.optional
        && (owned.relation.group.is_empty()
            || evaluate_relation(inventory, owner, owned, RelationScope::Runtime).relation
                == owned.relation)
}

pub(super) fn evaluate_relation(
    inventory: &Inventory,
    owner: &ChangeNode,
    owned: &OwnedRelation,
    scope: RelationScope,
) -> RelationEvaluation {
    if owned.relation.group.is_empty() {
        return evaluate_relation_member(inventory, owner, owned, scope);
    }
    alternatives(owner, owned)
        .map(|member| evaluate_relation_member(inventory, owner, member, scope.clone()))
        .min_by_key(|row| {
            let rank = match row.state {
                EvaluationState::Satisfied => 0,
                EvaluationState::Unknown => 1,
                EvaluationState::Disabled => 2,
                EvaluationState::VersionMismatch => 3,
                EvaluationState::Optional if !row.targets.is_empty() => 4,
                _ => 5,
            };
            (rank, !row.relation.install_by_default)
        })
        .expect("a group includes its declaring rule")
}

pub(super) fn evaluate_relation_member(
    inventory: &Inventory,
    owner: &ChangeNode,
    owned: &OwnedRelation,
    scope: RelationScope,
) -> RelationEvaluation {
    let relation = &owned.relation;
    if relation.filename.is_some() {
        return RelationEvaluation {
            owner_id: owner.id.clone(),
            relation: relation.clone(),
            scope,
            state: EvaluationState::Unknown,
            targets: Vec::new(),
            paths: Vec::new(),
            reason: "relation_metadata_unknown".into(),
            group_members: Vec::new(),
        };
    }
    let installed = owned_targets(inventory, owner, owned, false);
    let enabled = owned_targets(inventory, owner, owned, true);
    let mut target_ids = installed
        .iter()
        .map(|(index, _)| inventory.nodes[*index].id.clone())
        .collect::<Vec<_>>();
    target_ids.sort();
    target_ids.dedup();
    let states = enabled
        .iter()
        .map(|(index, plugin)| {
            let matched = matches(relation, plugin);
            let awaits_path = relation.kind == RelationKind::Conflicts
                && plugin.member_key.is_none()
                && inventory.nodes[*index]
                    .current
                    .as_ref()
                    .is_some_and(|candidate| candidate.verification_pending);
            // Keep the candidate eligible for download and rerun the solver
            // against the final member paths before preparing mutations.
            if awaits_path && matched.is_none() {
                Some(false)
            } else {
                matched
            }
        })
        .collect::<Vec<_>>();
    let duplicate_provider = enabled.len() > 1;
    let state = if relation.kind == RelationKind::Requires && relation.optional {
        EvaluationState::Optional
    } else if relation.kind == RelationKind::Requires && duplicate_provider {
        EvaluationState::Unknown
    } else {
        match relation.kind {
            RelationKind::Requires if states.contains(&Some(true)) => EvaluationState::Satisfied,
            RelationKind::Requires if states.contains(&None) => EvaluationState::Unknown,
            RelationKind::Requires => {
                if installed
                    .iter()
                    .any(|(_, plugin)| matches(relation, plugin) == Some(true))
                {
                    EvaluationState::Disabled
                } else if installed.is_empty() {
                    EvaluationState::Missing
                } else if installed
                    .iter()
                    .any(|(_, plugin)| matches(relation, plugin).is_none())
                {
                    EvaluationState::Unknown
                } else {
                    EvaluationState::VersionMismatch
                }
            }
            kind if states.iter().any(|matched| incompatible(kind, *matched)) => {
                EvaluationState::Conflict
            }
            _ if states.contains(&None) => EvaluationState::Unknown,
            _ => EvaluationState::Satisfied,
        }
    };
    let reason =
        if duplicate_provider && relation.kind == RelationKind::Requires && !relation.optional {
            DUPLICATE_ENABLED_PROVIDERS
        } else {
            match state {
                EvaluationState::Satisfied => "relation_satisfied",
                EvaluationState::Missing => "required_plugin_missing",
                EvaluationState::Disabled => "required_plugin_disabled",
                EvaluationState::VersionMismatch => "required_version_mismatch",
                EvaluationState::Conflict => "enabled_plugins_incompatible",
                EvaluationState::Unknown => "relation_metadata_unknown",
                EvaluationState::Optional => "optional_requirement",
            }
        };
    RelationEvaluation {
        owner_id: owner.id.clone(),
        relation: relation.clone(),
        scope,
        state,
        targets: target_ids,
        paths: Vec::new(),
        reason: reason.into(),
        group_members: Vec::new(),
    }
}

pub(super) fn scoped_relations(
    node: &ChangeNode,
    readiness: bool,
) -> impl Iterator<Item = &OwnedRelation> {
    node.current.iter().flat_map(move |candidate| {
        candidate.relations.iter().filter(move |owned| {
            (readiness || node.enabled) && relation_active(candidate, owned, readiness)
        })
    })
}

pub(super) fn scoped_evaluations<'a>(
    node: &'a ChangeNode,
    evaluation: &'a NodeEvaluation,
    readiness: bool,
) -> impl Iterator<Item = (&'a OwnedRelation, &'a RelationEvaluation)> {
    let rows = if readiness {
        &evaluation.readiness
    } else {
        &evaluation.runtime
    };
    representatives(node, readiness)
        .zip(rows)
        .map(move |(first, row)| {
            let selected = if first.relation.group.is_empty() || first.relation == row.relation {
                first
            } else {
                alternatives(node, first)
                    .find(|member| member.relation == row.relation)
                    .expect("group evaluation selects one of its declared rules")
            };
            (selected, row)
        })
}

/// Authoritative batch evaluation of installed facts and hypothetical re-enablement.
/// Disabled owners emit readiness diagnostics, never current-runtime constraints.
pub(crate) fn evaluate(inventory: &Inventory) -> Vec<NodeEvaluation> {
    inventory
        .nodes
        .iter()
        .map(|node| NodeEvaluation {
            node_id: node.id.clone(),
            enabled: node.enabled,
            runtime: representatives(node, false)
                .map(|owned| evaluate_relation(inventory, node, owned, RelationScope::Runtime))
                .collect(),
            readiness: representatives(node, true)
                .map(|owned| evaluate_relation(inventory, node, owned, RelationScope::Readiness))
                .collect(),
            metadata_known: node
                .current
                .as_ref()
                .is_none_or(|candidate| candidate.relations_known),
            file_conflicts: Vec::new(),
        })
        .collect()
}

pub(super) fn evaluate_snapshot(inventory: &Inventory) -> Vec<NodeEvaluation> {
    let mut evaluations = evaluate(inventory);
    group_members::project(inventory, &mut evaluations);
    evaluations
}
