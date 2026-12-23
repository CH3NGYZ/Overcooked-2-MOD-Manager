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
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::Instant;

const MIN_HALF: u64 = 512 * 1024;
const STALLED: Duration = Duration::from_millis(750);
const RATE_WARMUP: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(225);

struct Part {
    cursor: u64,
    end: u64,
    started: Instant,
    last_write: Option<Instant>,
    donated: bool,
    sample: (Instant, u64),
}

impl Part {
    fn new(start: u64, end: u64, now: Instant) -> Self {
        Self {
            cursor: start,
            end,
            started: now,
            last_write: None,
            donated: false,
            sample: (now, start),
        }
    }

    fn midpoint(&self, start: u64, now: Instant, fastest_finished: u64) -> Option<u64> {
        let remaining = self.end - self.cursor;
        if self.donated || remaining < 2 * MIN_HALF {
            return None;
        }
        let last_write = self.last_write?;
        let elapsed = now.duration_since(self.started);
        let stalled = now.duration_since(last_write) >= STALLED;
        let slow = elapsed >= RATE_WARMUP
            && bytes_per_second(self.cursor - start, elapsed) < fastest_finished / 2;
        (stalled || slow).then_some(self.cursor + remaining / 2)
    }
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
        if self.next_block < self.total {
            return Some(Assignment {
                start: self.next_block,
                end: self
                    .next_block
                    .saturating_add(self.block_size)
                    .min(self.total),
                donor: None,
            });
        }
        self.active
            .iter()
            .filter_map(|(&start, part)| {
                Some(Assignment {
                    start: part.midpoint(start, now, self.fastest_finished)?,
                    end: part.end,
                    donor: Some(start),
                })
            })
            .max_by_key(|work| work.end - work.start)
    }

    fn start(&mut self, work: &Assignment, now: Instant) {
        if let Some(donor) = work.donor {
            let part = self.active.get_mut(&donor).unwrap();
            part.end = work.start;
            // Don't repeatedly carve up one stalled request while it is still paused.
            part.donated = true;
        } else {
            self.next_block = work.end;
        }
        let previous = self
            .active
            .insert(work.start, Part::new(work.start, work.end, now));
        debug_assert!(previous.is_none());
    }

    fn finish(&mut self, start: u64, now: Instant) {
        let part = self.active.remove(&start).unwrap();
        debug_assert_eq!(part.cursor, part.end);
        if !part.donated {
            self.fastest_finished = self.fastest_finished.max(bytes_per_second(
                part.end - start,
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
    start: u64,
    end: u64,
    deadline: Option<Instant>,
    response: Option<Response>,
    _permit: Option<SemaphorePermit<'a>>,
}

impl<'a> RangeRequest<'a> {
    async fn next_chunk(
        mut self,
        client: &Client,
        url: &str,
        total: u64,
        etag: Option<&header::HeaderValue>,
    ) -> Result<(Self, Option<Bytes>), String> {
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
            let response = send_before_first_byte_deadline(request, self.deadline).await?;
            validate_partial(&response, self.start, self.end, total, etag)?;
            self.response = Some(response);
        }
        let response = self.response.as_mut().unwrap();
        loop {
            let chunk = if let Some(deadline) = self.deadline {
                tokio::time::timeout_at(deadline, response.chunk())
                    .await
                    .map_err(|_| FIRST_BYTE_TIMEOUT_ERROR.to_string())?
            } else {
                response.chunk().await
            }
            .map_err(|error| error.without_url().to_string())?;
            if !chunk.as_ref().is_some_and(|chunk| chunk.is_empty()) {
                self.deadline = None;
                return Ok((self, chunk));
            }
        }
    }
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
    let block_size = (total / 4 / u64::from(threads)).max(1);
    let mut schedule = Schedule::new(total, block_size);
    let mut active = FuturesUnordered::new();
    let mut permit_wait = None;
    let limit = threads as usize;
    let mut downloaded = 0;
    let now = Instant::now();
    let mut ticker = tokio::time::interval_at(now + TICK, TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    reporter.ranges(label, downloaded, total, false, schedule.segments(now));

    loop {
        if is_download_cancelled() {
            return Err("download.cancelled".into());
        }
        let work = schedule.next(limit, Instant::now());
        let is_tail = work.as_ref().is_some_and(|work| work.donor.is_some());
        let tail_permit = if is_tail {
            // Slow-tail work never queues ahead of untouched blocks in other volumes.
            match budget {
                Some(pool) => pool.try_acquire().ok().map(Some),
                None => Some(None),
            }
        } else {
            None
        };
        let has_work = work.is_some() && (!is_tail || tail_permit.is_some());
        if has_work && !is_tail {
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
                match tail_permit {
                    Some(permit) => permit,
                    None => permit_wait.as_mut().unwrap().await,
                }
            }, if has_work => {
                permit_wait = None;
                let work = work.unwrap();
                let now = Instant::now();
                schedule.start(&work, now);
                let request = RangeRequest {
                    start: work.start,
                    end: work.end,
                    deadline: first_byte_timeout.map(|timeout| now + timeout),
                    response: None,
                    _permit: permit,
                };
                active.push(request.next_chunk(client, url, total, etag));
            }
            result = active.next(), if !active.is_empty() => {
                if is_download_cancelled() {
                    return Err("download.cancelled".into());
                }
                let (request, chunk) = result.unwrap()?;
                let part = schedule.active.get_mut(&request.start).unwrap();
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
                    part.last_write = Some(Instant::now());
                    downloaded += count as u64;
                    reporter.received(count as u64);
                    if part.cursor < part.end || part.end == request.end {
                        // Unsliced requests must reach EOF even when the expected bytes are written.
                        active.push(request.next_chunk(client, url, total, etag));
                        continue;
                    }
                } else if part.cursor != part.end {
                    return Err(crate::locale_tag::with_params(
                        "download.chunkLengthMismatch",
                        &[("bytes", &(part.cursor - request.start).to_string())],
                    ));
                }
                schedule.finish(request.start, Instant::now());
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
mod tests {
    use super::*;

    const BLOCK: u64 = 4 * 1024 * 1024;

    #[test]
    fn claims_queued_blocks_before_splitting_the_unwritten_tail() {
        let now = Instant::now();
        let mut schedule = Schedule::new(2 * BLOCK, BLOCK);
        let first = schedule.next(3, now).unwrap();
        schedule.start(&first, now);
        let part = schedule.active.get_mut(&0).unwrap();
        part.cursor = MIN_HALF;
        part.last_write = Some(now);
        let later = now + STALLED;
        let queued = schedule.next(3, later).unwrap();
        assert_eq!(
            queued,
            Assignment {
                start: BLOCK,
                end: 2 * BLOCK,
                donor: None
            }
        );
        schedule.start(&queued, later);
        let helper = schedule.next(3, later).unwrap();
        assert_eq!(
            helper,
            Assignment {
                start: MIN_HALF + (BLOCK - MIN_HALF) / 2,
                end: BLOCK,
                donor: Some(0)
            }
        );
        schedule.start(&helper, later);
        assert_eq!(schedule.active[&0].end, helper.start);
        assert!(schedule.next(4, later).is_none());
        for work in [
            queued,
            helper,
            Assignment {
                start: 0,
                end: schedule.active[&0].end,
                donor: None,
            },
        ] {
            schedule.active.get_mut(&work.start).unwrap().cursor = work.end;
            schedule.finish(work.start, later);
        }
        let segments = schedule.segments(later);
        assert_eq!(segments.len(), 1);
        assert_eq!(
            (segments[0].start, segments[0].end, segments[0].downloaded),
            (0, 2 * BLOCK, 2 * BLOCK)
        );
        assert!(!segments[0].active);
    }

    #[test]
    fn does_not_split_before_data_or_when_a_half_would_be_too_small() {
        let now = Instant::now();
        let mut part = Part::new(0, BLOCK, now);
        assert_eq!(part.midpoint(0, now + STALLED, BLOCK), None);
        part.last_write = Some(now);
        part.cursor = BLOCK - 2 * MIN_HALF + 1;
        assert_eq!(part.midpoint(0, now + STALLED, BLOCK), None);
    }
}
