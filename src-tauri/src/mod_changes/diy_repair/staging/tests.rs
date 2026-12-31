use super::*;
use crate::{
    archive::{
        self,
        release_download::tests::{Server, reuse_tests::served},
    },
    config::ConfigService,
    mod_changes::transaction::{FileChange, StagedFile, StagedTree, TreeChange},
    models::{
        AssetRule, AssetRuleType, ModRepositoryBundle, PlanOverride, PlanReference, PlanStep,
        ReleaseInfo, RepositoryRelation, RepositorySource, RouteOverride,
    },
    repository_sources::{DEFAULT_INDEX_ID, SourceLocation, replacements::authorize_child_sources},
};
use std::io::{Cursor, Write};

pub(super) mod replay;

fn import_web_repositories(service: &ConfigService, config: &mut AppConfig) {
    const SOURCE: &str = "repositories-guojia99";
    const DOCUMENT: &str = "mods/mods-guojia99.toml";
    let mut repositories = SourceLocation::parse(DOCUMENT)
        .unwrap()
        .bundled_document()
        .unwrap()
        .repositories;
    for repo in &mut repositories {
        repo.source_id = Some(SOURCE.into());
    }
    config.repository_sources.push(RepositorySource {
        id: SOURCE.into(),
        nickname: "WLoader".into(),
        nickname_i18n: Default::default(),
        note_i18n: Default::default(),
        url: config.data_provider.document(DOCUMENT),
        region: None,
        builtin: true,
        parent_id: Some(DEFAULT_INDEX_ID.into()),
        network_plan: Default::default(),
    });
    assert!(
        service
            .import_bundle(
                config,
                &ModRepositoryBundle {
                    format: "oc2-mod-repository-bundle".into(),
                    schema_version: 1,
                    exported_at: String::new(),
                    repositories,
                    repository_sources: vec![],
                },
                "overwrite",
            )
            .valid
    );
    authorize_child_sources(
        config,
        DEFAULT_INDEX_ID,
        &[SOURCE.into()],
        service.data_selection().1,
    );
    for web in &mut config.repositories {
        if web.plugin_guid.eq_ignore_ascii_case(RUNTIME_WLOADER_GUID) {
            set_loopback_route(web);
        }
    }
}

fn web_fixture(state: &AppState) -> (AppConfig, ModRepositoryConfig) {
    let mut config = crate::config::default_config();
    state
        .config
        .save_with_selection(&mut config, Some("global"), None)
        .unwrap();
    import_web_repositories(&state.config, &mut config);
    let web = web_repository(&config).unwrap().clone();
    (config, web)
}

fn with_web_fixture(mut config: AppConfig, web: ModRepositoryConfig) -> AppConfig {
    let current = config
        .repositories
        .iter_mut()
        .find(|repo| repo.id == web.id)
        .unwrap();
    *current = web;
    config
}

fn requires(guid: &str, version: &str) -> RepositoryRelation {
    RepositoryRelation {
        kind: RelationKind::Requires,
        guid: guid.into(),
        map_id: None,
        filename: None,
        hash: None,
        version: version.into(),
        prerelease: None,
        location: None,
        optional: false,
        group: String::new(),
        install_by_default: false,
    }
}

