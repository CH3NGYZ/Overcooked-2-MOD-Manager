use super::*;
use crate::repository_sources::SourceLocation;
use sha2::{Digest, Sha256};

const DEPENDENCIES: [(&str, &str, &str, &str); 3] = [
    (
        "MultipartFix",
        "mods/mods-azhe-others.toml",
        "Overcooked-2-DIYLevel-LongMessageMultipartFix",
        "0.2.3",
    ),
    (
        "ExperienceOptimization",
        "mods/mods-azhe-others.toml",
        "Overcooked-2-DIYLevel-ExperienceOptimization",
        "1.15.1",
    ),
    (
        "FastInit",
        "mods/mods-kfyangc.toml",
        "Overcooked2-DIYLevelFastInit",
        "1.9.7",
    ),
];

struct PublishedPackage {
    input: &'static str,
    source: &'static str,
    repository: &'static str,
    version: &'static str,
    prerelease: bool,
    asset: &'static str,
    size: u64,
    digest: &'static str,
    core: &'static str,
    companion: &'static str,
    guid: &'static str,
}

const PACKAGES: [PublishedPackage; 2] = [
    PublishedPackage {
        input: "OC2_LOCAL_DIYLEVEL_ZIP",
        source: "mods/mods-gua.toml",
        repository: "Overcooked2-LevelEditor",
        version: "0.11.1",
        prerelease: true,
        asset: "OC2DIYLevel-v0.11.1.zip",
        size: 33_392_691,
        digest: "d76e0f4ce497bfaed93d256219c0867563c199969958729c819a25ac03268681",
        core: "BepInEx/plugins/OC2DIYLevel/OC2DIYLevel.dll",
        companion: "BepInEx/plugins/OC2DIYLevel/modules/IngredientSplitter/IngredientSplitterMod.dll",
        guid: FRAMEWORK_GUID,
    },
    PublishedPackage {
        input: "OC2_LOCAL_WEB_RUNTIME_ZIP",
        source: "mods/mods-guojia99.toml",
        repository: "OC2DIYLevelRuntimeWLoader",
        version: "4.0.0",
        prerelease: false,
        asset: "OC2DIYLevelRuntimeWLoader_v4.0.0_20261115.zip",
        size: 256_172_597,
        digest: "6024889e4c361cb89944e7dcf3cbe877758d0b11ef55e472912fb08f73d0c8b2",
        core: "BepInEx/plugins/OC2DIYLevelRuntimeWLoader/Loader.dll",
        companion: "BepInEx/plugins/OC2DIYLevelRuntimeWLoader/debugLog.dll",
        guid: mods::plugin_target::RUNTIME_WLOADER_GUID,
    },
];

fn published_repository(source: &str, name: &str) -> ModRepositoryExport {
    SourceLocation::parse(source)
        .unwrap()
        .bundled_document()
        .unwrap()
        .repositories
        .into_iter()
        .find(|repo| repo.repository.eq_ignore_ascii_case(name))
        .unwrap_or_else(|| panic!("missing repository {name} in {source}"))
}

