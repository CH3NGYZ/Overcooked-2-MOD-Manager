use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct MemberFacts {
    enabled: bool,
    conflicts: HashSet<String>,
}

fn guid_key(guid: &str) -> String {
    guid.trim().to_ascii_lowercase()
}

fn installed_members(node: &ChangeNode) -> impl Iterator<Item = &ProvidedPlugin> {
    node.current
        .iter()
        .flat_map(|candidate| &candidate.provides)
        // A read-only release subject can declare a GUID but cannot provide a DLL.
        .filter(|plugin| plugin.member_key.is_some() && !plugin.guid.trim().is_empty())
}

fn installed_facts(inventory: &Inventory) -> HashMap<String, MemberFacts> {
    let mut facts = HashMap::<String, MemberFacts>::new();
    for node in &inventory.nodes {
        for plugin in installed_members(node) {
            facts.entry(guid_key(&plugin.guid)).or_default().enabled |=
                node.enabled && plugin.enabled;
        }
    }

    for owner in &inventory.nodes {
        for owned in scoped_relations(owner, false) {
            let rule = &owned.relation;
            if rule.kind == RelationKind::Requires
                || rule.map_id.is_some()
                || rule.filename.is_some()
            {
                continue;
            }
            let target = guid_key(&rule.guid);
            if !facts.get(&target).is_some_and(|fact| fact.enabled) {
                continue;
            }
            let mut emitters = installed_members(owner)
                .filter(|plugin| {
                    plugin.enabled
                        && !same_guid(&plugin.guid, &rule.guid)
                        && owned
                            .owner_guid
                            .as_deref()
                            .is_none_or(|guid| same_guid(&plugin.guid, guid))
                        && owned
                            .owner_member_key
                            .as_ref()
                            .is_none_or(|key| plugin.member_key.as_ref() == Some(key))
                })
                .peekable();
            if emitters.peek().is_none()
                || !owned_targets(inventory, owner, owned, true)
                    .into_iter()
                    .any(|(_, plugin)| {
                        plugin.member_key.is_some()
                            && incompatible(rule.kind, matches(rule, plugin))
                    })
            {
                continue;
            }
            // Collapse to GUID peers only after an enabled physical pair is proven.
            for emitter in emitters {
                let source = guid_key(&emitter.guid);
                facts
                    .get_mut(&source)
                    .unwrap()
                    .conflicts
                    .insert(target.clone());
                facts.get_mut(&target).unwrap().conflicts.insert(source);
            }
        }
    }
    facts
}

pub(super) fn project(inventory: &Inventory, evaluations: &mut [NodeEvaluation]) {
    let mut facts = None;
    for (node, evaluation) in inventory.nodes.iter().zip(evaluations) {
        for (readiness, rows) in [
            (false, &mut evaluation.runtime),
            (true, &mut evaluation.readiness),
        ] {
            // The row can select a later provider; its first declaration retains the scope and order.
            for (owned, row) in representatives(node, readiness).zip(rows) {
                if owned.relation.group.is_empty() {
                    continue;
                }
                let facts = facts.get_or_insert_with(|| installed_facts(inventory));
                let group = alternatives(node, owned)
                    .map(|entry| (&entry.relation, guid_key(&entry.relation.guid)))
                    .collect::<Vec<_>>();
                row.group_members = group
                    .iter()
                    .map(|(relation, guid)| {
                        let member = facts.get(guid);
                        let member_owned = alternatives(node, owned)
                            .find(|entry| entry.relation == **relation)
                            .expect("group member must be declared by the same owner");
                        let mut member_owned = member_owned.clone();
                        if member.map(|fact| fact.enabled).unwrap_or(false) {
                            member_owned.relation.optional = false;
                        }
                        let member_evaluation = evaluate_relation_member(
                            inventory,
                            node,
                            &member_owned,
                            if readiness {
                                RelationScope::Readiness
                            } else {
                                RelationScope::Runtime
                            },
                        );
                        GroupMemberEvaluation {
                            relation: (*relation).clone(),
                            installed_enabled: member.map(|fact| fact.enabled),
                            state: Some(member_evaluation.state),
                            targets: Some(member_evaluation.targets),
                            reason: Some(member_evaluation.reason),
                            conflicts_with: member.map_or_else(Vec::new, |fact| {
                                group
                                    .iter()
                                    .filter(|(_, peer)| fact.conflicts.contains(peer))
                                    .map(|(peer, _)| peer.guid.clone())
                                    .collect()
                            }),
                        }
                    })
                    .collect();
            }
        }
    }
}
