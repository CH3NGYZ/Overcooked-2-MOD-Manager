use super::*;
use crate::{
    asset_bundle::{
        Recompression,
        recompress::{needs_conversion, tests::fixture, to_lz4hc3},
    },
    config::ConfigService,
};
use std::sync::atomic::Ordering;

struct Workspace {
    _temporary: tempfile::TempDir,
    game: PathBuf,
    state: AppState,
}

impl Workspace {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let game = root.join("game");
        let config = ConfigService::for_test(root.join("manager"));
        let mut settings = config.load_or_default();
        settings.game.path = game.to_str().unwrap().to_string();
        settings.game.runtime = crate::models::GameRuntime::Wine;
        fs::create_dir_all(game.join("BepInEx/plugins")).unwrap();
        fs::write(game.join("Overcooked2.exe"), b"fixture").unwrap();
        config.save(&settings).unwrap();
        Self {
            _temporary: temporary,
            game,
            state: AppState::with_config(config),
        }
    }

    fn plugin(&self, folder: &str, family: Family, version: &str, enabled: bool) -> InstalledMod {
        let dll_file = format!("BepInEx/plugins/{folder}/Actual-{}.dll", family.guid());
        let path = self.game.join(if enabled {
            dll_file.clone()
        } else {
            mods::disabled_dll_file(&dll_file)
        });
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            crate::mods::test_support::plugin_blob(family.guid(), "Fixture", version),
        )
        .unwrap();
        crate::mods::test_support::plain_mod(
            &dll_file,
            serde_json::json!({
                "guid": family.guid(), "version": version, "enabled": enabled,
            }),
        )
    }

    fn ready(&self) -> [PathBuf; 2] {
        let mods = vec![
            self.plugin("DIY", Family::Diy, "1.2.0", true),
            self.plugin("Web", Family::Web, "1.2.0", true),
        ];
        let mut snapshots = self.state.local_mod_snapshot.lock().unwrap();
        let generation = snapshots.begin(Some(&self.game));
        snapshots
            .publish(generation, Some(&self.game), mods)
            .unwrap();
        ["DIY", "Web"].map(|name| self.game.join("BepInEx/plugins").join(name))
    }
}

#[test]
fn queue_rules_bind_to_highest_dll_and_ignore_wrong_family_plain_files_and_links() {
    let ws = Workspace::new();
    let installed = [
        ws.plugin("Old", Family::Diy, "1.2.0", true),
        ws.plugin("New", Family::Diy, "1.2.1", false),
        ws.plugin("Web", Family::Web, "1.2.0", true),
    ];
    let dirs = directories(&ws.game, &installed);
    assert_eq!(dirs.len(), 2);
    assert!(dirs[0].1.ends_with("New"));
    assert!(dirs[1].1.ends_with("Web"));
    for (family, dir) in dirs {
        let (yes, no) = match family {
            Family::Diy => ("COMMON1", "commonW1"),
            Family::Web => ("commonw2", "common2"),
        };
        let bytes = fixture(&[2; 1024], false);
        fs::write(dir.join(yes), &bytes).unwrap();
        fs::write(dir.join(no), &bytes).unwrap();
        fs::write(dir.join("commonWtext"), b"not a bundle").unwrap();
        fs::write(dir.join("commontext"), b"not a bundle").unwrap();
        fs::create_dir(dir.join("levels")).unwrap();
        fs::write(dir.join("levels").join(yes), &bytes).unwrap();
        let backing = dir.join("backing");
        fs::write(&backing, &bytes).unwrap();
        fs::hard_link(&backing, dir.join(format!("{yes}-linked"))).unwrap();
        assert_eq!(paths(&dir, family).unwrap(), [dir.join(yes)]);
    }
    let ambiguous = [
        installed[0].clone(),
        installed[1].clone(),
        ws.plugin("Other", Family::Diy, "1.2.1", true),
    ];
    assert!(directories(&ws.game, &ambiguous).is_empty());
    let shared = [
        installed[1].clone(),
        ws.plugin("New", Family::Web, "1.2.0", true),
    ];
    assert!(directories(&ws.game, &shared).is_empty());
}

