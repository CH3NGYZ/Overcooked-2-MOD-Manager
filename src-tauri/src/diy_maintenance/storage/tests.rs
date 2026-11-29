use super::*;

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    game: PathBuf,
    old_package: PathBuf,
    staged_plugins: PathBuf,
    new_package: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let game = root.join("game");
        let old_package = game.join(PLUGINS_DIR).join("RenamedDIY");
        let staged_plugins = root.join("stage").join(PLUGINS_DIR);
        let new_package = staged_plugins.join("NewDIY");
        fs::create_dir_all(&old_package).unwrap();
        fs::create_dir_all(&new_package).unwrap();
        Self {
            _temp: temp,
            root,
            game,
            old_package,
            staged_plugins,
            new_package,
        }
    }

    fn data(&self) -> RepairTrees {
        inspect(&self.game, Some(&self.old_package)).unwrap()
    }

    fn backup(&self) -> RepairTrees {
        let data = self.data();
        let backup = backup_directory(&self.root.join("backups"), "diy-repair").unwrap();
        let archived = data.in_backup(&backup).unwrap();
        let before = Fingerprint::capture(&data.plugins).unwrap();
        let saved = copy_tree(&data.plugins, &archived.plugins, &before).unwrap();
        assert_eq!(saved, before);
        archived
    }
}

