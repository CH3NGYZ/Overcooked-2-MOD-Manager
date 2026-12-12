use crate::recycle_bin::errors::INCOMPLETE;
use crate::recycle_bin::file_io::copy_verified_and_remove;
use crate::recycle_bin::file_io::fingerprint;
use crate::recycle_bin::file_io::move_tracked;
use crate::recycle_bin::file_io::prepare_move;
use crate::recycle_bin::file_io::rollback_moves;
use crate::recycle_bin::records::StagedFile;
use std::fs;

use super::Workspace;

#[test]
fn rollback_skips_only_unmoved_files_that_still_match_their_record() {
    let workspace = Workspace::new();
    let payload = workspace.directory.join("payload");
    let game = workspace.directory.join("game");
    fs::create_dir_all(&payload).unwrap();
    fs::create_dir_all(&game).unwrap();
    let original = game.join("source.dll");
    fs::write(&original, b"recorded source").unwrap();
    let (size, sha256) = fingerprint(&original, None).unwrap();
    let file = StagedFile {
        relative: "source.dll".into(),
        size,
        sha256,
    };

    let mut receipt = prepare_move(&original, &file).unwrap();

    assert!(rollback_moves(
        &payload,
        &game,
        std::slice::from_mut(&mut receipt)
    ));
    assert_eq!(fs::read(&original).unwrap(), b"recorded source");

    fs::write(&original, b"changed source").unwrap();
    assert!(!rollback_moves(
        &payload,
        &game,
        std::slice::from_mut(&mut receipt)
    ));
    assert_eq!(fs::read(original).unwrap(), b"changed source");
}

#[test]
fn rollback_preserves_same_bytes_replacement_of_a_moved_copy() {
    let workspace = Workspace::new();
    let payload = workspace.directory.join("payload");
    let game = workspace.directory.join("game");
    fs::create_dir_all(&payload).unwrap();
    fs::create_dir_all(&game).unwrap();
    let original = game.join("source.dll");
    let staged = payload.join("source.dll");
    fs::write(&original, b"same bytes").unwrap();
    let (size, sha256) = fingerprint(&original, None).unwrap();
    let file = StagedFile {
        relative: "source.dll".into(),
        size,
        sha256,
    };
    let mut receipt = prepare_move(&original, &file).unwrap();
    fs::rename(&original, &staged).unwrap();
    receipt.destination_identity = Some(receipt.source_identity.clone());
    fs::rename(&staged, workspace.directory.join("held-copy.dll")).unwrap();
    fs::write(&staged, b"same bytes").unwrap();

    let mut receipts = [receipt];
    assert!(!rollback_moves(&payload, &game, &mut receipts));
    assert!(!original.exists());
    assert_eq!(fs::read(staged).unwrap(), b"same bytes");
}

#[test]
fn recycle_move_never_adopts_or_replaces_an_existing_same_bytes_target() {
    let workspace = Workspace::new();
    let source = workspace.directory.join("source.dll");
    let target = workspace.directory.join("target.dll");
    fs::write(&source, b"same bytes").unwrap();
    let (size, sha256) = fingerprint(&source, None).unwrap();
    let file = StagedFile {
        relative: "source.dll".into(),
        size,
        sha256,
    };
    let mut receipt = prepare_move(&source, &file).unwrap();
    fs::write(&target, b"same bytes").unwrap();
    let target_identity = crate::file_metadata::FileIdentity::capture(&target)
        .unwrap()
        .unwrap();

    assert!(move_tracked(&source, &target, &mut receipt, false).is_err());
    assert_eq!(fs::read(&source).unwrap(), b"same bytes");
    assert_eq!(fs::read(&target).unwrap(), b"same bytes");
    assert_eq!(
        crate::file_metadata::FileIdentity::capture(&target).unwrap(),
        Some(target_identity)
    );
}

#[cfg(windows)]
#[test]
#[ignore = "requires explicit NTFS temp and exFAT fixture roots"]
fn recycle_move_round_trips_across_ntfs_and_exfat_with_identity_tracking() {
    let base = std::path::PathBuf::from(std::env::var_os("OC2_VOLUME_TEST_EXFAT").unwrap());
    let external = tempfile::Builder::new()
        .prefix("oc2-recycle-move-")
        .tempdir_in(base)
        .unwrap();
    let game = external.path().join("game");
    fs::create_dir(&game).unwrap();
    let workspace = Workspace::new();
    let ntfs = std::path::PathBuf::from(std::env::var_os("OC2_VOLUME_TEST_NTFS_DATA").unwrap());
    assert_eq!(
        crate::file_metadata::write_volume(&workspace.directory).unwrap(),
        crate::file_metadata::write_volume(&ntfs).unwrap(),
        "the temporary payload must be on the configured NTFS volume",
    );
    assert!(crate::file_metadata::write_volume(&game).is_err());
    assert_ne!(
        crate::file_metadata::write_transaction_volume(&workspace.directory).unwrap(),
        crate::file_metadata::write_transaction_volume(&game).unwrap(),
    );
    let payload = workspace.directory.join("payload");
    fs::create_dir(&payload).unwrap();
    let original = game.join("plugin.dll");
    let recycle = payload.join("plugin.dll");
    fs::write(&original, b"NTFS to exFAT recycle fixture").unwrap();
    let original_identity = crate::file_metadata::FileIdentity::capture(&original)
        .unwrap()
        .unwrap();
    let (size, sha256) = fingerprint(&original, None).unwrap();
    let file = StagedFile {
        relative: "plugin.dll".into(),
        size,
        sha256,
    };
    let mut receipt = prepare_move(&original, &file).unwrap();

    move_tracked(&original, &recycle, &mut receipt, false).unwrap();
    assert!(!original.exists());
    assert_eq!(
        fs::read(&recycle).unwrap(),
        b"NTFS to exFAT recycle fixture"
    );
    let recycle_identity = crate::file_metadata::FileIdentity::capture(&recycle)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.destination_identity, Some(recycle_identity.clone()));
    assert_ne!(original_identity, recycle_identity);

    let mut receipts = [receipt];
    assert!(rollback_moves(&payload, &game, &mut receipts));
    assert_eq!(
        fs::read(&original).unwrap(),
        b"NTFS to exFAT recycle fixture"
    );
    assert!(!recycle.exists());
    assert!(rollback_moves(&payload, &game, &mut receipts));
}

#[test]
fn verified_copy_fallback_removes_source_only_after_integrity_check() {
    let workspace = Workspace::new();
    let source = workspace.directory.join("source.dll");
    let target = workspace.directory.join("target.dll");
    fs::write(&source, b"cross-volume-copy fixture").unwrap();
    let (size, sha256) = fingerprint(&source, None).unwrap();
    let file = StagedFile {
        relative: "fixture.dll".into(),
        size,
        sha256,
    };
    copy_verified_and_remove(&source, &target, &file, false).unwrap();
    assert!(!source.exists());
    assert_eq!(fs::read(&target).unwrap(), b"cross-volume-copy fixture");
    fs::write(&source, b"changed fixture").unwrap();
    let another = workspace.directory.join("failed-copy.dll");
    assert_eq!(
        copy_verified_and_remove(&source, &another, &file, false).unwrap_err(),
        INCOMPLETE
    );
    assert_eq!(fs::read(&source).unwrap(), b"changed fixture");
    assert!(!another.exists());
    assert!(copy_verified_and_remove(&source, &target, &file, false).is_err());
    assert_eq!(fs::read(target).unwrap(), b"cross-volume-copy fixture");
}
