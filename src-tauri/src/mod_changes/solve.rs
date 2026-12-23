use super::actions::ActionReasons;
use super::evaluate::{
    alternatives, evaluate, incompatible, matches, matches_directory, matches_location,
    owned_targets, relation_targets, same_guid, scoped_relations, targets,
};
use super::inventory::TrustedInventory;
use super::model::*;
use super::mutations::LooseReleaseSearch;
use super::session::OperationTrace;
use crate::models::{RelationKind, RepositoryRelation};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const MAX_SEARCH_STATES: usize = 30_000;

#[derive(Clone)]
struct SearchState {
    inventory: Inventory,
    decided: BTreeSet<usize>,
    replaced_installed: usize,
    /// Explicit/conflict disablement preserves its immediate reverse cascade.
    disabled_guids: BTreeSet<String>,
    /// Dependency fallback cascades search compatible owner versions before disabling.
    fallback_disabled_guids: BTreeSet<String>,
    reasons: ActionReasons,
    projected_loose_providers: BTreeSet<usize>,
    adding_defaults: bool,
}

#[derive(Clone, Copy)]
enum DisableSource {
    Immediate,
    GroupConflict,
    DependencyFallback,
}

impl DisableSource {
    fn guids(self, state: &mut SearchState) -> &mut BTreeSet<String> {
        match self {
            Self::Immediate => &mut state.disabled_guids,
            Self::GroupConflict | Self::DependencyFallback => &mut state.fallback_disabled_guids,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchPass {
    LimitReplacements(usize),
    CompatibleVersions,
    AllowDependencyDisable,
}

struct Search<'a, 'session> {
    original: &'a Inventory,
    trusted: Option<&'a TrustedInventory>,
    loose_releases: Option<&'a mut LooseReleaseSearch<'session>>,
    /// The adapter proved a specific replacement of these groups, not switches
    /// on their old DLLs or permission to upgrade already satisfied edges.
    replacement_only: BTreeSet<usize>,
    fixed: BTreeSet<usize>,
    roots: BTreeSet<usize>,
    repair_owner: Option<usize>,
    visited: BTreeMap<String, bool>,
    baseline: BTreeSet<String>,
    failure: Option<Diagnostic>,
    failure_traces: diagnostics::FailureTraces,
    default_installs: Vec<String>,
    catalog_unknown: bool,
    fixed_members: BTreeSet<(usize, String)>,
    policy: DependencyPolicy,
    trace: trace::SolveTrace<'a>,
    pass: SearchPass,
    preference_remaining: usize,
    preference_pruned: bool,
    installed_runtimes: BTreeSet<usize>,
    detached_map_members: BTreeSet<usize>,
    map_bundles: map_bundle_switches::MapBundleSwitches,
    map_switches: BTreeSet<usize>,
    runtime_replacement_limit: usize,
    runtime_replacement_pruned: bool,
}

mod defaults;
mod diagnostics;
mod group_conflicts;
mod map_bundle_switches;
mod package_switches;
mod policy;
mod reasons;
mod trace;
mod visit;

pub(crate) use policy::DependencyPolicy;

fn relation_key(owner: &str, relation: &RepositoryRelation) -> String {
    format!(
        "{owner}|{}|{}|{}|{}|{}|{:?}|{:?}|{:?}|{}",
        relation.kind.as_str(),
        relation.guid.to_lowercase(),
        relation
            .map_id
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase(),
        relation
            .filename
            .as_deref()
            .unwrap_or_default()
            .to_lowercase(),
        relation.version,
        relation.prerelease,
        relation.location,
        relation.hash,
        relation.group
    )
}

fn changed(original: &Inventory, current: &Inventory, index: usize) -> bool {
    original.nodes[index].current != current.nodes[index].current
        || original.nodes[index].enabled != current.nodes[index].enabled
}

fn provides(candidate: &Candidate, guid: &str) -> bool {
    candidate
        .provides
        .iter()
        .any(|plugin| same_guid(&plugin.guid, guid))
}

fn required_provider(inventory: &Inventory, relation: &RepositoryRelation) -> Option<usize> {
    if relation.kind == RelationKind::Requires
        && !relation.optional
        && let [(index, plugin)] = relation_targets(inventory, relation, true).as_slice()
        && matches(relation, plugin) == Some(true)
    {
        Some(*index)
    } else {
        None
    }
}

fn preserves_package_identity(current: &Candidate, candidate: &Candidate) -> bool {
    candidate.verification_pending
        || current
            .map_identity
            .as_ref()
            .zip(candidate.map_identity.as_ref())
            .is_some_and(|(left, right)| same_guid(&left.guid, &right.guid))
        // Historical versions can predate optional bundled plugins. The trusted
        // repository plus a surviving GUID identifies the same replacement unit;
        // required retired members are still checked by the whole-graph solver.
        || (current.source_id.as_ref().is_some_and(|source| {
            !source.trim().is_empty() && candidate.source_id.as_ref() == Some(source)
        }) && current
            .provides
            .iter()
            .any(|plugin| !plugin.guid.trim().is_empty() && provides(candidate, &plugin.guid)))
        || current
            .provides
            .iter()
            .filter(|plugin| !plugin.guid.trim().is_empty())
            .all(|plugin| provides(candidate, &plugin.guid))
}

fn ordered_candidates(
    trusted: Option<&TrustedInventory>,
    node: &ChangeNode,
    prefer_installed: bool,
) -> Vec<Candidate> {
    let mut candidates = node
        .candidates
        .iter()
        .filter(|candidate| candidate.installable && !candidate.raw)
        .map(|candidate| package_switches::replacement_candidate(trusted, node, candidate.clone()))
        .collect::<Vec<_>>();
    if let Some(current) = &node.current {
        if !candidates
            .iter()
            .any(|candidate| candidate.id == current.id)
        {
            candidates.push(current.clone());
        }
    }
    candidates.sort_by(|left, right| {
        let current = node.current.as_ref().map(|candidate| &candidate.id);
        let installed_order = (Some(&right.id) == current).cmp(&(Some(&left.id) == current));
        if prefer_installed && installed_order != Ordering::Equal {
            return installed_order;
        }
        if node.kind == NodeKind::Map {
            let bound = node
                .current
                .as_ref()
                .and_then(|candidate| candidate.source_id.as_ref());
            let compare = crate::releases::compare_release_versions(
                right.version.as_deref().unwrap_or(""),
                left.version.as_deref().unwrap_or(""),
            )
            .unwrap_or(Ordering::Equal);
            let source_order =
                (right.source_id.as_ref() == bound).cmp(&(left.source_id.as_ref() == bound));
            let order = compare
                .then(installed_order)
                .then(source_order)
                .then(left.source_id.cmp(&right.source_id));
            if order != Ordering::Equal {
                return order;
            }
        }
        crate::releases::compare_release_versions(
            right
                .tag
                .as_deref()
                .or(right.version.as_deref())
                .unwrap_or(""),
            left.tag
                .as_deref()
                .or(left.version.as_deref())
                .unwrap_or(""),
        )
        .unwrap_or(Ordering::Equal)
        .then(installed_order)
        .then(left.source_id.cmp(&right.source_id))
        .then(left.id.cmp(&right.id))
    });
    candidates.dedup_by(|left, right| left.id == right.id);
    if node.kind == NodeKind::Map
        && let Some(trusted) = trusted
    {
        // Keep the installed copy and other mirrors in their original slots.
        // A single source may deliberately publish 0.7 after 0.69.
        for map in trusted
            .config
            .map_repositories
            .iter()
            .filter(|map| map.asset_versions.len() > 1)
        {
            let slots = candidates
                .iter_mut()
                .filter(|candidate| {
                    candidate.source_id.as_deref() == Some(map.id.as_str())
                        && node
                            .current
                            .as_ref()
                            .is_none_or(|current| current.id != candidate.id)
                })
                .collect::<Vec<_>>();
            if slots.len() < 2 {
                continue;
            }
            let mut ordered = slots
                .iter()
                .map(|candidate| (**candidate).clone())
                .collect::<Vec<_>>();
            ordered.sort_by_cached_key(|candidate| {
                std::cmp::Reverse(
                    map.asset_versions.iter().rposition(|row| {
                        Some(row.mapset_version.trim()) == candidate.tag.as_deref()
                    }),
                )
            });
            for (slot, candidate) in slots.into_iter().zip(ordered) {
                *slot = candidate;
            }
        }
    }
    candidates
}

impl Search<'_, '_> {
    fn readiness(&self, index: usize, node: &ChangeNode) -> bool {
        self.repair_owner == Some(index) && !node.enabled
    }

    fn order(&self, state: &SearchState) -> BTreeMap<usize, usize> {
        let mut distances = self
            .roots
            .iter()
            .map(|index| (*index, 0))
            .collect::<BTreeMap<_, _>>();
        loop {
            let before = distances.len();
            for (index, distance) in distances.clone() {
                let own = state.inventory.nodes[index]
                    .current
                    .iter()
                    .flat_map(|candidate| &candidate.relations)
                    .map(|owned| &owned.relation);
                for (target, node) in state.inventory.nodes.iter().enumerate() {
                    let forward = node
                        .current
                        .iter()
                        .chain(&node.candidates)
                        .any(|candidate| {
                            own.clone().any(|relation| {
                                super::evaluate::candidate_targets(candidate, relation)
                                    .next()
                                    .is_some()
                            })
                        });
                    let reverse = node
                        .current
                        .iter()
                        .flat_map(|candidate| &candidate.relations)
                        .any(|owned| {
                            state.inventory.nodes[index]
                                .current
                                .as_ref()
                                .is_some_and(|candidate| {
                                    super::evaluate::candidate_targets(candidate, &owned.relation)
                                        .next()
                                        .is_some()
                                })
                        });
                    if forward || reverse {
                        distances.entry(target).or_insert(distance + 1);
                    }
                }
            }
            if distances.len() == before {
                break;
            }
        }
        distances
    }

    fn node_order(
        &self,
        state: &SearchState,
        distances: &BTreeMap<usize, usize>,
        index: usize,
    ) -> (usize, String, String) {
        let node = &state.inventory.nodes[index];
        let guid = node
            .current
            .iter()
            .chain(node.candidates.iter())
            .flat_map(|candidate| &candidate.provides)
            .map(|plugin| plugin.guid.trim().to_lowercase())
            .min()
            .unwrap_or_default();
        (
            distances.get(&index).copied().unwrap_or(usize::MAX),
            guid,
            node.id.clone(),
        )
    }

    fn changed_guids(&self, state: &SearchState) -> BTreeSet<(bool, String)> {
        // Runtime constraints observe enabled providers, their versions and
        // prerelease verdicts. Switching one sibling must not pull unrelated
        // baseline errors about every other member of its atomic package in.
        let providers = |inventory: &Inventory| {
            let mut values = BTreeMap::<_, Vec<_>>::new();
            for node in inventory.nodes.iter().filter(|node| node.enabled) {
                if let Some(candidate) = &node.current
                    && let Some(map) = candidate.map_identity.as_ref().filter(|map| map.enabled)
                    && let Some(id) = candidate.mapid.as_deref()
                {
                    values
                        .entry((true, id.trim().to_ascii_lowercase()))
                        .or_default()
                        .push((map.version.clone(), map.prerelease, map.member_key.clone()));
                }
                for plugin in node
                    .current
                    .iter()
                    .flat_map(|candidate| &candidate.provides)
                    .filter(|plugin| plugin.enabled && !plugin.guid.trim().is_empty())
                {
                    values
                        .entry((false, plugin.guid.trim().to_ascii_lowercase()))
                        .or_default()
                        .push((
                            plugin.version.clone(),
                            plugin.prerelease,
                            plugin.member_key.clone(),
                        ));
                }
            }
            for versions in values.values_mut() {
                versions.sort();
            }
            values
        };
        let before = providers(self.original);
        let after = providers(&state.inventory);
        before
            .keys()
            .chain(after.keys())
            .filter(|guid| before.get(*guid) != after.get(*guid))
            .cloned()
            .collect()
    }

    fn protected(&self, state: &SearchState, evaluations: &[NodeEvaluation]) -> BTreeSet<usize> {
        let mut protected = self
            .roots
            .iter()
            .copied()
            .filter(|index| {
                self.repair_owner == Some(*index)
                    || (state.inventory.nodes[*index].enabled
                        && !self.detached_map_members.contains(index))
            })
            .collect::<BTreeSet<_>>();
        loop {
            let previous = protected.len();
            for index in protected.clone() {
                let node = &state.inventory.nodes[index];
                if self.map_switches.contains(&index) && node.enabled {
                    protected.extend(
                        self.map_bundles
                            .members(index)
                            .iter()
                            .copied()
                            .filter(|&member| state.inventory.nodes[member].enabled),
                    );
                }
                for (owned, _) in super::evaluate::scoped_evaluations(
                    node,
                    &evaluations[index],
                    self.readiness(index, node),
                ) {
                    // As in evaluation, a required edge is only satisfied by
                    // a unique enabled provider, regardless of version matches.
                    if let Some(target) = required_provider(&state.inventory, &owned.relation)
                        .or_else(|| self.unconfirmed_provider(state, &owned.relation))
                    {
                        protected.insert(target);
                    }
                }
            }
            if protected.len() == previous {
                break;
            }
        }
        protected
    }

    fn relevant(
        &self,
        state: &SearchState,
        index: usize,
        owned: &OwnedRelation,
        protected: &BTreeSet<usize>,
        changed_guids: &BTreeSet<(bool, String)>,
    ) -> bool {
        let relation = &owned.relation;
        protected.contains(&index)
            || changed(self.original, &state.inventory, index)
            || alternatives(&state.inventory.nodes[index], owned).any(|member| {
                changed_guids.contains(&(
                    member.relation.map_id.is_some(),
                    member.relation.target_name().trim().to_ascii_lowercase(),
                ))
            })
            || !self
                .baseline
                .contains(&relation_key(&state.inventory.nodes[index].id, relation))
            || self.inbound_conflict_for_repair(state, index, owned)
    }

    fn inbound_conflict_for_repair(
        &self,
        state: &SearchState,
        index: usize,
        owned: &OwnedRelation,
    ) -> bool {
        let Some(target) = self
            .repair_owner
            .filter(|&target| state.inventory.nodes[target].enabled)
        else {
            return false;
        };
        let relation = &owned.relation;
        if relation.kind == RelationKind::Requires {
            return false;
        }
        let owner = &state.inventory.nodes[index];
        owned_targets(&state.inventory, owner, owned, true)
            .into_iter()
            .any(|(provider, plugin)| {
                (provider == target || self.map_bundles.owner(provider) == Some(target))
                    && incompatible(relation.kind, matches(relation, plugin))
            })
    }

    fn mark_failure(
        &mut self,
        owner: &ChangeNode,
        relation: Option<&RepositoryRelation>,
        incomplete: bool,
        code: &str,
    ) {
        let mut blocker = diagnostic(code, Some(&owner.id), incomplete);
        blocker.target_guid = relation.map(|relation| relation.target_name().to_owned());
        self.failure = Some(blocker);
    }

    fn with_candidate(
        &mut self,
        state: &SearchState,
        index: usize,
        mut candidate: Candidate,
        relation: Option<&RepositoryRelation>,
        reason: Option<&Arc<ChangeReason>>,
    ) -> Option<SearchState> {
        let mut replaced_installed = state.replaced_installed;
        if let SearchPass::LimitReplacements(limit) = self.pass {
            // In the bounded pass each candidate decision is final on its branch.
            // Switches and new installs do not replace an installed package.
            replaced_installed += usize::from(
                self.original.nodes[index]
                    .current
                    .as_ref()
                    .is_some_and(|installed| installed.id != candidate.id),
            );
            if replaced_installed > limit {
                self.trace.candidate(
                    &state.inventory.nodes[index],
                    &candidate,
                    relation,
                    "skip_replacement_budget",
                );
                self.preference_pruned = true;
                return None;
            }
        }
        let installed = state.inventory.nodes[index].current.as_ref();
        if self.replacement_only.contains(&index) {
            if installed.is_some_and(|current| current.id == candidate.id) {
                self.trace.candidate(
                    &state.inventory.nodes[index],
                    &candidate,
                    relation,
                    "skip_unproven_old_package",
                );
                return None;
            }
            // The combined old group cannot supply switch defaults for its new
            // release. Payload verification preserves eligible real members.
        } else if let Some(current) = installed {
            for plugin in &mut candidate.provides {
                let existing = current
                    .provides
                    .iter()
                    .find(|previous| {
                        plugin.member_key.is_some() && previous.member_key == plugin.member_key
                    })
                    .or_else(|| {
                        current.provides.iter().find(|previous| {
                            !plugin.guid.is_empty() && same_guid(&previous.guid, &plugin.guid)
                        })
                    });
                if let Some(existing) = existing {
                    plugin.enabled = existing.enabled;
                }
            }
        }
        let node = &state.inventory.nodes[index];
        if let Some(relation) = relation {
            if relation.kind == RelationKind::Requires && self.whole_mod_package(node) {
                if !node.enabled {
                    // Re-activating a stopped package enables all its members,
                    // even when a candidate kept their pre-switch logical states.
                    for member in &mut candidate.provides {
                        member.enabled = true;
                    }
                } else {
                    self.enable_required_members(index, node, &mut candidate, relation);
                }
            } else {
                for plugin in &mut candidate.provides {
                    if same_guid(&plugin.guid, &relation.guid)
                        && matches(relation, plugin) == Some(true)
                    {
                        plugin.enabled = true;
                    }
                }
            }
        }
        let mut next = state.clone();
        next.replaced_installed = replaced_installed;
        let keeps_runtime = self.installed_runtimes.contains(&index)
            && self.original.nodes[index]
                .current
                .as_ref()
                .is_some_and(|original| original.id == candidate.id);
        if node.kind == NodeKind::Map {
            if let Some(members) = self
                .trusted
                .and_then(|trusted| trusted.map_release_members.get(&candidate.id))
            {
                let related = Arc::new(ChangeReason {
                    kind: ReasonKind::RequiredBy,
                    related_node_ids: vec![node.id.clone()],
                    target_guid: None,
                    requirement: None,
                    prerelease: None,
                    condition_on_related: false,
                });
                self.map_bundles.select_release(
                    &mut next,
                    index,
                    members,
                    node.enabled,
                    &related,
                    |member| self.fixed.contains(&member) || state.decided.contains(&member),
                )?;
            }
        }
        let enables_installed_map = node.kind == NodeKind::Map
            && !node.enabled
            && installed.is_some_and(|old| old.id == candidate.id);
        next.inventory.nodes[index].current = Some(candidate);
        next.inventory.nodes[index].enabled = true;
        if enables_installed_map {
            self.map_bundles
                .synchronize(&mut next, index, DisableSource::Immediate, |member| {
                    self.fixed.contains(&member) || state.decided.contains(&member)
                })?;
        }
        if !keeps_runtime {
            next.decided.insert(index);
        }
        if let Some(reason) = reason {
            next.reasons.record(
                index,
                &state.inventory.nodes[index],
                &next.inventory.nodes[index],
                reason,
            );
        }
        Some(next)
    }

    fn replacements(
        &mut self,
        state: &SearchState,
        index: usize,
        reason: &Arc<ChangeReason>,
    ) -> Vec<SearchState> {
        let node = &state.inventory.nodes[index];
        if self.fixed.contains(&index) || state.decided.contains(&index) || !node.mutable {
            return Vec::new();
        }
        let trusted = self.trusted;
        let proven_upgrade = self.replacement_only.contains(&index);
        ordered_candidates(self.trusted, node, false)
            .into_iter()
            .filter(|candidate| {
                node.current.as_ref().is_none_or(|current| {
                    candidate.id != current.id
                        && (proven_upgrade
                            || trusted.is_some_and(|trusted| {
                                trusted
                                    .duplicate_releases
                                    .source_switch(&node.id, &candidate.id)
                                    .is_some()
                            })
                            || preserves_package_identity(current, candidate))
                })
            })
            .filter_map(|candidate| {
                self.with_candidate(state, index, candidate, None, Some(reason))
            })
            .collect()
    }

    fn disable(
        &self,
        state: &SearchState,
        index: usize,
        matched: Option<(&RepositoryRelation, &ProvidedPlugin)>,
        reason: &Arc<ChangeReason>,
        protected: &BTreeSet<usize>,
        source: DisableSource,
    ) -> Option<SearchState> {
        let node = &state.inventory.nodes[index];
        if node.is_registered_map_plugin() {
            let owner = self.map_bundles.owner(index)?;
            if self.fixed.contains(&index) || protected.contains(&index) {
                return None;
            }
            return self.disable(state, owner, None, reason, protected, source);
        }
        if self.fixed.contains(&index) || !node.mutable || self.replacement_only.contains(&index) {
            self.trace.branch(node, "skip_protected_switch", None);
            return None;
        }
        let matched = matched.filter(|(relation, _)| {
            relation.location.is_some()
                || (relation.kind == RelationKind::Conflicts
                    && node
                        .current
                        .iter()
                        .flat_map(|candidate| &candidate.provides)
                        .any(|member| matches_location(relation, member) == Some(false)))
                || !self.whole_mod_package(node)
        });
        let mut next = state.clone();
        let disable_guids = match source {
            DisableSource::Immediate => &mut next.disabled_guids,
            DisableSource::GroupConflict | DisableSource::DependencyFallback => {
                &mut next.fallback_disabled_guids
            }
        };
        let target = &mut next.inventory.nodes[index];
        let candidate = target.current.as_mut()?;
        let mut switched = false;
        let whole = matched.is_none_or(|(relation, _)| relation.map_id.is_some());
        for plugin in &mut candidate.provides {
            if plugin.enabled
                && (whole
                    || matched.is_some_and(|(relation, provider)| {
                        same_guid(&plugin.guid, &provider.guid)
                            && (relation.kind != RelationKind::Conflicts
                                || plugin.member_key == provider.member_key)
                    }))
            {
                disable_guids.insert(plugin.guid.trim().to_lowercase());
                plugin.enabled = false;
                switched = true;
            }
        }
        if whole || candidate.provides.iter().all(|plugin| !plugin.enabled) {
            switched |= target.enabled;
            target.enabled = false;
        }
        if !switched {
            return None;
        }
        if protected.contains(&index) {
            // An asset may contain an unrelated conflicting member. Preserve all
            // currently satisfied required edges, rather than protecting every DLL
            // merely because one member provides a required GUID.
            let group_conflict = matches!(source, DisableSource::GroupConflict);
            let disable_node = !next.inventory.nodes[index].enabled;
            // The group-selected provider is not a fixed root. It may give way
            // to a compatible sibling, but never at the expense of a required edge.
            if disable_node && (!group_conflict || node.kind != NodeKind::Mod) {
                self.trace.branch(node, "keep_required_node_enabled", None);
                return None;
            }
            for owner_index in protected {
                if *owner_index == index && disable_node {
                    continue;
                }
                let owner = &state.inventory.nodes[*owner_index];
                for owned in scoped_relations(owner, self.readiness(*owner_index, owner)) {
                    if owned.relation.kind != RelationKind::Requires || owned.relation.optional {
                        continue;
                    }
                    let satisfied = |state: &SearchState| {
                        alternatives(owner, owned).any(|member| {
                            let relation = &member.relation;
                            if group_conflict {
                                required_provider(&state.inventory, relation)
                                    .or_else(|| self.unconfirmed_provider(state, relation))
                                    .is_some()
                            } else {
                                relation_targets(&state.inventory, relation, true)
                                    .iter()
                                    .any(|(_, plugin)| matches(relation, plugin) == Some(true))
                            }
                        })
                    };
                    if satisfied(state) && !satisfied(&next) {
                        self.trace.branch(
                            node,
                            "keep_required_member_enabled",
                            Some(&owned.relation),
                        );
                        return None;
                    }
                }
            }
        }
        next.reasons
            .record(index, node, &next.inventory.nodes[index], reason);
        if node.kind == NodeKind::Map && node.enabled && !next.inventory.nodes[index].enabled {
            self.map_bundles
                .synchronize(&mut next, index, source, |member| {
                    self.fixed.contains(&member) || protected.contains(&member)
                })?;
        }
        Some(next)
    }

    fn may_install_outside_conflict_location(
        &self,
        candidate: &Candidate,
        relation: &RepositoryRelation,
    ) -> bool {
        let target = candidate.source_id.as_deref().and_then(|source_id| {
            self.trusted?
                .config
                .repositories
                .iter()
                .find(|repo| repo.id == source_id)
        });
        let target = target
            .and_then(|repo| crate::models::normalize_conflict_location(&repo.install_target));
        // A ZIP may put the DLL in a child directory, so the repository target
        // can only rule out an escape for a direct DLL asset.
        if !candidate.raw && !candidate.installable {
            return true;
        }
        target.is_none_or(|path| matches_directory(relation, &path) != Some(true))
    }

    fn repair(
        &mut self,
        state: &SearchState,
        owner: usize,
        owned: &OwnedRelation,
        issue: &RelationEvaluation,
        protected: &BTreeSet<usize>,
        group_priority: Option<Ordering>,
    ) -> (Vec<SearchState>, Option<SearchState>) {
        let relation = &issue.relation;
        let disable_source = if group_priority.is_some() {
            DisableSource::GroupConflict
        } else {
            DisableSource::Immediate
        };
        let mut branches = Vec::new();
        let is_conflict_edge = matches!(
            relation.kind,
            RelationKind::Conflicts | RelationKind::Compatible
        );
        let mut incompatible_nodes = Vec::new();
        let owner_node = &state.inventory.nodes[owner];
        if is_conflict_edge {
            let active_targets = scoped_relations(owner_node, self.readiness(owner, owner_node))
                .filter(|owned| owned.relation == *relation)
                .flat_map(|owned| owned_targets(&state.inventory, owner_node, owned, true));
            for (index, plugin) in active_targets {
                if incompatible(relation.kind, matches(relation, plugin)) {
                    incompatible_nodes.push(state.inventory.nodes[index].id.clone());
                    if let Some(next) = self.disable(
                        state,
                        index,
                        Some((relation, plugin)),
                        &reasons::provider_change(&state.inventory, index, issue),
                        protected,
                        disable_source,
                    ) {
                        branches.push(next);
                    }
                }
            }
        }
        let mut owner_branches = Vec::new();
        let owner_reason = reasons::owner_change(
            self.original,
            &state.inventory,
            owner,
            issue,
            &incompatible_nodes,
        );
        let owner_change_known =
            !self.installed_runtimes.contains(&owner) || issue.state != EvaluationState::Unknown;
        // A fixed target can force its conflicting owner off; an explicit
        // disable of a provider can also cascade to its nonrequired owners.
        if owner_change_known
            && (is_conflict_edge
                || relation.kind == RelationKind::Requires
                    && state
                        .disabled_guids
                        .contains(&relation.guid.trim().to_lowercase()))
            && let Some(next) =
                self.disable(state, owner, None, &owner_reason, protected, disable_source)
        {
            owner_branches.push(next);
        }
        // A reverse dependent first explores its own newer compatible historical versions
        // when the changed dependency is fixed by a root choice.
        let fixed_target = self.fixed.iter().any(|index| {
            state.inventory.nodes[*index]
                .current
                .as_ref()
                .is_some_and(|candidate| {
                    super::evaluate::candidate_targets(candidate, relation)
                        .next()
                        .is_some()
                })
        });
        if fixed_target && owner_change_known && owner_node.kind != NodeKind::Map {
            owner_branches.extend(self.replacements(state, owner, &owner_reason))
        }
        if relation.group.is_empty() {
            if group_priority == Some(Ordering::Less) {
                // An incompatibility can be declared by the non-default plugin.
                // The declaration direction must not choose which provider stays on.
                owner_branches.append(&mut branches);
                branches = owner_branches;
            } else {
                branches.extend(owner_branches);
            }
            self.provider_branches(state, issue, &incompatible_nodes, &mut branches);
        } else {
            // Exhaust the alternatives before considering changes to the dependent.
            let mut members: Vec<_> = alternatives(owner_node, owned).collect();
            members.sort_by_key(|member| {
                let installed = relation_targets(&state.inventory, &member.relation, false)
                    .iter()
                    .any(|(_, plugin)| matches(&member.relation, plugin) == Some(true));
                (!installed, !member.relation.install_by_default)
            });
            for member in members {
                let option = super::evaluate::evaluate_relation_member(
                    &state.inventory,
                    owner_node,
                    member,
                    issue.scope.clone(),
                );
                self.provider_branches(state, &option, &[], &mut branches);
            }
            branches.extend(owner_branches);
        }
        if !fixed_target && owner_change_known {
            branches.extend(self.replacements(state, owner, &owner_reason))
        }
        let mut fallback = None;
        // Only a complete version-only search may unlock this second-pass fallback.
        // Never discard a newly installed requirement to make its own install succeed.
        if self.pass == SearchPass::AllowDependencyDisable
            && relation.kind == RelationKind::Requires
            && issue.state != EvaluationState::Unknown
            && self.original.nodes[owner].enabled
            && self.original.nodes[owner].current.is_some()
        {
            let mut installed = state.clone();
            installed.inventory.nodes[owner].current = self.original.nodes[owner].current.clone();
            if let Some(next) = self.disable(
                &installed,
                owner,
                None,
                &owner_reason,
                protected,
                DisableSource::DependencyFallback,
            ) {
                fallback = Some(next);
            }
        }
        (branches, fallback)
    }

    fn provider_branches(
        &mut self,
        state: &SearchState,
        issue: &RelationEvaluation,
        incompatible_nodes: &[String],
        branches: &mut Vec<SearchState>,
    ) {
        let relation = &issue.relation;
        let mut indices = (0..state.inventory.nodes.len()).collect::<Vec<_>>();
        let distances = self.order(state);
        indices.sort_by_key(|index| {
            let installed_match = (!self.policy.prefers_newest()
                || self.installed_runtimes.contains(index))
                && relation.kind == RelationKind::Requires
                && self.original.nodes[*index]
                    .current
                    .iter()
                    .flat_map(|candidate| super::evaluate::candidate_targets(candidate, relation))
                    .any(|plugin| matches(relation, plugin) == Some(true));
            (!installed_match, self.node_order(state, &distances, *index))
        });
        for index in indices {
            let node = &state.inventory.nodes[index];
            if node.is_registered_map_plugin()
                || node.kind == NodeKind::Map
                    && (relation.map_id.is_none()
                        || (relation.kind != RelationKind::Requires && !node.enabled))
            {
                continue;
            }
            // Deciding a package fixes its version, not every sibling's switch.
            // Later requirements may still enable members of that exact candidate.
            if self.repair_owner != Some(index)
                && !self.replacement_only.contains(&index)
                && (self.fixed.contains(&index) || (state.decided.contains(&index) && node.mutable))
                && relation.kind == RelationKind::Requires
                && node.enabled
            {
                if node.current.is_some() {
                    let mut next = state.clone();
                    let actual = next.inventory.nodes[index].current.as_mut().unwrap();
                    if self.enable_required_members(index, node, actual, relation) {
                        next.reasons.record(
                            index,
                            node,
                            &next.inventory.nodes[index],
                            &reasons::provider_change(&state.inventory, index, issue),
                        );
                        branches.push(next);
                    }
                }
                continue;
            }
            if self.fixed.contains(&index) || state.decided.contains(&index) || !node.mutable {
                if self.trace.observing()
                    && node
                        .current
                        .iter()
                        .chain(&node.candidates)
                        .any(|candidate| provides(candidate, &relation.guid))
                {
                    let reason = if self.fixed.contains(&index) {
                        "skip_fixed_provider"
                    } else if state.decided.contains(&index) {
                        "skip_decided_provider"
                    } else if !node.mutable {
                        "skip_immutable_provider"
                    } else {
                        "skip_map_as_automatic_mod_provider"
                    };
                    self.trace.branch(node, reason, Some(relation));
                }
                continue;
            }
            // A switch or installed repair should re-enable a suitable installed
            // provider before downloading a replacement. Mismatches still try
            // compatible releases from newest to oldest.
            let mut reason = None;
            let keep_runtime = self.installed_runtimes.contains(&index);
            for candidate in ordered_candidates(
                self.trusted,
                node,
                keep_runtime || !self.policy.prefers_newest(),
            ) {
                // Consolidation supplies one candidate, already authorized by
                // physical Release evidence. Its verified core can have a wholly
                // different GUID; the solver still checks actual providers.
                let proven_upgrade = self.replacement_only.contains(&index)
                    && node
                        .current
                        .as_ref()
                        .is_some_and(|old| old.id != candidate.id);
                if node.current.as_ref().is_some_and(|current| {
                    !proven_upgrade
                        && !self.trusted.is_some_and(|trusted| {
                            trusted
                                .duplicate_releases
                                .source_switch(&node.id, &candidate.id)
                                .is_some()
                        })
                        && !preserves_package_identity(current, &candidate)
                }) {
                    if self.trace.observing()
                        && (provides(&candidate, &relation.guid)
                            || node
                                .current
                                .as_ref()
                                .is_some_and(|current| provides(current, &relation.guid)))
                    {
                        self.trace.candidate(
                            node,
                            &candidate,
                            Some(relation),
                            "skip_package_identity_changed",
                        );
                    }
                    continue;
                }
                let retires_conflicting_provider = proven_upgrade
                    && relation.kind == RelationKind::Conflicts
                    && incompatible_nodes.contains(&node.id)
                    && !provides(&candidate, &relation.guid);
                if keep_runtime
                    && node.current.as_ref().is_some_and(|current| {
                        current.id != candidate.id
                            && current.provides.iter().any(|member| {
                                same_guid(&member.guid, &relation.guid)
                                    && matches(relation, member).is_none()
                            })
                    })
                {
                    self.trace.candidate(
                        node,
                        &candidate,
                        Some(relation),
                        "keep_runtime_until_mismatch_confirmed",
                    );
                    continue;
                }
                if !retires_conflicting_provider
                    && !super::evaluate::candidate_targets(&candidate, relation).any(|plugin| {
                        match relation.kind {
                            RelationKind::Conflicts => {
                                matches(relation, plugin) == Some(false)
                                    || (candidate.verification_pending
                                        && plugin.member_key.is_none()
                                        && matches_location(relation, plugin).is_none()
                                        && self.may_install_outside_conflict_location(
                                            &candidate, relation,
                                        ))
                            }
                            _ => matches(relation, plugin) == Some(true),
                        }
                    })
                {
                    if provides(&candidate, &relation.guid)
                        || node
                            .current
                            .as_ref()
                            .is_some_and(|old| provides(old, &relation.guid))
                    {
                        self.trace
                            .candidate(node, &candidate, Some(relation), "provider_mismatch");
                    }
                    continue;
                }
                self.trace
                    .candidate(node, &candidate, Some(relation), "try_provider");
                branches.extend(self.with_candidate(
                    state,
                    index,
                    candidate,
                    (relation.kind == RelationKind::Requires).then_some(relation),
                    Some(reason.get_or_insert_with(|| {
                        reasons::provider_change(&state.inventory, index, issue)
                    })),
                ));
            }
        }
    }
}

fn diagnostic(code: &str, owner: Option<&str>, incomplete: bool) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        owner_id: owner.map(str::to_string),
        target_guid: None,
        message: code.into(),
        incomplete,
        traces: Vec::new(),
        traces_truncated: false,
    }
}

/// Pure planner; adapters own snapshots, repository policy and actual-asset verification.
#[cfg(test)]
pub(crate) fn solve(inventory: &Inventory, request: &ChangeRequest) -> SolveResult {
    solve_with_inventory(inventory, request).0
}

/// Execution adapters consume the exact solved package/member states, never replay
/// presentation actions to reconstruct a subtly different installed inventory.
#[cfg(test)]
pub(crate) fn solve_with_inventory(
    inventory: &Inventory,
    request: &ChangeRequest,
) -> (SolveResult, Option<Inventory>) {
    let policy = DependencyPolicy::for_plan(inventory, request, false);
    solve_with_policy(
        inventory,
        request,
        None,
        None,
        policy,
        Default::default(),
        None,
    )
    .expect("an inventory-only solve cannot check disk ownership")
}

pub(super) fn solve_with_policy(
    inventory: &Inventory,
    request: &ChangeRequest,
    trusted: Option<&TrustedInventory>,
    loose_releases: Option<&mut LooseReleaseSearch<'_>>,
    policy: DependencyPolicy,
    detached_map_members: BTreeSet<&str>,
    operation: Option<&OperationTrace<'_>>,
) -> Result<(SolveResult, Option<Inventory>), String> {
    let failure = |blocker: Diagnostic| SolveResult {
        default_installs: Vec::new(),
        status: if blocker.incomplete {
            SolveStatus::Incomplete
        } else {
            SolveStatus::Unsatisfiable
        },
        actions: Vec::new(),
        evaluations: evaluate(inventory),
        blockers: vec![blocker],
        notices: Vec::new(),
        impacts: Vec::new(),
    };
    match solve_inner(
        inventory,
        request,
        trusted,
        loose_releases,
        policy,
        detached_map_members,
        operation,
    ) {
        Ok((result, solved)) => Ok((result, Some(solved))),
        Err(SolveError::Graph(blocker)) => Ok((failure(*blocker), None)),
        Err(SolveError::Ownership(message)) => Err(message),
    }
}

enum SolveError {
    Graph(Box<Diagnostic>),
    Ownership(String),
}

impl From<Diagnostic> for SolveError {
    fn from(blocker: Diagnostic) -> Self {
        Self::Graph(Box::new(blocker))
    }
}

fn solve_inner<'a>(
    inventory: &'a Inventory,
    request: &ChangeRequest,
    trusted: Option<&'a TrustedInventory>,
    loose_releases: Option<&'a mut LooseReleaseSearch<'_>>,
    policy: DependencyPolicy,
    detached_map_members: BTreeSet<&str>,
    operation: Option<&'a OperationTrace<'a>>,
) -> Result<(SolveResult, Inventory), SolveError> {
    let trace = trace::SolveTrace::new(operation);
    let replacement_only = |id: &str| {
        trusted.is_some_and(|trusted| {
            trusted
                .duplicate_releases
                .upgrades
                .get(id)
                .is_some_and(|upgrade| upgrade.source_switch.is_none())
        })
    };
    let mut state = SearchState {
        inventory: inventory.clone(),
        decided: BTreeSet::new(),
        replaced_installed: 0,
        disabled_guids: BTreeSet::new(),
        fallback_disabled_guids: BTreeSet::new(),
        reasons: ActionReasons::default(),
        projected_loose_providers: BTreeSet::new(),
        adding_defaults: false,
    };
    let mut roots = BTreeSet::new();
    let map_bundles = map_bundle_switches::MapBundleSwitches::installed(inventory, trusted);
    // Repair keeps the owner's version and switches fixed. Only maps can be
    // repaired while disabled; a disabled MOD is checked when it is enabled.
    let repair_owner = match request.repair_dependencies_of.as_deref() {
        Some(id) => {
            if !request.roots.is_empty() {
                return Err(diagnostic("contradictory_roots", Some(id), false).into());
            }
            let index = inventory
                .nodes
                .iter()
                .position(|node| node.id == id && node.can_repair_dependencies())
                .ok_or_else(|| diagnostic("root_missing", Some(id), true))?;
            trace.branch(
                &inventory.nodes[index],
                "repair_installed_keep_version_and_switches",
                None,
            );
            roots.insert(index);
            state.decided.insert(index);
            Some(index)
        }
        None => None,
    };
    let mut seen_roots = BTreeMap::new();
    let mut map_switches = BTreeSet::new();
    let mut map_replacements = BTreeSet::new();
    let requested = reasons::requested();
    for root in &request.roots {
        let Some(index) = state
            .inventory
            .nodes
            .iter()
            .position(|node| node.id == root.node_id)
        else {
            return Err(diagnostic("root_missing", Some(&root.node_id), true).into());
        };
        let root_key = (&root.node_id, &root.member_key);
        if seen_roots
            .insert(root_key, root)
            .is_some_and(|previous| previous != root)
        {
            return Err(diagnostic("contradictory_roots", Some(&root.node_id), false).into());
        }
        let node = &mut state.inventory.nodes[index];
        let before = node.clone();
        trace.root(&inventory.nodes[index], root);
        if (root.member_key.is_some()
            && trusted.is_some_and(|trusted| trusted.atomic_mod_package(&node.id)))
            || (replacement_only(&node.id)
                && (!root.enabled
                    || root.member_key.is_some()
                    || !node
                        .candidates
                        .iter()
                        .any(|candidate| Some(&candidate.id) == root.candidate_id.as_ref())))
            || !node.mutable
                && (root.candidate_id.is_some()
                    || node.enabled != root.enabled
                    || root.member_key.is_some()
                    || node.kind == NodeKind::Map)
        {
            return Err(diagnostic("root_ownership_unsafe", Some(&node.id), true).into());
        }
        if let Some(id) = &root.candidate_id {
            let Some(candidate) = node
                .current
                .iter()
                .chain(node.candidates.iter())
                .find(|candidate| &candidate.id == id)
                .cloned()
            else {
                return Err(diagnostic("root_candidate_missing", Some(&node.id), true).into());
            };
            if node
                .current
                .as_ref()
                .is_none_or(|current| current.id != candidate.id)
                && !candidate.installable
            {
                return Err(
                    diagnostic("root_candidate_not_installable", Some(&node.id), true).into(),
                );
            }
            node.current = Some(package_switches::replacement_candidate(
                trusted, node, candidate,
            ));
        }
        let Some(candidate) = node.current.as_mut() else {
            return Err(diagnostic("root_candidate_missing", Some(&node.id), true).into());
        };
        if let Some(member) = &root.member_key {
            let Some(plugin) = candidate
                .provides
                .iter_mut()
                .find(|plugin| plugin.member_key.as_ref() == Some(member))
            else {
                return Err(diagnostic("root_member_missing", Some(&node.id), true).into());
            };
            plugin.enabled = root.enabled;
            if root.enabled {
                node.enabled = true
            }
        } else {
            node.enabled = root.enabled;
            if root.enabled && root.candidate_id.is_none() {
                for plugin in &mut candidate.provides {
                    plugin.enabled = true
                }
            }
        }
        if !root.enabled && (root.candidate_id.is_none() || before.enabled) {
            let disabled = if root.candidate_id.is_some() {
                before.current.as_ref()
            } else {
                Some(&*candidate)
            };
            for plugin in disabled.into_iter().flat_map(|current| &current.provides) {
                if (root.candidate_id.is_none() || plugin.enabled)
                    && (root.member_key.is_none() || root.member_key == plugin.member_key)
                {
                    state
                        .disabled_guids
                        .insert(plugin.guid.trim().to_lowercase());
                }
            }
        }
        state.decided.insert(index);
        roots.insert(index);
        if node.kind == NodeKind::Map && root.member_key.is_none() {
            if root.candidate_id.is_none() {
                map_switches.insert(index);
            } else if before.current.is_some() && before.current != node.current {
                map_replacements.insert(index);
            }
        }
        state.reasons.record(index, &before, node, &requested);
    }
    // Explicit imports pin every incoming external DLL as a root. A registered
    // member omitted by the replacement is recycled with the old map batch.
    for owner in map_replacements {
        for &member in map_bundles.members(owner) {
            let node = &mut state.inventory.nodes[member];
            if roots.contains(&member) || node.current.is_none() {
                continue;
            }
            if !node.mutable {
                return Err(diagnostic("root_ownership_unsafe", Some(&node.id), true).into());
            }
            node.current = None;
            node.enabled = false;
            state.decided.insert(member);
        }
    }
    for &index in &map_switches {
        if map_bundles
            .synchronize(&mut state, index, DisableSource::Immediate, |member| {
                roots.contains(&member)
            })
            .is_none()
        {
            return Err(diagnostic(
                "root_ownership_unsafe",
                Some(&inventory.nodes[index].id),
                true,
            )
            .into());
        }
    }
    // Whole-package and member intents can overlap. Check their combined state
    // instead of letting the order of the user's batch silently decide the root.
    for root in &request.roots {
        let node = state
            .inventory
            .nodes
            .iter()
            .find(|node| node.id == root.node_id)
            .unwrap();
        let candidate = node.current.as_ref().unwrap();
        let identity_matches = root
            .candidate_id
            .as_ref()
            .is_none_or(|id| candidate.id == *id);
        let enabled_matches =
            root.member_key
                .as_ref()
                .map_or(node.enabled == root.enabled, |member| {
                    candidate
                        .provides
                        .iter()
                        .find(|plugin| plugin.member_key.as_ref() == Some(member))
                        .is_some_and(|plugin| {
                            plugin.enabled == root.enabled && (!root.enabled || node.enabled)
                        })
                });
        if !identity_matches || !enabled_matches {
            return Err(diagnostic("contradictory_roots", Some(&node.id), false).into());
        }
    }
    let baseline = evaluate(inventory)
        .iter()
        .flat_map(|evaluation| {
            evaluation
                .runtime
                .iter()
                .filter(|issue| issue.state.is_issue())
                .map(|issue| relation_key(&issue.owner_id, &issue.relation))
        })
        .collect();
    let fixed_members = request
        .roots
        .iter()
        .filter_map(|root| {
            Some((
                inventory
                    .nodes
                    .iter()
                    .position(|node| node.id == root.node_id)?,
                root.member_key.clone()?,
            ))
        })
        .collect();
    let installed_runtimes = policy::installed_runtime_nodes(inventory, &roots);
    let detached_map_members = roots
        .iter()
        .copied()
        .filter(|index| detached_map_members.contains(inventory.nodes[*index].id.as_str()))
        .collect();
    let mut search = Search {
        original: inventory,
        trusted,
        loose_releases,
        replacement_only: inventory
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| replacement_only(&node.id).then_some(index))
            .collect(),
        fixed: roots.clone(),
        roots,
        repair_owner,
        fixed_members,
        visited: BTreeMap::new(),
        baseline,
        failure: None,
        failure_traces: diagnostics::FailureTraces::default(),
        default_installs: Vec::new(),
        catalog_unknown: inventory.nodes.iter().any(|node| !node.candidates_complete),
        policy,
        trace,
        pass: SearchPass::CompatibleVersions,
        preference_remaining: MAX_SEARCH_STATES,
        preference_pruned: false,
        installed_runtimes,
        detached_map_members,
        map_bundles,
        map_switches,
        runtime_replacement_limit: 0,
        runtime_replacement_pruned: false,
    };
    let solution = match search.find_solution(&state) {
        Ok(solution) => solution,
        Err(visit::SearchFailure::Ownership(message)) => {
            return Err(SolveError::Ownership(message));
        }
        Err(visit::SearchFailure::Blocked(incomplete)) => {
            let mut blocker = search
                .failure
                .unwrap_or_else(|| diagnostic("search_exhausted", None, incomplete));
            blocker.incomplete |= incomplete;
            search.failure_traces.attach(&mut blocker);
            return Err(blocker.into());
        }
    };
    let actions = super::actions::build_actions(
        inventory,
        &solution.inventory,
        &solution.reasons,
        &solution.projected_loose_providers,
    );
    let mut impacts = solution
        .inventory
        .nodes
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            !solution.projected_loose_providers.contains(index)
                && changed(inventory, &solution.inventory, *index)
        })
        .map(|(_, node)| node.id.clone())
        .collect::<Vec<_>>();
    impacts.extend(
        state
            .inventory
            .nodes
            .iter()
            .enumerate()
            .filter(|(index, _)| search.roots.contains(index))
            .map(|(_, node)| node.id.clone()),
    );
    impacts.sort();
    impacts.dedup();
    let evaluations = evaluate(&solution.inventory);
    let notices = search.unconfirmed_notices(&solution, &evaluations);
    search.trace.solution(&search, &solution, &evaluations);
    Ok((
        SolveResult {
            status: SolveStatus::Ready,
            actions,
            evaluations,
            blockers: Vec::new(),
            notices,
            impacts,
            default_installs: search.default_installs,
        },
        solution.inventory,
    ))
}
