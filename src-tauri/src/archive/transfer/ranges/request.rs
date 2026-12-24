use super::super::{
    FIRST_BYTE_TIMEOUT_ERROR, RangeProbe, checkpoint, http_status, preferred_ip,
    send_before_first_byte_deadline, validate_partial,
};
use bytes::Bytes;
use reqwest::{Client, Response, StatusCode, header};
use tokio::sync::{SemaphorePermit, oneshot};
use tokio::time::Instant;

pub(super) enum ReadError {
    TimedOut,
    Interrupted(String),
    Invalid(String),
    Rejected(String),
}

impl ReadError {
    pub(super) fn reason(&self, wrote_bytes: bool) -> &str {
        match self {
            Self::TimedOut if wrote_bytes => "download.rangeStalled",
            Self::TimedOut => "download.rangeFirstByteTimeout",
            Self::Interrupted(message) | Self::Invalid(message) | Self::Rejected(message) => {
                message
            }
        }
    }
}

pub(super) struct RangeRequest<'a> {
    pub(super) part_start: u64,
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) deadline: Instant,
    response: Option<Response>,
    _permit: Option<SemaphorePermit<'a>>,
}

impl<'a> RangeRequest<'a> {
    pub(super) fn new(
        start: u64,
        end: u64,
        deadline: Instant,
        permit: Option<SemaphorePermit<'a>>,
    ) -> Self {
        Self {
            part_start: start,
            start,
            end,
            deadline,
            response: None,
            _permit: permit,
        }
    }

    pub(super) fn restart(&mut self, start: u64, end: u64, deadline: Instant) {
        self.response = None;
        self.start = start;
        self.end = end;
        self.deadline = deadline;
    }

    async fn next_chunk(
        &mut self,
        client: &Client,
        url: &str,
        probe: &RangeProbe,
    ) -> Result<Option<Bytes>, ReadError> {
        if self.response.is_none() {
            let mut request = client
                .get(url)
                .header(header::ACCEPT_ENCODING, "identity")
                .header(
                    header::RANGE,
                    format!("bytes={}-{}", self.start, self.end - 1),
                );
            if let Some(etag) = &probe.etag {
                request = request.header(header::IF_RANGE, etag.clone());
            }
            let response = send_before_first_byte_deadline(request, Some(self.deadline))
                .await
                .map_err(|error| match error.as_str() {
                    FIRST_BYTE_TIMEOUT_ERROR => ReadError::TimedOut,
                    preferred_ip::UNMATCHED_PEER => ReadError::Rejected(error),
                    _ => ReadError::Interrupted(error),
                })?;
            match response.status() {
                StatusCode::PARTIAL_CONTENT
                | StatusCode::OK
                | StatusCode::RANGE_NOT_SATISFIABLE => {}
                StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => {
                    return Err(ReadError::TimedOut);
                }
                status => return Err(ReadError::Rejected(http_status(status))),
            }
            validate_partial(
                &response,
                self.start,
                self.end,
                probe.total,
                probe.etag.as_ref(),
            )
            .map_err(ReadError::Invalid)?;
            if let Some((version, etag)) = probe.cache_version.as_ref().zip(probe.etag.as_ref())
                && checkpoint::version(response.url(), probe.total, etag.as_bytes()) != *version
            {
                return Err(ReadError::Invalid("download.badRangeResponse".into()));
            }
            self.response = Some(response);
        }
        let response = self.response.as_mut().unwrap();
        loop {
            let chunk = tokio::time::timeout_at(self.deadline, response.chunk())
                .await
                .map_err(|_| ReadError::TimedOut)?
                .map_err(|error| {
                    if error.is_timeout() {
                        ReadError::TimedOut
                    } else {
                        ReadError::Interrupted(error.without_url().to_string())
                    }
                })?;
            if !chunk.as_ref().is_some_and(|chunk| chunk.is_empty()) {
                return Ok(chunk);
            }
        }
    }
}

pub(super) async fn next_range_chunk<'a>(
    mut request: RangeRequest<'a>,
    mut stop: oneshot::Receiver<()>,
    client: &Client,
    url: &str,
    probe: &RangeProbe,
) -> Option<(
    RangeRequest<'a>,
    oneshot::Receiver<()>,
    Result<Option<Bytes>, ReadError>,
)> {
    let result = tokio::select! {
        biased;
        _ = &mut stop => return None,
        result = request.next_chunk(client, url, probe) => result,
    };
    Some((request, stop, result))
}