fn write(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn inspection_handles_missing_plugins_without_creating_directories() {
    let fixture = Fixture::new();
    let absent = fixture.root.join("other-game");
    let inspected = inspect(&absent, None).unwrap();
    assert_eq!(inspected.plugins, absent.join(PLUGINS_DIR));
    assert_eq!(inspected.save_files, None);
    assert_eq!(inspected.levels, None);
    assert!(!absent.exists());
}

#[test]
fn inspection_uses_only_the_selected_dll_directory() {
    let fixture = Fixture::new();
    let unselected = fixture.game.join(PLUGINS_DIR).join("OC2DIYLevel");
    write(&unselected, "levels/not-selected/scene", b"old version");
    write(&fixture.old_package, "savefiles/slot.save", b"progress");
    fs::create_dir(fixture.old_package.join("levels")).unwrap();
    let selected = fixture.data();
    assert_eq!(
        selected.save_files,
        Some(fixture.old_package.join("savefiles"))
    );
    assert_eq!(selected.levels, None);
    assert_eq!(inspect(&fixture.game, None).unwrap().save_files, None);
    assert!(inspect(&fixture.game, Some(&fixture.new_package)).is_err());
}

#[test]
fn a_save_file_where_the_directory_belongs_is_not_a_skippable_absence() {
    let fixture = Fixture::new();
    write(&fixture.old_package, "savefiles", b"wrong type");
    assert!(inspect(&fixture.game, Some(&fixture.old_package)).is_err());
}

#[test]
fn snapshot_copies_the_entire_plugins_tree_and_preserves_original_paths() {
    let fixture = Fixture::new();
    write(&fixture.old_package, "levels/Home/info", b"map");
    write(&fixture.old_package, "savefiles/slot.save", b"progress");
    let plugins = fixture.game.join(PLUGINS_DIR);
    write(&plugins, "OtherMod/file.dll.disabled", b"unrelated module");
    write(&plugins, "OtherMod/settings.ini", b"other settings");
    fs::create_dir(plugins.join("Empty")).unwrap();
    let archived = fixture.backup();
    assert_eq!(
        archived.save_files,
        Some(archived.plugins.join("RenamedDIY/savefiles"))
    );
    assert_eq!(
        archived.levels,
        Some(archived.plugins.join("RenamedDIY/levels"))
    );
    assert_eq!(
        fs::read(archived.plugins.join("OtherMod/settings.ini")).unwrap(),
        b"other settings"
    );
    assert!(archived.plugins.join("Empty").is_dir());
    assert!(plugins.join("RenamedDIY/savefiles/slot.save").is_file());
}

#[test]
fn copy_refuses_changed_or_overlapping_trees() {
    let fixture = Fixture::new();
    write(&fixture.old_package, "saved-file", b"original");
    let before = Fingerprint::capture(&fixture.old_package).unwrap();
    let nested = fixture.old_package.join("inside");
    assert_eq!(
        copy_tree(&fixture.old_package, &nested, &before),
        Err("backup.overlap".into())
    );
    assert!(!nested.exists());
    write(&fixture.old_package, "saved-file", b"changed");
    let output = fixture.root.join("backup");
    assert!(copy_tree(&fixture.old_package, &output, &before).is_err());
    assert!(!output.exists());
}

#[test]
fn restores_saved_data_to_new_package_and_preserves_whole_old_maps() {
    let fixture = Fixture::new();
    write(&fixture.old_package, "savefiles/slot.save", b"progress");
    write(&fixture.old_package, "levels/Custom/info", b"local map");
    write(
        &fixture.old_package,
        "levels/Sample/info",
        b"user changed this sample",
    );
    write(
        &fixture.new_package,
        "levels/sample/info",
        b"official sample",
    );
    write(
        &fixture.new_package,
        "levels/sample/shipped-only",
        b"not the user's map",
    );
    write(
        &fixture.new_package,
        "levels/another-example/info",
        b"extra sample",
    );
    fs::create_dir(fixture.new_package.join("savefiles")).unwrap();
    let archived = fixture.backup();
    let before = Fingerprint::capture(&archived.plugins).unwrap();
    restore_saves(
        archived.save_files.as_deref().unwrap(),
        &fixture.new_package.join(SAVE_FILES),
    )
    .unwrap();
    restore_levels(
        archived.levels.as_deref().unwrap(),
        &fixture.new_package.join(LEVELS),
    )
    .unwrap();
    assert_eq!(
        fs::read(fixture.new_package.join("savefiles/slot.save")).unwrap(),
        b"progress"
    );
    assert_eq!(
        fs::read(fixture.new_package.join("levels/Custom/info")).unwrap(),
        b"local map"
    );
    assert_eq!(
        fs::read(fixture.new_package.join("levels/Sample/info")).unwrap(),
        b"user changed this sample"
    );
    assert!(
        !fixture
            .new_package
            .join("levels/Sample/shipped-only")
            .exists()
    );
    assert_eq!(
        fs::read(fixture.new_package.join("levels/another-example/info")).unwrap(),
        b"extra sample"
    );
    let names = fs::read_dir(fixture.new_package.join("levels"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        names,
        ["Custom", "Sample", "another-example"]
            .into_iter()
            .map(OsString::from)
            .collect()
    );
    assert_eq!(Fingerprint::capture(&archived.plugins).unwrap(), before);
    assert_eq!(fs::read_dir(&fixture.new_package).unwrap().count(), 2);
}

#[test]
fn restore_refuses_to_replace_existing_saves_or_a_different_type_of_map_entry() {
    let fixture = Fixture::new();
    write(&fixture.old_package, "savefiles/slot.save", b"backed up");
    write(
        &fixture.new_package,
        "savefiles/slot.save",
        b"unexpected incumbent",
    );
    let archived = fixture.backup();
    let before = Fingerprint::capture(&fixture.new_package).unwrap();
    assert!(
        restore_saves(
            archived.save_files.as_deref().unwrap(),
            &fixture.new_package.join(SAVE_FILES)
        )
        .is_err()
    );
    assert_eq!(Fingerprint::capture(&fixture.new_package).unwrap(), before);

    let fixture = Fixture::new();
    write(
        &fixture.old_package,
        "levels/ambiguous/info",
        b"old directory",
    );
    write(&fixture.new_package, "levels/ambiguous", b"unexpected file");
    let archived = fixture.backup();
    let before = Fingerprint::capture(&fixture.new_package).unwrap();
    assert!(
        restore_levels(
            archived.levels.as_deref().unwrap(),
            &fixture.new_package.join(LEVELS)
        )
        .is_err()
    );
    assert_eq!(Fingerprint::capture(&fixture.new_package).unwrap(), before);
}

#[test]
fn independent_save_backup_has_unique_local_time_names_and_only_save_files() {
    let fixture = Fixture::new();
    write(&fixture.old_package, "savefiles/slot.save", b"progress");
    write(&fixture.old_package, "levels/Foo/info", b"not a save");
    let saves = fixture.data().save_files.unwrap();
    let before = Fingerprint::capture(&saves).unwrap();
    let root = fixture.root.join("backups");
    let first = backup_directory(&root, "diy-saves").unwrap();
    let second = backup_directory(&root, "diy-saves").unwrap();
    assert_ne!(first, second);
    assert_eq!(first.parent(), Some(root.join("diy-saves").as_path()));
    let name = first.file_name().unwrap().to_str().unwrap();
    let timestamp =
        chrono::NaiveDateTime::parse_from_str(&name[..23], "%Y-%m-%d_%H-%M-%S_%3f").unwrap();
    assert!(
        (chrono::Local::now().naive_local() - timestamp)
            .num_seconds()
            .abs()
            < 10
    );
    copy_tree(&saves, &first.join(SAVE_FILES), &before).unwrap();
    assert_eq!(
        fs::read(first.join("savefiles/slot.save")).unwrap(),
        b"progress"
    );
    assert_eq!(fs::read_dir(&first).unwrap().count(), 1);
    assert_eq!(Fingerprint::capture(&saves).unwrap(), before);
    assert!(backup_directory(&root, "../diy-saves").is_err());
}

#[test]
fn preflight_rejects_live_hardlinks_without_touching_external_alias() {
    let fixture = Fixture::new();
    let plugins = fixture.data().plugins;
    let external = fixture.root.join("external.dll");
    fs::write(&external, b"shared bytes").unwrap();
    let alias = plugins.join("alias.dll");
    fs::hard_link(&external, &alias).unwrap();
    assert!(ensure_repairable_plugins(&plugins).is_err());
    assert_eq!(fs::read(&external).unwrap(), b"shared bytes");
    fs::remove_file(&alias).unwrap();
    assert!(ensure_repairable_plugins(&plugins).is_ok());
}

#[test]
fn orphan_probe_detects_nested_unclaimed_data_but_ignores_empty_folders() {
    let fixture = Fixture::new();
    let plugins = fixture.data().plugins;
    fs::create_dir(fixture.old_package.join("levels")).unwrap();
    assert_eq!(orphaned_data(&plugins).unwrap(), None);
    write(&fixture.old_package, "SaveFiles/slot.save", b"stale save");
    assert_eq!(
        orphaned_data(&plugins).unwrap(),
        Some(fixture.old_package.join("SaveFiles"))
    );
}

#[cfg(windows)]
#[test]
fn junctions_are_neither_mistaken_for_missing_data_nor_followed_to_backup() {
    let fixture = Fixture::new();
    let foreign = fixture.root.join("outside");
    write(&foreign, "slot.txt", b"external");
    let link = fixture.old_package.join(SAVE_FILES);
    let output = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&link)
        .arg(&foreign)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert!(inspect(&fixture.game, Some(&fixture.old_package)).is_err());
    assert!(Fingerprint::capture(&fixture.game.join(PLUGINS_DIR)).is_err());
    assert_eq!(fs::read(foreign.join("slot.txt")).unwrap(), b"external");
    fs::remove_dir(link).unwrap();
}
