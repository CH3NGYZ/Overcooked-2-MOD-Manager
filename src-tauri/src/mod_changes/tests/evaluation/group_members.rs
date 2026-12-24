use super::*;
use crate::mod_changes::evaluate::evaluate_snapshot;

fn choices(guids: &[&str]) -> Vec<OwnedRelation> {
    guids
        .iter()
        .map(|guid| {
            let mut choice = relation(RelationKind::Requires, guid, ">=2");
            choice.relation.group = "fixture-choices".into();
            choice
        })
        .collect()
}

fn installed(guid: &str, relations: Vec<OwnedRelation>) -> ChangeNode {
    node(guid, Some(candidate(guid, "1.0", relations)), vec![])
}

fn assert_members(row: &RelationEvaluation, expected: &[(&str, Option<bool>, &[&str])]) {
    let members = &row.group_members;
    assert_eq!(members.len(), expected.len());
    for (member, (guid, enabled, conflicts)) in members.iter().zip(expected) {
        assert_eq!(member.relation.guid.as_str(), *guid);
        assert_eq!(member.installed_enabled, *enabled, "{guid}");
        assert_eq!(member.conflicts_with.as_slice(), *conflicts, "{guid}");
    }
}

fn assert_member_states(row: &RelationEvaluation, expected: &[(&str, EvaluationState)]) {
    assert_eq!(row.group_members.len(), expected.len());
    for (member, (guid, state)) in row.group_members.iter().zip(expected) {
        assert_eq!(member.relation.guid.as_str(), *guid);
        assert_eq!(member.state.as_ref(), Some(state), "{guid}");
        assert!(member.targets.is_some(), "{guid}");
        assert!(member.reason.is_some(), "{guid}");
    }
}

#[test]
fn snapshot_preserves_the_baseline_and_projects_installed_facts_in_declaration_order() {
    let mut rules = choices(&["fixture-a", "fixture-b"]);
    rules[1].relation.version.clear();
    rules[1].relation.install_by_default = true;
    rules[1].relation.prerelease = Some(false);
    let declared = rules.clone();
    rules.insert(1, relation(RelationKind::Requires, "ungrouped", "*"));
    let mut inventory = Inventory {
        nodes: vec![installed("owner", rules)],
    };
    let mut subject = installed("fixture-a", vec![]);
    subject.enabled = false;
    subject.current.as_mut().unwrap().provides[0].member_key = None;
    inventory.nodes.push(subject);

    let snapshot = evaluate_snapshot(&inventory);
    let row = &snapshot[0].runtime[0];
    // The baseline ranks a version mismatch above a missing default, even without a DLL.
    assert_eq!(row.relation.guid, "fixture-a");
    assert_eq!(row.state, EvaluationState::VersionMismatch);
    assert_members(row, &[("fixture-a", None, &[]), ("fixture-b", None, &[])]);
    let wire = serde_json::to_value(row).unwrap();
    assert!(wire["group_members"][0].get("installed_enabled").is_none());
    assert!(wire["group_members"][0].get("conflicts_with").is_none());

    inventory.nodes.push(installed("FIXTURE-A", vec![]));
    let snapshot = evaluate_snapshot(&inventory);
    let row = &snapshot[0].runtime[0];
    assert_eq!(row.state, EvaluationState::VersionMismatch);
    assert_members(
        row,
        &[("fixture-a", Some(true), &[]), ("fixture-b", None, &[])],
    );

    inventory.nodes.push(installed("fixture-b", vec![]));
    inventory.nodes[2].enabled = false;
    let mut snapshot = evaluate_snapshot(&inventory);
    for rows in [&snapshot[0].runtime, &snapshot[0].readiness] {
        let row = &rows[0];
        assert_eq!(row.relation.guid, "fixture-b");
        assert_eq!(row.state, EvaluationState::Satisfied);
        assert_members(
            row,
            &[
                ("fixture-a", Some(false), &[]),
                ("fixture-b", Some(true), &[]),
            ],
        );
        for (member, owned) in row.group_members.iter().zip(&declared) {
            assert_eq!(member.relation, owned.relation);
        }
        assert!(rows[1].group_members.is_empty());
    }
    let wire = serde_json::to_value(&snapshot[0].runtime[0]).unwrap();
    assert_eq!(wire["group_members"][0]["installed_enabled"], false);
    for evaluation in &mut snapshot {
        for row in evaluation
            .runtime
            .iter_mut()
            .chain(&mut evaluation.readiness)
        {
            row.group_members.clear();
        }
    }
    let baseline = evaluate(&inventory);
    assert_eq!(snapshot, baseline);
    let baseline_wire = serde_json::to_value(&baseline[0].runtime[0]).unwrap();
    assert!(baseline_wire.get("group_members").is_none());
    assert_eq!(
        serde_json::from_value::<RelationEvaluation>(baseline_wire).unwrap(),
        baseline[0].runtime[0]
    );

    inventory.nodes.push(installed("fixture-a", vec![]));
    assert_members(
        &evaluate_snapshot(&inventory)[0].runtime[0],
        &[
            ("fixture-a", Some(true), &[]),
            ("fixture-b", Some(true), &[]),
        ],
    );
}

