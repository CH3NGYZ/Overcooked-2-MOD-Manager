use super::{
    evaluate::evaluate,
    inventory_maps,
    model::*,
    solve::{solve, solve_with_inventory},
};
use crate::models::{RelationKind, RepositoryRelation};

fn relation(kind: RelationKind, guid: &str, version: &str) -> OwnedRelation {
    OwnedRelation {
        owner_member_key: None,
        owner_guid: None,
        relation: RepositoryRelation {
            kind,
            guid: guid.into(),
            map_id: None,
            filename: None,
            hash: None,
            version: version.into(),
            prerelease: None,
            location: None,
            optional: false,
            group: String::new(),
            install_by_default: false,
        },
    }
}

fn candidate(guid: &str, version: &str, relations: Vec<OwnedRelation>) -> Candidate {
    Candidate {
        id: format!("{guid}@{version}"),
        source_id: Some(guid.into()),
        tag: Some(format!("v{version}")),
        version: Some(version.into()),
        map_identity: None,
        mapid: None,
        provides: vec![ProvidedPlugin {
            member_key: Some(format!("BepInEx/plugins/{guid}.dll")),
            guid: guid.into(),
            version: Some(version.into()),
            prerelease: None,
            enabled: true,
        }],
        relations,
        relations_known: true,
        installable: true,
        raw: false,
        verification_pending: false,
    }
}

#[test]
fn only_explicit_map_ids_satisfy_map_dependencies() {
    let mut map = candidate("Author|Map|中文名", "1.0", vec![]);
    map.map_identity = map.provides.pop();
    let mut rule = relation(RelationKind::Requires, "", ">=1").relation;
    rule.map_id = Some("Author|Map|中文名".into());
    assert_eq!(super::evaluate::candidate_targets(&map, &rule).count(), 0);
    map.mapid = Some("fixture.maps.Äbc".into());
    assert_eq!(super::evaluate::candidate_targets(&map, &rule).count(), 0);
    rule.map_id = Some("FIXTURE.maps.ÄBC".into());
    assert_eq!(super::evaluate::candidate_targets(&map, &rule).count(), 1);
    rule.map_id = Some("fixture.maps.äbc".into());
    assert_eq!(super::evaluate::candidate_targets(&map, &rule).count(), 0);
}

fn node(guid: &str, current: Option<Candidate>, candidates: Vec<Candidate>) -> ChangeNode {
    ChangeNode {
        id: guid.into(),
        kind: NodeKind::Mod,
        enabled: current.is_some(),
        current,
        mutable: true,
        candidates,
        candidates_complete: true,
    }
}

fn intent(node_id: &str, candidate_id: Option<String>, enabled: bool) -> ChangeRequest {
    ChangeRequest {
        roots: vec![RootIntent {
            node_id: node_id.into(),
            candidate_id,
            enabled,
            member_key: None,
        }],
        ..Default::default()
    }
}

fn action_for<'a>(result: &'a SolveResult, id: &str, kind: ActionKind) -> &'a ChangeAction {
    result
        .actions
        .iter()
        .find(|action| action.node_id == id && action.kind == kind)
        .unwrap_or_else(|| panic!("missing {id} {kind:?}: {result:?}"))
}

mod constraints;
mod diagnostics;
mod evaluation;
mod maps;
mod members;
mod runtime_policy;
mod solver;

mod dependency_groups {
    use super::*;

    fn choices(optional: bool) -> Vec<OwnedRelation> {
        [("sorting", ">=1.15.1", false), ("browser", "", true)]
            .into_iter()
            .map(|(guid, version, default)| {
                let mut edge = relation(RelationKind::Requires, guid, version);
                edge.relation.group = "level_browser".into();
                edge.relation.optional = optional;
                edge.relation.install_by_default = default;
                edge
            })
            .collect()
    }