fn zip(directory: &str, plugin: &str, guid: &str, version: &str) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file(
            format!("{directory}/{plugin}.dll"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    writer
        .write_all(&mods::plugin_blob(guid, plugin, version))
        .unwrap();
    if guid == DIYLEVEL.guid {
        writer
            .start_file(
                format!("{directory}/levels/sample/info"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer.write_all(b"shipped sample map").unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn repository(identity: &RepositoryIdentity) -> ModRepositoryConfig {
    let mut repository = crate::community::repository_from_coordinates(
        &Provider::Github,
        identity.owner,
        identity.repository,
        "",
        "",
    )
    .unwrap();
    repository.id = uuid::Uuid::new_v4().to_string();
    repository.source_id = None;
    repository.plugin_guid = identity.guid.into();
    repository.install_target = PLUGINS_DIR.into();
    repository.cached_releases_complete = true;
    repository.releases_cached_at = Some(1);
    repository.asset_rules = vec![AssetRule {
        rule_type: AssetRuleType::Glob,
        value: "*.zip".into(),
    }];
    set_loopback_route(&mut repository);
    repository
}

fn set_loopback_route(repository: &mut ModRepositoryConfig) {
    let route = PlanReference::Override(PlanOverride {
        release: Some(RouteOverride {
            route: Some(vec![PlanStep::Direct]),
            race: Some(false),
            max_parallelism: Some(1),
            download_threads: Some(1),
            cache_seconds: None,
            release_perpage: None,
        }),
        ..Default::default()
    });
    repository.network_plan.international = Some(route.clone());
    repository.network_plan.mainland = Some(route);
}

fn release(server: &Server, index: usize, version: &str, content: &[u8]) -> ReleaseInfo {
    ReleaseInfo {
        release_id: None,
        tag_name: format!("v{version}"),
        version: Some(version.into()),
        name: version.into(),
        body: String::new(),
        published_at: None,
        tag_created_at: None,
        release_published_at: None,
        release_created_at: None,
        shared_release_tag: None,
        api_prerelease: Some(false),
        prerelease: false,
        draft: false,
        assets: vec![served(server, index, "mod.zip", content)],
    }
}

#[test]
fn preview_distinguishes_missing_release_cache_from_other_blockers() {
    let temporary = tempfile::tempdir().unwrap();
    let state = AppState::with_config(ConfigService::for_test(temporary.path().join("data")));
    let prerequisite = RepositoryIdentity {
        owner: "fixture",
        repository: "runtime",
        guid: "com.example.repair-runtime",
    };
    let server = Server::new(vec![vec![1]], false);
    let (config, uncached_web) = web_fixture(&state);
    let mut web = uncached_web.clone();
    let mut framework = repository(&DIYLEVEL);
    let mut dependency = repository(&prerequisite);
    web.cached_releases = vec![release(&server, 0, "4.1.0", &[1])];
    web.relations = vec![requires(DIYLEVEL.guid, ">=0.11.0,<0.12.0")];
    framework.cached_releases = vec![release(&server, 0, "0.11.1", &[1])];
    framework.relations = vec![requires(prerequisite.guid, ">=2.0.0")];
    dependency.cached_releases_complete = false;
    dependency.releases_cached_at = None;

    let check = |web, repositories: Vec<_>, expected| {
        let workspace = tempfile::tempdir_in(temporary.path()).unwrap();
        let mut config = with_web_fixture(config.clone(), web);
        config.repositories.extend(repositories);
        let result = preview(&state, workspace.path(), config);
        assert_eq!(result.err().as_deref(), Some(expected));
    };

    check(
        uncached_web,
        vec![framework.clone(), dependency.clone()],
        MISSING_RELEASE_CACHE,
    );
    check(
        web.clone(),
        vec![repository(&DIYLEVEL), dependency.clone()],
        MISSING_RELEASE_CACHE,
    );
    check(
        web.clone(),
        vec![framework.clone(), dependency.clone()],
        MISSING_RELEASE_CACHE,
    );
    check(web.clone(), vec![framework.clone()], INVALID_PACKAGE);
    check(
        web.clone(),
        vec![dependency.clone()],
        "source.repositoryMissing",
    );
    let mut gated_web = web.clone();
    gated_web.pinned_version = Some("v9.0.0".into());
    check(
        gated_web,
        vec![framework.clone(), dependency.clone()],
        "source.noInstallableRelease",
    );
    let mut incompatible_framework = framework.clone();
    incompatible_framework.cached_releases = vec![release(&server, 0, "0.12.0", &[1])];
    check(
        web.clone(),
        vec![incompatible_framework, dependency.clone()],
        INVALID_PACKAGE,
    );
    dependency.cached_releases = vec![release(&server, 0, "1.0.0", &[1])];
    check(web, vec![framework, dependency], INVALID_PACKAGE);
    assert_eq!(server.request_count(), 0);
}

#[tokio::test]
async fn isolated_staging_downloads_compatible_chain_without_real_writes() {
    let storage = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(storage.path()).unwrap();
    let real_game = root.join("current-game");
    let real_plugins = real_game.join(PLUGINS_DIR);
    fs::create_dir_all(&real_plugins).unwrap();
    fs::write(real_plugins.join("unrelated.dll"), b"original plugin").unwrap();
    let workspace = root.join("workspace");
    fs::create_dir(&workspace).unwrap();

    let prerequisite = RepositoryIdentity {
        owner: "fixture",
        repository: "preflight-prerequisite",
        guid: "com.example.diy-repair-prerequisite",
    };
    let artifacts = [
        zip("web", "Web", RUNTIME_WLOADER_GUID, "4.1.0"),
        zip("DIYNew", "DIY", DIYLEVEL.guid, "0.12.0"),
        zip("DIY", "DIY", DIYLEVEL.guid, "0.11.1"),
        zip("prerequisite", "Prerequisite", prerequisite.guid, "2.0.0"),
    ];
    let server = Server::new(artifacts.to_vec(), false);
    let state = AppState::with_config(ConfigService::for_test(root.join("current-data")));
    let (config, mut web) = web_fixture(&state);
    web.cached_releases = vec![release(&server, 0, "4.1.0", &artifacts[0])];
    web.relations = vec![requires(DIYLEVEL.guid, ">=0.11.0,<0.12.0")];
    let mut framework = repository(&DIYLEVEL);
    framework.cached_releases = vec![
        release(&server, 1, "0.12.0", &artifacts[1]),
        release(&server, 2, "0.11.1", &artifacts[2]),
    ];
    framework.relations = vec![requires(prerequisite.guid, ">=2.0.0")];
    let mut dependency = repository(&prerequisite);
    dependency.cached_releases = vec![release(&server, 3, "2.0.0", &artifacts[3])];
    let mut config = with_web_fixture(config, web);
    config.game.path = real_game.to_string_lossy().into_owned();
    config.repositories.extend([framework, dependency]);
    state.config.save(&config).unwrap();
    let original_config = fs::read(state.config.config_path()).unwrap();
    let staged = install(&state, &workspace, config.clone(), |_| {}, || {})
        .await
        .unwrap();

    let manifests = archive::read_manifests(&staged.manifests_dir);
    assert_eq!(server.request_count(), 3);
    assert_eq!(manifests.len(), 3);
    assert!(
        manifests
            .iter()
            .any(|manifest| manifest.release_tag == "v0.11.1")
    );
    assert_eq!(
        staged.package_root.canonicalize().unwrap(),
        staged
            .game_root
            .join(PLUGINS_DIR)
            .join("DIY")
            .canonicalize()
            .unwrap()
    );
    assert_eq!(
        fs::read(staged.package_root.join("levels/sample/info")).unwrap(),
        b"shipped sample map"
    );
    assert!(!staged.game_root.join(PLUGINS_DIR).join("DIYNew").exists());
    assert!(!staged.game_root.join("BepInEx/core").exists());
    assert!(!workspace.join("data/config.toml").exists());
    assert!(
        !workspace
            .join("data")
            .join(crate::mod_changes::transaction::DIRECTORY_NAME)
            .exists()
    );
    assert!(!state.config.manifests_dir().exists());
    assert_eq!(
        fs::read(state.config.config_path()).unwrap(),
        original_config
    );
    assert_eq!(
        fs::read(real_plugins.join("unrelated.dll")).unwrap(),
        b"original plugin"
    );
    assert_eq!(fs::read_dir(real_plugins).unwrap().count(), 1);
    let shared_cache = state.config.cache_dir().join("release-assets");
    assert_eq!(fs::read_dir(&shared_cache).unwrap().count(), 3);
    drop(staged);
    let retry = tempfile::tempdir_in(&root).unwrap();
    let staged = install(&state, retry.path(), config, |_| {}, || {})
        .await
        .unwrap();
    assert_eq!(
        server.request_count(),
        3,
        "repair must reuse verified packages"
    );
    assert_eq!(archive::read_manifests(&staged.manifests_dir).len(), 3);
    assert!(!retry.path().join("data/cache/release-assets").exists());
    let cache_entries = fs::read_dir(state.config.cache_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(cache_entries, [shared_cache]);
}

#[tokio::test]
async fn isolated_staging_uses_the_available_official_web_endpoint() {
    let artifacts = [
        zip("web", "Web", RUNTIME_WLOADER_GUID, "4.1.0"),
        zip("DIY", "DIY", DIYLEVEL.guid, "0.11.1"),
    ];

    for (region, expected_provider, web_tag) in [
        ("global", Provider::Github, "v4.1.0"),
        ("cn", Provider::Gitee, "4.1.0"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::with_config(ConfigService::for_test(temp.path().join("real-data")));
        let mut config = crate::config::default_config();
        state
            .config
            .save_with_selection(&mut config, Some(region), None)
            .unwrap();
        let server = Server::new(artifacts.to_vec(), false);
        import_web_repositories(&state.config, &mut config);
        assert!(config.repositories.len() >= 2);
        let expected_provider = if region == "cn"
            && config
                .repositories
                .iter()
                .any(|repo| repo.provider == Provider::Gitcode)
        {
            Provider::Gitcode
        } else {
            expected_provider
        };
        let web_tag = if expected_provider == Provider::Gitcode {
            "v4.1.0"
        } else {
            web_tag
        };
        for web in &mut config.repositories {
            let mut cached = release(&server, 0, "4.1.0", &artifacts[0]);
            cached.assets[0].name = "OC2DIYLevelRuntimeWLoader_fixture.zip".into();
            if web.provider == Provider::Gitee {
                cached.tag_name = "4.1.0".into();
            }
            web.cached_releases = vec![cached];
        }
        let mut framework = repository(&DIYLEVEL);
        framework.cached_releases = vec![release(&server, 1, "0.11.1", &artifacts[1])];
        config.repositories.push(framework);
        let mut untrusted = config.clone();
        untrusted.replacement_sources.clear();
        assert_eq!(
            web_repository(&untrusted).unwrap_err(),
            "source.repositoryMissing"
        );
        let workspace = tempfile::tempdir_in(temp.path()).unwrap();
        let staged = install(&state, workspace.path(), config, |_| {}, || {})
            .await
            .unwrap();
        let manifests = archive::read_manifests(&staged.manifests_dir);
        let web = manifests
            .iter()
            .find(|manifest| manifest.release_tag == web_tag)
            .unwrap();
        assert_eq!(
            web.repository_binding.as_ref().unwrap().provider,
            expected_provider
        );
        assert_eq!(manifests.len(), 2);
        assert_eq!(server.request_count(), 2);
    }
}

#[test]
fn frozen_config_cannot_persist_production_snapshot() {
    const FAKE_GITHUB_TOKEN: &str = "fixture-not-a-real-credential";
    let temp = tempfile::tempdir().unwrap();
    let source = ConfigService::for_test(temp.path().join("real"));
    let mut config = crate::config::default_config();
    config.auth.github_token = FAKE_GITHUB_TOKEN.into();
    let staged = source.for_isolated_mod_install(temp.path().join("staged"), config.clone());
    assert_eq!(staged.load().unwrap().auth.github_token, FAKE_GITHUB_TOKEN);
    assert!(staged.save(&config).is_err());
    assert!(!staged.config_path().exists());
}

#[tokio::test]
async fn failed_staging_download_keeps_original_game_and_manifests_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let game = root.join("game");
    let data = root.join("data");
    let workspace = root.join("workspace");
    let installed_path = format!("{PLUGINS_DIR}/OldDIY/DIY.dll");
    let installed = game.join(&installed_path);
    fs::create_dir_all(installed.parent().unwrap()).unwrap();
    fs::write(&installed, b"original framework").unwrap();
    fs::create_dir(&workspace).unwrap();

    let web_zip = zip("web", "Web", RUNTIME_WLOADER_GUID, "4.1.0");
    let framework_zip = zip("DIY", "DIY", DIYLEVEL.guid, "0.11.1");
    let server = Server::new(vec![web_zip.clone(), framework_zip.clone()], false);
    let state = AppState::with_config(ConfigService::for_test(data.clone()));
    let (config, mut web) = web_fixture(&state);
    web.cached_releases = vec![release(&server, 0, "4.1.0", &web_zip)];
    web.relations = vec![requires(DIYLEVEL.guid, ">=0.11.0,<0.12.0")];
    let mut framework = repository(&DIYLEVEL);
    let mut mismatched = release(&server, 1, "0.11.1", &framework_zip);
    mismatched.assets[0].digest = Some(format!("sha256:{}", "0".repeat(64)));
    framework.cached_releases = vec![mismatched];

    let mut config = with_web_fixture(config, web);
    config.game.path = game.to_string_lossy().into_owned();
    config.repositories.push(framework);
    state.config.save(&config).unwrap();
    archive::write_manifest(
        &state.config.manifests_dir(),
        &archive::new_manifest(
            "old",
            "v0.10.0",
            Default::default(),
            Default::default(),
            vec![installed_path],
            vec![],
        ),
    )
    .unwrap();
    let game_before = Fingerprint::capture(&game).unwrap();
    let config_before = fs::read(state.config.config_path()).unwrap();
    let manifests_before = Fingerprint::capture(&state.config.manifests_dir()).unwrap();

    let error = install(
        &state,
        &workspace,
        state.config.load().unwrap(),
        |_| {},
        || {},
    )
    .await
    .err()
    .expect("mismatched SHA-256 must prevent the isolated install");

    assert_eq!(
        crate::locale_tag::diagnostic_tag(&error),
        "download.checksumMismatch",
        "{error}"
    );
    assert!(server.request_count() > 0);
    assert_eq!(Fingerprint::capture(&game).unwrap(), game_before);
    assert_eq!(fs::read(state.config.config_path()).unwrap(), config_before);
    assert_eq!(
        Fingerprint::capture(&state.config.manifests_dir()).unwrap(),
        manifests_before
    );
    assert!(!workspace.join("game").join(PLUGINS_DIR).exists());
    assert!(!workspace.join("data/manifests").exists());
}

#[test]
fn staged_plugin_paths_follow_inventory_case_rules_and_require_a_child() {
    let root = Path::new("test-game");
    assert!(is_staged_plugin(
        &root.join(PLUGINS_DIR).join("framework/levels/sample"),
        root
    ));
    assert_eq!(
        is_staged_plugin(&root.join("bepinex/plugins/framework/levels/sample"), root),
        cfg!(windows)
    );
    assert!(!is_staged_plugin(&root.join(PLUGINS_DIR), root));
    assert!(!is_staged_plugin(
        &root.join("BepInEx/plugins-extra/file"),
        root
    ));
}

#[test]
fn materialization_rejects_collisions_and_non_additions_before_writing() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let roots = TransactionRoots {
        game_root: root.join("game"),
        data_root: root.join("data"),
    };
    let staging = root.join("staging");
    let source_directory = staging.join("framework");
    fs::create_dir_all(&source_directory).unwrap();
    fs::create_dir(&roots.game_root).unwrap();
    fs::create_dir_all(roots.data_root.join("manifests")).unwrap();
    let source = source_directory.join("plugin.dll");
    fs::write(&source, b"verified plugin").unwrap();
    let staged = StagedFile::capture(source).unwrap();
    let existing = roots.data_root.join("manifests/example.toml");
    fs::write(&existing, b"existing manifest").unwrap();
    let file = |root, relative: &str, source, expected| OwnedMutation {
        mutation: Mutation::File(FileChange {
            target: TransactionPath {
                root,
                relative: relative.into(),
            },
            source,
            expected,
            require_single_link: false,
        }),
        items: Default::default(),
    };
    let plugin = || {
        file(
            RootKind::Game,
            "BepInEx/plugins/framework/plugin.dll",
            Some(staged.clone()),
            Fingerprint::Missing,
        )
    };
    let tree = || OwnedMutation {
        mutation: Mutation::Tree(TreeChange {
            target: TransactionPath {
                root: RootKind::Game,
                relative: "BepInEx/plugins/framework".into(),
            },
            source: Some(StagedTree::capture(source_directory.clone()).unwrap()),
            expected: Fingerprint::Missing,
        }),
        items: Default::default(),
    };
    for changes in [
        vec![plugin(), plugin()],
        vec![plugin(), tree()],
        vec![tree(), plugin()],
        vec![
            plugin(),
            file(
                RootKind::Data,
                "manifests/example.toml",
                Some(staged.clone()),
                Fingerprint::Missing,
            ),
        ],
        vec![
            plugin(),
            file(
                RootKind::Game,
                "BepInEx/plugins/existing.dll",
                Some(staged.clone()),
                staged.fingerprint.clone(),
            ),
        ],
        vec![
            plugin(),
            file(
                RootKind::Game,
                "BepInEx/plugins/remove.dll",
                None,
                Fingerprint::Missing,
            ),
        ],
    ] {
        assert!(materialize_additions(&staging, &roots, &changes).is_err());
        assert_eq!(fs::read_dir(&roots.game_root).unwrap().count(), 0);
        assert_eq!(fs::read(&existing).unwrap(), b"existing manifest");
    }
}

#[test]
fn materialization_rejects_changed_or_external_source_payloads() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let roots = TransactionRoots {
        game_root: root.join("game"),
        data_root: root.join("data"),
    };
    let staging = root.join("staging");
    for directory in [&roots.game_root, &roots.data_root, &staging] {
        fs::create_dir(directory).unwrap();
    }
    let relative = "BepInEx/plugins/plugin.dll";
    let local = staging.join("staged.dll");
    let external = root.join("outside.dll");
    fs::write(&local, b"staged").unwrap();
    fs::write(&external, b"outside").unwrap();
    let changed = StagedFile::capture(local.clone()).unwrap();
    fs::write(&local, b"changed").unwrap();
    for source in [StagedFile::capture(external).unwrap(), changed] {
        let changes = [OwnedMutation {
            mutation: Mutation::File(FileChange {
                target: TransactionPath {
                    root: RootKind::Game,
                    relative: relative.into(),
                },
                source: Some(source),
                expected: Fingerprint::Missing,
                require_single_link: false,
            }),
            items: Default::default(),
        }];
        assert!(materialize_additions(&staging, &roots, &changes).is_err());
        assert!(!roots.game_root.join(relative).exists());
    }
}

#[test]
fn staged_manifest_cannot_claim_a_file_outside_plugins() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let roots = TransactionRoots {
        game_root: root.join("game"),
        data_root: root.join("data"),
    };
    let manifests = roots.data_root.join("manifests");
    fs::create_dir_all(roots.game_root.join("BepInEx/core")).unwrap();
    let core = "BepInEx/core/BepInEx.dll";
    fs::write(roots.game_root.join(core), b"unrelated file").unwrap();
    archive::write_manifest(
        &manifests,
        &archive::new_manifest(
            "unsafe-target",
            "v1.0.0",
            Default::default(),
            Default::default(),
            vec![core.into()],
            vec![],
        ),
    )
    .unwrap();
    assert_eq!(
        verify_output(
            &roots,
            &manifests,
            &[],
            &crate::config::default_config(),
            "staging-test"
        ),
        Err(INVALID_PACKAGE.into()),
    );
}
