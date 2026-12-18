use super::*;
use crate::manager_data::storage::{DataAction, ResetPhase, ResetRecord};
use crate::mod_changes::transaction::{
    FileChange, Fingerprint, Mutation, RootKind, StagedFile, TransactionPath, TransactionRoots,
};

struct Fixture {
    _temp: tempfile::TempDir,
    location: PathBuf,
    source: PathBuf,
    selected: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(temp.path()).unwrap();
        let selected = base.join("replacement").join(user_paths::DATA_DIRECTORY);
        fs::create_dir_all(&selected).unwrap();
        Self {
            _temp: temp,
            location: base.join("bootstrap").join("data-location.json"),
            source: base.join("previous").join(user_paths::DATA_DIRECTORY),
            selected,
        }
    }

    fn blocked_parent() -> Self {
        let fixture = Self::new();
        fs::write(fixture.source.parent().unwrap(), b"not a directory").unwrap();
        fixture
    }

    fn choose(&self, failure: Failure<'_>, confirmed_fresh: bool) -> Reselection {
        failure
            .reselect(
                &self.location,
                &self.selected,
                confirmed_fresh,
                || Ok(self.source.clone()),
                |_| Some(self.game_root()),
            )
            .unwrap()
    }

    fn choose_blocked_parent(&self) -> Reselection {
        self.choose(
            Failure::Locate(&self.source, false, DirectoryProblem::NotDirectory),
            false,
        )
    }

    fn store_source(&self) -> Vec<u8> {
        fs::create_dir_all(&self.source).unwrap();
        user_paths::write_location_at(&self.location, &self.source).unwrap();
        fs::read(&self.location).unwrap()
    }

    fn custom_root(&self) -> DataRoot {
        let root = user_paths::locate_root(&self.location).unwrap();
        assert_eq!(root.path, self.source);
        assert!(root.custom);
        root
    }

    fn config(&self) -> String {
        let mut config = crate::config::default_config();
        config.game.path = self.game_root().to_string_lossy().into_owned();
        toml::to_string(&config).unwrap()
    }

    fn game_root(&self) -> PathBuf {
        self.selected.parent().unwrap().join("game")
    }
}

fn prepare_recovery(data_root: &Path, game_root: &Path) -> PathBuf {
    fs::create_dir_all(data_root).unwrap();
    fs::create_dir_all(game_root).unwrap();
    let payload = data_root.join("payload.dll");
    fs::write(&payload, b"pending mod").unwrap();
    let pending = transaction::prepare(
        &data_root.join(transaction::DIRECTORY_NAME),
        &TransactionRoots {
            game_root: game_root.to_path_buf(),
            data_root: data_root.to_path_buf(),
        },
        vec![Mutation::File(FileChange {
            target: TransactionPath {
                root: RootKind::Game,
                relative: "mod.dll".into(),
            },
            source: Some(StagedFile::capture(payload).unwrap()),
            expected: Fingerprint::Missing,
            require_single_link: false,
        })],
    )
    .unwrap();
    Path::new(pending.id()).join("journal.json")
}

struct DenyFileCreation<'a>(&'a Path);

impl<'a> DenyFileCreation<'a> {
    fn apply(path: &'a Path) -> Self {
        let inverse = Self(path);
        let result = Self::icacls(path, ["/deny", "*S-1-1-0:(WD)"]);
        assert!(result.status.success(), "icacls deny failed: {result:?}");
        inverse
    }

    fn icacls(path: &Path, args: [&str; 2]) -> std::process::Output {
        std::process::Command::new("icacls.exe")
            .arg(crate::display_path::display_path(path))
            .args(args)
            .output()
            .unwrap()
    }
}

impl Drop for DenyFileCreation<'_> {
    fn drop(&mut self) {
        let result = Self::icacls(self.0, ["/remove:d", "*S-1-1-0"]);
        if !std::thread::panicking() {
            assert!(result.status.success(), "icacls restore failed: {result:?}");
        }
    }
}

#[test]
fn blocked_parent_can_reselect_existing_config_without_moving_it() {
    let fixture = Fixture::blocked_parent();
    let config = fixture.config();
    let file = fixture.selected.join("config.toml");
    fs::write(&file, &config).unwrap();
    let recycle = fixture.selected.join("recycle-bin");
    fs::create_dir(&recycle).unwrap();
    fs::write(recycle.join("keep"), b"existing recycle data").unwrap();

    assert_eq!(fixture.choose_blocked_parent(), Reselection::Restart);
    let root = user_paths::locate_root_with_default(&fixture.location, || unreachable!()).unwrap();
    assert_eq!(root.path, fixture.selected);
    assert!(root.custom);
    assert_eq!(fs::read_to_string(file).unwrap(), config);
    assert_eq!(
        fs::read(recycle.join("keep")).unwrap(),
        b"existing recycle data"
    );
    assert!(!fixture.source.exists());
}