    #[test]
    fn grouped_providers_are_scoped_to_the_declaring_member() {
        let mut rules = choices(false);
        for rule in &mut rules {
            rule.owner_member_key = Some("first.dll".into());
        }
        let mut second = choices(false);
        for rule in &mut second {
            rule.owner_member_key = Some("second.dll".into());
            rule.relation.guid.push_str("-other");
        }
        rules.extend(second);
        let mut owner = candidate("one", "1.0", rules);
        owner.provides[0].member_key = Some("first.dll".into());
        let mut sibling = candidate("two", "1.0", vec![]).provides.remove(0);
        sibling.member_key = Some("second.dll".into());
        owner.provides.push(sibling);
        let inventory = Inventory {
            nodes: vec![
                node("one", Some(owner), vec![]),
                node("browser", Some(candidate("browser", "1.0", vec![])), vec![]),
            ],
        };
        let evaluations = evaluate(&inventory);
        assert_eq!(evaluations[0].runtime.len(), 2);
        assert_eq!(evaluations[0].runtime[0].state, EvaluationState::Satisfied);
        assert_eq!(evaluations[0].runtime[1].state, EvaluationState::Missing);
    }

    #[test]
    fn removing_one_matching_member_preserves_a_required_alternative() {
        let mut solved = install(&graph(false), 0);
        let mut other = solved.nodes[2].candidates[0].clone();
        other.relations.clear();
        solved.nodes[2].current = Some(other);
        solved.nodes[2].enabled = true;
        let path = solved.nodes[1].current.as_ref().unwrap().provides[0]
            .member_key
            .clone()
            .unwrap();
        assert_eq!(
            crate::mod_changes::evaluate::dependent_after_member_removal(
                &mut solved,
                &path,
                "browser"
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn an_existing_compatible_nondefault_satisfies_the_required_group() {
        let mut inventory = graph(false);
        inventory.nodes[2].current = Some(inventory.nodes[2].candidates[0].clone());
        inventory.nodes[2].enabled = true;
        let solved = install(&inventory, 0);
        assert!(solved.nodes[1].current.is_none());
        assert_eq!(solved.nodes[2], inventory.nodes[2]);
        assert_eq!(
            evaluate(&solved)[0].runtime[0].state,
            EvaluationState::Satisfied
        );
    }

    #[test]
    fn a_default_with_its_own_prerequisite_does_not_make_it_mandatory() {
        let mut inventory = graph(true);
        inventory.nodes[1].candidates[0].relations.push(relation(
            RelationKind::Requires,
            "helper",
            "",
        ));
        let solved = install(&inventory, 0);
        assert!(solved.nodes[1].current.is_none());
        inventory.nodes.push(node(
            "helper",
            None,
            vec![candidate("helper", "1.0", vec![])],
        ));
        let root = &inventory.nodes[0];
        let request = intent(&root.id, Some(root.candidates[0].id.clone()), true);
        let (result, solved) = solve_with_inventory(&inventory, &request);
        assert_eq!(result.status, SolveStatus::Ready);
        assert_eq!(result.default_installs, ["browser", "helper"]);
        assert!(solved.unwrap().nodes[4].enabled);
    }

    fn graph(optional: bool) -> Inventory {
        let mut rules = choices(optional);
        rules.insert(1, relation(RelationKind::Requires, "fix", ">=1"));
        let diy = candidate("diy", "1.0", rules);
        let browser = candidate(
            "browser",
            "1.0",
            vec![relation(RelationKind::Conflicts, "sorting", "")],
        );
        let sorting = candidate(
            "sorting",
            "1.16.0",
            vec![
                relation(RelationKind::Requires, "diy", ""),
                relation(RelationKind::Conflicts, "browser", ""),
            ],
        );
        Inventory {
            nodes: vec![
                node("diy", None, vec![diy]),
                node("browser", None, vec![browser]),
                node("sorting", None, vec![sorting]),
                node("fix", None, vec![candidate("fix", "1.0", vec![])]),
            ],
        }
    }

    fn install(inventory: &Inventory, index: usize) -> Inventory {
        let target = &inventory.nodes[index];
        let request = intent(&target.id, Some(target.candidates[0].id.clone()), true);
        let (result, solved) = solve_with_inventory(inventory, &request);
        assert_eq!(result.status, SolveStatus::Ready, "{result:?}");
        solved.unwrap()
    }

    #[test]
    fn fresh_install_adds_the_default_and_preserves_independent_requirements() {
        let solved = install(&graph(true), 0);
        assert!(solved.nodes[1].enabled && solved.nodes[3].enabled);
        assert!(solved.nodes[2].current.is_none());
        let evaluations = evaluate(&solved);
        let rows = &evaluations[0].runtime;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].relation.guid, "browser");
        assert_eq!(rows[1].relation.guid, "fix");
        assert!(rows.iter().all(|row| !row.state.is_issue()));
    }

    #[test]
    fn map_bringing_in_a_new_runtime_also_gets_the_default() {
        let mut inventory = graph(true);
        let mut map = node(
            "map",
            None,
            vec![candidate(
                "map",
                "1.0",
                vec![relation(RelationKind::Requires, "diy", "")],
            )],
        );
        map.kind = NodeKind::Map;
        inventory.nodes.push(map);
        let solved = install(&inventory, 4);
        assert!(solved.nodes[0].enabled && solved.nodes[1].enabled && solved.nodes[3].enabled);
        assert!(solved.nodes[2].current.is_none());
    }

    #[test]
    fn installed_or_deliberately_disabled_alternatives_suppress_the_default() {
        for index in [1, 2] {
            for enabled in [false, true] {
                let mut inventory = graph(true);
                let item = &mut inventory.nodes[index];
                item.current = Some(item.candidates[0].clone());
                item.enabled = enabled;
                let solved = install(&inventory, 0);
                assert_eq!(&solved.nodes[1..3], &inventory.nodes[1..3]);
                assert!(solved.nodes[3].enabled);
            }
        }
    }

    #[test]
    fn switching_or_removing_the_default_never_disables_or_reinstalls_the_owner() {
        let installed = install(&graph(true), 0);
        let switched = install(&installed, 2);
        assert!(switched.nodes[0].enabled && switched.nodes[2].enabled);
        assert!(!switched.nodes[1].enabled);
        let (result, disabled) = solve_with_inventory(&installed, &intent("browser", None, false));
        assert_eq!(result.status, SolveStatus::Ready);
        let mut removed = disabled.unwrap();
        assert!(removed.nodes[0].enabled && !removed.nodes[1].enabled);
        removed.nodes[1].current = None;
        assert!(
            evaluate(&removed)[0]
                .runtime
                .iter()
                .all(|row| !row.state.is_issue())
        );
        let repair = ChangeRequest {
            repair_dependencies_of: Some("diy".into()),
            ..Default::default()
        };
        let (result, repaired) = solve_with_inventory(&removed, &repair);
        assert_eq!(result.status, SolveStatus::Ready);
        assert_eq!(repaired.unwrap(), removed);
        assert!(install(&removed, 0).nodes[1].current.is_none());
        removed.nodes[0].candidates[0] = candidate("diy", "2.0", choices(true));
        assert!(install(&removed, 0).nodes[1].current.is_none());
    }

    #[test]
    fn optional_default_cannot_block_or_displace_the_mandatory_plan() {
        let mut inventory = graph(true);
        inventory.nodes[1].candidates[0].relations.push(relation(
            RelationKind::Conflicts,
            "fix",
            "",
        ));
        let solved = install(&inventory, 0);
        assert!(solved.nodes[3].enabled && solved.nodes[1].current.is_none());
        inventory.nodes[1].candidates.clear();
        inventory.nodes[1].candidates_complete = false;
        let solved = install(&inventory, 0);
        assert!(solved.nodes[3].enabled && solved.nodes[2].current.is_none());
    }

    const LISTED_CHOP_SPEED: &str = "com.example.listed-chop-speed";
    const MANUAL_CHOP_SPEED: &str = "com.example.manual-chop-speed";

    fn map_group(optional: bool) -> Inventory {
        let rules = [(MANUAL_CHOP_SPEED, false), (LISTED_CHOP_SPEED, true)]
            .into_iter()
            .map(|(guid, install_by_default)| {
                let mut edge = relation(RelationKind::Requires, guid, ">=2");
                edge.relation.group = "solo_chop_speed".into();
                edge.relation.optional = optional;
                edge.relation.install_by_default = install_by_default;
                edge
            })
            .collect();
        let mut map = candidate("map", "1.0", rules);
        map.map_identity = map.provides.pop();
        let mut map = node("map", None, vec![map]);
        map.kind = NodeKind::Map;
        Inventory {
            nodes: vec![
                map,
                node(
                    LISTED_CHOP_SPEED,
                    None,
                    vec![candidate(LISTED_CHOP_SPEED, "2.0", vec![])],
                ),
            ],
        }
    }

    fn append_manual_chop_speed(inventory: &mut Inventory, version: &str, enabled: bool) {
        let mut plugin = candidate(MANUAL_CHOP_SPEED, version, vec![]);
        plugin.source_id = None;
        plugin.tag = None;
        let mut installed = node("loose:manual-chop-speed", Some(plugin), vec![]);
        installed.enabled = enabled;
        inventory.nodes.push(installed);
    }

    fn installed_chop_speed_pair(optional: bool) -> Inventory {
        let mut inventory = map_group(optional);
        append_manual_chop_speed(&mut inventory, "2.0", true);
        let listed = &mut inventory.nodes[1];
        listed.current = Some(listed.candidates[0].clone());
        listed.enabled = true;
        inventory
    }

    #[test]
    fn map_group_conflicts_keep_the_compatible_default_in_either_declaration_direction() {
        for optional in [false, true] {
            for (owner, target) in [(1, MANUAL_CHOP_SPEED), (2, LISTED_CHOP_SPEED)] {
                let mut inventory = installed_chop_speed_pair(optional);
                inventory.nodes[owner]
                    .current
                    .as_mut()
                    .unwrap()
                    .relations
                    .push(relation(RelationKind::Conflicts, target, ">=2"));
                let root = &inventory.nodes[0];
                let request = intent(&root.id, Some(root.candidates[0].id.clone()), true);
                let (result, solved) = solve_with_inventory(&inventory, &request);
                assert_eq!(result.status, SolveStatus::Ready, "{result:?}");
                let solved = solved.unwrap();
                assert_eq!(solved.nodes[1], inventory.nodes[1]);
                assert!(!solved.nodes[2].enabled);
                assert!(solved.nodes[2].current.is_some());
                action_for(&result, "loose:manual-chop-speed", ActionKind::Disable);
                assert!(result.default_installs.is_empty());
            }
        }
    }

    #[test]
    fn an_or_group_does_not_invent_conflicts_or_ignore_conflict_version_ranges() {
        for version in [None, Some(">=3")] {
            let mut inventory = installed_chop_speed_pair(false);
            if let Some(version) = version {
                inventory.nodes[2]
                    .current
                    .as_mut()
                    .unwrap()
                    .relations
                    .push(relation(
                        RelationKind::Conflicts,
                        LISTED_CHOP_SPEED,
                        version,
                    ));
            }
            assert_eq!(&install(&inventory, 0).nodes[1..], &inventory.nodes[1..]);
        }
    }

    #[test]
    fn an_explicit_group_member_wins_over_default_preference() {
        let mut inventory = installed_chop_speed_pair(false);
        inventory.nodes[2]
            .current
            .as_mut()
            .unwrap()
            .relations
            .push(relation(RelationKind::Conflicts, LISTED_CHOP_SPEED, ""));
        let mut request = intent(
            "map",
            Some(inventory.nodes[0].candidates[0].id.clone()),
            true,
        );
        request.roots.push(
            intent("loose:manual-chop-speed", None, true)
                .roots
                .remove(0),
        );
        let (result, solved) = solve_with_inventory(&inventory, &request);
        assert_eq!(result.status, SolveStatus::Ready, "{result:?}");
        let solved = solved.unwrap();
        assert!(!solved.nodes[1].enabled);
        assert!(solved.nodes[2].enabled);
    }

    #[test]
    fn installing_an_unrelated_item_does_not_touch_an_existing_group_conflict() {
        let mut inventory = installed_chop_speed_pair(true);
        inventory.nodes[0].current = Some(inventory.nodes[0].candidates[0].clone());
        inventory.nodes[0].enabled = true;
        inventory.nodes[2]
            .current
            .as_mut()
            .unwrap()
            .relations
            .push(relation(RelationKind::Conflicts, LISTED_CHOP_SPEED, ""));
        inventory.nodes.push(node(
            "unrelated",
            None,
            vec![candidate("unrelated", "1.0", vec![])],
        ));
        assert_eq!(&install(&inventory, 3).nodes[..3], &inventory.nodes[..3]);
    }

    #[test]
    fn required_map_group_preserves_a_compatible_manual_dll_or_installs_the_listed_default() {
        let mut inventory = map_group(false);
        assert!(install(&inventory, 0).nodes[1].enabled);

        append_manual_chop_speed(&mut inventory, "2.0", true);
        let solved = install(&inventory, 0);
        assert_eq!(solved.nodes[2], inventory.nodes[2]);
        assert!(solved.nodes[1].current.is_none());
        let evaluation = evaluate(&solved);
        let [matched] = evaluation[0].runtime.as_slice() else {
            panic!("map dependency group must produce one evaluation");
        };
        assert_eq!(matched.state, EvaluationState::Satisfied);
        assert_eq!(matched.relation.guid, MANUAL_CHOP_SPEED);

        inventory.nodes.pop();
        append_manual_chop_speed(&mut inventory, "1.0", true);
        let solved = install(&inventory, 0);
        assert!(solved.nodes[1].enabled);
        assert_eq!(solved.nodes[2], inventory.nodes[2]);
    }

    #[test]
    fn optional_map_group_rechecks_on_each_install_but_not_on_enable_or_repair() {
        let mut inventory = map_group(true);
        let request = intent(
            "map",
            Some(inventory.nodes[0].candidates[0].id.clone()),
            true,
        );
        let (result, solved) = solve_with_inventory(&inventory, &request);
        assert_eq!(result.status, SolveStatus::Ready);
        assert_eq!(result.default_installs, [LISTED_CHOP_SPEED]);
        inventory.nodes[0] = solved.unwrap().nodes.remove(0);
        assert!(install(&inventory, 0).nodes[1].enabled);

        for request in [
            intent("map", None, true),
            ChangeRequest {
                repair_dependencies_of: Some("map".into()),
                ..Default::default()
            },
        ] {
            let (result, solved) = solve_with_inventory(&inventory, &request);
            assert_eq!(result.status, SolveStatus::Ready, "{result:?}");
            assert!(result.default_installs.is_empty());
            assert!(solved.unwrap().nodes[1].current.is_none());
        }

        for enabled in [false, true] {
            let mut inventory = inventory.clone();
            append_manual_chop_speed(&mut inventory, "2.0", enabled);
            let solved = install(&inventory, 0);
            assert!(solved.nodes[1].current.is_none());
            assert_eq!(solved.nodes[2], inventory.nodes[2]);
        }
    }

    #[test]
    fn required_groups_accept_one_compatible_member_and_backtrack_on_conflict() {
        let mut inventory = graph(false);
        assert!(install(&inventory, 0).nodes[1].enabled);
        inventory.nodes[1].candidates[0].relations.push(relation(
            RelationKind::Conflicts,
            "fix",
            "",
        ));
        let solved = install(&inventory, 0);
        assert!(solved.nodes[2].enabled && solved.nodes[1].current.is_none());
        let evaluations = evaluate(&solved);
        assert_eq!(evaluations[0].runtime[0].relation.guid, "sorting");
        assert_eq!(evaluations[0].runtime[0].state, EvaluationState::Satisfied);
        inventory.nodes[1].candidates.clear();
        inventory.nodes[2].candidates[0].provides[0].version = Some("1.0.0".into());
        let id = inventory.nodes[0].candidates[0].id.clone();
        assert_ne!(
            solve(&inventory, &intent("diy", Some(id), true)).status,
            SolveStatus::Ready
        );
    }
}
