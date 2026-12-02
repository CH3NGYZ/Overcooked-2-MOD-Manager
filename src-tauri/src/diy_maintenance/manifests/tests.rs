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
fn drops_framework_plugin_claims_but_keeps_framework_metadata() {
    let fixture = Fixture::new();
    let id = crate::bepinex::install::BEPINEX_MANIFEST_ID;
    let plugin = "BepInEx/plugins/OC2ModSettings.dll";
    let core = "BepInEx/core/BepInEx.dll";
    let manifest_path = manifest(
        &fixture.roots.data_root,
        id,
        &[&format!("{plugin}.disabled"), core, "winhttp.dll"],
    );
    let manifests_dir = manifest_path.parent().unwrap();
    let mut original = archive::read_manifest(manifests_dir, id).unwrap();
    original.release_tag = "5.4.23.5".into();
    original
        .installed_dll_versions
        .insert(plugin.into(), "1.2.1".into());
    original
        .installed_dll_versions
        .insert(core.into(), "5.4.22.0".into());
    archive::write_manifest(manifests_dir, &original).unwrap();
    let bytes = fs::read(&manifest_path).unwrap();

    let changes = fixture.plan().unwrap();
    let [Mutation::File(change)] = changes.as_slice() else {
        panic!("expected one framework manifest rewrite");
    };
    assert_eq!(change.target.relative, format!("manifests/{id}.toml"));
    assert_eq!(
        change.expected,
        Fingerprint::capture(&manifest_path).unwrap()
    );
    let staged = &change.source.as_ref().unwrap().path;
    let saved = archive::read_manifest(staged.parent().unwrap(), id).unwrap();
    original.files.remove(0);
    original.installed_dll_versions.remove(plugin);
    assert_eq!(
        toml::to_string(&saved).unwrap(),
        toml::to_string(&original).unwrap()
    );
    assert_eq!(fs::read(&manifest_path).unwrap(), bytes);
    assert_eq!(
        fs::read(fixture.backup.join(&change.target.relative)).unwrap(),
        bytes
    );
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
