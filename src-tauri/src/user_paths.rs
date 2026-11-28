use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

mod location;
pub(crate) use location::{bootstrap_dir, location_file, read_location_at, write_location_at};
#[cfg(windows)]
mod windows_documents;
#[cfg(windows)]
pub(crate) use windows_documents::{
    Problem as DirectoryProblem, resolve_root as windows_data_root,
};

/// 数据目录名。
const DATA_DIRECTORY: &str = "OC2ModManager";

/// 数据根定位失败时返回的 tag（`config` 域：配置目录不可用）。
const ROOT_UNAVAILABLE: &str = "config.directoryUnavailable";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DataRoot {
    pub(crate) path: PathBuf,
    pub(crate) custom: bool,
    pub(crate) documents_alias: Option<PathBuf>,
}

#[derive(Debug)]
pub(crate) enum DataRootError {
    Location(String),
    #[cfg(windows)]
    Directory {
        requested: PathBuf,
        custom: bool,
        problem: DirectoryProblem,
    },
}

impl From<DataRootError> for String {
    fn from(error: DataRootError) -> Self {
        match error {
            DataRootError::Location(error) => error,
            #[cfg(windows)]
            DataRootError::Directory { .. } => ROOT_UNAVAILABLE.into(),
        }
    }
}

static SESSION_ROOT: OnceLock<DataRoot> = OnceLock::new();

/// 管理器自身可执行文件所在目录。
///
/// 只用于定位旧版本（1.3.x 及更早）留在安装目录里的数据，**不再作为数据根**。
/// 历史上把数据根写成 `install_dir()/OC2ModManager` 在 macOS 上是致命的：
/// `.app` 里的可执行文件恰好也叫 `OC2ModManager`（没有 `.exe` 扩展名），
/// 于是「数据根」等于可执行文件本身，`create_dir_all` 只会得到
/// `Not a directory`，Tauri 把这个错误变成启动期 panic，用户连日志都没有。
pub(crate) fn install_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|_| "migrate.exeDirectoryUnknown")?;
    exe.parent()
        .filter(|parent| parent.is_absolute())
        .map(Path::to_path_buf)
        .ok_or_else(|| "migrate.exeDirectoryUnknown".into())
}

/// 数据根所在父目录。
///
/// Windows 取系统「文档」已知文件夹，macOS 取 `~/Library/Application Support`。
/// 两者都走系统 API 而不是拼 `%USERPROFILE%\Documents`：Windows 的文档可能被
/// 重定向到 OneDrive 或别的盘符，硬拼路径会写到一个用户根本找不到的地方。
#[cfg(windows)]
fn data_parent() -> Result<PathBuf, String> {
    windows_documents::default_documents()
}

#[cfg(target_os = "macos")]
fn data_parent() -> Result<PathBuf, String> {
    dirs::data_dir().ok_or_else(|| ROOT_UNAVAILABLE.to_string())
}

/// 数据根：`<文档|Application Support>/OC2ModManager`。
///
/// 数据与程序彻底分开：
///   · 管理器更新（macOS 是整包替换 `.app`）不会带走配置、清单、备份；
///   · 卸载程序不会顺手删掉用户的回收站与备份；
///   · 便携版、安装版、调试版共用同一份数据，不再各存一套。
pub(crate) fn default_root() -> Result<PathBuf, String> {
    let root = data_parent()?.join(DATA_DIRECTORY);
    // 数据根必须是一个目录路径，不能恰好等于可执行文件：一旦重合，
    // 之后每次文件操作都只会返回 `Not a directory` / `File exists`，
    // 而且 panic 日志也写不进去 —— 正是 macOS 那次崩溃的现场。
    if let Ok(executable) = std::env::current_exe() {
        if root == executable {
            return Err(ROOT_UNAVAILABLE.to_string());
        }
    }
    Ok(root)
}

/// 启动恢复结束前读取固定定位文件；正常会话固定使用初始化时的同一数据根。
pub(crate) fn root() -> Result<PathBuf, String> {
    if let Some(root) = SESSION_ROOT.get() {
        return Ok(root.path.clone());
    }
    Ok(locate_root(&location_file()?)?.path)
}

pub(crate) fn locate_root(file: &Path) -> Result<DataRoot, DataRootError> {
    locate_root_with_default(file, default_root)
}

