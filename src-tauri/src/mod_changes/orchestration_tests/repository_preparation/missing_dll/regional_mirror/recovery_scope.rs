use super::*;
use crate::mod_changes::guard;

#[tokio::test]
async fn source_switch_requires_recovery_confirmation_for_an_install_target() {
    let test = setup_mirrors();
    let state = &test.fixture.state;
    let transaction_root = state.config.mod_change_transactions_dir();
    let data_root = transaction_root.parent().unwrap();
    let staged = data_root.join("interrupted-release.bin");
    write(&staged, b"interrupted release");
    let transaction = prepare(
        &transaction_root,
        &TransactionRoots {
            game_root: test.fixture.game.clone(),
            data_root: data_root.into(),
        },
        vec![Mutation::File(FileChange {
            target: TransactionPath {
                root: RootKind::Game,
                relative: DESTINATION.into(),
            },
            source: Some(StagedFile::capture(staged).unwrap()),
            expected: Fingerprint::Missing,
            require_single_link: false,
        })],
    )
    .unwrap();
    let id = transaction.id().to_owned();
    let directory = transaction_root.join(&id);
    drop(transaction);
    let entry = guard::list(state)
        .unwrap()
        .into_iter()
        .find(|entry| entry.id == id)
        .unwrap();
    assert!(entry.scope_known);
    guard::decide(state, &id, &entry.revision, guard::Decision::Pause).unwrap();

    let before = test.fingerprints();
    let retained = Fingerprint::capture(&directory).unwrap();
    let plan = test.ready_mirror().await;
    let [conflict] = plan.recovery_conflicts.as_slice() else {
        panic!("expected one recovery conflict for the install target");
    };
    let evidence = serde_json::to_value(conflict).unwrap();
    assert_eq!(evidence["transaction_id"], id);
    let expected = crate::display_path::display_path(&test.fixture.game.join(DESTINATION));
    assert_eq!(evidence["paths"], serde_json::json!([expected]));

    let mut session = take(&test.fixture, &plan);
    assert_eq!(
        execution::commit(&test.fixture.state, &mut session, |_| {}).unwrap_err(),
        "modChanges.recoveryRequired"
    );
    assert_eq!(test.fingerprints(), before);
    assert_eq!(Fingerprint::capture(&directory).unwrap(), retained);

    let approval = plan.recovery_approval.as_deref().unwrap();
    execution::commit_with_recovery(state, &mut session, Some(approval), |_| {}).unwrap();
    test.assert_new_install();
    assert_eq!(Fingerprint::capture(&directory).unwrap(), retained);
}