#[test]
fn rejecting_empty_or_invalid_configuration_does_not_publish_a_path() {
    let fixture = Fixture::blocked_parent();
    let rejected = Reselection::Rejected(Issue::InvalidSelection);
    assert_eq!(fixture.choose_blocked_parent(), rejected);
    fs::write(fixture.selected.join("config.toml"), b"not valid TOML").unwrap();
    fs::write(
        fixture.selected.join("config.previous.toml"),
        fixture.config(),
    )
    .unwrap();
    assert_eq!(fixture.choose_blocked_parent(), rejected);
    assert!(!fixture.location.exists());
}

#[test]
fn selecting_the_previous_config_does_not_create_a_replacement() {
    let fixture = Fixture::blocked_parent();
    let config = fixture.config();
    let backup = fixture.selected.join("config.previous.toml");
    fs::write(&backup, &config).unwrap();

    assert_eq!(fixture.choose_blocked_parent(), Reselection::Restart);
    assert!(!fixture.selected.join("config.toml").exists());
    assert_eq!(fs::read_to_string(backup).unwrap(), config);
    assert_eq!(
        user_paths::locate_root(&fixture.location).unwrap().path,
        fixture.selected
    );
}

#[test]
fn missing_custom_parent_or_leaf_can_be_reselected_without_recreating_it() {
    for remove_parent in [true, false] {
        let fixture = Fixture::new();
        fixture.store_source();
        let root = fixture.custom_root();
        fs::write(fixture.selected.join("config.toml"), fixture.config()).unwrap();
        fs::remove_dir(&fixture.source).unwrap();
        if remove_parent {
            fs::remove_dir(fixture.source.parent().unwrap()).unwrap();
        }
        let failure = if remove_parent {
            Failure::Locate(&fixture.source, true, DirectoryProblem::Unavailable)
        } else {
            Failure::DataRoot(&root)
        };

        assert_eq!(fixture.choose(failure, false), Reselection::Restart);
        assert_eq!(
            user_paths::locate_root(&fixture.location).unwrap().path,
            fixture.selected
        );
        assert!(!fixture.source.exists());
    }
}

#[test]
fn stale_selection_does_not_overwrite_a_new_location_or_a_restored_source() {
    for switch_pointer in [true, false] {
        let fixture = Fixture::new();
        fixture.store_source();
        let root = fixture.custom_root();
        fs::remove_dir(&fixture.source).unwrap();
        fs::write(fixture.selected.join("config.toml"), fixture.config()).unwrap();
        if switch_pointer {
            let other = fixture
                .selected
                .parent()
                .unwrap()
                .join("other")
                .join(user_paths::DATA_DIRECTORY);
            fs::create_dir_all(&other).unwrap();
            user_paths::write_location_at(&fixture.location, &other).unwrap();
        } else {
            fs::create_dir(&fixture.source).unwrap();
        }
        let before = fs::read(&fixture.location).unwrap();

        assert_eq!(
            fixture.choose(Failure::DataRoot(&root), false),
            Reselection::Restart
        );
        assert_eq!(fs::read(&fixture.location).unwrap(), before);
    }
}

#[test]
fn an_empty_replacement_requires_confirmation_and_must_stay_empty() {
    let fixture = Fixture::new();
    let before = fixture.store_source();
    let root = fixture.custom_root();
    fs::remove_dir(&fixture.source).unwrap();

    assert_eq!(
        fixture.choose(Failure::DataRoot(&root), false),
        Reselection::ConfirmFresh
    );
    assert_eq!(fs::read(&fixture.location).unwrap(), before);
    let unrelated = fixture.selected.join("keep.txt");
    fs::write(&unrelated, b"unrelated data").unwrap();
    assert_eq!(
        fixture.choose(Failure::DataRoot(&root), true),
        Reselection::Rejected(Issue::InvalidReplacement),
    );
    assert_eq!(fs::read(&fixture.location).unwrap(), before);
    assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated data");
    fs::remove_file(unrelated).unwrap();

    assert_eq!(
        fixture.choose(Failure::DataRoot(&root), true),
        Reselection::Restart
    );
    assert_eq!(
        user_paths::locate_root(&fixture.location).unwrap().path,
        fixture.selected
    );
    assert!(fs::read_dir(&fixture.selected).unwrap().next().is_none());
    assert!(!fixture.source.exists());
}

