use super::*;
use crate::level_sets::{install, paths, scan, zip_inspect};
use std::{env, fs, time::Instant};

/// Exercises the original ZIP, a scratch installation, and real preview assets
/// without running map DLLs or writing to the installed game.
#[test]
#[ignore = "set OC2_LARGE_MAP_ZIP and provide the installed game assets"]
fn imports_scans_and_previews_the_large_map_zip() {
    let zip = PathBuf::from(env::var_os("OC2_LARGE_MAP_ZIP").expect("original ZIP path"));
    let started = Instant::now();
    let sets = zip_inspect::inspect_zip(&zip).expect("inspect original large-map ZIP");
    let [set] = sets.as_slice() else {
        panic!("expected one level set")
    };
    assert!(!set.metadata.levels.is_empty());
    eprintln!(
        "ZIP inspection: name={}, version={}, levels={}, files={}, elapsed={:?}",
        set.metadata.name,
        set.metadata.version,
        set.metadata.levels.len(),
        set.files.len(),
        started.elapsed()
    );

    let scratch = tempfile::tempdir().unwrap();
    fs::create_dir_all(scratch.path().join(crate::framework::DIYLEVEL_DIR)).unwrap();
    let roots = paths::test_roots(scratch.path());
    install::install_parsed_sets(
        &sets,
        &zip,
        &roots,
        &scratch.path().join("manifests"),
        std::slice::from_ref(&set.dir_name),
        None,
    )
    .expect("extract only into scratch game root");
    let started = Instant::now();
    let mut scanned = scan::scan_level_sets(&roots);
    assert_eq!(scanned.len(), 1);
    let scanned = scanned.pop().unwrap();
    assert_eq!(
        scanned.metadata.as_ref(),
        Some(&set.metadata),
        "{:?}",
        scanned.error
    );
    eprintln!("Installed-map scan: elapsed={:?}", started.elapsed());

    let game = PathBuf::from(
        env::var_os("OC2_GAME_ROOT")
            .unwrap_or_else(|| "E:/SteamLibrary/steamapps/common/Overcooked! 2".into()),
    );
    let roots = paths::test_roots(&game);
    let info = scan::locate_info_file(&scanned.path).expect("installed info file");
    if let Some(loose) = env::var_os("OC2_LARGE_INFO_FIXTURE") {
        let read_input = crate::asset_bundle::read_level_set_metadata_input;
        let loose = read_input(Path::new(&loose)).expect("unpacked LZMA fixture");
        let zipped = read_input(&info).expect("installed ZIP fixture");
        assert_eq!(loose.digest(), zipped.digest());
        assert_eq!(loose.parse().unwrap(), set.metadata);
        eprintln!("Metadata digest and parse are identical for both packings");
    }
    let started = Instant::now();
    let mut context = Context::load_file(&info, &scanned.path, &roots).expect("preview catalog");
    assert_eq!(context.levels.len(), set.metadata.levels.len());
    assert!(context.raw.is_empty() && context.documents.iter().all(|doc| doc.backing.is_some()));
    for (actual, expected) in context.levels.iter().zip(&set.metadata.levels) {
        assert_eq!(
            (&actual.name, &actual.scene_name),
            (&expected.name, &expected.scene_name)
        );
        assert!(actual.scene_exists, "missing scene {}", actual.scene_name);
    }
    eprintln!(
        "Preview catalog: scenes={}, Horde-enabled levels={}, elapsed={:?}",
        context.levels.len(),
        context
            .levels
            .iter()
            .filter(|level| !level.horde_players.is_empty())
            .count(),
        started.elapsed()
    );

    let picture = (0..context.levels.len())
        .find_map(|index| {
            let picture = context.picture(index).expect("read level screenshot");
            assert_ne!(picture.state, "error");
            (picture.state == "ready").then_some(picture)
        })
        .expect("a level with a packaged screenshot");
    assert!(
        picture
            .data_url
            .as_deref()
            .is_some_and(|url| url.starts_with("data:image/png;base64,iVBORw0KGgo"))
    );
    let index = context
        .levels
        .iter()
        .position(|level| level.active_recipe_count > 0)
        .expect("a playable menu");
    let recipes = context.recipes(index).expect("read level recipes");
    assert_eq!(recipes.len(), context.levels[index].recipe_count);
    let resolved = recipes
        .iter()
        .filter(|recipe| recipe.active && recipe.resolved)
        .count();
    assert!(resolved > 0, "at least one active recipe must resolve");
    eprintln!(
        "Preview assets: screenshot={}x{}, recipes={}/{}, elapsed={:?}",
        picture.width,
        picture.height,
        resolved,
        recipes.len(),
        started.elapsed()
    );
}
