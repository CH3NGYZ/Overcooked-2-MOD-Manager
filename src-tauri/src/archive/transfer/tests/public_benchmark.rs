use super::*;
use reqwest::Client;
use std::fs::{self, File};

#[tokio::test]
#[ignore = "downloads a public file; opt in with OC2_BENCH_GITHUB or OC2_BENCH_EDGEONE plus OC2_BENCH_SHA256"]
async fn public_asset_one_four_eight() {
    let expected = std::env::var("OC2_BENCH_SHA256").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut failures = 0;
    let mut trials = 0;
    for (route, env) in [
        ("GitHub", "OC2_BENCH_GITHUB"),
        ("EdgeOne", "OC2_BENCH_EDGEONE"),
    ] {
        let Ok(url) = std::env::var(env) else {
            continue;
        };
        for slots in [1, 4, 8] {
            trials += 1;
            let client = Client::builder()
                .connect_timeout(Duration::from_secs(12))
                .read_timeout(Duration::from_secs(15))
                .referer(false)
                .build()
                .unwrap();
            let reporter = DownloadReporter::new(route);
            let started = std::time::Instant::now();
            let result = tokio::time::timeout(
                Duration::from_secs(90),
                download_to_temp_with_threads_and_first_byte_timeout(
                    &client,
                    &url,
                    dir.path(),
                    route,
                    &reporter,
                    slots,
                    Some(Duration::from_secs(12)),
                ),
            )
            .await;
            let elapsed = started.elapsed().as_millis();
            let snapshot = reporter.snapshot();
            let outcome = match &result {
                Ok(Ok(path)) => {
                    let digest = crate::archive::sha256_reader(File::open(&path).unwrap()).unwrap();
                    fs::remove_file(path).unwrap();
                    if digest == expected {
                        "verified"
                    } else {
                        "digest_mismatch"
                    }
                }
                Ok(Err(error)) => crate::locale_tag::diagnostic_tag(&error),
                Err(_) => "benchmark_timeout",
            };
            failures += usize::from(outcome != "verified");
            println!(
                "route={route} slots={slots} elapsed_ms={elapsed} bytes={} ranged={} outcome={outcome}",
                snapshot.downloaded,
                !snapshot.segments.is_empty(),
            );
        }
    }
    assert!(trials > 0, "no public asset selected");
    assert_eq!(failures, 0);
}
