use super::paths::{INVALID, io_error, validate_absolute, validate_relative};
use super::types::{Fingerprint, Journal};
use super::{check, diagnostics};
use crate::file_check;
use std::{
    fs,
    fs::{File, OpenOptions},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub(super) fn sync_parent(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        File::open(parent)
            .and_then(|file| file.sync_all())
            .map_err(|error| super::paths::io_at(parent, "sync_parent", error))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn remove_empty_directory(path: &Path) -> Result<(), String> {
    remove_empty_directory_with(path, || fs::remove_dir(path))
}

// A just-unlinked child can remain visible until its last handle closes.
// Only retry the empty-directory operation on the same validated directory.
// Never repeat the walk or remove files that appeared after the inventory.
pub(super) fn remove_empty_directory_with(
    path: &Path,
    mut remove: impl FnMut() -> io::Result<()>,
) -> Result<(), String> {
    use crate::file_metadata::FileIdentity;
    use std::time::Duration;

    let io_error = |error| super::paths::io_at(path, "private_cleanup_rmdir", error);
    let identity = FileIdentity::capture_directory(path).ok().flatten();
    let mut result = remove();
    for delay in [1, 4, 16, 32] {
        if identity.is_none()
            || !matches!(&result, Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(delay));
        validate_absolute(path)?;
        if FileIdentity::capture_directory(path).map_err(io_error)? != identity {
            return Err(super::paths::UNSAFE.into());
        }
        result = remove();
    }
    result.map_err(io_error)
}

pub(crate) fn rename(source: &Path, target: &Path, replace: bool) -> Result<(), String> {
    rename_checked(source, target, replace, check::WRITE)
}

pub(super) fn publish_new_data_tree(source: &Path, target: &Path) -> Result<(), String> {
    rename_private(source, target, false)
}

// Both operations publish manager-owned siblings. Live moves and rollback keep
// their original, immediate failure behavior.
fn rename_private(source: &Path, target: &Path, replace: bool) -> Result<(), String> {
    rename_inner(source, target, replace, check::WRITE, true).map_err(|failure| match failure {
        RenameFailure::Unchanged(error) | RenameFailure::Sync(error) => error,
    })
}

pub(super) fn rename_checked(
    source: &Path,
    target: &Path,
    replace: bool,
    stage: &str,
) -> Result<(), String> {
    rename_durable(source, target, replace, stage).map_err(|failure| match failure {
        RenameFailure::Unchanged(error) | RenameFailure::Sync(error) => error,
    })
}

pub(super) enum RenameFailure {
    Unchanged(String),
    Sync(String),
}

pub(super) fn rename_durable(
    source: &Path,
    target: &Path,
    replace: bool,
    stage: &str,
) -> Result<(), RenameFailure> {
    rename_inner(source, target, replace, stage, false)
}

fn rename_inner(
    source: &Path,
    target: &Path,
    replace: bool,
    stage: &str,
    retry_private: bool,
) -> Result<(), RenameFailure> {
    for path in [source, target] {
        validate_absolute(path)
            .map_err(|error| RenameFailure::Unchanged(check::context(stage, path, &error)))?;
    }
    let write_error = |error: std::io::Error| {
        log::warn!(
            target: diagnostics::TARGET,
            "整链事务改名失败：{}步骤={stage}，源={:?}，目标={:?}，允许替换={replace}，OS码={:?}，分类={:?}",
            diagnostics::Location, diagnostics::path(source), diagnostics::path(target), error.raw_os_error(), error.kind()
        );
        RenameFailure::Unchanged(file_check::report_io(
            stage,
            target,
            error,
            file_check::WRITE,
        ))
    };
    #[cfg(windows)]
    {
        use winapi::shared::winerror::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
        use winapi::um::winbase::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW};
        let source_wide = super::paths::windows_path(source);
        let target_wide = super::paths::windows_path(target);
        let flags = MOVEFILE_WRITE_THROUGH
            | if replace {
                MOVEFILE_REPLACE_EXISTING
            } else {
                0
            };
        let move_file = || {
            if unsafe { MoveFileExW(source_wide.as_ptr(), target_wide.as_ptr(), flags) } == 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        };
        let identities = || private_rename_identities(source, target, replace);
        let owned = retry_private.then(identities).flatten();
        let delays = [40, 80, 160, 320, 640];
        let mut retries = delays.into_iter();
        loop {
            let Err(error) = move_file() else { break };
            if owned.is_none()
                || !matches!(
                    error.raw_os_error().map(|code| code as u32),
                    Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
                )
            {
                return Err(write_error(error));
            }
            let Some(delay) = retries.next() else {
                return Err(write_error(error));
            };
            std::thread::sleep(std::time::Duration::from_millis(delay));
            if identities() != owned {
                return Err(write_error(error));
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = retry_private;
        if replace {
            fs::rename(source, target).map_err(write_error)?;
        } else {
            rename_exclusive(source, target).map_err(write_error)?;
        }
    }
    let sync = |path| {
        sync_parent(path).map_err(|error| {
            log::warn!(
                target: diagnostics::TARGET,
                "整链事务已改名但未能确认刷盘：{}步骤={stage}，源={:?}，目标={:?}，失败位置={:?}",
                diagnostics::Location, diagnostics::path(source), diagnostics::path(target), diagnostics::path(path)
            );
            RenameFailure::Sync(check::context(stage, path, &error))
        })
    };
    sync(source)?;
    if source.parent() != target.parent() {
        sync(target)?;
    }
    Ok(())
}

#[cfg(windows)]
fn private_rename_identities(
    source: &Path,
    target: &Path,
    replace: bool,
) -> Option<(
    crate::file_metadata::FileIdentity,
    crate::file_metadata::FileIdentity,
    Option<crate::file_metadata::FileIdentity>,
)> {
    use crate::file_metadata::FileIdentity;
    let parent = source.parent()?;
    if target.parent()? != parent
        || validate_absolute(source).is_err()
        || validate_absolute(target).is_err()
    {
        return None;
    }
    let parent = FileIdentity::capture_directory(parent).ok()??;
    let source = if replace {
        FileIdentity::capture(source).ok()??
    } else {
        FileIdentity::capture_directory(source).ok()??
    };
    let target = FileIdentity::capture(target).ok()?;
    if !replace && target.is_some() {
        return None;
    }
    Some((parent, source, target))
}

#[cfg(target_os = "macos")]
fn rename_exclusive(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, io, os::unix::ffi::OsStrExt};
    let source = CString::new(source.as_os_str().as_bytes())?;
    let target = CString::new(target.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn rename_exclusive(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

pub(super) const JOURNAL_FILE: &str = "journal.json";
pub(super) const MAX_JOURNAL_BYTES: u64 = 32 * 1024 * 1024;

pub(super) fn write_journal(directory: &Path, journal: &Journal) -> Result<(), String> {
    write_json(directory, JOURNAL_FILE, journal)
}

pub(super) fn write_json(
    directory: &Path,
    name: &str,
    value: &impl serde::Serialize,
) -> Result<(), String> {
    let target = directory.join(name);
    validate_absolute(&target)?;
    let temporary = directory.join(format!("{name}-{}.tmp", Uuid::new_v4()));
    let bytes = serde_json::to_vec(value).map_err(io_error)?;
    let write_error = |error| diagnostic_io(check::WRITE, &temporary, error, file_check::WRITE);
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(write_error)?;
    output.write_all(&bytes).map_err(write_error)?;
    output.sync_all().map_err(write_error)?;
    drop(output);
    rename_private(&temporary, &target, true)
}

pub(super) fn read_journal(directory: &Path) -> Result<Journal, String> {
    let path = directory.join(JOURNAL_FILE);
    parse_journal(
        &path,
        &read_record(&path, MAX_JOURNAL_BYTES)?.ok_or(INVALID)?,
    )
}

pub(super) fn read_record(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let io = |error| super::paths::io_at(path, "read_transaction_record", error);
    validate_absolute(path)?;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io(error)),
    };
    if super::paths::is_link(&metadata) || !metadata.is_file() || metadata.len() > limit {
        log::warn!(
            target: diagnostics::TARGET,
            "整链事务记录类型或大小不符合要求：{}路径={:?}，是普通文件={}，大小={}，上限={limit}",
            diagnostics::Location, diagnostics::path(path), metadata.is_file(), metadata.len(),
        );
        return Err(INVALID.into());
    }
    let file = File::open(path).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() || !super::paths::has_single_link(&file) {
        return Err(INVALID.into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > limit {
        return Err(INVALID.into());
    }
    Ok(Some(bytes))
}

pub(super) fn parse_journal(path: &Path, bytes: &[u8]) -> Result<Journal, String> {
    serde_json::from_slice(bytes).map_err(|error| {
        log::warn!(
            target: diagnostics::TARGET,
            "整链事务记录解析失败：{}路径={:?}，类型={:?}，行={}，列={}",
            diagnostics::Location, diagnostics::path(path), error.classify(), error.line(), error.column(),
        );
        INVALID.into()
    })
}

pub(super) fn private_path(
    directory: &Path,
    relative: &str,
    stage: &str,
) -> Result<PathBuf, String> {
    let path = directory.join(relative);
    validate_relative(relative)
        .and_then(|()| validate_absolute(&path))
        .map_err(|error| check::context(stage, &path, &error))?;
    Ok(path)
}

pub(crate) fn copy_verified(
    source: &Path,
    target: &Path,
    expected: &Fingerprint,
    source_stage: &str,
    write_stage: &str,
    created: impl FnOnce(&File) -> Result<(), String>,
) -> Result<Fingerprint, String> {
    let result = (|| {
        check::expect(source, source_stage, expected)?;
        copy_new_file(
            source,
            target,
            source_stage,
            write_stage,
            created,
            &mut None,
        )?;
        let target_stage = if write_stage == check::WRITE_BACKUP {
            check::BACKUP
        } else {
            check::STAGED
        };
        let actual = check::capture(target, target_stage)?;
        check::compare(target, target_stage, &actual, expected)?;
        check::expect(source, source_stage, expected)?;
        Ok(actual)
    })();
    result.inspect_err(|error: &String| {
        log::warn!(
            target: diagnostics::TARGET,
            "整链事务复制失败：{}源={:?}，目标={:?}，源步骤={source_stage}，写步骤={write_stage}，期望={}，错误={:?}",
            diagnostics::Location, diagnostics::path(source), diagnostics::path(target),
            diagnostics::Stamp(expected), crate::locale_tag::diagnostic_tag(error)
        );
    })
}

struct CountedWriter<'a> {
    output: &'a mut File,
    report: &'a mut dyn FnMut(u64),
}

impl Write for CountedWriter<'_> {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let written = self.output.write(buffer)?;
        (self.report)(written as u64);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}

pub(super) fn copy_new_file(
    source: &Path,
    target: &Path,
    source_stage: &str,
    write_stage: &str,
    created: impl FnOnce(&File) -> Result<(), String>,
    bytes: &mut Option<&mut dyn FnMut(u64)>,
) -> Result<(), String> {
    let _time = diagnostics::slow_phase("copy_and_sync_file");
    validate_absolute(target).map_err(|error| check::context(write_stage, target, &error))?;
    let write_error = |error| diagnostic_io(write_stage, target, error, file_check::WRITE);
    let mut input = File::open(source)
        .map_err(|error| diagnostic_io(source_stage, source, error, file_check::READ))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(write_error)?;
    created(&output)?;
    let copied = if let Some(report) = bytes {
        std::io::copy(
            &mut BufReader::with_capacity(64 * 1024, input),
            &mut CountedWriter {
                output: &mut output,
                report: *report,
            },
        )
    } else {
        std::io::copy(&mut input, &mut output)
    };
    copied.map_err(|error| diagnostic_io(write_stage, target, error, file_check::COPY))?;
    output.sync_all().map_err(write_error)?;
    drop(output);
    sync_parent(target).map_err(|error| check::context(write_stage, target, &error))
}

pub(super) fn diagnostic_io(
    stage: &str,
    path: &Path,
    error: std::io::Error,
    fallback: &'static str,
) -> String {
    super::paths::log_io(path, stage, &error);
    file_check::report_io(stage, path, error, fallback)
}

pub(super) fn remove_file_checked(
    path: &Path,
    expected: &Fingerprint,
    require_single_link: bool,
) -> Result<(), String> {
    check::expect(path, check::TARGET, expected)?;
    if expected == &Fingerprint::Missing {
        return Ok(());
    }
    if require_single_link {
        super::paths::guard_single_link(path)?;
    }
    let permissions = fs::metadata(path)
        .map_err(|error| diagnostic_io(check::TARGET, path, error, file_check::READ))?
        .permissions();
    remove_file_with_permissions(path, permissions)
}

pub(super) fn remove_file_with_permissions(
    path: &Path,
    mut permissions: fs::Permissions,
) -> Result<(), String> {
    if permissions.readonly() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o200);
        }
        #[cfg(not(unix))]
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions)
            .map_err(|error| diagnostic_io(check::WRITE, path, error, file_check::WRITE))?;
    }
    fs::remove_file(path)
        .map_err(|error| diagnostic_io(check::WRITE, path, error, file_check::WRITE))?;
    sync_parent(path).map_err(|error| check::writing(path, &error))
}
