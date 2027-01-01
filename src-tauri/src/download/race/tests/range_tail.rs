use super::*;
use crate::archive::DownloadSegmentProgress;

const PART: u64 = 1024 * 1024;
const STEP: Duration = Duration::from_millis(250);

async fn segmented(reporter: &DownloadReporter, tail_step: u64) {
    let mut progress = DownloadProgress::connecting("range fixture");
    progress.total = Some(4 * PART);
    progress.phase = DownloadPhase::Downloading;
    progress.segments = (0..4)
        .map(|index| DownloadSegmentProgress {
            start: index * PART,
            end: (index + 1) * PART,
            downloaded: 0,
            active: true,
            speed_bytes: 0,
        })
        .collect();
    for tick in 0.. {
        let before = progress.downloaded;
        for (index, part) in progress.segments.iter_mut().enumerate() {
            let chunk = match (index, tick) {
                (3, 16..) => tail_step,
                (3, _) => 16 * 1024,
                _ => 64 * 1024,
            };
            part.downloaded = (part.downloaded + chunk).min(PART);
            part.active = part.downloaded < PART;
            part.speed_bytes = if part.active { chunk * 4 } else { 0 };
        }
        progress.downloaded = progress.segments.iter().map(|part| part.downloaded).sum();
        reporter.received(progress.downloaded - before);
        reporter.update(progress.clone());
        if progress.total == Some(progress.downloaded) {
            return;
        }
        tokio::time::sleep(STEP).await;
    }
}

async fn race_with_history(tail_step: u64) -> (Vec<u8>, Vec<Duration>) {
    let directory = tempfile::tempdir().unwrap();
    let history = Arc::new(DownloadHistory::new(directory.path().to_path_buf()));
    let primary = candidate("primary");
    history_with_verified_preference(&history, &primary);
    let session = history.session();
    let now = Instant::now();
    let mut backup_starts = Vec::new();
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        race_candidates(
            vec![primary, candidate("backup")],
            || false,
            |candidate, reporter| {
                let backup = candidate.url.contains("backup");
                if backup {
                    backup_starts.push(now.elapsed());
                }
                async move {
                    if backup {
                        return Ok(vec![2]);
                    }
                    segmented(&reporter, tail_step).await;
                    Ok(vec![1])
                }
            },
            Some(context(Some(&session), Some(4 * PART))),
            RacePolicy::default(),
            |_| {},
        ),
    )
    .await
    .unwrap()
    .unwrap();
    (result, backup_starts)
}

#[tokio::test(start_paused = true)]
async fn healthy_range_tail_never_opens_a_backup_lane() {
    let (winner, starts) = race_with_history(16 * 1024).await;
    assert!(
        starts.is_empty(),
        "stable last segment opened backup at {starts:?}"
    );
    assert_eq!(winner, vec![1]);
}

#[tokio::test(start_paused = true)]
async fn actual_range_tail_speed_drop_or_stall_opens_a_backup_lane() {
    for step in [2 * 1024, 0] {
        let (winner, starts) = race_with_history(step).await;
        assert_eq!(winner, vec![2]);
        assert_eq!(starts.len(), 1);
        assert!(
            (Duration::from_secs(4)..=Duration::from_secs(7)).contains(&starts[0]),
            "{starts:?}"
        );
    }
}
