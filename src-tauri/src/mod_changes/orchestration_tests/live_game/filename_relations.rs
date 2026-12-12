use super::*;

const MUSIC_DIR: &str = "BepInEx/plugins/FixtureMusic";
const MUSIC_NAME: &str = "theme.bank";
const MUSIC_PATH: &str = "BepInEx/plugins/FixtureMusic/theme.bank";

fn filename_relation(
    kind: RelationKind,
    filename: &str,
    directory: Option<&str>,
) -> RepositoryRelation {
    RepositoryRelation {
        kind,
        filename: Some(filename.into()),
        location: directory.map(|directory| vec![directory.into()]),
        ..requires("", "")
    }
}

fn assert_missing_music(plan: &ChangePlan) {
    assert_eq!(plan.result.status, SolveStatus::Unsatisfiable);
    assert!(
        plan.result.blockers.iter().any(|blocker| {
            blocker.code == "required_file_missing" && blocker.owner_id.as_deref() == Some(MAP_ID)
        }),
        "{:?}",
        plan.result
    );
}

#[tokio::test]
async fn map_import_requires_direct_music_and_protects_it_from_another_owner() {
    let conflict = filename_relation(RelationKind::Conflicts, MUSIC_NAME, Some(MUSIC_DIR));
    let f = setup(
        vec![repository(
            CONFLICT,
            CONFLICT_GUID,
            &[VERSION],
            vec![conflict],
        )],
        vec![filename_relation(
            RelationKind::Requires,
            MUSIC_NAME,
            Some(MUSIC_DIR),
        )],
    );
    install(&f, CONFLICT, CONFLICT_GUID, VERSION, false);
    write(
        &f.game.join(MUSIC_DIR).join("nested").join(MUSIC_NAME),
        b"same name in a subdirectory",
    );

    let before = snapshot(&f);
    let missing = planning::create(&f.state, import(&f, &[])).unwrap();
    assert_missing_music(&missing);

    let staged = planning::create(&f.state, import(&f, &[(MUSIC_PATH, b"staged music")])).unwrap();
    assert_map_only(&staged);
    let staged = ready(prepare(&f, &staged).await);
    execution::cancel(&f.state, &staged.plan_id).unwrap();
    assert_eq!(snapshot(&f), before);

    let music = f.game.join(MUSIC_PATH);
    write(&music, b"installed music");
    let installed = planning::create(&f.state, import(&f, &[])).unwrap();
    assert_map_only(&installed);
    let installed = ready(prepare(&f, &installed).await);
    execution::commit(&f.state, &mut take(&f, &installed), |_| {}).unwrap();
    assert_eq!(fs::read(installed_map(&f).join("scene")).unwrap(), SCENE);

    let before = snapshot(&f);
    let blocked = planning::create(&f.state, request(CONFLICT, None, true)).unwrap();
    assert_missing_music(&blocked);
    assert!(blocked.file_conflict_removals.is_empty());
    assert_eq!(snapshot(&f), before);
    assert_eq!(fs::read(music).unwrap(), b"installed music");
}

#[test]
fn filename_conflict_cannot_remove_a_required_guid_provider() {
    let guid = "fixture.audio";
    let f = setup(
        vec![],
        vec![
            requires(guid, ">=1"),
            filename_relation(RelationKind::Conflicts, "Audio.dll", None),
        ],
    );
    let dll = f.game.join("BepInEx/plugins/Audio.dll");
    let content = mods::plugin_blob(guid, "Audio", "1.0.0");
    write(&dll, &content);

    let before = snapshot(&f);
    let plan = planning::create(&f.state, import(&f, &[])).unwrap();
    assert_eq!(
        plan.result.status,
        SolveStatus::Unsatisfiable,
        "{:?}",
        plan.result
    );
    assert!(
        plan.result.blockers.iter().any(|blocker| {
            blocker
                .message
                .starts_with("modChanges.conflictingFileRequired?")
        }),
        "{:?}",
        plan.result
    );
    assert!(plan.file_conflict_removals.is_empty());
    assert_eq!(snapshot(&f), before);
}

