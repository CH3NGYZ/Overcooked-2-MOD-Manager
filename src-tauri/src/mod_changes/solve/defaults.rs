//! Optional defaults extend a valid install plan. They never become runtime constraints.
use super::visit::SearchFailure;
use super::*;

impl Search<'_, '_> {
    pub(super) fn only_adds(before: &SearchState, after: &SearchState) -> bool {
        before
            .inventory
            .nodes
            .iter()
            .zip(&after.inventory.nodes)
            .all(|(old, new)| {
                old.current.is_none() || (old.enabled == new.enabled && old.current == new.current)
            })
    }

    pub(super) fn with_first_install_defaults(
        &mut self,
        state: &SearchState,
    ) -> Result<Option<SearchState>, SearchFailure> {
        if self.policy == DependencyPolicy::MapFilesOnly {
            return Ok(None);
        }
        for (index, node) in state.inventory.nodes.iter().enumerate() {
            if !node.enabled
                || node.kind != NodeKind::Mod
                || self.original.nodes[index].current.is_some()
            {
                continue;
            }
            for owned in scoped_relations(node, false) {
                let rule = &owned.relation;
                if rule.kind != RelationKind::Requires
                    || !rule.optional
                    || !rule.install_by_default
                    || rule.group.is_empty()
                {
                    continue;
                }
                // A change of source can move a previously installed owner to a new node.
                if owned
                    .owner_guid
                    .as_deref()
                    .is_some_and(|guid| !targets(self.original, guid, false).is_empty())
                    || alternatives(node, owned).any(|member| {
                        [self.original, &state.inventory].iter().any(|inventory| {
                            !targets(inventory, &member.relation.guid, false).is_empty()
                        })
                    })
                {
                    continue;
                }
                let issue = super::super::evaluate::evaluate_relation_member(
                    &state.inventory,
                    node,
                    owned,
                    RelationScope::Runtime,
                );
                let mut branches = Vec::new();
                self.provider_branches(state, &issue, &[], &mut branches);
                for mut branch in branches {
                    if !Self::only_adds(state, &branch) {
                        continue;
                    }
                    branch.adding_defaults = true;
                    self.trace
                        .branch(node, "try_first_install_default", Some(rule));
                    match self.visit(branch) {
                        Ok(solution) => return Ok(Some(solution)),
                        Err(SearchFailure::Blocked(_)) => continue,
                        Err(error) => return Err(error),
                    }
                }
                self.trace
                    .branch(node, "skip_unavailable_default", Some(rule));
            }
        }
        Ok(None)
    }
}
