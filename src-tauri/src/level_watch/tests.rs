use super::*;
use notify::{
    EventKind,
    event::{CreateKind, ModifyKind, RemoveKind, RenameMode},
};
use std::{fs, path::Path, sync::mpsc, time::Duration};

fn changed_sets(roots: &[PathBuf], paths: &[PathBuf]) -> Option<Vec<String>> {
    let mut names = std::collections::BTreeSet::new();
    for path in paths {
        let relative = roots
            .iter()
            .find_map(|root| crate::directory_watch::relative_path(path, root))?;
        let Some(std::path::Component::Normal(name)) = relative.components().next() else {
            return None;
        };
        names.insert(name.to_string_lossy().into_owned());
    }
    Some(names.into_iter().collect())
}

#[test]
fn filter_projects_only_current_sets_and_real_root_topology() {
    let temp = tempfile::tempdir().unwrap();
    let game = crate::game::resolve_existing_ancestor(temp.path()).unwrap();
    let map = game.join("BepInEx/plugins/New/levels");
    let disabled = game.join("BepInEx/cache/modmanager_disabled_maps");
    fs::create_dir_all(&map).unwrap();
    let scopes = [
        RootScope::new(&game, map.clone(), map.clone()),
        RootScope::new(&game, disabled.clone(), disabled.clone()),
    ];
    let event = |kind, path: &Path| Event::new(kind).add_path(path.to_path_buf());
    let remove = EventKind::Remove(RemoveKind::Any);
    for path in [
        game.join("save.json"),
        game.join("BepInEx/plugins/Old/levels/pear/info"),
        game.join("BepInEx/plugins/New/settings.cfg"),
        game.join("BepInEx/cache/Other"),
        map.clone(),
    ] {
        assert!(!accept_event(
            &scopes,
            &mut event(EventKind::Modify(ModifyKind::Any), &path)
        ));
        if path != map {
            assert!(!accept_event(&scopes, &mut event(remove, &path)));
        }
    }
    let mut multi = event(
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
        &map.join("pear/info"),
    )
    .add_path(disabled.join("pear/info"))
    .add_path(game.join("outside"));
    assert!(accept_event(&scopes, &mut multi));
    assert_eq!(
        multi.paths,
        [map.join("pear/info"), disabled.join("pear/info")]
    );
    let cache = game.join("BepInEx/cache");
    fs::create_dir(&cache).unwrap();
    let mut created = event(EventKind::Create(CreateKind::Any), &cache);
    assert!(accept_event(&scopes, &mut created));
    assert_eq!(created.paths, [cache]);
    let mut removed = event(remove, map.parent().unwrap());
    assert!(accept_event(&scopes, &mut removed));
    assert_eq!(removed.paths, [map.parent().unwrap()]);
}

#[test]
fn os_watch_ignores_siblings_and_recovers_missing_and_replaced_roots() {
    let temp = tempfile::tempdir().unwrap();
    let game = crate::game::resolve_existing_ancestor(temp.path()).unwrap();
    let map = game.join("BepInEx/plugins/New/levels");
    let old = game.join("BepInEx/plugins/Old/levels");
    let disabled = game.join("BepInEx/cache/modmanager_disabled_maps");
    fs::create_dir_all(&map).unwrap();
    fs::create_dir_all(&old).unwrap();
    let watcher = LevelWatcher::default();
    let register = |reattach| {
        let (sent, received) = mpsc::channel();
        let scopes = [map.clone(), disabled.clone()]
            .into_iter()
            .map(|path| RootScope::new(&game, path.clone(), path))
            .collect();
        watcher.watch_paths(&game, scopes, reattach, move |_, roots, batch| {
            let _ = sent.send(changed_sets(roots, &batch));
        });
        received
    };
    let received = register(false);
    fs::write(old.join("not-a-current-map"), "ignored").unwrap();
    fs::write(map.parent().unwrap().join("not-in-levels"), "ignored").unwrap();
    fs::write(game.join("BepInEx/neighbor"), "ignored").unwrap();
    assert_eq!(
        received.recv_timeout(Duration::from_millis(1200)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    let current_set = map.join("current");
    fs::create_dir(&current_set).unwrap();
    fs::write(current_set.join("info"), "first").unwrap();
    assert_eq!(
        received.recv_timeout(Duration::from_secs(5)).unwrap(),
        Some(vec!["current".into()])
    );

    // Missing intermediate cache directory then the disabled root both appear.
    fs::create_dir_all(&disabled).unwrap();
    assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap(), None);
    let received = register(true);
    fs::create_dir(disabled.join("paused")).unwrap();
    assert_eq!(
        received.recv_timeout(Duration::from_secs(5)).unwrap(),
        Some(vec!["paused".into()])
    );

    // Directory replacement at the same path is not the same native handle.
    fs::rename(&map, game.join("retired-levels")).unwrap();
    fs::create_dir(&map).unwrap();
    assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap(), None);
    let received = register(true);
    fs::create_dir(map.join("fresh")).unwrap();
    assert_eq!(
        received.recv_timeout(Duration::from_secs(5)).unwrap(),
        Some(vec!["fresh".into()])
    );
}

#[cfg(windows)]
#[test]
fn windows_watch_allows_rename_and_delete_of_plugins_with_live_map_events() {
    let temp = tempfile::tempdir().unwrap();
    let game = crate::game::resolve_existing_ancestor(temp.path()).unwrap();
    let plugins = game.join(crate::mods::file_state::PLUGINS_DIR);
    let levels = plugins.join("DIYLevel/levels");
    let disabled = game.join("BepInEx/cache/modmanager_disabled_maps");
    fs::create_dir_all(&levels).unwrap();
    fs::create_dir_all(&disabled).unwrap();
    let watcher = LevelWatcher::default();
    let (sent, received) = mpsc::channel();
    let scopes = [&levels, &disabled]
        .into_iter()
        .map(|root| RootScope::new(&game, root.clone(), root.clone()))
        .collect();
    watcher.watch_paths(&game, scopes, false, move |_, roots, batch| {
        let _ = sent.send(changed_sets(roots, &batch));
    });
    let next = || received.recv_timeout(Duration::from_secs(5)).unwrap();
    fs::create_dir(levels.join("original")).unwrap();
    assert_eq!(next(), Some(vec!["original".into()]));

    let disabled_map = disabled.join("paused");
    fs::create_dir(&disabled_map).unwrap();
    assert_eq!(next(), Some(vec!["paused".into()]));

    let retired = plugins.with_file_name(".oc2-batch-test.tree-old");
    fs::rename(&plugins, &retired).unwrap();
    assert_eq!(next(), None);
    fs::rename(&retired, &plugins).unwrap();
    assert_eq!(next(), None);

    fs::remove_dir_all(&plugins).unwrap();
    assert_eq!(next(), None);
    fs::create_dir_all(&levels).unwrap();
    assert_eq!(next(), None);
    let new_map = levels.join("fresh");
    fs::create_dir(&new_map).unwrap();
    fs::write(new_map.join("info"), b"new map").unwrap();
    assert_eq!(next(), Some(vec!["fresh".into()]));
}