pub(crate) fn locate_root_with_default(
    file: &Path,
    default: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<DataRoot, DataRootError> {
    #[cfg(windows)]
    let configured = location::read_location_path(file).map_err(DataRootError::Location)?;
    #[cfg(not(windows))]
    let configured = location::read_location(file).map_err(DataRootError::Location)?;
    let custom = configured.is_some();
    let requested = configured
        .map_or_else(default, Ok)
        .map_err(DataRootError::Location)?;
    #[cfg(windows)]
    let (path, documents_alias) = {
        let (path, redirected) =
            windows_data_root(&requested, !custom, true).map_err(|problem| {
                DataRootError::Directory {
                    requested: requested.clone(),
                    custom,
                    problem,
                }
            })?;
        (path, redirected.then_some(requested))
    };
    #[cfg(not(windows))]
    let (path, documents_alias) = (requested, None);
    Ok(DataRoot {
        path,
        custom,
        documents_alias,
    })
}

pub(crate) fn accessible_default_root() -> Result<PathBuf, String> {
    let root = default_root()?;
    #[cfg(windows)]
    let root = windows_data_root(&root, true, true)
        .map_err(|_| ROOT_UNAVAILABLE.to_string())?
        .0;
    Ok(root)
}

/// 必须由启动恢复完成后的 initialize 调用，避免配置与日志在同一会话切根。
pub(crate) fn freeze_root(root: DataRoot) -> Result<(), String> {
    location::validate_root_shape(&root.path)?;
    match SESSION_ROOT.set(root) {
        Ok(()) => Ok(()),
        Err(candidate) if SESSION_ROOT.get() == Some(&candidate) => Ok(()),
        Err(_) => Err(ROOT_UNAVAILABLE.into()),
    }
}

pub(crate) fn data_directory_alias() -> Option<(&'static Path, &'static Path)> {
    let root = SESSION_ROOT.get()?;
    Some((root.documents_alias.as_deref()?, root.path.as_path()))
}

pub(crate) fn logs_dir() -> Result<PathBuf, String> {
    Ok(root()?.join("logs"))
}

pub(crate) fn backups_dir() -> Result<PathBuf, String> {
    Ok(root()?.join("backups"))
}

pub(crate) fn updates_dir() -> Result<PathBuf, String> {
    Ok(root()?.join("cache/updates"))
}

/// 旧版本数据根：安装目录下的 `OC2ModManager/`。
fn legacy_root() -> Result<PathBuf, String> {
    Ok(install_dir()?.join(DATA_DIRECTORY))
}

/// 旧数据迁移的结果。
///
/// 迁移发生在日志插件初始化之前（要先搬走旧目录，再在新数据根里建日志目录），
/// 所以这里只返回结果，由调用方在日志可用后补记。
pub(crate) enum LegacyMigration {
    /// 没有旧数据，或新位置早就在用。
    None,
    /// 已搬到新位置。
    Moved { legacy: PathBuf, target: PathBuf },
    /// 搬迁中途失败：程序仍用新位置启动，旧目录原样保留。
    Failed {
        legacy: PathBuf,
        target: PathBuf,
        error: std::io::Error,
    },
}

/// 把旧版本留在安装目录里的数据搬到新数据根，启动时调用一次。
///
/// 迁移失败不能让管理器起不来：最坏情况是用户重新配置一遍，而不是打不开程序。
pub(crate) fn migrate_legacy_root() -> LegacyMigration {
    let (Ok(legacy), Ok(target)) = (legacy_root(), root()) else {
        return LegacyMigration::None;
    };
    match migrate_between(&legacy, &target) {
        Ok(false) => LegacyMigration::None,
        Ok(true) => LegacyMigration::Moved { legacy, target },
        Err(error) => LegacyMigration::Failed {
            legacy,
            target,
            error,
        },
    }
}

/// 把 `legacy` 的顶层条目搬到 `target`，返回是否真的搬了东西。
///
/// 只搬目标里不存在的条目：安装器可能已经在目标写过 `install-language.txt`，
/// 那份比旧值新，不能被覆盖。
fn migrate_between(legacy: &Path, target: &Path) -> std::io::Result<bool> {
    if legacy == target || !legacy.is_dir() {
        return Ok(false);
    }
    // 目标已经写过配置：这台机器早就在用新版本，任何旧目录都只是残留。
    if crate::config::existing_config_path(target)?.is_some() {
        return Ok(false);
    }
    fs::create_dir_all(target)?;
    let mut moved = false;
    for entry in fs::read_dir(legacy)? {
        let entry = entry?;
        let destination = target.join(entry.file_name());
        if destination.exists() {
            continue;
        }
        move_entry(&entry.path(), &destination)?;
        moved = true;
    }
    if moved {
        // 旧目录搬空后顺手删掉：安装目录里留一个空的同名目录，
        // 用户会以为数据还在那儿。还有残留（被跳过的条目）时删除会失败，忽略即可。
        let _ = fs::remove_dir(legacy);
    }
    Ok(moved)
}

/// 移动一个条目：同一卷用 `rename`（瞬时），跨卷退化为复制后删除。
fn move_entry(source: &Path, target: &Path) -> std::io::Result<()> {
    if fs::rename(source, target).is_ok() {
        return Ok(());
    }
    copy_entry(source, target)?;
    remove_entry(source)
}

fn copy_entry(source: &Path, target: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(source)?.is_dir() {
        fs::create_dir_all(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_entry(&entry.path(), &target.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(source, target).map(|_| ())
    }
}

fn remove_entry(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(test)]
#[path = "user_paths/tests.rs"]
mod tests;
