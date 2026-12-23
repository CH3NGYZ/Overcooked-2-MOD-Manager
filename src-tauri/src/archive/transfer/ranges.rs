use super::{
    DownloadReporter, FIRST_BYTE_TIMEOUT_ERROR, acquire_slot, is_download_cancelled,
    send_before_first_byte_deadline, validate_partial,
};
use crate::archive::integrity::validate_download_size;
use crate::archive::progress::DownloadSegmentProgress;
use bytes::Bytes;
use futures_util::{StreamExt, stream::FuturesUnordered};
use reqwest::{Client, Response, header};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;
use tokio::sync::{Semaphore, SemaphorePermit, oneshot};
use tokio::time::Instant;

const MIB: u64 = 1024 * 1024;
const MIN_BLOCK_SIZE: u64 = 4 * MIB;
const MIN_SPLIT_HALF: u64 = MIB;
const STALLED: Duration = Duration::from_millis(750);
const ZERO_PROGRESS_RETRY: Duration = Duration::from_secs(5);
const MAX_ZERO_PROGRESS_RETRIES: u8 = 3;
const RATE_WARMUP: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(225);

struct Part {
    cursor: u64,
    end: u64,
    attempt_start: u64,
    started: Instant,
    last_write: Option<Instant>,
    donated: bool,
    single_owner: bool,
    zero_progress_retries: u8,
    sample: (Instant, u64),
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
            zero_progress_retries: 0,
            sample: (now, start),
            _stop: None,
        }
    }

    fn retry(&mut self, now: Instant) -> bool {
        if self.cursor == self.end || self.zero_progress_retries >= MAX_ZERO_PROGRESS_RETRIES {
            return false;
        }
        self.zero_progress_retries += 1;
        self.attempt_start = self.cursor;
        self.started = now;
        self.last_write = None;
        true
    }

    fn handoff_start(&self, now: Instant, fastest_finished: u64) -> Option<u64> {
        let last_write = self.last_write?;
        let remaining = self.end - self.cursor;
        if self.donated || remaining == 0 {
            return None;
        }
        if !self.single_owner && remaining >= 2 * MIN_SPLIT_HALF {
            return Some(self.cursor + remaining / 2);
        }

        // A short suffix always has one owner. Give its replacement a full
        // five seconds before conceding the remaining bytes again.
        let (stall_limit, warmup) = if self.single_owner {
            (ZERO_PROGRESS_RETRY, ZERO_PROGRESS_RETRY)
        } else {
            (STALLED, RATE_WARMUP)
        };
        let elapsed = now.duration_since(self.started);
        let stalled = now.duration_since(last_write) >= stall_limit;
        let slow = elapsed >= warmup
            && bytes_per_second(self.cursor - self.attempt_start, elapsed) < fastest_finished / 2;
        (stalled || slow).then_some(self.cursor)
    }
}

