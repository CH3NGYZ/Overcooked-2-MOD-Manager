//! An OR requirement does not imply a conflict. A requested group's active
//! providers bring their declared mutual incompatibilities into the plan.
use super::*;

pub(super) struct Member<'a> {
    node: usize,
    plugin: &'a ProvidedPlugin,
    priority: (bool, bool),
}

impl Search<'_, '_> {
    pub(super) fn active_groups<'a>(
        &self,
        state: &'a SearchState,
        protected: &BTreeSet<usize>,
    ) -> Vec<Vec<Member<'a>>> {
        protected
            .iter()
            .flat_map(|&index| {
                let owner = &state.inventory.nodes[index];
                super::super::evaluate::representatives(owner, false)
                    .filter(|rule| !rule.relation.group.is_empty())
                    .filter_map(|rule| {
                        let active = alternatives(owner, rule)
                            .flat_map(|member| {
                                let rule = &member.relation;
                                let providers = targets(&state.inventory, &rule.guid, true);
                                let unique = providers.len() == 1;
                                providers.into_iter().map(move |(node, plugin)| {
                                    let compatible = unique && matches(rule, plugin) == Some(true);
                                    Member {
                                        node,
                                        plugin,
                                        priority: (
                                            compatible,
                                            compatible && rule.install_by_default,
                                        ),
                                    }
                                })
                            })
                            .collect::<Vec<_>>();
                        (active.len() > 1).then_some(active)
                    })
            })
            .collect()
    }
}

/// Compare the declaring plugin to the victim only when both belong to the same
/// active group and the installed target actually matches the conflicting rule.
pub(super) fn priority(
    inventory: &Inventory,
    groups: &[Vec<Member<'_>>],
    owner: usize,
    owned: &OwnedRelation,
) -> Option<Ordering> {
    if groups.is_empty() || owned.relation.guid.trim().is_empty() {
        return None;
    }
    let mut result = None;
    let owner_node = &inventory.nodes[owner];
    for (target, plugin) in owned_targets(inventory, owner_node, owned, true) {
        if !incompatible(owned.relation.kind, matches(&owned.relation, plugin)) {
            continue;
        }
        for group in groups {
            let Some(victim) = group
                .iter()
                .find(|peer| peer.node == target && std::ptr::eq(peer.plugin, plugin))
            else {
                continue;
            };
            for emitter in group.iter().filter(|member| {
                member.node == owner
                    && !same_guid(&member.plugin.guid, &victim.plugin.guid)
                    && owned
                        .owner_guid
                        .as_deref()
                        .is_none_or(|guid| same_guid(guid, &member.plugin.guid))
                    && owned
                        .owner_member_key
                        .as_ref()
                        .is_none_or(|key| member.plugin.member_key.as_ref() == Some(key))
            }) {
                let order = emitter.priority.cmp(&victim.priority);
                // Different relevant groups may prefer opposite survivors. In
                // that case keep the ordinary conflict branch order.
                match result {
                    Some(previous) if previous != order => return Some(Ordering::Equal),
                    _ => result = Some(order),
                }
            }
        }
    }
    result
}
