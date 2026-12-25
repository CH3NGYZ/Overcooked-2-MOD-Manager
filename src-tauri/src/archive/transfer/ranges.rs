use super::{DownloadReporter, RangeProbe, acquire_slot, check_cancelled, checkpoint};
use crate::archive::integrity::validate_download_size;
use crate::archive::progress::DownloadSegmentProgress;
use futures_util::{StreamExt, stream::FuturesUnordered};
use request::{RangeRequest, ReadError, next_range_chunk};
use reqwest::Client;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Semaphore, oneshot};
use tokio::time::Instant;

mod request;

const MIB: u64 = 1024 * 1024;
const KIB: u64 = 1024;
pub(super) const MIN_BLOCK_SIZE: u64 = 4 * MIB;
const MIN_PART_SIZE: u64 = 32 * KIB;
const MIN_TAKEOVER_SIZE: u64 = MIN_PART_SIZE;
const STALLED: Duration = Duration::from_secs(5);
const ZERO_PROGRESS_RETRY: Duration = Duration::from_secs(5);
const MAX_PART_RETRIES: u8 = 10;
const RATE_WINDOW: Duration = Duration::from_secs(1);
const RATE_MAX_AGE: Duration = Duration::from_secs(5);
const HELPER_STARTUP_SECONDS: f64 = 0.5;
const TICK: Duration = Duration::from_millis(225);

struct Part {
    cursor: u64,
    end: u64,
    attempt_start: u64,
    started: Instant,
    last_write: Option<Instant>,
    donated: bool,
    single_owner: bool,
    retries: u8,
    sample: (Instant, u64),
    rate_sample: (Instant, u64),
    recent_rate: Option<u64>,
    _stop: Option<oneshot::Sender<()>>,
}

impl Part {
    fn new(start: u64, end: u64, now: Instant) -> Self {
        Self {
            cursor: start,
            end,
            attempt_start: start,
            started: now,
            last_write: None,
            donated: false,
            single_owner: false,
            retries: 0,
            sample: (now, start),
            rate_sample: (now, start),
            recent_rate: None,
            _stop: None,
        }
    }

    fn retry(&mut self, now: Instant) -> bool {
        if self.cursor == self.end || self.retries >= MAX_PART_RETRIES {
            return false;
        }
        self.retries += 1;
        self.attempt_start = self.cursor;
        self.started = now;
        self.last_write = None;
        self.rate_sample = (now, self.cursor);
        self.recent_rate = None;
        true
    }

    fn rate(&self, now: Instant) -> Option<u64> {
        if now.duration_since(self.last_write?) >= STALLED {
            Some(0)
        } else {
            self.recent_rate.filter(|rate| *rate > 0)
        }
    }

    fn observe_rate(&mut self, now: Instant) {
        let (sample_time, sample_cursor) = self.rate_sample;
        let elapsed = now.duration_since(sample_time);
        if elapsed >= RATE_WINDOW {
            self.recent_rate = Some(bytes_per_second(self.cursor - sample_cursor, elapsed));
            self.rate_sample = (now, self.cursor);
        }
    }
}

fn initial_block_size(total: u64, threads: u32) -> u64 {
    let parts = (total / MIN_BLOCK_SIZE).clamp(1, u64::from(threads));
    total.div_ceil(parts)
}

fn bytes_per_second(bytes: u64, duration: Duration) -> u64 {
    (bytes as f64 / duration.as_secs_f64().max(0.001)) as u64
}

#[derive(Debug, PartialEq, Eq)]
struct Assignment {
    start: u64,
    end: u64,
    donor: Option<u64>,
}

struct Schedule<'a> {
    total: u64,
    block_size: u64,
    next_block: u64,
    last_finished_rate: Option<(Instant, u64)>,
    takeover_used: &'a AtomicBool,
    active: BTreeMap<u64, Part>,
    finished: BTreeMap<u64, u64>,
}

impl<'a> Schedule<'a> {
    fn new(total: u64, block_size: u64, takeover_used: &'a AtomicBool) -> Self {
        Self {
            total,
            block_size,
            next_block: 0,
            last_finished_rate: None,
            takeover_used,
            active: BTreeMap::new(),
            finished: BTreeMap::new(),
        }
    }

