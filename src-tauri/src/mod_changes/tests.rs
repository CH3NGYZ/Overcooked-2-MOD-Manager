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