fn initial_block_size(total: u64, threads: u32) -> u64 {
    (total / 2 / u64::from(threads)).max(MIN_BLOCK_SIZE)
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

struct Schedule {
    total: u64,
    block_size: u64,
    next_block: u64,
    fastest_finished: u64,
    active: BTreeMap<u64, Part>,
    finished: BTreeMap<u64, u64>,
}

impl Schedule {
    fn new(total: u64, block_size: u64) -> Self {
        Self {
            total,
            block_size,
            next_block: 0,
            fastest_finished: 0,
            active: BTreeMap::new(),
            finished: BTreeMap::new(),
        }
    }

    fn next(&self, limit: usize, now: Instant) -> Option<Assignment> {
        if self.active.len() >= limit {
            return None;
        }

        // Active ranges are ordered by their file offsets, ahead of the untouched tail.
        self.active
            .iter()
            .find_map(|(&part_start, part)| {
                let start = part.handoff_start(now, self.fastest_finished)?;
                Some(Assignment {
                    start,
                    end: part.end,
                    donor: Some(part_start),
                })
            })
            .or_else(|| {
                (self.next_block < self.total).then(|| Assignment {
                    start: self.next_block,
                    end: self
                        .next_block
                        .saturating_add(self.block_size)
                        .min(self.total),
                    donor: None,
                })
            })
    }

    fn start(&mut self, work: &Assignment, now: Instant) -> &mut Part {
        let single_owner = if let Some(donor) = work.donor {
            let part = self.active.get_mut(&donor).unwrap();
            part.end = work.start;
            // Don't carve up this response again while it is still paused.
            part.donated = true;
            let takeover = part.cursor == part.end;
            if takeover {
                // Removing the donor closes its stop channel and releases the old response.
                self.finish(donor, now);
            }
            takeover
        } else {
            self.next_block = work.end;
            false
        };
        debug_assert!(!self.active.contains_key(&work.start));
        self.active.entry(work.start).or_insert_with(|| {
            let mut part = Part::new(work.start, work.end, now);
            part.single_owner = single_owner;
            part
        })
    }

    fn finish(&mut self, start: u64, now: Instant) {
        let part = self.active.remove(&start).unwrap();
        debug_assert_eq!(part.cursor, part.end);
        if !part.donated {
            self.fastest_finished = self.fastest_finished.max(bytes_per_second(
                part.end - part.attempt_start,
                now.duration_since(part.started),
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
        if self.next_block < self.total {
            segments.push(DownloadSegmentProgress {
                start: self.next_block,
                end: self.total,
                downloaded: 0,
                active: false,
                speed_bytes: 0,
            });
        }
        debug_assert!(segments.windows(2).all(|pair| pair[0].end == pair[1].start));
        segments
    }
}

struct RangeRequest<'a> {
    part_start: u64,
    start: u64,
    end: u64,
    deadline: Instant,
    response: Option<Response>,
    _permit: Option<SemaphorePermit<'a>>,
}

impl RangeRequest<'_> {
    async fn next_chunk(
        &mut self,
        client: &Client,
        url: &str,
        total: u64,
        etag: Option<&header::HeaderValue>,
    ) -> Result<Option<Bytes>, String> {
        if self.response.is_none() {
            let mut request = client
                .get(url)
                .header(header::ACCEPT_ENCODING, "identity")
                .header(
                    header::RANGE,
                    format!("bytes={}-{}", self.start, self.end - 1),
                );
            if let Some(etag) = etag {
                request = request.header(header::IF_RANGE, etag.clone());
            }
            let response = send_before_first_byte_deadline(request, Some(self.deadline)).await?;
            validate_partial(&response, self.start, self.end, total, etag)?;
            self.response = Some(response);
        }
        let response = self.response.as_mut().unwrap();
        loop {
            let chunk = tokio::time::timeout_at(self.deadline, response.chunk())
                .await
                .map_err(|_| FIRST_BYTE_TIMEOUT_ERROR.to_string())?
                .map_err(|error| error.without_url().to_string())?;
            if !chunk.as_ref().is_some_and(|chunk| chunk.is_empty()) {
                return Ok(chunk);
            }
        }
    }
}

async fn next_range_chunk<'a>(
    mut request: RangeRequest<'a>,
    mut stop: oneshot::Receiver<()>,
    client: &Client,
    url: &str,
    total: u64,
    etag: Option<&header::HeaderValue>,
) -> Option<(
    RangeRequest<'a>,
    oneshot::Receiver<()>,
    Result<Option<Bytes>, String>,
)> {
    let result = tokio::select! {
        biased;
        _ = &mut stop => return None,
        result = request.next_chunk(client, url, total, etag) => result,
    };
    Some((request, stop, result))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn download_ranges(
    client: &Client,
    url: &str,
    target: &Path,
    label: &str,
    reporter: &DownloadReporter,
    total: u64,
    threads: u32,
    first_byte_timeout: Option<Duration>,
    etag: Option<&header::HeaderValue>,
    budget: Option<&Semaphore>,
) -> Result<(), String> {
    if is_download_cancelled() {
        return Err("download.cancelled".into());
    }
    let mut output = File::create(target).map_err(|error| error.to_string())?;
    output.set_len(total).map_err(|error| error.to_string())?;
    let mut schedule = Schedule::new(total, initial_block_size(total, threads));
    let mut active = FuturesUnordered::new();
    let mut permit_wait = None;
    let limit = threads as usize;
    let first_wait = first_byte_timeout
        .unwrap_or(ZERO_PROGRESS_RETRY)
        .min(ZERO_PROGRESS_RETRY);
    let mut downloaded = 0;
    let now = Instant::now();
    let mut ticker = tokio::time::interval_at(now + TICK, TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    reporter.ranges(label, downloaded, total, false, schedule.segments(now));

    loop {
        if is_download_cancelled() {
            return Err("download.cancelled".into());
        }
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
                let part = schedule.start(&work, now);
                part._stop = Some(stop);
                let request = RangeRequest {
                    part_start: work.start,
                    start: work.start,
                    end: work.end,
                    deadline: now + if part.single_owner { ZERO_PROGRESS_RETRY } else { first_wait },
                    response: None,
                    _permit: permit,
                };
                active.push(next_range_chunk(request, stopped, client, url, total, etag));
            }
            result = active.next(), if !active.is_empty() => {
                if is_download_cancelled() {
                    return Err("download.cancelled".into());
                }
                let Some((mut request, stopped, result)) = result.unwrap() else {
                    continue;
                };
                let now = Instant::now();
                let part = schedule.active.get_mut(&request.part_start).unwrap();
                let chunk = match result {
                    Ok(chunk) => chunk,
                    Err(error) if error == FIRST_BYTE_TIMEOUT_ERROR && part.retry(now) => {
                        // Keep the slot and the progress; only the unfinished suffix needs a new GET.
                        request.response = None;
                        request.start = part.cursor;
                        request.end = part.end;
                        request.deadline = now + if part.single_owner { ZERO_PROGRESS_RETRY } else { first_wait };
                        active.push(next_range_chunk(request, stopped, client, url, total, etag));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if let Some(chunk) = chunk {
                    if chunk.len() as u64 > request.end - part.cursor {
                        return Err(crate::locale_tag::with_params(
                            "download.chunkTooLong",
                            &[("bytes", &(part.cursor - request.start).saturating_add(chunk.len() as u64).to_string())],
                        ));
                    }
                    let count = chunk.len().min((part.end - part.cursor) as usize);
                    output.seek(SeekFrom::Start(part.cursor)).map_err(|error| error.to_string())?;
                    output.write_all(&chunk[..count]).map_err(|error| error.to_string())?;
                    part.cursor += count as u64;
                    let written_at = Instant::now();
                    part.last_write = Some(written_at);
                    part.zero_progress_retries = 0;
                    downloaded += count as u64;
                    reporter.received(count as u64);
                    if part.cursor < part.end || part.end == request.end {
                        // Unsliced requests must reach EOF even when the expected bytes are written.
                        request.deadline = written_at + ZERO_PROGRESS_RETRY;
                        active.push(next_range_chunk(request, stopped, client, url, total, etag));
                        continue;
                    }
                } else if part.cursor != part.end {
                    return Err(crate::locale_tag::with_params(
                        "download.chunkLengthMismatch",
                        &[("bytes", &(part.cursor - request.start).to_string())],
                    ));
                }
                schedule.finish(request.part_start, Instant::now());
                // A donor need not read the rest of its original response.
                drop(request);
            }
        }
    }
    validate_download_size(downloaded, Some(total))?;
    output.flush().map_err(|error| error.to_string())?;
    output.sync_all().map_err(|error| error.to_string())?;
    drop(output);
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
    if is_download_cancelled() {
        return Err("download.cancelled".into());
    }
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
