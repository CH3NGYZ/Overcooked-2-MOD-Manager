use crate::config::{self, explicit_repository};
use crate::mod_changes::{evaluate::same_guid, inventory::TrustedInventory, model::*};
use crate::models::{
    ModDownloadMode, ModRepositoryConfig, Provider, RelationKind, RepositoryRelation,
};
use std::collections::BTreeSet;

/// Probe only unresolved required Release providers in a real map solver trace.
/// A ready solution needs no network, even if other versions remain uncached.
pub(in crate::mod_changes) fn repositories(
    trusted: &TrustedInventory,
    staged_roots: &BTreeSet<String>,
    result: &SolveResult,
) -> Vec<String> {
    if result.status != SolveStatus::Incomplete {
        return Vec::new();
    }
    let mut seen = BTreeSet::new();
    let mut repositories = Vec::new();
    for trace in result
        .blockers
        .iter()
        .filter(|blocker| blocker.incomplete)
        .flat_map(|blocker| &blocker.traces)
    {
        let (Some(root), Some(step)) = (trace.first(), trace.last()) else {
            continue;
        };
        // Explicit map-import roots are staged in the solver inventory, not in
        // the original wire request. Only follow the selected solution trace.
        if !staged_roots.contains(&root.owner_id)
            || !matches!(
                step.state,
                EvaluationState::Missing
                    | EvaluationState::Unknown
                    | EvaluationState::VersionMismatch
            )
        {
            continue;
        }
        let Some(relation) = step.relation.as_ref() else {
            continue;
        };
        let mut applicable = applicable(trusted, relation);
        let Some((anchor, _)) = applicable
            .iter()
            .find(|(_, node)| node.current.is_some())
            .or_else(|| applicable.first())
            .copied()
        else {
            continue;
        };
        applicable.retain(|(repo, _)| {
            repo.id == anchor.id || explicit_repository::same_members(repo, anchor)
        });
        applicable.sort_by_key(|(repo, _)| match repo.provider {
            Provider::Gitcode => 0,
            Provider::Gitee => 1,
            Provider::Github => 2,
        });
        repositories.extend(applicable.into_iter().filter_map(|(repo, node)| {
            (!node.candidates_complete && seen.insert(repo.id.as_str())).then(|| repo.id.clone())
        }));
    }
    repositories
}

pub(in crate::mod_changes) fn applicable<'a>(
    trusted: &'a TrustedInventory,
    relation: &RepositoryRelation,
) -> Vec<(&'a ModRepositoryConfig, &'a ChangeNode)> {
    if relation.kind != RelationKind::Requires
        || relation.optional
        || relation.map_id.is_some()
        || relation.filename.is_some()
    {
        return Vec::new();
    }
    let config = &trusted.config;
    config
        .repositories
        .iter()
        .filter_map(|repo| {
            if repo.download_mode != ModDownloadMode::Release
                || !same_guid(&repo.plugin_guid, &relation.guid)
                || relation
                    .prerelease
                    .is_some_and(|required| !repo.channel.allows_prerelease(required))
                || (config.region != "cn" && repo.provider != Provider::Github)
                || config::unique_mod_repository_by_id(config, &repo.id).is_none()
            {
                return None;
            }
            // Only the solver's inventory can establish an installed binding or a vacant target.
            let node = trusted.inventory.nodes.iter().find(|node| {
                trusted
                    .files
                    .get(&node.id)
                    .and_then(|files| files.summary.repository_id.as_deref())
                    == Some(repo.id.as_str())
                    && node.mutable
            })?;
            if !config::mod_repository_is_available(config, repo, &config.region)
                && !(node.current.is_some() && explicit_repository::selectable(config, repo))
            {
                return None;
            }
            Some((repo, node))
        })
        .collect()
}
