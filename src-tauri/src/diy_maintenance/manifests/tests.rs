use super::*;
use crate::archive;
use std::path::PathBuf;

struct Fixture {
    _temp: tempfile::TempDir,
    roots: TransactionRoots,
    staged: PathBuf,
    backup: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let roots = TransactionRoots {
            game_root: root.join("game"),
            data_root: root.join("data"),
        };
        let staged = root.join("stage");
        let backup = root.join("backup");
        for path in [&roots.game_root, &roots.data_root, &staged, &backup] {
            fs::create_dir(path).unwrap();
        }
        Self {
            _temp: temp,
            roots,
            staged,
            backup,
        }
    }

    fn plan(&self) -> Result<Vec<Mutation>, String> {
        mutations(&self.roots, &self.staged, &self.backup, "repair-test")
    }
}

fn manifest(root: &Path, id: &str, files: &[&str]) -> PathBuf {
    let directory = root.join("manifests");
    let manifest = archive::new_manifest(
        id,
        "v1.0",
        BTreeMap::new(),
        BTreeMap::new(),
        files.iter().map(ToString::to_string).collect(),
        Vec::new(),
    );
    archive::write_manifest(&directory, &manifest).unwrap();
    directory.join(format!("{id}.toml"))
}

#[test]
fn retires_only_plugin_manifests_and_retains_exact_old_bytes() {
    let fixture = Fixture::new();
    let old = manifest(
        &fixture.roots.data_root,
        "diy",
        &["BepInEx/plugins/DIY/old.dll"],
    );
    let retired = manifest(
        &fixture.roots.data_root,
        "abandoned",
        &["BepInEx/plugins/Old.dll.disabled"],
    );
    let unrelated = manifest(&fixture.roots.data_root, "other", &["outside.txt"]);
    let registry = fixture.roots.data_root.join("map-registry.toml");
    fs::write(&registry, b"unrelated map registry").unwrap();
    let new = manifest(&fixture.staged, "diy", &["BepInEx/plugins/DIY/new.dll"]);
    manifest(&fixture.staged, "loader", &["BepInEx/plugins/Loader.dll"]);

    let changes = fixture.plan().unwrap();
    assert_eq!(changes.len(), 3);
    let [
        Mutation::File(removed),
        Mutation::File(replaced),
        Mutation::File(added),
    ] = changes.as_slice()
    else {
        panic!("expected only file mutations");
    };
    assert_eq!(removed.target.relative, "manifests/abandoned.toml");
    assert!(removed.source.is_none() && removed.require_single_link);
    assert_eq!(replaced.target.relative, "manifests/diy.toml");
    assert_eq!(replaced.source.as_ref().unwrap().path, new);
    assert_eq!(replaced.expected, Fingerprint::capture(&old).unwrap());
    assert_eq!(added.target.relative, "manifests/loader.toml");
    assert_eq!(added.expected, Fingerprint::Missing);
    for path in [old, retired] {
        let relative = path.strip_prefix(&fixture.roots.data_root).unwrap();
        assert_eq!(
            fs::read(fixture.backup.join(relative)).unwrap(),
            fs::read(path).unwrap()
        );
    }
    assert_eq!(
        fs::read_dir(fixture.backup.join("manifests"))
            .unwrap()
            .count(),
        2
    );
    assert!(unrelated.is_file());
    assert_eq!(fs::read(registry).unwrap(), b"unrelated map registry");
}

#[test]
fn refuses_mixed_scope_and_staged_collision_with_preserved_record() {
    let fixture = Fixture::new();
    let mixed = manifest(
        &fixture.roots.data_root,
        "mixed",
        &["BepInEx/plugins/Plugin.dll", "BepInEx/config/plugin.cfg"],
    );
    assert!(fixture.plan().is_err());
    assert!(mixed.is_file());
    assert!(!fixture.backup.join("manifests").exists());

    let fixture = Fixture::new();
    let retained = manifest(&fixture.roots.data_root, "other", &["outside.txt"]);
    manifest(&fixture.staged, "Other", &["BepInEx/plugins/Plugin.dll"]);
    assert!(fixture.plan().is_err());
    assert!(retained.is_file());
    assert!(!fixture.backup.join("manifests").exists());
}

#[test]
fn refuses_noncanonical_toml_name_and_case_aliased_file_claims() {
    let fixture = Fixture::new();
    let canonical = manifest(&fixture.roots.data_root, "test", &["BepInEx/plugins/A.dll"]);
    fs::rename(
        canonical,
        fixture.roots.data_root.join("manifests/alias.toml"),
    )
    .unwrap();
    assert!(fixture.plan().is_err());

    let fixture = Fixture::new();
    manifest(
        &fixture.staged,
        "test",
        &["BepInEx/plugins/A.dll", "BepInEx/plugins/a.dll"],
    );
    assert!(fixture.plan().is_err());
    assert!(!fixture.backup.join("manifests").exists());
}

#[test]
fn accepts_manual_and_reused_repository_manifest_ids() {
    let fixture = Fixture::new();
    let generated = "manual-77a977d4-aeca-4832-abcc-82d5a6df843a";
    let reused = "f81c1fc6-487e-4a28-8bc2-04eab7029748";
    for (id, file) in [
        (generated, "BepInEx/plugins/Local.dll"),
        (reused, "BepInEx/plugins/Reused.dll"),
    ] {
        manifest(&fixture.roots.data_root, id, &[file]);
    }
    let changes = fixture.plan().unwrap();
    assert_eq!(changes.len(), 2);
    for id in [generated, reused] {
        let relative = format!("manifests/{id}.toml");
        assert!(fixture.backup.join(relative).is_file());
    }
}
