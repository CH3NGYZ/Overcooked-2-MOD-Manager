use super::*;
use std::{fs, path::PathBuf};

const NTFS_GAME: &str = "OC2_VOLUME_TEST_NTFS_GAME";
const NTFS_DATA: &str = "OC2_VOLUME_TEST_NTFS_DATA";
const EXFAT: &str = "OC2_VOLUME_TEST_EXFAT";
const FAT: &str = "OC2_VOLUME_TEST_FAT";
const REFS: &str = "OC2_VOLUME_TEST_REFS";
const FIXTURE_ROOT: &str = "OC2ModManager-VolumeFixtures";
const MARKER: &str = "marker.txt";
const BEFORE: &[u8] = b"before";
const AFTER: &[u8] = b"after";

struct Volumes {
    game: tempfile::TempDir,
    data: tempfile::TempDir,
    roots: TransactionRoots,
}

impl Volumes {
    fn new(game: &str, data: &str) -> Self {
        let (game, game_root) = isolated(game);
        let (data, data_root) = isolated(data);
        fs::write(game_root.join(MARKER), BEFORE).unwrap();
        fs::write(data_root.join(MARKER), BEFORE).unwrap();
        Self {
            game,
            data,
            roots: TransactionRoots {
                game_root,
                data_root,
            },
        }
    }

    fn journal(&self) -> PathBuf {
        self.roots.data_root.join(DIRECTORY_NAME)
    }

    fn assert_markers(&self, bytes: &[u8]) {
        assert_eq!(fs::read(self.roots.game_root.join(MARKER)).unwrap(), bytes);
        assert_eq!(fs::read(self.roots.data_root.join(MARKER)).unwrap(), bytes);
    }

    fn close(self) {
        self.game.close().unwrap();
        self.data.close().unwrap();
    }
}

fn isolated(variable: &str) -> (tempfile::TempDir, PathBuf) {
    let path =
        PathBuf::from(std::env::var_os(variable).unwrap_or_else(|| panic!("set {variable}")));
    assert_eq!(path.file_name().unwrap(), FIXTURE_ROOT);
    paths::validate_absolute(&path).unwrap();
    let parent = path.canonicalize().unwrap();
    assert_eq!(parent.file_name().unwrap(), FIXTURE_ROOT);
    let fixture = tempfile::Builder::new()
        .prefix("run-")
        .tempdir_in(&parent)
        .unwrap();
    let physical = fixture.path().canonicalize().unwrap();
    assert_eq!(physical.parent(), Some(parent.as_path()));
    println!("{variable}: {}", physical.display());
    (fixture, physical)
}

fn accepted_volume_commits_and_rolls_back(game: &str, data: &str) {
    let volumes = Volumes::new(game, data);
    assert_ne!(
        crate::file_metadata::write_transaction_volume(&volumes.roots.game_root).unwrap(),
        crate::file_metadata::write_transaction_volume(&volumes.roots.data_root).unwrap(),
    );
    let staged = volumes.roots.data_root.join("replacement.txt");
    fs::write(&staged, AFTER).unwrap();
    let changes = || {
        [RootKind::Game, RootKind::Data]
            .into_iter()
            .map(|root| {
                let target = TransactionPath {
                    root,
                    relative: MARKER.into(),
                };
                let expected =
                    Fingerprint::capture(&target.resolve(&volumes.roots).unwrap()).unwrap();
                Mutation::File(FileChange {
                    target,
                    source: Some(StagedFile::capture(staged.clone()).unwrap()),
                    expected,
                    require_single_link: false,
                })
            })
            .collect()
    };
    let prepare = || super::prepare(&volumes.journal(), &volumes.roots, changes()).unwrap();
    let rollback = prepare().apply_checked(
        || false,
        || Ok(()),
        || {
            volumes.assert_markers(AFTER);
            Err("fixture: rollback after both writes".into())
        },
        |_| {},
    );
    assert_eq!(
        rollback.err().as_deref(),
        Some("fixture: rollback after both writes")
    );
    volumes.assert_markers(BEFORE);
    assert!(!has_pending(&volumes.journal()).unwrap());

    let pending = prepare();
    let private_payload = pending.directory.join("after/0");
    fs::write(&private_payload, b"alter").unwrap();
    let error = pending.apply().unwrap_err();
    assert!(error.contains(check::STAGED), "{error}");
    volumes.assert_markers(BEFORE);
    assert!(!has_pending(&volumes.journal()).unwrap());

    let pending = prepare();
    let target = volumes.roots.game_root.join(MARKER);
    let mut permissions = fs::metadata(&target).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&target, permissions).unwrap();
    pending.apply().unwrap();
    volumes.assert_markers(AFTER);
    let mut permissions = fs::metadata(&target).unwrap().permissions();
    permissions.set_readonly(false);
    fs::set_permissions(&target, permissions).unwrap();
    assert!(!has_pending(&volumes.journal()).unwrap());
    volumes.close();
}

