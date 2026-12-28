use super::{LogKind, with_history};
use chrono::{DateTime, Utc};
use oc2_native::protocol::{CATALOG_DETAIL_TRACE, CatalogDetailTrace, Request};
use serde::Deserialize;
use std::backtrace::Backtrace;
use std::fmt::Write as _;
use std::io;
use std::panic::PanicHookInfo;
use std::path::Path;
use std::process::{Child, ExitStatus};

/// Owned by one host-side pipe reader, never shared between renderer launches.
#[derive(Default)]
pub(crate) struct RendererCrash {
    latest: Option<(DateTime<Utc>, CatalogDetailTrace)>,
}

impl RendererCrash {
    pub(crate) fn observe(&mut self, request: &Request) -> bool {
        if request.id != 0 || request.command != CATALOG_DETAIL_TRACE {
            return false;
        }
        if let Ok(detail) = CatalogDetailTrace::deserialize(&request.args) {
            let received = Utc::now();
            self.latest = Some((received, detail));
            log::debug!(
                "[renderer-detail] received_at={received} kind={:?} stage={:?}",
                detail.kind,
                detail.stage
            );
        }
        true
    }

    pub(crate) fn wait(&self, child: &mut Child) -> io::Result<ExitStatus> {
        self.wait_with(child, |report| {
            with_history(|history| history.append(LogKind::Crash, report.as_bytes()))
        })
    }

    fn wait_with(
        &self,
        child: &mut Child,
        write_report: impl FnOnce(&str) -> io::Result<()>,
    ) -> io::Result<ExitStatus> {
        let pid = child.id();
        let status = child.wait()?;
        if !status.success()
            && let Err(error) = write_report(&self.exit_report(pid, status))
        {
            // A logging failure must never suppress the caller's fallback.
            log::warn!("Could not write GPUI crash log: {:?}", error.kind());
        }
        Ok(status)
    }

    fn exit_report(&self, pid: u32, status: ExitStatus) -> String {
        let mut report = format!(
            "[{}][abnormal_exit] role=gpui-renderer pid={pid} host_pid={} version={}",
            Utc::now().to_rfc3339(),
            std::process::id(),
            env!("CARGO_PKG_VERSION"),
        );
        if let Some(code) = status.code() {
            let _ = write!(report, " exit_code={code} exit_hex=0x{:08X}", code as u32);
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                if let Some(signal) = status.signal() {
                    let _ = write!(report, " signal={signal}");
                }
            }
        }
        if let Some((received, detail)) = &self.latest {
            let _ = writeln!(
                report,
                "\nlast_received_detail: kind={:?} stage={:?} received_at={}",
                detail.kind,
                detail.stage,
                received.to_rfc3339()
            );
        } else {
            report.push_str("\nlast_received_detail: none\n");
        }
        report
    }
}

pub(super) fn host_panic_report(panic: &PanicHookInfo<'_>) -> String {
    let mut report = format!(
        "[{}][panic] role=host pid={} version={}",
        Utc::now().to_rfc3339(),
        std::process::id(),
        env!("CARGO_PKG_VERSION"),
    );
    if let Some(location) = panic.location()
        && let Some(file) = Path::new(location.file()).file_name()
    {
        let _ = write!(
            report,
            " source={}:{}:{}",
            file.to_string_lossy(),
            location.line(),
            location.column()
        );
    }
    // Do not persist the panic payload or source paths. Keep a bounded number
    // of function frames; some release frames can be unsymbolized.
    report.push_str("\nbacktrace (symbols only):\n");
    let stack = Backtrace::force_capture().to_string();
    for line in stack
        .lines()
        .filter(|line| {
            line.trim_start().split_once(':').is_some_and(|(index, _)| {
                !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())
            })
        })
        .take(32)
    {
        report.push_str(&line[..line.floor_char_boundary(512)]);
        report.push('\n');
    }
    report
}

#[cfg(test)]
mod tests;
