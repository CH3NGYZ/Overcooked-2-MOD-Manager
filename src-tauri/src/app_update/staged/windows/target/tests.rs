use super::*;

#[test]
fn a_manager_directory_does_not_require_an_uninstaller_or_a_two_file_layout() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("管理器 folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("desktop.ini"), b"keep").unwrap();
    fs::create_dir(folder.join("logs")).unwrap();
    assert!(safe_location(&folder).is_ok());
    let image = folder.join(MANAGER_EXECUTABLE);
    fs::write(&image, b"other program with the same name").unwrap();
    assert!(!manager_image(&image, "1.0.0"));
    assert_eq!(fs::read(folder.join("desktop.ini")).unwrap(), b"keep");
}

#[test]
fn the_repair_source_pin_holds_its_path_without_needing_directory_writes() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("read only source");
    fs::create_dir(&folder).unwrap();
    let pins = protected::pin_local_path(&folder).unwrap();
    let renamed = work.path().join("other");
    assert!(fs::rename(&folder, &renamed).is_err());
    drop(pins);
    fs::rename(folder, renamed).unwrap();
}

#[test]
fn a_game_tree_is_never_an_in_place_or_repair_target() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    fs::create_dir(root.join("Overcooked2_Data")).unwrap();
    assert!(safe_location(root).is_err());
    assert!(safe_location(&root.join("subfolder")).is_err());
    fs::remove_dir(root.join("Overcooked2_Data")).unwrap();
    assert!(safe_location(&root.join("BepInEx").join("plugins")).is_err());
}

#[test]
fn retirement_will_not_delete_different_bytes_written_to_the_same_identity() {
    let work = tempfile::tempdir().unwrap();
    let source = work.path().join(MANAGER_EXECUTABLE);
    fs::write(&source, b"old").unwrap();
    let original = OriginalImage::capture(&lock_file(&source).unwrap()).unwrap();
    fs::write(&source, b"unrelated").unwrap();
    assert!(retire(&source, &original).is_err());
    assert_eq!(fs::read(source).unwrap(), b"unrelated");
}

#[test]
fn repair_only_accepts_the_original_single_link_image_after_a_failed_install() {
    let work = tempfile::tempdir().unwrap();
    let source = work.path().join(MANAGER_EXECUTABLE);
    fs::write(&source, b"old").unwrap();
    let original = OriginalImage::capture(&lock_file(&source).unwrap()).unwrap();
    assert!(original.reopen(&source).is_ok());
    fs::write(&source, b"other").unwrap();
    assert!(original.reopen(&source).is_err());
    fs::write(&source, b"old").unwrap();
    fs::hard_link(&source, work.path().join("other.exe")).unwrap();
    assert!(original.reopen(&source).is_err());
}

#[test]
fn an_exclusive_occupant_allows_only_an_identity_checked_read_only_repair_pin() {
    use std::os::windows::fs::OpenOptionsExt;
    let work = tempfile::tempdir().unwrap();
    let source = work.path().join(MANAGER_EXECUTABLE);
    fs::write(&source, b"old").unwrap();
    let original = OriginalImage::capture(&lock_file(&source).unwrap()).unwrap();
    let other = work.path().join("other.exe");
    fs::write(&other, b"old").unwrap();
    let _occupant = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&source)
        .unwrap();
    assert!(lock_file(&source).is_err());
    assert!(original.repair_pin(&source).is_ok());
    assert!(original.repair_pin(&other).is_err());
}

#[test]
fn retirement_refuses_a_second_link_to_the_old_image() {
    let work = tempfile::tempdir().unwrap();
    let source = work.path().join(MANAGER_EXECUTABLE);
    let alias = work.path().join("other.exe");
    fs::write(&source, b"old").unwrap();
    let identity = OriginalImage::capture(&lock_file(&source).unwrap()).unwrap();
    fs::hard_link(&source, &alias).unwrap();
    assert!(retire(&source, &identity).is_err());
    assert_eq!(fs::read(source).unwrap(), b"old");
    assert_eq!(fs::read(alias).unwrap(), b"old");
}

#[test]
fn retirement_removes_only_the_original_file_and_keeps_legacy_data() {
    let work = tempfile::tempdir().unwrap();
    let source = work.path().join(MANAGER_EXECUTABLE);
    let user_file = work.path().join("desktop.ini");
    fs::write(&source, b"old").unwrap();
    fs::write(&user_file, b"untouched").unwrap();
    let identity = OriginalImage::capture(&lock_file(&source).unwrap()).unwrap();
    fs::rename(&source, work.path().join("moved.exe")).unwrap();
    fs::write(&source, b"other").unwrap();
    assert!(retire(&source, &identity).is_err());
    assert_eq!(fs::read(&source).unwrap(), b"other");
    let replacement = OriginalImage::capture(&lock_file(&source).unwrap()).unwrap();
    retire(&source, &replacement).unwrap();
    assert!(!source.exists());
    assert_eq!(fs::read(user_file).unwrap(), b"untouched");
}

#[test]
fn repair_uses_only_an_absent_standard_child_and_never_clears_a_collision() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    let first = repair_destination(root).unwrap();
    assert_eq!(first, root.join("OC2ModManager").join(MANAGER_EXECUTABLE));
    fs::create_dir(first.parent().unwrap()).unwrap();
    fs::write(&first, b"not the manager").unwrap();
    let second = repair_destination(root).unwrap();
    assert_ne!(first, second);
    assert!(validate_repair(root, &first).is_err());
    assert!(validate_repair(root, &second).is_ok());
    assert!(validate_repair(root, &root.join("arbitrary").join(MANAGER_EXECUTABLE)).is_err());
    assert!(validate_repair(root, &root.join("OC2ModManager-2").join("other.exe")).is_err());
    fs::create_dir(second.parent().unwrap()).unwrap();
    assert!(validate_repair(root, &second).is_err());
    assert_eq!(fs::read(first).unwrap(), b"not the manager");
}