#[test]
fn each_group_member_projects_its_own_requirement_verdict() {
    let rules = choices(&["fixture-a", "fixture-b"]);
    let inventory = Inventory {
        nodes: vec![
            installed("owner", rules),
            node(
                "fixture-a-node",
                Some(candidate("fixture-a", "1.0", vec![])),
                vec![],
            ),
            node(
                "fixture-b-node",
                Some(candidate("fixture-b", "3.0", vec![])),
                vec![],
            ),
        ],
    };

    let row = &evaluate_snapshot(&inventory)[0].runtime[0];
    assert_member_states(
        row,
        &[
            ("fixture-a", EvaluationState::VersionMismatch),
            ("fixture-b", EvaluationState::Satisfied),
        ],
    );
}

#[test]
fn one_sided_conflicts_project_both_peers_only_for_exact_enabled_victims() {
    let mut rule = relation(RelationKind::Conflicts, "FIXTURE-A", "==1.0");
    rule.relation.location = Some(vec!["BepInEx/plugins/slot".into()]);
    rule.relation.prerelease = Some(false);
    let mut file_rule = relation(RelationKind::Conflicts, "", "*");
    file_rule.relation.filename = Some("fixture-a.dll".into());
    let mut map = installed("map", choices(&["fixture-a", "Fixture-B"]));
    map.kind = NodeKind::Map;
    map.enabled = false;
    let baseline = Inventory {
        nodes: vec![
            map,
            installed("fixture-a", vec![]),
            installed("fixture-b", vec![rule, file_rule]),
        ],
    };
    for (version, prerelease, directory, member_enabled, node_enabled, conflict) in [
        ("1.0", false, "slot", true, true, true),
        ("2.0", false, "slot", true, true, false),
        ("1.0", true, "slot", true, true, false),
        ("1.0", false, "other", true, true, false),
        ("1.0", false, "slot", false, true, false),
        ("1.0", false, "slot", true, false, false),
    ] {
        let mut inventory = baseline.clone();
        let victim = &mut inventory.nodes[1];
        victim.enabled = node_enabled;
        let provider = &mut victim.current.as_mut().unwrap().provides[0];
        provider.enabled = member_enabled;
        provider.prerelease = Some(prerelease);
        provider.version = Some(version.into());
        provider.member_key = Some(format!("BepInEx/plugins/{directory}/fixture-a.dll"));
        let snapshot = evaluate_snapshot(&inventory);
        assert!(snapshot[0].runtime.is_empty());
        let a_peers: &[&str] = if conflict { &["Fixture-B"] } else { &[] };
        let b_peers: &[&str] = if conflict { &["fixture-a"] } else { &[] };
        assert_members(
            &snapshot[0].readiness[0],
            &[
                ("fixture-a", Some(member_enabled && node_enabled), a_peers),
                ("Fixture-B", Some(true), b_peers),
            ],
        );
        if version == "2.0" {
            let mut disabled_match = installed("fixture-a", vec![]);
            disabled_match.enabled = false;
            disabled_match.current.as_mut().unwrap().provides[0].member_key =
                Some("BepInEx/plugins/slot/disabled.dll".into());
            inventory.nodes.push(disabled_match);
            assert_members(
                &evaluate_snapshot(&inventory)[0].readiness[0],
                &[
                    ("fixture-a", Some(true), &[]),
                    ("Fixture-B", Some(true), &[]),
                ],
            );
        }
    }
}

