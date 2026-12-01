use super::*;
use crate::archive::test_support::write_zip;
use crate::archive::{new_manifest, validate_zip, write_manifest};
use crate::locale_tag::diagnostic_tag;
use std::io::{Cursor, Write};
use uuid::Uuid;

#[test]
fn pending_replacement_uses_the_original_zip_snapshot_for_rollback() {
    let workspace = tempfile::tempdir().unwrap();
    let game = workspace.path().join("game");
    let core = game.join("BepInEx/core");
    fs::create_dir_all(&core).unwrap();
    fs::write(core.join("BepInEx.Preloader.dll"), b"original preloader").unwrap();
    let archive = workspace.path().join("framework.zip");
    write_zip(
        &archive,
        &[
            ("BepInEx/core/BepInEx.Preloader.dll", b"archive preloader"),
            ("BepInEx/core/new.dll", b"new core"),
        ],
    );
    let replacement = workspace.path().join("replacement.dll");
    fs::write(&replacement, b"legacy macOS preloader").unwrap();
    let mut pending = extract_framework_zip_pending(&archive, &game).unwrap();
    pending
        .replace_file("BepInEx/core/BepInEx.Preloader.dll", &replacement)
        .unwrap();
    assert_eq!(
        fs::read(core.join("BepInEx.Preloader.dll")).unwrap(),
        b"legacy macOS preloader"
    );
    drop(pending);
    assert_eq!(
        fs::read(core.join("BepInEx.Preloader.dll")).unwrap(),
        b"original preloader"
    );
    assert!(!core.join("new.dll").exists());
}

#[test]
fn pending_replacement_refuses_files_outside_the_archive_and_keeps_them_unchanged() {
    let workspace = tempfile::tempdir().unwrap();
    let game = workspace.path().join("game");
    let core = game.join("BepInEx/core");
    fs::create_dir_all(&core).unwrap();
    fs::write(core.join("existing.dll"), b"unrelated existing file").unwrap();
    let archive = workspace.path().join("framework.zip");
    write_zip(&archive, &[("BepInEx/core/new.dll", b"new core")]);
    let replacement = workspace.path().join("replacement.dll");
    fs::write(&replacement, b"replacement").unwrap();
    let mut pending = extract_framework_zip_pending(&archive, &game).unwrap();
    for relative in ["BepInEx/core/existing.dll", "BepInEx/core/missing.dll"] {
        assert_eq!(
            pending.replace_file(relative, &replacement).unwrap_err(),
            "archive.pendingTargetMissing"
        );
    }
    assert_eq!(
        fs::read(core.join("existing.dll")).unwrap(),
        b"unrelated existing file"
    );
    assert!(!core.join("missing.dll").exists());
    drop(pending);
    assert!(!core.join("new.dll").exists());
}