#[tokio::test]
async fn map_import_confirms_and_recycles_only_direct_conflicting_libraries() {
    let dependencies = [
        "BepInEx/plugins/LegacyAudio/ArchiveCodec.dll",
        "BepInEx/plugins/LegacyCodec.dll",
    ];
    let preserved = [
        "BepInEx/plugins/ArchiveCodec.dll",
        "BepInEx/plugins/LegacyAudio/nested/ArchiveCodec.dll",
        "BepInEx/plugins/LegacyAudio/LegacyCodec.dll",
    ];
    let library = include_bytes!("../duplicate_release_target/fastinit_version.pe");
    let f = setup(
        vec![],
        vec![
            filename_relation(
                RelationKind::Conflicts,
                "ArchiveCodec.dll",
                Some("BepInEx/plugins/LegacyAudio"),
            ),
            filename_relation(RelationKind::Conflicts, "LegacyCodec.dll", None),
        ],
    );
    for path in dependencies.into_iter().chain(preserved) {
        write(&f.game.join(path), library);
    }

    let before = snapshot(&f);
    let plan = planning::create(&f.state, import(&f, &[])).unwrap();
    assert_map_only(&plan);
    let prepared = ready(prepare(&f, &plan).await);
    for preview in [&plan, &prepared] {
        let mut paths = preview
            .file_conflict_removals
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>();
        paths.sort_unstable();
        assert_eq!(paths, dependencies);
    }
    let recycle = f.state.config.mod_recycle_bin_dir();
    assert_eq!(snapshot(&f), before);
    assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
    execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
    for path in dependencies {
        assert!(!f.game.join(path).exists(), "{path}");
    }
    for path in preserved {
        assert_eq!(fs::read(f.game.join(path)).unwrap().as_slice(), library);
    }

    let entries = crate::recycle_bin::list(&recycle).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("expected one recycle entry for both conflicting libraries");
    };
    crate::recycle_bin::restore(
        &recycle,
        &f.state.config.manifests_dir(),
        &f.game,
        &entry.id,
    )
    .unwrap();
    for path in dependencies {
        assert_eq!(fs::read(f.game.join(path)).unwrap().as_slice(), library);
    }
    assert!(crate::recycle_bin::list(&recycle).unwrap().is_empty());
}

#[tokio::test]
async fn filename_hash_requires_matching_installed_or_staged_music() {
    use sha2::{Digest, Sha256};
    let content = b"required music";
    let requirement = RepositoryRelation {
        hash: Some(format!("{:X}", Sha256::digest(content))),
        ..filename_relation(RelationKind::Requires, MUSIC_NAME, Some(MUSIC_DIR))
    };
    let f = setup(vec![], vec![requirement]);
    write(
        &f.game.join(MUSIC_DIR).join("nested").join(MUSIC_NAME),
        content,
    );
    let wrong =
        planning::create(&f.state, import(&f, &[(MUSIC_PATH, b"wrong staged bytes")])).unwrap();
    assert_missing_music(&wrong);
    let staged = planning::create(&f.state, import(&f, &[(MUSIC_PATH, content)])).unwrap();
    assert_map_only(&staged);
    let staged = ready(prepare(&f, &staged).await);
    execution::cancel(&f.state, &staged.plan_id).unwrap();

    let path = f.game.join(MUSIC_PATH);
    write(&path, b"wrong installed bytes");
    assert_missing_music(&planning::create(&f.state, import(&f, &[])).unwrap());
    write(&path, content);
    let live = planning::create(&f.state, import(&f, &[])).unwrap();
    assert_map_only(&live);
    let live = ready(prepare(&f, &live).await);
    execution::commit(&f.state, &mut take(&f, &live), |_| {}).unwrap();
    assert_eq!(fs::read(path).unwrap(), content);
}

#[tokio::test]
async fn filename_hash_recycles_only_same_name_directory_and_content() {
    use sha2::{Digest, Sha256};
    let content = b"old music";
    let other = "BepInEx/plugins/OtherMusic/theme.bank";
    let renamed = "BepInEx/plugins/FixtureMusic/renamed.bank";
    let nested = "BepInEx/plugins/FixtureMusic/nested/theme.bank";
    let conflict = RepositoryRelation {
        hash: Some(format!("{:x}", Sha256::digest(content))),
        location: Some(vec![MUSIC_DIR.into(), "BepInEx/plugins/OtherMusic".into()]),
        ..filename_relation(RelationKind::Conflicts, MUSIC_NAME, None)
    };
    let f = setup(vec![], vec![conflict]);
    for path in [MUSIC_PATH, renamed, nested] {
        write(&f.game.join(path), content);
    }
    write(&f.game.join(other), b"same name, different bytes");
    let plan = planning::create(&f.state, import(&f, &[])).unwrap();
    assert_map_only(&plan);
    let plan = ready(prepare(&f, &plan).await);
    assert_eq!(
        plan.file_conflict_removals
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        [MUSIC_PATH]
    );
    execution::commit(&f.state, &mut take(&f, &plan), |_| {}).unwrap();
    assert!(!f.game.join(MUSIC_PATH).exists());
    for path in [other, renamed, nested] {
        assert!(f.game.join(path).exists(), "{path}");
    }
}
