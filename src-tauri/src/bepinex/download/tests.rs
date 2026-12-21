use super::*;
use crate::archive::DownloadRoute;
use crate::network_policy::Route;
use std::sync::Mutex;
use std::time::Duration;

const ARCHIVE_NAME: &str = "BepInEx_macos_universal_5.4.23.5.zip";
const PRELOADER_NAME: &str = "BepInEx.Preloader.dll";

#[tokio::test]
#[ignore = "Downloads pinned public GitHub/Gitee assets; run in isolation"]
async fn public_macos_downloads_finish_the_shared_progress_only_after_the_last_file() {
    let mut config = crate::config::default_config();
    let mut policy = NetworkPolicy::bundled().unwrap();
    let release: Route =
        toml::from_str("route = [{ kind = 'direct' }]\nmax_parallelism = 1\ndownload_threads = 1")
            .unwrap();
    for provider in [Provider::Github, Provider::Gitee] {
        for region in ["cn", "global"] {
            let plan = policy
                .resolve(&provider, RepositoryKind::Mod, region, &Default::default())
                .unwrap();
            policy.plans.get_mut(&plan.id).unwrap().release = release.clone();
        }
    }
    config.network_policy = Some(Arc::new(policy));

    for (provider, host, region, version) in [
        (Provider::Github, "github.com", "cn", "15.7"),
        (Provider::Github, "github.com", "global", "15.7"),
        (Provider::Gitee, "gitee.com", "cn", "15.7"),
        (Provider::Gitee, "gitee.com", "global", "15.7"),
        (Provider::Github, "github.com", "global", "26.0"),
        (Provider::Gitee, "gitee.com", "cn", "26.0"),
    ] {
        config.region = region.into();
        let scenario = format!("macOS {version}, {provider:?}, {region}");
        let expected = if version == "15.7" {
            [ARCHIVE_NAME, PRELOADER_NAME].as_slice()
        } else {
            [ARCHIVE_NAME].as_slice()
        };
        let cache = tempfile::tempdir().unwrap();
        let history = Arc::new(DownloadHistory::new(cache.path().to_path_buf()));
        let progress = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&progress);
        crate::archive::start_download();
        let downloads = tokio::time::timeout(
            Duration::from_secs(90),
            download_framework(
                &config,
                &history,
                cache.path(),
                Package::MacOS,
                &provider,
                Some(version),
                move |event| recorded.lock().unwrap().push(event),
            ),
        )
        .await
        .unwrap_or_else(|error| panic!("{scenario} timed out: {error}"))
        .unwrap_or_else(|error| panic!("{scenario} download failed: {error}"));

        let archive = downloads.archive.path().to_path_buf();
        let preloader = downloads
            .legacy_preloader
            .as_ref()
            .map(|file| file.path().to_path_buf());
        assert!(archive.is_file());
        assert_eq!(preloader.is_some(), expected.len() == 2);
        if let Some(path) = &preloader {
            assert_eq!(
                std::fs::metadata(path).unwrap().len(),
                LEGACY_MACOS_PRELOADER_SIZE
            );
        }

        let events = progress.lock().unwrap();
        let mut filenames = events
            .iter()
            .filter_map(|event| {
                let route = event.route?;
                assert_eq!(route, DownloadRoute::Direct, "{scenario}");
                assert!(
                    event.route_id.is_none(),
                    "{scenario}: {:?}",
                    event.file_name
                );
                event.file_name.as_deref()
            })
            .collect::<Vec<_>>();
        filenames.dedup();
        assert_eq!(filenames, expected, "{scenario}");
        let (last, preceding) = events.split_last().unwrap();
        assert!(last.finished, "{scenario}");
        assert_eq!(last.file_name.as_deref(), expected.last().copied());
        assert!(preceding.iter().all(|event| !event.finished), "{scenario}");

        drop(downloads);
        assert!(!archive.exists());
        assert!(preloader.is_none_or(|path| !path.exists()));
        println!(
            "{scenario}: {filenames:?} from {host}, {} progress events",
            events.len()
        );
    }
}
