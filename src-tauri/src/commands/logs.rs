use crate::file_check::log_path;
use crate::models::{LogFileEntry, RustLog};
use crate::repository_sources::mask_owned_proxy_hosts;
use chrono::Utc;
use history::{History, MAX_RUST_BYTES};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use tauri_plugin_log::{Target, TargetKind, fern};

mod audit;
mod files;
mod history;

pub(crate) use audit::{trace_ipc, trace_native_drop};

static HISTORY: OnceLock<Mutex<History>> = OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogKind {
    Rust,
    Frontend,
    Crash,
}

impl LogKind {
    const ALL: [Self; 3] = [Self::Rust, Self::Frontend, Self::Crash];

    fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Frontend => "frontend",
            Self::Crash => "crash",
        }
    }

    fn parse(value: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == value)
            .ok_or_else(|| "log.unknownKind".into())
    }
}

fn unavailable() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "Unknown or replaced log file")
}

fn file_error(error: io::Error) -> String {
    if error.kind() == io::ErrorKind::NotFound {
        "log.fileUnavailable".into()
    } else {
        // The caller must no longer be holding HISTORY before logging again.
        log::warn!("Log operation failed: {error}");
        "log.fileOperationFailed".into()
    }
}

pub(crate) fn start(directory: &Path, data_root: &Path) -> io::Result<Target> {
    let header = format!(
        "[{}][会话] id={}，version={}，pid={}，platform={}/{}，os={:?}，build={:?}，elevated={}，distribution={:?}，exe={:?}，data_root={:?}，logs={:?}\n",
        Utc::now().to_rfc3339(),
        uuid::Uuid::new_v4(),
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        sysinfo::System::os_version(),
        sysinfo::System::kernel_version(),
        crate::is_elevated(),
        crate::app_update::distribution::current(),
        std::env::current_exe().ok().as_deref().map(log_path),
        log_path(data_root),
        log_path(directory),
    );
    let history = History::start(directory, MAX_RUST_BYTES, &header)?;
    HISTORY
        .set(Mutex::new(history))
        .map_err(|_| io::Error::other("Log history already initialized"))?;
    // Keep the plugin's formatting, stdout and filters. Its built-in rotator
    // recycles the active path, whereas a selected history entry must keep its identity.
    let writer = fern::Output::call(|record| {
        let line = format!("{}\n", record.args());
        let line = mask_owned_proxy_hosts(&line);
        if let Err(error) = with_history(|history| history.append(LogKind::Rust, line.as_bytes())) {
            eprintln!("Could not write Rust log: {error}");
        }
    });
    Ok(Target::new(TargetKind::Dispatch(
        fern::Dispatch::new().chain(writer),
    )))
}

fn with_history<T>(action: impl FnOnce(&mut History) -> io::Result<T>) -> io::Result<T> {
    let mut history = HISTORY
        .get()
        .ok_or_else(unavailable)?
        .lock()
        .map_err(|_| io::Error::other("Log history lock poisoned"))?;
    action(&mut history)
}

async fn log_operation<T: Send + 'static>(
    kind: String,
    action: impl FnOnce(&mut History, LogKind) -> io::Result<T> + Send + 'static,
) -> Result<T, String> {
    let kind = LogKind::parse(&kind)?;
    tauri::async_runtime::spawn_blocking(move || {
        with_history(|history| action(history, kind)).map_err(file_error)
    })
    .await
    .map_err(|_| "log.fileOperationFailed".to_owned())?
}

#[tauri::command]
pub async fn list_log_files(kind: String) -> Result<Vec<LogFileEntry>, String> {
    log_operation(kind, History::list).await
}

#[tauri::command]
pub async fn read_log(kind: String, id: String) -> Result<RustLog, String> {
    log_operation(kind, move |history, kind| history.read(kind, &id)).await
}

#[tauri::command]
pub async fn clear_log(kind: String, id: String) -> Result<RustLog, String> {
    let log = log_operation(kind, move |history, kind| history.clear(kind, &id)).await?;
    // Read the truncated file under the writer lock before writing this audit line.
    log::info!("清空日志：文件={}", log.path);
    Ok(log)
}

