use super::race::ActiveSource;
use crate::archive::DownloadSegmentProgress;
use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
use std::time::Duration;
use tokio::time::Instant;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct SourceSpeed {
    whole_route: SpeedWindow,
    last_advance: Option<Instant>,
    segments: HashMap<u64, SegmentSpeed>,
    tail_slow: Option<bool>,
}

#[derive(Default)]
struct SpeedWindow {
    samples: VecDeque<(Instant, u64)>,
    comparable: bool,
    bytes_per_second: u64,
}

impl SpeedWindow {
    fn sample(&mut self, now: Instant, bytes: u64, window: Duration) {
        self.samples.push_back((now, bytes));
        while self.samples.len() > 1 && now.duration_since(self.samples[1].0) >= window {
            self.samples.pop_front();
        }
        let (beginning, previous) = self.samples[0];
        let elapsed = now.duration_since(beginning);
        self.comparable = elapsed >= window;
        self.bytes_per_second =
            (bytes.saturating_sub(previous) as f64 / elapsed.as_secs_f64().max(0.001)) as u64;
    }
}

#[derive(Default)]
struct SegmentSpeed {
    window: SpeedWindow,
    best: u64,
}

pub(super) fn leading_source(
    sources: &HashMap<usize, ActiveSource>,
    previous: Option<usize>,
) -> Option<usize> {
    sources
        .iter()
        .max_by_key(|(id, source)| {
            (
                source.reporter.snapshot().downloaded,
                previous == Some(**id),
                std::cmp::Reverse(**id),
            )
        })
        .map(|(id, _)| *id)
}

impl SourceSpeed {
    pub(super) fn sample(&mut self, now: Instant, transferred: u64, window: Duration) {
        // The first tick with real data is the baseline. Connection and first-byte
        // waits are handled by the existing deadlines, not by a low speed estimate.
        if self.whole_route.samples.is_empty() && transferred == 0 {
            return;
        }
        if self
            .whole_route
            .samples
            .back()
            .is_none_or(|(_, bytes)| transferred > *bytes)
        {
            self.last_advance = Some(now);
        }
        self.whole_route.sample(now, transferred, window);
    }

    pub(super) fn sample_segments(
        &mut self,
        now: Instant,
        segments: &[DownloadSegmentProgress],
        window: Duration,
    ) {
        let mut completed = false;
        let mut waiting = false;
        let mut comparable = true;
        let mut recent = 0u64;
        let mut baseline = 0u64;
        for part in segments {
            if part.downloaded >= part.end - part.start {
                completed = true;
            } else if part.active {
                let speed = self.segments.entry(part.start).or_default();
                speed.window.sample(now, part.downloaded, window);
                comparable &= speed.window.comparable && speed.best > 0;
                baseline = baseline.saturating_add(speed.best);
                recent = recent.saturating_add(speed.window.bytes_per_second);
                if speed.window.comparable {
                    speed.best = speed.best.max(speed.window.bytes_per_second);
                }
            } else {
                waiting = true;
            }
        }
        // Compare the same ranges once the remaining work has all been assigned.
        // Finished ranges can no longer contribute, and new helpers need their own sample.
        self.segments.retain(|_, speed| {
            speed
                .window
                .samples
                .back()
                .is_some_and(|(sampled, _)| *sampled == now)
        });
        self.tail_slow =
            (completed && !waiting).then_some(comparable && speed_dropped(recent, baseline));
    }

    pub(super) fn slowed(&self, verified_speed: Option<u64>) -> bool {
        self.tail_slow.unwrap_or_else(|| {
            self.comparable_speed()
                .zip(verified_speed)
                .is_some_and(|(recent, baseline)| speed_dropped(recent, baseline))
        })
    }

    pub(super) fn comparable_speed(&self) -> Option<u64> {
        self.whole_route
            .comparable
            .then_some(self.whole_route.bytes_per_second)
    }

    pub(super) fn display_speed(&self) -> Option<u64> {
        (self.whole_route.samples.len() >= 2).then_some(self.whole_route.bytes_per_second)
    }

    pub(super) fn stalled(&self, now: Instant, first_byte: Instant) -> bool {
        now.duration_since(self.last_advance.unwrap_or(first_byte)) >= Duration::from_secs(3)
    }
}

fn speed_dropped(recent: u64, baseline: u64) -> bool {
    recent > 0 && recent.saturating_mul(2) < baseline
}

pub(super) fn fastest_backup(sources: &HashMap<usize, ActiveSource>) -> Option<usize> {
    sources
        .iter()
        .max_by_key(|(id, source)| {
            (
                source.verifying(),
                source.speed.display_speed().unwrap_or_default(),
                source.reporter.snapshot().downloaded,
                Reverse(**id),
            )
        })
        .map(|(id, _)| *id)
}

pub(super) fn probe_should_stop(
    primary: &ActiveSource,
    probe: &ActiveSource,
    expected: Option<u64>,
) -> bool {
    if primary.verifying() {
        return false;
    }
    let primary_progress = primary.reporter.snapshot();
    let probe_progress = probe.reporter.snapshot();
    let primary_total = expected.or(primary_progress.total).filter(|size| *size > 0);
    let probe_total = expected.or(probe_progress.total).filter(|size| *size > 0);
    let total = primary_total.filter(|size| Some(*size) == probe_total);
    let sample_bytes = total.map_or(1024 * 1024, |size| {
        size.min((size / 10).clamp(256 * 1024, 2 * 1024 * 1024))
    });
    if probe_progress.downloaded < sample_bytes {
        return false;
    }
    let (Some(primary_speed), Some(probe_speed)) =
        (primary.speed.display_speed(), probe.speed.display_speed())
    else {
        return false;
    };
    if primary_speed == 0 {
        return false;
    }
    if let Some(size) = total {
        let primary_remaining = u128::from(size.saturating_sub(primary_progress.downloaded));
        let probe_remaining = u128::from(size.saturating_sub(probe_progress.downloaded));
        return probe_remaining * u128::from(primary_speed)
            > primary_remaining * u128::from(probe_speed);
    }
    probe_speed.saturating_mul(4) < primary_speed.saturating_mul(3)
}

pub(super) fn switching_candidate(
    sources: &HashMap<usize, ActiveSource>,
    progress_leader: Option<usize>,
    expected_size: Option<u64>,
    reference_speed: u64,
) -> Option<(usize, u64)> {
    let mut fastest = 0;
    let mut laggard = None;
    for (&id, source) in sources {
        let Some(speed) = source.speed.comparable_speed() else {
            continue;
        };
        let progress = source.reporter.snapshot();
        let size = expected_size.or(progress.total.filter(|size| *size > 0));
        // A source that already has the file may still be verifying its contents.
        if progress.finished || size.is_some_and(|size| progress.downloaded >= size) {
            continue;
        }
        fastest = fastest.max(speed);
        if Some(id) != progress_leader
            && speed < reference_speed
            && (speed == 0 || source.speed.tail_slow != Some(false))
        {
            let rank = (speed, progress.downloaded, Reverse(id));
            if laggard.is_none_or(|previous| rank < previous) {
                laggard = Some(rank);
            }
        }
    }
    let (speed, _, Reverse(id)) = laggard?;
    // Keep similarly paced routes, even when all are well below the setting.
    // Strict comparison also keeps every source if there is no positive sample.
    (speed.saturating_mul(2) < fastest).then_some((id, fastest))
}
