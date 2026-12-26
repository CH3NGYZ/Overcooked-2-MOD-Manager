use super::control::is_download_cancelled;
use super::integrity::validate_download_size;
use super::progress::{DownloadProgress, DownloadReporter, emit_progress};
use crate::download::preferred_ip::transfer as preferred_ip;
use crate::http_diagnostics::HttpRequestExt;
use futures_util::StreamExt;
use reqwest::{Client, Response, StatusCode, header};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use uuid::Uuid;

mod checkpoint;
mod ranges;
pub(crate) use checkpoint::save_before_exit as save_download_checkpoints_before_exit;

const FIRST_BYTE_TIMEOUT_ERROR: &str = "download.firstByteTimeout";
pub(super) const RANGE_SIZE_THRESHOLD: u64 = 2 * ranges::MIN_BLOCK_SIZE;
pub(crate) const MAX_SEGMENTS: u32 = 64;

/// One deadline covers connection, response headers and the first nonempty payload.
pub(crate) async fn send_before_first_byte_deadline(
    request: reqwest::RequestBuilder,
    deadline: Option<Instant>,
) -> Result<Response, String> {
    let sent = if let Some(deadline) = deadline {
        tokio::time::timeout_at(deadline, request.send_logged())
            .await
            .map_err(|_| FIRST_BYTE_TIMEOUT_ERROR.to_string())?
    } else {
        request.send_logged().await
    };
    let response = sent.map_err(|error| {
        if error.is_timeout() {
            FIRST_BYTE_TIMEOUT_ERROR.to_string()
        } else {
            error.without_url().to_string()
        }
    })?;
    preferred_ip::observe_response(&response)?;
    Ok(response)
}

pub(crate) async fn first_nonempty_chunk<S>(
    body: &mut S,
    deadline: Option<Instant>,
) -> Result<Option<bytes::Bytes>, String>
where
    S: futures_util::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Unpin,
{
    loop {
        let next = if let Some(deadline) = deadline {
            tokio::time::timeout_at(deadline, body.next())
                .await
                .map_err(|_| FIRST_BYTE_TIMEOUT_ERROR.to_string())?
        } else {
            body.next().await
        };
        match next {
            Some(Ok(chunk)) if chunk.is_empty() => continue,
            Some(result) => {
                return result
                    .map(Some)
                    .map_err(|error| error.without_url().to_string());
            }
            None => return Ok(None),
        }
    }
}

// Drop closes partial transfers before handing control back to the candidate pool.
struct TemporaryDownload {
    path: PathBuf,
    keep: bool,
}

impl Drop for TemporaryDownload {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Default)]
pub(crate) struct TransferState {
    range_started: AtomicBool,
    takeover_used: AtomicBool,
}

impl TransferState {
    fn check_single_stream(&self) -> Result<(), String> {
        if self.range_started.load(Ordering::Relaxed) {
            return Err("download.badRangeResponse".into());
        }
        Ok(())
    }

    pub(crate) fn verified_candidate(
        &self,
        path: PathBuf,
        reporter: &DownloadReporter,
    ) -> Result<PathBuf, String> {
        // Another candidate can accept Range while a single stream is being verified.
        if let Err(error) = self.check_single_stream() {
            if reporter.snapshot().segments.is_empty() {
                let _ = fs::remove_file(path);
                return Err(error);
            }
        }
        Ok(path)
    }
}