#[test]
fn invalid_replacement_leaves_the_saved_location_unchanged() {
    let fixture = Fixture::new();
    let before = fixture.store_source();
    let root = fixture.custom_root();
    fs::remove_dir(&fixture.source).unwrap();
    let wrong_name = fixture.selected.with_file_name("NotManagerData");
    fs::create_dir(&wrong_name).unwrap();

    let result = Failure::DataRoot(&root)
        .reselect(
            &fixture.location,
            &wrong_name,
            false,
            || unreachable!(),
            |_| unreachable!(),
        )
        .unwrap();
    assert_eq!(result, Reselection::Rejected(Issue::InvalidReplacement));
    assert_eq!(fs::read(&fixture.location).unwrap(), before);
    assert!(fs::read_dir(&wrong_name).unwrap().next().is_none());
}

#[test]
fn choosing_a_directory_does_not_discard_fixed_pending_or_malformed_records() {
    for malformed in [true, false] {
        let fixture = Fixture::new();
        let before = fixture.store_source();
        let root = fixture.custom_root();
        fs::remove_dir(&fixture.source).unwrap();
        fs::write(fixture.selected.join("config.toml"), fixture.config()).unwrap();
        let paths = ResetPaths::with_control(&fixture.selected, fixture.location.parent().unwrap())
            .unwrap();
        let journal = paths.journal();
        if malformed {
            fs::write(&journal, b"preserve unreadable journal").unwrap();
        } else {
            paths
                .write_record(&ResetRecord {
                    token: uuid::Uuid::new_v4(),
                    owner_pid: u32::MAX,
                    owner_started: 0,
                    phase: ResetPhase::Pending,
                    error: None,
                    reported: false,
                    locale: None,
                    failed_from: None,
                    action: DataAction::Clear,
                    fingerprint: None,
                    data_root: Some(fixture.source.clone()),
                })
                .unwrap();
        }
        let record = fs::read(&journal).unwrap();

        assert_eq!(
            fixture.choose(Failure::DataRoot(&root), false),
            Reselection::Rejected(Issue::RecoveryBlocked),
        );
        assert_eq!(fs::read(&fixture.location).unwrap(), before);
        assert_eq!(fs::read(journal).unwrap(), record);
    }
}

#[test]
fn readable_read_only_source_cannot_leave_its_transaction_behind() {
    let fixture = Fixture::new();
    let location = fixture.store_source();
    let root = fixture.custom_root();
    fs::write(fixture.selected.join("config.toml"), fixture.config()).unwrap();
    let game = fixture.game_root();
    let journal = fixture
        .source
        .join(transaction::DIRECTORY_NAME)
        .join(prepare_recovery(&fixture.source, &game));
    let before = fs::read(&journal).unwrap();

    let _permissions = DenyFileCreation::apply(&fixture.source);
    assert!(not_writable(&root, false));
    assert_eq!(fs::read(&journal).unwrap(), before);
    assert_eq!(
        fixture.choose(Failure::DataRoot(&root), false),
        Reselection::Rejected(Issue::RecoveryBlocked),
    );
    assert_eq!(fs::read(&fixture.location).unwrap(), location);
    assert_eq!(fs::read(&journal).unwrap(), before);
    assert!(!game.join("mod.dll").exists());
}

#[test]
fn reselecting_keeps_transactions_only_at_their_verified_root() {
    for moved in [false, true] {
        let fixture = Fixture::blocked_parent();
        fs::write(fixture.selected.join("config.toml"), fixture.config()).unwrap();
        let base = fixture.location.parent().unwrap().parent().unwrap();
        let data_root = if moved {
            base.join("original").join(user_paths::DATA_DIRECTORY)
        } else {
            fixture.selected.clone()
        };
        let game_root = fixture.game_root();
        let transaction_root = data_root.join(transaction::DIRECTORY_NAME);
        let relative = prepare_recovery(&data_root, &game_root);
        let original = fs::read(transaction_root.join(&relative)).unwrap();
        let selected_transactions = fixture.selected.join(transaction::DIRECTORY_NAME);
        if moved {
            fs::rename(transaction_root, &selected_transactions).unwrap();
        }

        let result = fixture.choose_blocked_parent();
        if moved {
            assert_eq!(result, Reselection::Rejected(Issue::RecoveryBlocked));
            assert!(!fixture.location.exists());
        } else {
            assert_eq!(result, Reselection::Restart);
            assert_eq!(
                user_paths::locate_root(&fixture.location).unwrap().path,
                fixture.selected
            );
        }
        assert!(!game_root.join("mod.dll").exists());
        assert_eq!(
            fs::read(selected_transactions.join(relative)).unwrap(),
            original
        );
    }
}
