use super::*;
use crate::mod_changes::{
    session::SessionLease,
    transaction::{
        FileChange, Fingerprint, Mutation, RootKind, StagedFile, TransactionPath, TransactionRoots,
        TreeChange,
    },
};

fn older_backup(state: &AppState, game: &Path) -> PathBuf {
    let path = storage::backup_directory(&state.config.backups_dir(), "diy-repair").unwrap();
    put(&path, "plugins/old.dll", b"previous automatic backup");
    storage::mark_repair_backup(&path, game).unwrap();
    path
}

#[test]
fn only_old_automatic_backups_for_the_same_game_are_removed_before_reset() {
    let fixture = fixture();
    old_framework(&fixture);
    let state = &fixture.state;
    let game = &fixture.game;
    let old = [older_backup(state, game), older_backup(state, game)];
    let other_game = game.with_file_name("other-game");
    fs::create_dir(&other_game).unwrap();
    let other_backup = older_backup(state, &other_game);
    let independent = storage::backup_directory(&state.config.backups_dir(), "diy-saves").unwrap();
    put(&independent, "savefiles/slot", b"independent save");
    assert!(!independent.join(storage::REPAIR_BACKUP_MARKER).exists());
    let group = old[0].parent().unwrap();
    let unknown = group.join("manual");
    put(&unknown, "plugins/manual.dll", b"manual backup");
    let lookalike = group.join("2026-01-01_12-34-56_000");
    put(&lookalike, "plugins/manual.dll", b"manually dated backup");
    let foreign = older_backup(state, game);
    put(&foreign, "notes.txt", b"unrecognized content");
    let replaced = older_backup(state, game);
    let moved = group.join("keep-copy");
    fs::rename(&replaced, &moved).unwrap();
    put(&replaced, "plugins/old.dll", b"user restored copy");
    fs::copy(
        moved.join(storage::REPAIR_BACKUP_MARKER),
        replaced.join(storage::REPAIR_BACKUP_MARKER),
    )
    .unwrap();

    let initial = preflight(state, &request_for(state, false, false)).unwrap();
    let progress = Reporter::new(|_| {});
    let backup = backup_plugins(state, &initial, &progress).unwrap();
    assert!(old.iter().all(|path| path.exists()));
    let operation = uuid::Uuid::new_v4().to_string();
    write_repair(
        state,
        &initial,
        &fixture.staged,
        &backup,
        &progress,
        &operation,
    )
    .unwrap();
    assert!(old.iter().all(|path| !path.exists()));
    assert!(backup.path.join(storage::REPAIR_BACKUP_MARKER).is_file());
    assert!(backup.path.join("plugins/OldFramework/other.txt").is_file());
    assert!(independent.join("savefiles/slot").is_file());
    assert!(other_backup.join("plugins/old.dll").is_file());
    assert!(unknown.join("plugins/manual.dll").is_file());
    assert!(lookalike.join("plugins/manual.dll").is_file());
    assert!(foreign.join("notes.txt").is_file());
    assert_eq!(
        fs::read(replaced.join("plugins/old.dll")).unwrap(),
        b"user restored copy"
    );
    assert!(moved.join("plugins/old.dll").is_file());
}

#[test]
fn incomplete_current_backup_cannot_authorize_pruning() {
    let fixture = fixture();
    let state = &fixture.state;
    let old = older_backup(state, &fixture.game);
    let current = storage::backup_directory(&state.config.backups_dir(), "diy-repair").unwrap();
    put(&current, "plugins/incomplete.dll", b"unverified");
    put(
        &current,
        storage::REPAIR_BACKUP_MARKER,
        b"interrupted write",
    );
    let error = storage::prune_repair_backups(&fixture.state, &current, &fixture.game).unwrap_err();
    assert_eq!(
        crate::locale_tag::diagnostic_tag(&error),
        "modChanges.writeInstallBackup"
    );
    assert!(old.join("plugins/old.dll").is_file());
    assert!(current.join("plugins/incomplete.dll").is_file());
}

