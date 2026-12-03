use super::*;
use crate::{models::ModRepositoryBundle, repository_sources::SourceLocation};
use sha2::{Digest, Sha256};

struct Asset {
    path: &'static str,
    name: &'static str,
    source: &'static str,
    repository: &'static str,
    version: &'static str,
    sha: &'static str,
}

const ASSETS: [Asset; 5] = [
    Asset {
        path: "diylevel-exact-replay/assets/web/OC2DIYLevelRuntimeWLoader_v4.0.0_20261115.zip",
        name: "OC2DIYLevelRuntimeWLoader_v4.0.0_20261115.zip",
        source: "mods/mods-guojia99.toml",
        repository: "OC2DIYLevelRuntimeWLoader",
        version: "4.0.0",
        sha: "6024889e4c361cb89944e7dcf3cbe877758d0b11ef55e472912fb08f73d0c8b2",
    },
    Asset {
        path: "diylevel-exact-replay/assets/framework/OC2DIYLevel-v0.11.1.zip",
        name: "OC2DIYLevel-v0.11.1.zip",
        source: "mods/mods-gua.toml",
        repository: DIYLEVEL.repository,
        version: "0.11.1",
        sha: "d76e0f4ce497bfaed93d256219c0867563c199969958729c819a25ac03268681",
    },
    Asset {
        path: "diagnose-ownership-233/verified-assets/OC2DIYLevel-LongMessageMultipartFix-v0.2.3.zip",
        name: "OC2DIYLevel-LongMessageMultipartFix-v0.2.3.zip",
        source: "mods/mods-azhe-others.toml",
        repository: "Overcooked-2-DIYLevel-LongMessageMultipartFix",
        version: "0.2.3",
        sha: "3859243c0f53811bb9db292906ca1c1d78fe20c527c7925a05a0358b41730cd4",
    },
    Asset {
        path: "diagnose-ownership-233/verified-assets/OC2DIYLevel-ExperienceOptimization-v1.15.1.zip",
        name: "OC2DIYLevel-ExperienceOptimization-v1.15.1.zip",
        source: "mods/mods-azhe-others.toml",
        repository: "Overcooked-2-DIYLevel-ExperienceOptimization",
        version: "1.15.1",
        sha: "03214d309bec0c694a70801553496a36e8572ad9452a57d8d1e2033345023f94",
    },
    Asset {
        path: "diagnose-ownership-233/verified-assets/DIYLevelFastInit.dll",
        name: "DIYLevelFastInit.dll",
        source: "mods/mods-kfyangc.toml",
        repository: "Overcooked2-DIYLevelFastInit",
        version: "1.9.7",
        sha: "69d1f99b70c1a8c28b9323f399d3f39ea0c89181c70829a4986aeb04e9c25abb",
    },
];

pub(crate) fn exact_assets_state(data: PathBuf, game: &Path) -> (AppState, Server) {
    let inputs = PathBuf::from(
        std::env::var_os("OC2_DIY_REPAIR_ASSET_ROOT").expect("set the pinned asset directory"),
    );
    assert!(
        inputs.is_absolute(),
        "use an absolute pinned asset directory"
    );
    let bytes = ASSETS.map(|asset| {
        let path = inputs.join(asset.path);
        let bytes = fs::read(&path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
        assert_eq!(format!("{:x}", Sha256::digest(&bytes)), asset.sha);
        bytes
    });
    let server = Server::new(bytes.to_vec(), false);
    let state = AppState::with_config(ConfigService::for_test(data));
    let mut config = crate::config::default_config();
    state
        .config
        .save_with_selection(&mut config, Some("global"), None)
        .unwrap();
    config.game.path = game.to_string_lossy().into_owned();
    import_web_repositories(&state.config, &mut config);
    let repositories = ASSETS.iter().skip(1).map(|asset| {
        SourceLocation::parse(asset.source)
            .unwrap()
            .bundled_document()
            .unwrap()
            .repositories
            .into_iter()
            .find(|repo| repo.repository.eq_ignore_ascii_case(asset.repository))
            .unwrap()
    });
    assert!(
        state
            .config
            .import_bundle(
                &mut config,
                &ModRepositoryBundle {
                    format: "oc2-mod-repository-bundle".into(),
                    schema_version: 1,
                    exported_at: String::new(),
                    repositories: repositories.collect(),
                    repository_sources: vec![],
                },
                "overwrite"
            )
            .valid
    );
    assert_eq!(config.repositories.len(), ASSETS.len() + 1);
    for (index, asset) in ASSETS.iter().enumerate() {
        let repo = config
            .repositories
            .iter_mut()
            .find(|repo| repo.repository.eq_ignore_ascii_case(asset.repository))
            .unwrap();
        set_loopback_route(repo);
        let mut cached = release(&server, index, asset.version, &bytes[index]);
        cached.assets[0].name = asset.name.into();
        repo.cached_releases = vec![cached];
        repo.cached_releases_complete = true;
        repo.releases_cached_at = Some(1);
    }
    state.config.save(&config).unwrap();
    (state, server)
}

#[tokio::test]
#[ignore = "set OC2_DIY_REPAIR_ASSET_ROOT to the directory with the five pinned public releases"]
async fn diy_staging_installs_exact_published_chain() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let game = root.join("original-game");
    let workspace = root.join("workspace");
    fs::create_dir(&game).unwrap();
    fs::create_dir(&workspace).unwrap();
    let (state, server) = exact_assets_state(root.join("original-data"), &game);
    let staged = install(
        &state,
        &workspace,
        state.config.load().unwrap(),
        |_| {},
        || {},
    )
    .await
    .unwrap();
    assert_eq!(server.request_count(), ASSETS.len());
    assert_eq!(
        archive::read_manifests(&staged.manifests_dir).len(),
        ASSETS.len()
    );
    assert!(
        staged
            .package_root
            .join("levels/oc1_story/info_oc1_story")
            .is_file()
    );
    assert_eq!(fs::read_dir(game).unwrap().count(), 0);
}