    fn next(&self, limit: usize, now: Instant) -> Option<Assignment> {
        if self.active.len() >= limit {
            return None;
        }

        let start = self
            .finished
            .range(..=self.next_block)
            .next_back()
            .map_or(self.next_block, |(_, &end)| end.max(self.next_block));
        if start < self.total {
            let gap_end = self
                .finished
                .range(start..)
                .next()
                .map_or(self.total, |(&next, _)| next);
            return Some(Assignment {
                start,
                end: start.saturating_add(self.block_size).min(gap_end),
                donor: None,
            });
        }
        self.help_slowest(now)
    }

    fn help_slowest(&self, now: Instant) -> Option<Assignment> {
        let helper_rate = self
            .last_finished_rate
            .filter(|(time, _)| now.duration_since(*time) <= RATE_MAX_AGE)
            .map_or(0, |(_, rate)| rate)
            .max(
                self.active
                    .values()
                    .filter_map(|part| part.rate(now))
                    .max()
                    .unwrap_or(0),
            );
        if helper_rate == 0 {
            return None;
        }
        let helper_rate = helper_rate as f64;
        let can_take_over = !self.takeover_used.load(Ordering::Relaxed);
        let mut slowest = None;
        let mut longest = 0.0;
        for (&donor, part) in &self.active {
            let Some(rate) = part.rate(now) else { continue };
            let remaining = part.end - part.cursor;
            let (keep, eta) = if rate == 0
                && remaining >= MIN_TAKEOVER_SIZE
                && can_take_over
                && part.retries < MAX_PART_RETRIES
            {
                let quiet = now.duration_since(part.last_write.unwrap());
                if quiet < STALLED {
                    continue;
                }
                // Without a takeover, the ordinary retry will pick up this suffix.
                let retry_wait = ZERO_PROGRESS_RETRY.saturating_sub(quiet).as_secs_f64();
                (
                    0,
                    retry_wait + HELPER_STARTUP_SECONDS + remaining as f64 / helper_rate,
                )
            } else if rate > 0 && remaining > MIN_PART_SIZE {
                let helper_size = if remaining > 2 * MIN_PART_SIZE {
                    remaining / 2
                } else {
                    MIN_PART_SIZE
                };
                (remaining - helper_size, remaining as f64 / rate as f64)
            } else {
                continue;
            };
            // Several tails can be equally slow; fill one idle slot from the slowest range.
            if eta > longest {
                longest = eta;
                slowest = Some(Assignment {
                    start: part.cursor + keep,
                    end: part.end,
                    donor: Some(donor),
                });
            }
        }
        slowest
    }

    fn start(&mut self, work: &Assignment, now: Instant) -> Option<&mut Part> {
        let takeover_retries = if let Some(donor) = work.donor {
            let part = self.active.get_mut(&donor).unwrap();
            let takeover = (part.cursor == work.start).then_some(part.retries);
            if takeover.is_some() && self.takeover_used.swap(true, Ordering::Relaxed) {
                return None;
            }
            part.end = work.start;
            part.donated = true;
            if takeover.is_some() {
                // Removing the donor closes its stop channel and releases the old response.
                self.finish(donor, now);
            }
            takeover
        } else {
            self.next_block = work.end;
            None
        };
        debug_assert!(!self.active.contains_key(&work.start));
        let mut part = Part::new(work.start, work.end, now);
        if let Some(retries) = takeover_retries {
            part.single_owner = true;
            part.retries = retries + 1;
        }
        Some(self.active.entry(work.start).or_insert(part))
    }

    fn finish(&mut self, start: u64, now: Instant) {
        let part = self.active.remove(&start).unwrap();
        debug_assert_eq!(part.cursor, part.end);
        if !part.donated {
            self.last_finished_rate = Some((
                now,
                bytes_per_second(
                    part.end - part.attempt_start,
                    now.duration_since(part.started),
                ),
            ));
        }
        let mut merged_start = start;
        let mut merged_end = part.end;
        if let Some((&left, _)) = self
            .finished
            .range(..start)
            .next_back()
            .filter(|&(_, &end)| end == start)
        {
            self.finished.remove(&left);
            merged_start = left;
        }
        if let Some(right_end) = self.finished.remove(&part.end) {
            merged_end = right_end;
        }
        self.finished.insert(merged_start, merged_end);
    }