#[test]
fn rollback_removes_only_directories_created_by_the_installation() {
    let verification =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/verification/archive-rollback");
    for existing_framework in [false, true] {
        let root = verification.join(Uuid::new_v4().to_string());
        let game = root.join("game");
        fs::create_dir_all(game.join("Existing")).unwrap();
        if existing_framework {
            fs::create_dir_all(game.join("BepInEx/plugins")).unwrap();
        }
        let archive = root.join("framework.zip");
        write_zip(
            &archive,
            &[
                ("BepInEx/plugins/Plugin.dll", b"new plugin"),
                ("doorstop_libs/libdoorstop.so", b"new loader"),
                ("Existing/nested/file.dll", b"new file"),
            ],
        );
        let mut pending = extract_framework_zip_pending(&archive, &game).unwrap();
        pending.rollback().unwrap();
        assert_eq!(game.join("BepInEx").exists(), existing_framework);
        assert_eq!(game.join("BepInEx/plugins").exists(), existing_framework);
        assert!(game.join("Existing").is_dir());
        assert!(!game.join("Existing/nested").exists());
        assert!(!game.join("doorstop_libs").exists());
        assert!(
            fs::canonicalize(&root)
                .unwrap()
                .starts_with(fs::canonicalize(&verification).unwrap())
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn rollback_keeps_unrelated_files_added_to_new_directories() {
    let verification =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/verification/archive-rollback");
    let root = verification.join(Uuid::new_v4().to_string());
    let game = root.join("game");
    fs::create_dir_all(&game).unwrap();
    let archive = root.join("framework.zip");
    write_zip(&archive, &[("BepInEx/plugins/Plugin.dll", b"new plugin")]);
    let mut pending = extract_framework_zip_pending(&archive, &game).unwrap();
    fs::write(game.join("BepInEx/plugins/user.cfg"), b"keep user file").unwrap();
    pending.rollback().unwrap();
    assert!(!game.join("BepInEx/plugins/Plugin.dll").exists());
    assert_eq!(
        fs::read(game.join("BepInEx/plugins/user.cfg")).unwrap(),
        b"keep user file"
    );
    assert!(
        fs::canonicalize(&root)
            .unwrap()
            .starts_with(fs::canonicalize(&verification).unwrap())
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_manifest_commit_restores_overwritten_dll_and_zip_files() {
    for zip in [false, true] {
        let root = std::env::temp_dir().join(format!("oc2-manifest-rollback-{}", Uuid::new_v4()));
        let game = root.join("game");
        let plugins = game.join("BepInEx/plugins");
        fs::create_dir_all(&plugins).unwrap();
        fs::write(plugins.join("Existing.dll"), b"old DLL").unwrap();
        let asset = root.join(if zip { "update.zip" } else { "Existing.dll" });
        let pending = if zip {
            write_zip(
                &asset,
                &[("Existing.dll", b"new DLL"), ("New.dll", b"new member")],
            );
            extract_local_mod_zip_pending(&asset, &game, "update.zip").unwrap()
        } else {
            fs::write(&asset, b"new DLL").unwrap();
            copy_asset_pending(&asset, &game, "BepInEx/plugins", "Existing.dll").unwrap()
        };
        assert_eq!(fs::read(plugins.join("Existing.dll")).unwrap(), b"new DLL");
        let manifest = new_manifest(
            "package",
            "v2",
            Default::default(),
            Default::default(),
            pending.files().to_vec(),
            Vec::new(),
        );
        let blocked = root.join("blocked-manifests");
        fs::write(&blocked, b"not a directory").unwrap();
        assert!(write_manifest(&blocked, &manifest).is_err());
        drop(pending);
        assert_eq!(fs::read(plugins.join("Existing.dll")).unwrap(), b"old DLL");
        assert!(!plugins.join("New.dll").exists());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn online_zip_rolls_back_written_files_when_preserved_directory_install_fails() {
    let root = std::env::temp_dir().join(format!("oc2-online-rollback-zip-{}", Uuid::new_v4()));
    let game = root.join("game");
    let blocked = game.join("BepInEx/plugins/OC2DIYLevel/Blocked.dll");
    fs::create_dir_all(&blocked).unwrap();
    fs::write(blocked.join("existing.txt"), b"existing").unwrap();
    let replaced = game.join("BepInEx/plugins/OC2DIYLevel/Plugin.dll");
    fs::write(&replaced, b"old plugin").unwrap();
    let zip = root.join("rollback.zip");
    write_zip(
        &zip,
        &[
            ("OC2DIYLevel/Plugin.dll", b"plugin"),
            ("OC2DIYLevel/Blocked.dll", b"blocked"),
        ],
    );

    assert!(extract_mod_zip(&zip, &game, "BepInEx/plugins", "rollback.zip").is_err());
    assert_eq!(fs::read(replaced).unwrap(), b"old plugin");
    assert_eq!(fs::read(blocked.join("existing.txt")).unwrap(), b"existing");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn online_zip_rolls_back_written_files_when_entry_crc_fails() {
    let root = tempfile::tempdir().unwrap();
    let game = root.path().join("game");
    let target = game.join("BepInEx/plugins/Fixture");
    fs::create_dir_all(&target).unwrap();
    let existing = target.join("first.txt");
    let unrelated = target.join("keep.txt");
    fs::write(&existing, b"original file").unwrap();
    fs::write(&unrelated, b"unrelated file").unwrap();

    let second_payload = b"plain fixture data";
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("Fixture/first.txt", options).unwrap();
    writer.write_all(b"replacement file").unwrap();
    writer.start_file("Fixture/second.txt", options).unwrap();
    writer.write_all(second_payload).unwrap();
    let mut bytes = writer.finish().unwrap().into_inner();
    let second_offset = {
        let mut archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let entry = archive.by_index(1).unwrap();
        usize::try_from(entry.data_start().unwrap()).unwrap()
    };
    assert_eq!(
        &bytes[second_offset..second_offset + second_payload.len()],
        second_payload
    );
    bytes[second_offset] = b'P';
    let archive = root.path().join("fixture.zip");
    fs::write(&archive, bytes).unwrap();
    let validation_error = validate_zip(&archive).unwrap_err();
    assert_eq!(
        diagnostic_tag(&validation_error),
        "archive.zipValidationFailed"
    );

    let plan = prepare_repository_mod_zip(&archive, &game, "BepInEx/plugins", "fixture.zip")
        .expect("the CRC mismatch does not invalidate the ZIP layout");
    let extraction_error = extract_prepared_mod_zip(&archive, &game, &plan)
        .err()
        .expect("extraction must reject the corrupt entry");
    assert_eq!(fs::read(&existing).unwrap(), b"original file");
    assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated file");
    assert!(!target.join("second.txt").exists());
    assert_eq!(
        diagnostic_tag(&extraction_error),
        "archive.zipValidationFailed"
    );
}