#[test]
fn failed_recovery_protects_an_old_backup_from_pruning() {
    let fixture = fixture();
    old_framework(&fixture);
    let state = &fixture.state;
    let old = older_backup(state, &fixture.game);
    let initial = preflight(state, &request_for(state, false, false)).unwrap();
    let progress = Reporter::new(|_| {});
    let backup = backup_plugins(state, &initial, &progress).unwrap();
    let target = old.join("plugins/old.dll");
    let relative = inventory::relative(&initial.roots.data_root, &target).unwrap();
    let pending = transaction::prepare(
        &state.config.mod_change_transactions_dir(),
        &initial.roots,
        vec![Mutation::File(FileChange {
            target: TransactionPath {
                root: RootKind::Data,
                relative,
            },
            source: None,
            expected: Fingerprint::capture(&target).unwrap(),
            require_single_link: false,
        })],
    )
    .unwrap();
    let transaction_directory = state
        .config
        .mod_change_transactions_dir()
        .join(pending.id());
    let failure = pending
        .apply_checked(
            || false,
            || Ok(()),
            || {
                fs::write(&target, b"external edit").unwrap();
                Err("modChanges.targetChanged".into())
            },
            |_| {},
        )
        .unwrap_err();
    assert!(transaction::needs_recovery(&failure));

    let operation = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        write_repair(
            state,
            &initial,
            &fixture.staged,
            &backup,
            &progress,
            &operation,
        )
        .unwrap_err(),
        "modChanges.recoveryMaterialProtected"
    );

    assert_eq!(fs::read(&target).unwrap(), b"external edit");
    assert!(old.join(storage::REPAIR_BACKUP_MARKER).is_file());
    assert!(transaction_directory.join("before/0").is_file());
    assert!(fixture.game.join(OLD).exists());
    assert!(!fixture.game.join(NEW).exists());
}

#[cfg(windows)]
#[test]
fn blocked_old_cleanup_keeps_verified_backup_and_never_resets_plugins() {
    use std::os::windows::fs::OpenOptionsExt;
    use winapi::um::winnt::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let fixture = fixture();
    old_framework(&fixture);
    let state = &fixture.state;
    let old = older_backup(state, &fixture.game);
    let blocker = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(old.join("plugins/old.dll"))
        .unwrap();
    let initial = preflight(state, &request_for(state, false, false)).unwrap();
    let original = Fingerprint::capture(&initial.trees.plugins).unwrap();
    let progress = Reporter::new(|_| {});
    let backup = backup_plugins(state, &initial, &progress).unwrap();
    let operation = uuid::Uuid::new_v4().to_string();
    let error = write_repair(
        state,
        &initial,
        &fixture.staged,
        &backup,
        &progress,
        &operation,
    )
    .unwrap_err();
    assert_eq!(
        crate::locale_tag::diagnostic_tag(&error),
        "modChanges.writeInstallBackup"
    );
    assert_eq!(
        Fingerprint::capture(&initial.trees.plugins).unwrap(),
        original
    );
    assert!(
        backup
            .path
            .join("plugins/OldFramework/savefiles/slot.json")
            .is_file()
    );
    assert!(guard::list(state).unwrap().is_empty());
    assert!(old.join(storage::REPAIR_BACKUP_MARKER).is_file());
    drop(blocker);
    let retry = uuid::Uuid::new_v4().to_string();
    write_repair(state, &initial, &fixture.staged, &backup, &progress, &retry).unwrap();
    assert!(!old.exists());
}

#[tokio::test]
async fn concurrent_change_plan_is_rejected_before_copying_or_pruning_a_backup() {
    let fixture = fixture();
    old_framework(&fixture);
    let state = &fixture.state;
    let request = request_for(state, false, false);
    let old = older_backup(state, &fixture.game);
    let _lease = SessionLease::creating(state).unwrap();
    let result = repair(state.clone(), request, |_| {}).await;
    assert!(!result.ok);
    assert_eq!(result.message, "modChanges.busy");
    assert!(old.join("plugins/old.dll").is_file());
    assert_eq!(fs::read_dir(old.parent().unwrap()).unwrap().count(), 1);
}