#[test]
fn same_group_id_keeps_each_node_and_declaring_scope_separate() {
    let first = choices(&["a", "b"]);
    let mut owner = installed("first", first);
    let mut other_guid = choices(&["a", "c"]);
    let mut other_key = choices(&["a", "d"]);
    for rule in &mut other_guid {
        rule.owner_guid = Some("first".into());
    }
    for rule in &mut other_key {
        rule.owner_member_key = Some("BepInEx/plugins/first.dll".into());
    }
    let relations = &mut owner.current.as_mut().unwrap().relations;
    relations.extend(other_guid);
    relations.extend(other_key);
    let inventory = Inventory {
        nodes: vec![
            owner,
            installed("other", choices(&["b", "c"])),
            installed("a", vec![]),
            installed("b", vec![relation(RelationKind::Conflicts, "a", "*")]),
            installed("c", vec![]),
        ],
    };
    let projected = evaluate_snapshot(&inventory);
    assert_eq!(projected[0].runtime.len(), 3);
    assert_members(
        &projected[0].runtime[0],
        &[("a", Some(true), &["b"]), ("b", Some(true), &["a"])],
    );
    assert_members(
        &projected[0].runtime[1],
        &[("a", Some(true), &[]), ("c", Some(true), &[])],
    );
    assert_members(
        &projected[0].runtime[2],
        &[("a", Some(true), &[]), ("d", None, &[])],
    );
    assert_members(
        &projected[1].runtime[0],
        &[("b", Some(true), &[]), ("c", Some(true), &[])],
    );
}

#[test]
fn package_rules_belong_only_to_the_enabled_emitter_in_both_owner_scopes() {
    for (owner_guid, owner_key, emitter_enabled, conflict) in [
        (Some("a"), Some("a"), true, true),
        (Some("a"), None, true, true),
        (None, Some("a"), true, true),
        (Some("a"), Some("a"), false, false),
        (Some("other"), Some("a"), true, false),
        (Some("a"), Some("other"), true, false),
        (Some("other"), Some("other"), true, false),
    ] {
        let mut rule = relation(RelationKind::Compatible, "b", ">=2");
        rule.owner_guid = owner_guid.map(str::to_owned);
        rule.owner_member_key = owner_key.map(|key| format!("BepInEx/plugins/{key}.dll"));
        let mut package = candidate("other", "1.0", vec![rule]);
        let mut emitter = candidate("a", "1.0", vec![]).provides.remove(0);
        emitter.enabled = emitter_enabled;
        package.provides.push(emitter);
        package
            .provides
            .push(candidate("b", "1.0", vec![]).provides.remove(0));
        let inventory = Inventory {
            nodes: vec![
                installed("owner", choices(&["a", "b"])),
                node("package", Some(package), vec![]),
            ],
        };
        let a_peers: &[&str] = if conflict { &["b"] } else { &[] };
        let b_peers: &[&str] = if conflict { &["a"] } else { &[] };
        assert_members(
            &evaluate_snapshot(&inventory)[0].runtime[0],
            &[
                ("a", Some(emitter_enabled), a_peers),
                ("b", Some(true), b_peers),
            ],
        );
    }
}