#[tokio::test]
#[ignore = "requires OC2_LOCAL_DIYLEVEL_ZIP and OC2_LOCAL_WEB_RUNTIME_ZIP pointing to the pinned published packages"]
async fn real_local_framework_zip_companions_do_not_override_core_version_status() {
    let dependencies = DEPENDENCIES.map(|(name, source, repo, version)| {
        let declaration = published_repository(source, repo);
        repository(name, &declaration.plugin_guid, &[version], vec![])
    });
    let fixture = fixture(dependencies.to_vec());
    let mut config = fixture.state.config.load().unwrap();
    let bundle = ModRepositoryBundle {
        format: "oc2-mod-repository-bundle".into(),
        schema_version: 1,
        exported_at: String::new(),
        repositories: PACKAGES
            .iter()
            .map(|package| published_repository(package.source, package.repository))
            .collect(),
        repository_sources: vec![],
    };
    assert!(
        fixture
            .state
            .config
            .import_bundle(&mut config, &bundle, "overwrite")
            .valid
    );
    for package in &PACKAGES {
        let repo = config
            .repositories
            .iter_mut()
            .find(|repo| repo.repository == package.repository)
            .unwrap();
        let mut cached = repository(package.repository, package.guid, &[package.version], vec![])
            .cached_releases;
        let release = &mut cached[0];
        release.api_prerelease = Some(package.prerelease);
        release.prerelease = package.prerelease;
        release.assets = vec![ReleaseAsset {
            name: package.asset.into(),
            created_at: None,
            size: package.size,
            download_count: None,
            download_url: format!(
                "https://github.com/{}/{}/releases/download/{}/{}",
                repo.username, repo.repository, release.tag_name, package.asset
            ),
            digest: Some(format!("sha256:{}", package.digest)),
        }];
        repo.cached_releases = cached;
        repo.cached_releases_complete = true;
        repo.releases_cached_at = Some(1);
    }
    fixture.state.config.save(&config).unwrap();
    for ((name, _, _, version), repo) in DEPENDENCIES.iter().zip(&dependencies) {
        install(&fixture, name, &repo.plugin_guid, version, true);
    }
    for package in &PACKAGES {
        let zip = std::path::PathBuf::from(
            std::env::var_os(package.input).unwrap_or_else(|| panic!("set {}", package.input)),
        );
        let bytes = fs::read(&zip).unwrap();
        assert_eq!(bytes.len() as u64, package.size);
        assert_eq!(format!("{:x}", Sha256::digest(&bytes)), package.digest);
        let asset = zip.file_name().unwrap().to_str().unwrap();
        let request = manual_request(stage_preview(&fixture, asset, &bytes));
        let plan = planning::create(&fixture.state, request).unwrap();
        assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
        let outcome = preparation::prepare(fixture.state.clone(), plan.plan_id, |_| {}).await;
        assert_eq!(outcome.error, None);
        let mut session = take(&fixture, &outcome.plan.unwrap());
        super::super::super::execution::commit(&fixture.state, &mut session, |_| {}).unwrap();
    }

    let manifest_dir = fixture.state.config.manifests_dir();
    let manifests = archive::read_manifests(&manifest_dir);
    let installed = mods::scan_mods_with_manifests(&fixture.game, &config, Some(&manifest_dir));
    let mut unexpected = Vec::new();
    for package in &PACKAGES {
        let core = installed
            .iter()
            .find(|mod_item| mod_item.dll_file.eq_ignore_ascii_case(package.core))
            .unwrap_or_else(|| panic!("missing core at {}", package.core));
        let companion = installed
            .iter()
            .find(|mod_item| mod_item.dll_file.eq_ignore_ascii_case(package.companion))
            .unwrap_or_else(|| panic!("missing companion at {}", package.companion));
        let manifest_id = core.package_id.as_deref().unwrap();
        let manifest = manifests
            .iter()
            .find(|manifest| manifest.repository_id == manifest_id)
            .unwrap();
        assert!(manifest.is_manual());
        assert!(
            manifest
                .files
                .iter()
                .any(|file| file.eq_ignore_ascii_case(package.companion))
        );
        assert!(core.manual_install && companion.manual_install);
        assert_eq!(companion.package_id, core.package_id);
        assert_eq!(core.guid.as_deref(), Some(package.guid));
        let repo = config
            .repositories
            .iter()
            .find(|repo| repo.repository == package.repository)
            .unwrap();
        assert!(
            repo.bundled_plugin_guids
                .iter()
                .any(|guid| companion.guid.as_ref() == Some(guid))
        );
        assert_eq!(core.version.as_deref(), Some(package.version));
        assert!(
            core.labels.contains(&InstalledModStatusLabel::Latest),
            "{core:?}"
        );
        if !companion.release_companion
            || companion.labels.contains(&InstalledModStatusLabel::Unbound)
        {
            unexpected.push((package.companion, &companion.status, &companion.labels));
        }
    }
    assert!(
        unexpected.is_empty(),
        "installed companions contribute standalone statuses: {unexpected:?}"
    );
}