#[test]
#[ignore = "requires OC2_COMMON_DIY_ZIP and OC2_COMMON_WEB_ZIP; writes only temporary copies"]
fn real_guid_selected_common_bundles_convert_through_streaming_transactions() {
    let ws = Workspace::new();
    for variable in ["OC2_COMMON_DIY_ZIP", "OC2_COMMON_WEB_ZIP"] {
        let source = PathBuf::from(std::env::var_os(variable).expect(variable));
        let name = source.file_name().unwrap().to_str().unwrap();
        crate::archive::extract_local_mod_zip_pending(&source, &ws.game, name)
            .unwrap()
            .commit();
    }
    let installed =
        mods::scan_mods_with_manifests(&ws.game, &ws.state.config.load_or_default(), None);
    let dirs = directories(&ws.game, &installed);
    assert_eq!(dirs.len(), 2, "GUID-selected DIYLevel and Web directories");
    let roots = crate::level_sets::LevelSetRoots::new(ws.game.clone(), None);
    super::super::set_game_running(false, None);
    let mut converted = [0; 2];
    for (index, (family, directory)) in dirs.into_iter().enumerate() {
        let files = paths(&directory, family).unwrap();
        assert!(!files.is_empty(), "{}", directory.display());
        for path in files {
            let needed = needs_conversion(&path, Recompression::Lz4Hc3).unwrap();
            let started = std::time::Instant::now();
            let convert = || {
                super::super::convert(
                    &path,
                    &roots,
                    Some((&directory, family)),
                    &std::sync::atomic::AtomicBool::new(true),
                    &ws.state.config.cache_dir().join("conversion-test"),
                    &ws.state,
                    &|_, _| {},
                    super::super::GENERATION.load(Ordering::SeqCst),
                )
                .unwrap()
            };
            assert_eq!(convert(), Some(needed));
            assert!(!needs_conversion(&path, Recompression::Lz4Hc3).unwrap());
            assert_eq!(convert(), Some(false));
            converted[index] += usize::from(needed);
            eprintln!(
                "common streaming: {} converted={needed} elapsed={:?}",
                path.display(),
                started.elapsed()
            );
        }
    }
    assert!(converted.iter().all(|&count| count > 0), "{converted:?}");
}

#[test]
fn confirmed_cleanup_backs_up_only_bundles_in_the_wrong_directories() {
    let ws = Workspace::new();
    let [diy, web] = ws.ready();
    let lzma = fixture(&vec![7; 250_000], false);
    let lz4 = to_lz4hc3(&lzma, &|_, _| {}, &|| true).unwrap().unwrap();
    let different = fixture(&vec![8; 250_000], false);
    for (dir, name, data) in [
        (&diy, "commonW1", &lzma),
        (&web, "commonW1", &lz4),
        (&web, "common1", &lzma),
        (&diy, "common1", &lz4),
        (&diy, "commonW-only", &lzma),
        (&web, "common-different", &different),
        (&diy, "common-different", &lzma),
    ] {
        fs::write(dir.join(name), data).unwrap();
    }
    fs::write(web.join("common-ordinary"), b"not an asset bundle").unwrap();
    let preview = inspect(&ws.state).unwrap();
    assert_eq!(preview.pairs.len(), 4);
    assert_eq!(
        preview.pairs.iter().filter(|pair| pair.duplicate).count(),
        2
    );
    assert!(diy.join("commonW1").exists() && web.join("common1").exists());
    let result = apply(&ws.state, &preview.revision).unwrap();
    assert_eq!(result.removed, 4);
    let backup = PathBuf::from(result.backup_path).join("BepInEx/plugins");
    assert!(!diy.join("commonW1").exists() && !web.join("common1").exists());
    assert_eq!(fs::read(web.join("commonW1")).unwrap(), lz4);
    assert_eq!(fs::read(diy.join("common1")).unwrap(), lz4);
    assert_eq!(fs::read(diy.join("common-different")).unwrap(), lzma);
    assert_eq!(
        fs::read(web.join("common-ordinary")).unwrap(),
        b"not an asset bundle"
    );
    assert!(!diy.join("commonW-only").exists() && !web.join("common-different").exists());
    assert_eq!(fs::read(backup.join("DIY/commonW-only")).unwrap(), lzma);
    assert_eq!(
        fs::read(backup.join("Web/common-different")).unwrap(),
        different
    );
    assert_eq!(fs::read(backup.join("DIY/commonW1")).unwrap(), lzma);
    assert_eq!(fs::read(backup.join("Web/common1")).unwrap(), lzma);
    assert!(inspect(&ws.state).unwrap().pairs.is_empty());
}

#[test]
fn running_game_and_stale_preview_are_rejected_without_changing_files() {
    let ws = Workspace::new();
    let [diy, web] = ws.ready();
    let same = fixture(&[9; 1024], true);
    let different = fixture(&[8; 1024], true);
    let fixed = diy.join("common2");
    let misplaced = web.join("common2");
    fs::write(&fixed, &same).unwrap();
    fs::write(&misplaced, &same).unwrap();
    let preview = inspect(&ws.state).unwrap();
    ws.state.game_running_for_test.store(true, Ordering::SeqCst);
    assert_eq!(
        apply(&ws.state, &preview.revision).unwrap_err(),
        "game.running"
    );
    ws.state
        .game_running_for_test
        .store(false, Ordering::SeqCst);
    fs::write(&fixed, &different).unwrap();
    assert_eq!(apply(&ws.state, &preview.revision).unwrap_err(), STALE);
    assert_eq!(fs::read(&misplaced).unwrap(), same);
    assert_eq!(fs::read(&fixed).unwrap(), different);
    assert!(!ws.state.config.backups_dir().exists());
}