    fn segments(&mut self, now: Instant) -> Vec<DownloadSegmentProgress> {
        let mut segments = Vec::with_capacity(self.active.len() + self.finished.len() + 1);
        for (&start, &end) in &self.finished {
            segments.push(DownloadSegmentProgress {
                start,
                end,
                downloaded: end - start,
                active: false,
                speed_bytes: 0,
            });
        }
        for (&start, part) in &mut self.active {
            part.observe_rate(now);
            let (sample_time, sample_cursor) = part.sample;
            segments.push(DownloadSegmentProgress {
                start,
                end: part.end,
                downloaded: part.cursor - start,
                active: true,
                speed_bytes: bytes_per_second(
                    part.cursor - sample_cursor,
                    now.duration_since(sample_time),
                ),
            });
            part.sample = (now, part.cursor);
        }
        segments.sort_unstable_by_key(|part| part.start);
        let mut at = 0;
        let mut gaps = Vec::new();
        for (start, end) in segments
            .iter()
            .map(|part| (part.start, part.end))
            .chain(std::iter::once((self.total, self.total)))
        {
            debug_assert!(at <= start);
            if at < start {
                gaps.push(DownloadSegmentProgress {
                    start: at,
                    end: start,
                    downloaded: 0,
                    active: false,
                    speed_bytes: 0,
                });
            }
            at = end;
        }
        if !gaps.is_empty() {
            segments.extend(gaps);
            segments.sort_unstable_by_key(|part| part.start);
        }
        segments
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn download_ranges(
    client: &Client,
    url: &str,
    target: &Path,
    label: &str,
    reporter: &DownloadReporter,
    threads: u32,
    first_byte_timeout: Option<Duration>,
    probe: RangeProbe,
    budget: Option<&Semaphore>,
    takeover_used: &AtomicBool,
) -> Result<(), String> {
    check_cancelled()?;
    let total = probe.total;
    let mut output = checkpoint::Output::open(target, url, total, probe.cache_version.as_deref())
        .map_err(|error| error.to_string())?;
    let mut schedule = Schedule::new(total, initial_block_size(total, threads), takeover_used);
    schedule.finished = output.restored();
    let mut active = FuturesUnordered::new();
    let mut permit_wait = None;
    let limit = threads as usize;
    let first_wait = first_byte_timeout
        .unwrap_or(ZERO_PROGRESS_RETRY)
        .min(ZERO_PROGRESS_RETRY);
    let mut downloaded = schedule
        .finished
        .iter()
        .map(|(&start, &end)| end - start)
        .sum();
    let now = Instant::now();
    let mut ticker = tokio::time::interval_at(now + TICK, TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    reporter.ranges(label, downloaded, total, false, schedule.segments(now));

    loop {
        check_cancelled()?;
        // A stopped donor can still be holding a request slot until it is polled.
        let work = if active.len() < limit {
            schedule.next(limit, Instant::now())
        } else {
            None
        };
        let is_handoff = work.as_ref().is_some_and(|work| work.donor.is_some());
        let handoff_permit = if is_handoff {
            // Handoff work uses only an immediately available cross-volume slot.
            match budget {
                Some(pool) => pool.try_acquire().ok().map(Some),
                None => Some(None),
            }
        } else {
            None
        };
        let has_work = work.is_some() && (!is_handoff || handoff_permit.is_some());
        if has_work && !is_handoff {
            permit_wait.get_or_insert_with(|| Box::pin(acquire_slot(budget)));
        } else {
            permit_wait = None;
            if active.is_empty() {
                break;
            }
        }
        tokio::select! {
            biased;
            _ = ticker.tick() => {
                reporter.ranges(label, downloaded, total, false, schedule.segments(Instant::now()));
            }
            permit = async {
                match handoff_permit {
                    Some(permit) => permit,
                    None => permit_wait.as_mut().unwrap().await,
                }
            }, if has_work => {
                permit_wait = None;
                let work = work.unwrap();
                let now = Instant::now();
                let (stop, stopped) = oneshot::channel();
                let Some(part) = schedule.start(&work, now) else { continue };
                part._stop = Some(stop);
                let deadline = now + if part.single_owner { ZERO_PROGRESS_RETRY } else { first_wait };
                let request = RangeRequest::new(work.start, work.end, deadline, permit);
                active.push(next_range_chunk(request, stopped, client, url, &probe));
            }
            result = active.next(), if !active.is_empty() => {
                check_cancelled()?;
                let Some((mut request, stopped, result)) = result.unwrap() else {
                    continue;
                };
                let now = Instant::now();
                let part = schedule.active.get_mut(&request.part_start).unwrap();
                let result = result.and_then(|chunk| {
                    if chunk.is_none() && part.cursor != part.end {
                        return Err(ReadError::Interrupted(crate::locale_tag::with_params(
                            "download.chunkLengthMismatch",
                            &[("bytes", &(part.cursor - request.start).to_string())],
                        )));
                    }
                    Ok(chunk)
                });
                let chunk = match result {
                    Ok(chunk) => chunk,
                    Err(error) => {
                        let reason = error.reason(part.cursor > request.part_start);
                        let tag = crate::locale_tag::diagnostic_tag(reason);
                        if matches!(error, ReadError::TimedOut | ReadError::Interrupted(_)) && part.retry(now) {
                            log::debug!(
                                "分片续传：任务={label}，片起点={}，续传区间={}..{}，重试={}/{MAX_PART_RETRIES}，原因={tag}",
                                request.part_start, part.cursor, part.end, part.retries,
                            );
                            // Keep the slot and the progress; only the unfinished suffix needs a new GET.
                            let deadline = now + if part.single_owner { ZERO_PROGRESS_RETRY } else { first_wait };
                            request.restart(part.cursor, part.end, deadline);
                            active.push(next_range_chunk(request, stopped, client, url, &probe));
                            continue;
                        }
                        log::warn!(
                            "分片失败：任务={label}，片起点={}，已写至={}，片终点={}，重试={}/{MAX_PART_RETRIES}，原因={tag}",
                            request.part_start, part.cursor, part.end, part.retries,
                        );
                        if matches!(error, ReadError::Invalid(_)) {
                            output.discard();
                        }
                        return Err(reason.into());
                    },
                };
                if let Some(chunk) = chunk {
                    if chunk.len() as u64 > request.end - part.cursor {
                        output.discard();
                        return Err(crate::locale_tag::with_params(
                            "download.chunkTooLong",
                            &[("bytes", &(part.cursor - request.start).saturating_add(chunk.len() as u64).to_string())],
                        ));
                    }
                    let count = chunk.len().min((part.end - part.cursor) as usize);
                    if count != 0 {
                        output.write(part.cursor, &chunk[..count]).map_err(|error| error.to_string())?;
                    }
                    part.cursor += count as u64;
                    let written_at = Instant::now();
                    part.last_write = Some(written_at);
                    downloaded += count as u64;
                    reporter.received(count as u64);
                    if part.cursor < part.end || part.end == request.end {
                        // Unsliced requests must reach EOF even when the expected bytes are written.
                        request.deadline = written_at + ZERO_PROGRESS_RETRY;
                        active.push(next_range_chunk(request, stopped, client, url, &probe));
                        continue;
                    }
                }
                schedule.finish(request.part_start, Instant::now());
                // A donor need not read the rest of its original response.
                drop(request);
            }
        }
    }
    validate_download_size(downloaded, Some(total))?;
    check_cancelled()?;
    output.finish(target).map_err(|error| error.to_string())?;
    let actual = fs::metadata(target)
        .map_err(|error| error.to_string())?
        .len();
    if actual != total {
        return Err(crate::locale_tag::with_params(
            "download.chunkDiskLengthMismatch",
            &[
                ("actual", &actual.to_string()),
                ("total", &total.to_string()),
            ],
        ));
    }
    check_cancelled()?;
    reporter.ranges(
        label,
        downloaded,
        total,
        true,
        schedule.segments(Instant::now()),
    );
    Ok(())
}

#[cfg(test)]
mod tests;