#[tauri::command]
pub async fn copy_log_file(kind: String, id: String) -> Result<(), String> {
    let kind = LogKind::parse(&kind)?;
    tauri::async_runtime::spawn_blocking(move || {
        let path = with_history(|history| history.selected_path(kind, &id)).map_err(file_error)?;
        copy_to_clipboard(&path).map_err(file_error)
    })
    .await
    .map_err(|_| "log.fileOperationFailed".to_owned())?
}

fn copy_to_clipboard(path: &Path) -> io::Result<()> {
    // Native clipboard libraries may themselves log when the clipboard is busy.
    let mut clipboard = arboard::Clipboard::new().map_err(io::Error::other)?;
    clipboard.set().file_list(&[path]).map_err(io::Error::other)
}

#[tauri::command]
pub async fn write_frontend_log(level: String, message: String) -> Result<(), String> {
    log::trace!("写入前端日志：等级={}，长度={}", level, message.len());
    const MAX_FRONTEND_LOG_BYTES: usize = 64 * 1024;
    let message = if message.len() > MAX_FRONTEND_LOG_BYTES {
        crate::locale_tag::with_params(
            "log.frontendTruncated",
            &[(
                "text",
                &&message[..message.floor_char_boundary(MAX_FRONTEND_LOG_BYTES)].to_string(),
            )],
        )
    } else {
        message
    };
    let line = format!(
        "[{}][{}] {message}\n",
        Utc::now().format("%Y-%m-%d %H:%M:%S UTC"),
        level.to_ascii_lowercase()
    );
    log_operation("frontend".into(), move |history, kind| {
        history.append(kind, mask_owned_proxy_hosts(&line).as_bytes())
    })
    .await
}

#[tauri::command]
pub fn record_ipc_failure(command: String, elapsed_ms: u32, rejected: bool, tag: Option<String>) {
    let Some(command) = audit::command_name(&command) else {
        return;
    };
    let tag = tag
        .as_deref()
        .filter(|tag| crate::locale_tag::is_bare_tag(tag))
        .unwrap_or("unclassified");
    let status = if rejected {
        "rejected"
    } else {
        "returned_not_ok"
    };
    log::warn!(
        "[ipc] 命令未成功：command={command}，status={status}，tag={tag}，elapsed_ms={elapsed_ms}（界面回执）"
    );
}

#[tauri::command]
pub fn record_file_drop(
    result: audit::FileDropResult,
    update_stage: audit::UpdateStage,
    file_type: audit::DropFileType,
    count: u32,
) {
    let level = if matches!(result, audit::FileDropResult::Dispatched) {
        log::Level::Debug
    } else {
        log::Level::Warn
    };
    log::log!(
        level,
        "[drop] 文件拖放：result={result:?}，update_stage={update_stage:?}，type={file_type:?}，count={count}"
    );
}

pub(crate) fn install_panic_logger() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        previous(panic);
        let line = format!(
            "[{}][panic] {panic}\n",
            Utc::now().format("%Y-%m-%d %H:%M:%S UTC")
        );
        let line = mask_owned_proxy_hosts(&line);
        // A panic could be unwinding the thread currently holding HISTORY.
        if let Some(mut history) = HISTORY.get().and_then(|history| history.try_lock().ok())
            && history.append(LogKind::Crash, line.as_bytes()).is_ok()
        {
            return;
        }
        let fallback = std::env::temp_dir().join("oc2-modmanager-crash.log");
        if let Err(error) = append_fallback(&fallback, line.as_bytes()) {
            eprintln!("panic 日志写入失败：{}（{error}）", fallback.display());
        }
    }));
}

fn append_fallback(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match OpenOptions::new().create_new(true).append(true).open(path) {
        Ok(mut file) => file.write_all(bytes),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let mut options = OpenOptions::new();
            options.append(true);
            files::open_plain_file(path, options)?.write_all(bytes)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod log_tests;
