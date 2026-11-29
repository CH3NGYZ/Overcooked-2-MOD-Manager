use super::*;
use crate::mod_changes::transaction;
use serde_json::{Value, json};

const OLD: &str = "BepInEx/plugins/Former/levels";
const NEW: &str = "BepInEx/plugins/Current/levels";
const EXTERNAL: &str = "BepInEx/plugins/Loose/Map.dll";

struct Fixture {
    _temp: tempfile::TempDir,
    roots: TransactionRoots,
    staged: StagedInstall,
    backup: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let game_root = root.join("game");
        let data_root = root.join("data");
        let stage = root.join("stage");
        let package_root = stage.join("BepInEx/plugins/Current");
        let manifests_dir = root.join("staged-data/manifests");
        let backup = data_root.join("backups/diy-repair/test");
        for directory in [
            game_root.join(OLD),
            data_root.join("manifests"),
            stage.join(NEW),
            manifests_dir.clone(),
            backup.join("manifests"),
        ] {
            fs::create_dir_all(directory).unwrap();
        }
        Self {
            _temp: temp,
            roots: TransactionRoots {
                game_root,
                data_root,
            },
            staged: StagedInstall {
                game_root: stage,
                package_root,
                manifests_dir,
            },
            backup,
        }
    }

    fn registry(&self) -> PathBuf {
        self.roots
            .data_root
            .join("manifests")
            .join(LEVEL_SET_PLUGIN_REGISTRY)
    }

    fn archive(&self) -> PathBuf {
        self.backup
            .join("manifests")
            .join(LEVEL_SET_PLUGIN_REGISTRY)
    }

    fn seed_registry(&self, entries: &[&str]) -> Vec<u8> {
        let entries: Vec<_> = entries
            .iter()
            .map(|dll| json!({ "dll": dll, "owner": { "name": "Map" }, "private": "kept" }))
            .collect();
        let bytes =
            serde_json::to_vec(&json!({ "version": 1, "entries": entries, "extension": 9 }))
                .unwrap();
        fs::write(self.registry(), &bytes).unwrap();
        bytes
    }

    fn change(&self) -> Result<Option<Mutation>, String> {
        mutation(
            &self.roots,
            Some(&self.roots.game_root.join(OLD)),
            &self.staged,
            &self.backup,
        )
    }

    fn install(
        &self,
        mutations: Vec<Mutation>,
        before_commit: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        transaction::prepare_for_operation(
            &self.roots.data_root.join("transactions"),
            &self.roots,
            mutations,
            Some("diy-level-registry-test"),
            Vec::new(),
        )?
        .apply_checked(|| false, || Ok(()), before_commit, |_| {})?;
        Ok(())
    }
}

fn put(root: &Path, relative: &str, content: &[u8]) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

#[test]
fn remaps_restored_disabled_dll_and_keeps_external_claim_and_backup() {
    let fixture = Fixture::new();
    let former = format!("{OLD}/Map/Internal.dll");
    let current = format!("{NEW}/Map/Internal.dll");
    put(
        &fixture.roots.game_root,
        &mods::disabled_dll_file(&former),
        b"map plugin",
    );
    put(
        &fixture.staged.game_root,
        &mods::disabled_dll_file(&current),
        b"map plugin",
    );
    let normalized_legacy = format!(".\\{} ", former.replace('/', "\\"));
    let before = fixture.seed_registry(&[&normalized_legacy, EXTERNAL]);
    let change = fixture.change().unwrap().unwrap();
    assert_eq!(fs::read(fixture.registry()).unwrap(), before);
    assert_eq!(fs::read(fixture.archive()).unwrap(), before);
    fixture.install(vec![change], || Ok(())).unwrap();

    let result: Value = serde_json::from_slice(&fs::read(fixture.registry()).unwrap()).unwrap();
    assert_eq!(result["entries"][0]["dll"].as_str(), Some(current.as_str()));
    assert_eq!(result["entries"][0]["private"], "kept");
    assert_eq!(result["entries"][1]["dll"].as_str(), Some(EXTERNAL));
    assert_eq!(result["extension"], 9);
}

#[test]
fn leaves_unrestored_claims_byte_exact_when_their_paths_stay_empty() {
    let fixture = Fixture::new();
    let stale = format!("{OLD}/Map/Stale.dll");
    let before = fixture.seed_registry(&[&stale, EXTERNAL]);
    assert!(fixture.change().unwrap().is_none());
    assert_eq!(fs::read(fixture.registry()).unwrap(), before);
    assert!(!fixture.archive().exists());
}

#[test]
fn rejects_external_and_projected_stale_claims_occupied_by_a_staged_dll() {
    for (claim, staged) in [
        (
            EXTERNAL.to_owned(),
            "BepInEx/plugins/loose/MAP.dll.disabled".into(),
        ),
        (
            format!("{OLD}/Map/Missing.dll"),
            format!("{NEW}/Map/Missing.dll"),
        ),
    ] {
        let fixture = Fixture::new();
        let before = fixture.seed_registry(&[&claim]);
        put(
            &fixture.staged.game_root,
            &staged,
            b"not the registered map plugin",
        );
        let error = fixture.change().err().unwrap();
        assert_eq!(
            crate::locale_tag::diagnostic_tag(&error),
            "modChanges.installTargetPathCollision"
        );
        assert_eq!(fs::read(fixture.registry()).unwrap(), before);
        assert!(!fixture.archive().exists());
    }
}

#[test]
fn rejects_conflicting_claims_at_the_new_location() {
    let fixture = Fixture::new();
    let former = format!("{OLD}/Map/Internal.dll");
    let current = format!("{NEW}/Map/Internal.dll");
    fixture.seed_registry(&[&former, &current]);
    put(&fixture.roots.game_root, &former, b"map plugin");
    put(&fixture.staged.game_root, &current, b"map plugin");
    assert_eq!(
        crate::locale_tag::diagnostic_tag(&fixture.change().err().unwrap()),
        "modChanges.installTargetPathCollision"
    );
}

#[test]
fn rolls_back_the_rewritten_registry_with_the_repair_transaction() {
    let fixture = Fixture::new();
    let former = format!("{OLD}/Map/Internal.dll");
    let current = format!("{NEW}/Map/Internal.dll");
    let before = fixture.seed_registry(&[&former]);
    put(&fixture.roots.game_root, &former, b"map plugin");
    put(&fixture.staged.game_root, &current, b"map plugin");
    let change = fixture.change().unwrap().unwrap();
    let result = fixture.install(vec![change], || Err("game.running".into()));
    assert_eq!(result, Err("game.running".into()));
    assert_eq!(fs::read(fixture.registry()).unwrap(), before);
    assert_eq!(fs::read(fixture.archive()).unwrap(), before);
}