#[cfg(test)]
pub async fn download_to_temp_with_threads_and_first_byte_timeout(
    client: &Client,
    url: &str,
    temp_dir: &Path,
    label: &str,
    reporter: &DownloadReporter,
    threads: u32,
    first_byte_timeout: Option<Duration>,
) -> Result<PathBuf, String> {
    download_with_budget(
        client,
        url,
        temp_dir,
        label,
        reporter,
        threads,
        first_byte_timeout,
        None,
        &TransferState::default(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_with_budget(
    client: &Client,
    url: &str,
    temp_dir: &Path,
    label: &str,
    reporter: &DownloadReporter,
    threads: u32,
    first_byte_timeout: Option<Duration>,
    budget: Option<&Semaphore>,
    transfer: &TransferState,
) -> Result<PathBuf, String> {
    check_cancelled()?;
    let _priority = crate::download::preferred_ip::foreground_download();
    reporter.update(DownloadProgress::connecting(label));
    fs::create_dir_all(temp_dir).map_err(|error| error.to_string())?;
    let mut temporary = TemporaryDownload {
        path: temp_dir.join(format!("{}.download", Uuid::new_v4())),
        keep: false,
    };
    let target = &temporary.path;
    let threads = threads.clamp(1, MAX_SEGMENTS);
    if threads > 1 {
        let permit = acquire_slot(budget).await;
        check_cancelled()?;
        let deadline = preferred_ip::initial_deadline(first_byte_timeout);
        let probe = send_before_first_byte_deadline(
            identity_get(client, url).header(header::RANGE, "bytes=0-0"),
            deadline,
        )
        .await;
        match probe {
            Ok(response) if response.status() == StatusCode::OK => {
                // The server ignored Range: consume this GET, not a second copy.
                download_stream(response, target, label, reporter, deadline, transfer).await?;
                temporary.keep = true;
                return Ok(temporary.path.clone());
            }
            Ok(response) => {
                let status = response.status();
                if !status.is_success()
                    && !matches!(
                        status,
                        StatusCode::RANGE_NOT_SATISFIABLE | StatusCode::BAD_REQUEST
                    )
                {
                    return Err(http_status(status));
                }
                let supported = validate_probe(response, deadline).await;
                drop(permit);
                if let Some(probe) = supported? {
                    transfer.range_started.store(true, Ordering::Relaxed);
                    preferred_ip::accept_initial();
                    Box::pin(ranges::download_ranges(
                        client,
                        url,
                        target,
                        label,
                        reporter,
                        threads,
                        first_byte_timeout,
                        probe,
                        budget,
                        &transfer.takeover_used,
                    ))
                    .await?;
                    temporary.keep = true;
                    return Ok(temporary.path.clone());
                }
            }
            Err(error)
                if error == FIRST_BYTE_TIMEOUT_ERROR || error == preferred_ip::UNMATCHED_PEER =>
            {
                return Err(error);
            }
            Err(_) => {}
        }
    }

    let _permit = acquire_slot(budget).await;
    check_cancelled()?;
    transfer.check_single_stream()?;
    let deadline = preferred_ip::initial_deadline(first_byte_timeout);
    let response = send_before_first_byte_deadline(identity_get(client, url), deadline).await?;
    download_stream(response, target, label, reporter, deadline, transfer).await?;
    temporary.keep = true;
    Ok(temporary.path.clone())
}

async fn acquire_slot(budget: Option<&Semaphore>) -> Option<tokio::sync::SemaphorePermit<'_>> {
    match budget {
        Some(pool) => Some(pool.acquire().await.expect("transfer pool is never closed")),
        None => None,
    }
}

fn identity_get(client: &Client, url: &str) -> reqwest::RequestBuilder {
    let request = client.get(url).header(header::ACCEPT_ENCODING, "identity");
    if is_github_release_asset_api_url(url) {
        request.header(header::ACCEPT, "application/octet-stream")
    } else {
        request
    }
}

fn is_github_release_asset_api_url(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    let Some(mut segments) = url.path_segments() else {
        return false;
    };
    segments.next() == Some("repos")
        && segments.next().is_some_and(|owner| !owner.is_empty())
        && segments.next().is_some_and(|repo| !repo.is_empty())
        && segments.next() == Some("releases")
        && segments.next() == Some("assets")
        && segments
            .next()
            .is_some_and(|asset_id| asset_id.parse::<u64>().is_ok())
        && segments.next().is_none()
}

fn check_cancelled() -> Result<(), String> {
    // Exit and self-update stop ordinary transfers, not installation transactions.
    if is_download_cancelled() || super::control::app_update_in_progress() {
        Err("download.cancelled".into())
    } else {
        Ok(())
    }
}

fn validate_partial(
    response: &Response,
    start: u64,
    end: u64,
    total: u64,
    etag: Option<&header::HeaderValue>,
) -> Result<(), String> {
    let fields = response.headers();
    let ranges = fields.get_all(header::CONTENT_RANGE);
    let expected = format!("bytes {start}-{}/{total}", end - 1);
    if response.status() != StatusCode::PARTIAL_CONTENT
        || ranges.iter().count() != 1
        || fields
            .get(header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            != Some(&expected)
        || response
            .content_length()
            .is_some_and(|length| length != end - start)
        || fields
            .get_all(header::CONTENT_ENCODING)
            .iter()
            .any(|value| value != "identity")
        || etag.is_some_and(|etag| {
            fields
                .get(header::ETAG)
                .is_some_and(|actual| actual != etag)
        })
    {
        return Err("download.badRangeResponse".into());
    }
    Ok(())
}

struct RangeProbe {
    total: u64,
    etag: Option<header::HeaderValue>,
    cache_version: Option<String>,
}

async fn validate_probe(
    response: Response,
    deadline: Option<Instant>,
) -> Result<Option<RangeProbe>, String> {
    let Some(total) = response
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes 0-0/"))
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|total| *total > RANGE_SIZE_THRESHOLD)
    else {
        return Ok(None);
    };
    if validate_partial(&response, 0, 1, total, None).is_err() {
        return Ok(None);
    }
    let etag = response
        .headers()
        .get(header::ETAG)
        .filter(|value| {
            let bytes = value.as_bytes();
            bytes.len() >= 2 && bytes.starts_with(b"\"") && bytes.ends_with(b"\"")
        })
        .cloned();
    let cache_version = etag
        .as_ref()
        .map(|etag| checkpoint::version(response.url(), total, etag.as_bytes()));
    let mut body = response.bytes_stream();
    match first_nonempty_chunk(&mut body, deadline).await {
        Ok(Some(chunk)) if chunk.len() == 1 => {}
        Err(error) if error == FIRST_BYTE_TIMEOUT_ERROR => return Err(error),
        _ => return Ok(None),
    }
    Ok(
        matches!(first_nonempty_chunk(&mut body, deadline).await, Ok(None)).then_some(RangeProbe {
            total,
            etag,
            cache_version,
        }),
    )
}

fn http_status(status: StatusCode) -> String {
    crate::locale_tag::with_params("download.httpStatus", &[("status", &status.to_string())])
}

async fn download_stream(
    response: Response,
    target: &Path,
    label: &str,
    reporter: &DownloadReporter,
    deadline: Option<Instant>,
    transfer: &TransferState,
) -> Result<(), String> {
    check_cancelled()?;
    transfer.check_single_stream()?;
    if !response.status().is_success() || response.status() == StatusCode::PARTIAL_CONTENT {
        return Err(http_status(response.status()));
    }
    let total = response.content_length();
    let mut file = File::create(target).map_err(|error| error.to_string())?;
    let mut body = response.bytes_stream();
    let started = std::time::Instant::now();
    let mut downloaded = 0_u64;
    let first_chunk = first_nonempty_chunk(&mut body, deadline).await?;
    transfer.check_single_stream()?;
    if first_chunk.is_some() {
        preferred_ip::accept_initial();
    }
    let mut next_chunk = first_chunk.map(Ok::<_, reqwest::Error>);
    while let Some(chunk) = next_chunk {
        check_cancelled()?;
        transfer.check_single_stream()?;
        let chunk = chunk.map_err(|error| error.without_url().to_string())?;
        file.write_all(&chunk).map_err(|error| error.to_string())?;
        reporter.received(chunk.len() as u64);
        downloaded += chunk.len() as u64;
        emit_progress(reporter, label, downloaded, total, started.elapsed(), false);
        next_chunk = body.next().await;
    }
    transfer.check_single_stream()?;
    validate_download_size(downloaded, total)?;
    file.flush().map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    drop(file);
    let actual = fs::metadata(target)
        .map_err(|error| error.to_string())?
        .len();
    if actual != downloaded {
        return Err(crate::locale_tag::with_params(
            "download.diskLengthMismatch",
            &[
                ("actual", &actual.to_string()),
                ("downloaded", &downloaded.to_string()),
            ],
        ));
    }
    emit_progress(reporter, label, downloaded, total, started.elapsed(), true);
    Ok(())
}

#[cfg(test)]
mod tests;
