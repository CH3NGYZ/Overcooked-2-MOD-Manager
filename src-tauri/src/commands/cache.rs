use crate::app_state::AppState;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::TryLockError;
use tauri::State;

#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct CacheUsage {
    pub bytes: u64,
    pub clearable: bool,
}

#[tauri::command]
pub async fn get_cache_usage(state: State<'_, AppState>) -> Result<CacheUsage, String> {
    let cache = state.config.cache_dir();
    tauri::async_runtime::spawn_blocking(move || cache_usage(&cache))
        .await
        .map_err(|_| worker_failed("cache.readFailed"))?
}

#[tauri::command]
pub async fn clear_cache(state: State<'_, AppState>) -> Result<CacheUsage, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || clear_cache_in(&state))
        .await
        .map_err(|_| worker_failed("cache.clearFailed"))?
}

fn clear_cache_in(state: &AppState) -> Result<CacheUsage, String> {
    let _operation = state.operation.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => "cache.busy",
        TryLockError::Poisoned(_) => "lock.poisoned",
    })?;
    state.app_updates.ensure_current()?;
    let _session =
        crate::mod_changes::session::SessionLease::try_idle(state)?.ok_or("cache.busy")?;
    crate::mod_changes::guard::check_unscoped_write(state)?;
    let cache = state.config.cache_dir();
    clear_resettable_cache(&cache)?;
    cache_usage(&cache)
}

fn cache_usage(cache: &Path) -> Result<CacheUsage, String> {
    walk_cache(cache, CacheWalk::Measure)
}

pub(super) fn clear_resettable_cache(cache: &Path) -> Result<(), String> {
    walk_cache(cache, CacheWalk::Clear).map(|_| ())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CacheWalk {
    Measure,
    MeasureReserved,
    Clear,
}

fn walk_cache(cache: &Path, mode: CacheWalk) -> Result<CacheUsage, String> {
    let failure = if mode == CacheWalk::Clear {
        "cache.clearFailed"
    } else {
        "cache.readFailed"
    };
    let mut usage = CacheUsage::default();
    let Some(metadata) =
        allow_missing(fs::symlink_metadata(cache)).map_err(|error| io_failed(failure, error))?
    else {
        return Ok(usage);
    };
    if !metadata.is_dir() || is_alias(&metadata) {
        log::warn!("[cache] 拒绝访问不安全的缓存根目录");
        return Err("cache.unsafePath".into());
    }
    walk_directory(cache, mode, true, &mut usage).map_err(|error| io_failed(failure, error))?;
    Ok(usage)
}

// True only when this directory has no children that must be left in place.
fn walk_directory(
    directory: &Path,
    mode: CacheWalk,
    is_root: bool,
    usage: &mut CacheUsage,
) -> io::Result<bool> {
    let Some(entries) = allow_missing(fs::read_dir(directory))? else {
        return Ok(mode != CacheWalk::MeasureReserved);
    };
    let mut removable = mode != CacheWalk::MeasureReserved;
    for entry in entries {
        let Some(entry) = allow_missing(entry)? else {
            continue;
        };
        let mode = if is_root
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case("level-compression"))
        {
            // The converter creates work before taking operation; some files are the only recovery copy.
            if mode == CacheWalk::Clear {
                continue;
            }
            CacheWalk::MeasureReserved
        } else {
            mode
        };
        let path = entry.path();
        let Some(metadata) = allow_missing(fs::symlink_metadata(&path))? else {
            continue;
        };
        if is_alias(&metadata) {
            removable = false;
            continue;
        }
        let can_remove = if metadata.is_dir() {
            walk_directory(&path, mode, false, usage)?
        } else if metadata.is_file() {
            if mode != CacheWalk::Clear {
                usage.bytes = usage.bytes.saturating_add(metadata.len());
            }
            mode != CacheWalk::MeasureReserved
        } else {
            false
        };
        removable &= can_remove;
        if can_remove {
            if mode == CacheWalk::Clear {
                let removed = if metadata.is_dir() {
                    fs::remove_dir(&path)
                } else {
                    fs::remove_file(&path)
                };
                allow_missing(removed)?;
            } else {
                usage.clearable = true;
            }
        }
    }
    Ok(removable)
}

fn is_alias(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

// Other cache users can legitimately expire or replace entries during traversal.
fn allow_missing<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn io_failed(key: &str, error: io::Error) -> String {
    log::warn!(
        "[cache] {key}：kind={:?}，os_code={:?}",
        error.kind(),
        error.raw_os_error(),
    );
    key.into()
}

fn worker_failed(key: &str) -> String {
    log::warn!("[cache] {key}：后台任务没有完成");
    key.into()
}

#[cfg(test)]
mod tests;
