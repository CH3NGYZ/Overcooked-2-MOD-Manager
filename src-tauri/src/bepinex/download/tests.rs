use super::*;
use crate::network_policy::Step;
use std::sync::Mutex;
use std::time::Duration;

const ARCHIVE_NAME: &str = "BepInEx_macos_universal_5.4.23.5.zip";
const PRELOADER_NAME: &str = "BepInEx.Preloader.dll";

#[tokio::test]
#[ignore = "Downloads pinned public GitHub/Gitee assets; run in isolation"]
async fn public_macos_downloads_finish_the_shared_progress_only_after_the_last_file() {
    let mut config = crate::config::default_config();
    let mut policy = NetworkPolicy::bundled().unwrap();
    for provider in [Provider::Github, Provider::Gitee] {
        let plan = policy
            .resolve(
                &provider,
                RepositoryKind::Mod,
                &config.region,
                &Default::default(),
            )
            .unwrap();
        let release = &mut policy.plans.get_mut(&plan.id).unwrap().release;
        release.route = vec![Step::Direct];
        release.race = false;
        release.max_parallelism = 1;
        release.download_threads = 1;
    }
    config.network_policy = Some(Arc::new(policy));

    for (version, expected) in [
        ("15.7", [ARCHIVE_NAME, PRELOADER_NAME].as_slice()),
        ("26.0", [ARCHIVE_NAME].as_slice()),
    ] {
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
                &Provider::Github,
                Some(version),
                move |event| recorded.lock().unwrap().push(event),
            ),
        )
        .await
        .unwrap_or_else(|error| panic!("macOS {version} timed out: {error}"))
        .unwrap_or_else(|error| panic!("macOS {version} download failed: {error}"));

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
            .filter_map(|event| event.file_name.as_deref())
            .collect::<Vec<_>>();
        filenames.dedup();
        assert_eq!(filenames, expected, "macOS {version}");
        let (last, preceding) = events.split_last().unwrap();
        assert!(last.finished, "macOS {version}");
        assert_eq!(last.file_name.as_deref(), expected.last().copied());
        assert!(
            preceding.iter().all(|event| !event.finished),
            "macOS {version}"
        );

        drop(downloads);
        assert!(!archive.exists());
        assert!(preloader.is_none_or(|path| !path.exists()));
        println!(
            "macOS {version}: {filenames:?}, {} progress events",
            events.len()
        );
    }
}