fn map_transaction_on_exfat() {
    let volumes = Volumes::new(EXFAT, NTFS_DATA);
    let dir = "BepInEx/plugins/OC2DIYLevel/levels/Selected Map";
    let game = volumes.roots.game_root.join(dir);
    fs::create_dir_all(game.join("nested")).unwrap();
    fs::write(game.join("nested/info"), BEFORE).unwrap();
    let staged = volumes.roots.data_root.join("map-fixture");
    fs::create_dir(&staged).unwrap();
    fs::write(staged.join("info"), AFTER).unwrap();
    let prepare = |install: bool| {
        super::prepare(
            &volumes.journal(),
            &volumes.roots,
            vec![Mutation::Tree(TreeChange {
                target: TransactionPath {
                    root: RootKind::Game,
                    relative: dir.into(),
                },
                source: install.then(|| StagedTree::capture(staged.clone()).unwrap()),
                expected: Fingerprint::capture(&game).unwrap(),
            })],
        )
        .unwrap()
    };
    let before = Fingerprint::capture(&game).unwrap();
    let mut pending = prepare(true);
    pending.journal.state = JournalState::Applying;
    pending.persist().unwrap();
    pending.apply_record(0, || {}).unwrap();
    assert_eq!(fs::read(game.join("info")).unwrap(), AFTER);
    let id = pending.id().to_owned();
    drop(pending);
    let report = recover_all(&volumes.journal(), &volumes.roots).unwrap();
    assert_eq!(report.recovered, [id], "blocked: {:?}", report.blocked);
    assert_eq!(Fingerprint::capture(&game).unwrap(), before);
    prepare(true).apply().unwrap();
    assert_eq!(fs::read(game.join("info")).unwrap(), AFTER);
    prepare(false).apply().unwrap();
    assert!(!game.exists());
    prepare(true).apply().unwrap();
    assert_eq!(fs::read(game.join("info")).unwrap(), AFTER);
    assert!(!has_pending(&volumes.journal()).unwrap());
    volumes.close();
}

#[test]
#[ignore = "requires explicit exFAT and NTFS OC2ModManager-VolumeFixtures roots"]
fn real_exfat_game_root_commits_and_recovers_map_trees() {
    map_transaction_on_exfat();
}

#[test]
#[ignore = "requires explicit exFAT and NTFS OC2ModManager-VolumeFixtures roots"]
fn real_exfat_game_root_commits_and_rolls_back() {
    accepted_volume_commits_and_rolls_back(EXFAT, NTFS_DATA);
}

#[test]
#[ignore = "requires an explicit exFAT OC2ModManager-VolumeFixtures root"]
fn real_exfat_remains_rejected_by_strict_volume_policy() {
    let (fixture, root) = isolated(EXFAT);
    assert!(matches!(
        crate::file_metadata::write_volume(&root),
        Err(crate::file_metadata::WriteVolumeError::Unsupported(filesystem))
            if filesystem == "exFAT"
    ));
    fixture.close().unwrap();
}

#[test]
#[ignore = "requires explicit FAT and NTFS OC2ModManager-VolumeFixtures roots"]
fn real_fat_game_root_commits_and_rolls_back() {
    accepted_volume_commits_and_rolls_back(FAT, NTFS_DATA);
}

#[test]
#[ignore = "requires explicit NTFS and exFAT OC2ModManager-VolumeFixtures roots"]
fn real_exfat_data_root_commits_and_rolls_back() {
    accepted_volume_commits_and_rolls_back(NTFS_GAME, EXFAT);
}

#[test]
#[ignore = "requires explicit ReFS and NTFS OC2ModManager-VolumeFixtures roots"]
fn real_refs_game_root_commits_and_rolls_back() {
    accepted_volume_commits_and_rolls_back(REFS, NTFS_DATA);
}

#[test]
#[ignore = "requires explicit OC2ModManager-VolumeFixtures roots on two NTFS volumes"]
fn real_separate_ntfs_roots_commit_and_roll_back_together() {
    accepted_volume_commits_and_rolls_back(NTFS_GAME, NTFS_DATA);
}
