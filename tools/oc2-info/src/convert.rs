//! Standalone conversion and directory traversal; the shared converter owns the codec.
use crate::asset_bundle::Recompression;
use std::{ffi::OsString, path::Path, process::ExitCode};
#[cfg(feature = "bundle-recompression")]
use std::{fs, io};
#[cfg(feature = "bundle-recompression")]
mod replace;
#[cfg(feature = "bundle-recompression")]
use replace::{replace, snapshot};

/// Select conversion before parsing any other operation or its environment variables.
pub(super) fn request(
    arguments: &[OsString],
) -> Result<Option<(Recompression, &Path)>, &'static str> {
    if arguments.iter().any(|arg| arg == "--convert") {
        return Err("--convert 已改名为 --convert2lz4hc3；反向转换请用 --convert2lzma");
    }
    let mut modes = arguments.iter().enumerate().filter_map(|(index, arg)| {
        let target = match arg.to_str()? {
            "--convert2lz4hc3" => Recompression::Lz4Hc3,
            "--convert2lzma" => Recompression::Lzma,
            _ => return None,
        };
        Some((index, target))
    });
    let Some((index, target)) = modes.next() else {
        return Ok(None);
    };
    if modes.next().is_some() {
        return Err("只能指定一个转换参数：--convert2lz4hc3 或 --convert2lzma");
    }
    let path = arguments
        .get(index + 1)
        .filter(|path| !path.is_empty() && !path.to_string_lossy().starts_with('-'))
        .ok_or("转换参数后面缺少文件或文件夹路径")?;
    Ok(Some((target, Path::new(path))))
}

pub(super) fn run(target: Recompression, path: &Path) -> ExitCode {
    #[cfg(feature = "bundle-recompression")]
    {
        let stats = scan(target, path);
        eprintln!(
            "转换完成：扫描 {} 个文件，已转换 {}，跳过非 UnityFS {}，跳过无需转换 {}，跳过链接 {}，失败 {}",
            stats.files,
            stats.converted,
            stats.not_bundle,
            stats.unchanged,
            stats.links,
            stats.failed
        );
        ExitCode::from(u8::from(stats.failed != 0))
    }
    #[cfg(not(feature = "bundle-recompression"))]
    {
        let _ = (target, path);
        eprintln!("此构建为只读版，不支持转换；请使用默认功能重新构建");
        ExitCode::from(1)
    }
}

#[cfg(feature = "bundle-recompression")]
#[derive(Default)]
struct Summary {
    files: usize,
    converted: usize,
    not_bundle: usize,
    unchanged: usize,
    links: usize,
    failed: usize,
}

#[cfg(feature = "bundle-recompression")]
fn failed(stats: &mut Summary, path: &Path, error: impl std::fmt::Display) {
    stats.failed += 1;
    eprintln!("转换失败：{}：{error}", path.display());
}

#[cfg(feature = "bundle-recompression")]
fn scan(target: Recompression, path: &Path) -> Summary {
    let mut stats = Summary::default();
    let mut pending = vec![path.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                failed(&mut stats, &path, error);
                continue;
            }
        };
        if is_link(&metadata) {
            stats.links += 1;
            eprintln!("跳过链接：{}", path.display());
        } else if metadata.is_dir() {
            match fs::read_dir(&path) {
                Ok(entries) => {
                    // Snapshot names before any conversion creates same-directory temporary files.
                    for entry in entries {
                        match entry {
                            Ok(entry) => pending.push(entry.path()),
                            Err(error) => failed(&mut stats, &path, error),
                        }
                    }
                }
                Err(error) => failed(&mut stats, &path, error),
            }
        } else if metadata.is_file() {
            stats.files += 1;
            match convert_file(target, &path) {
                Ok(Outcome::Converted) => stats.converted += 1,
                Ok(Outcome::NotBundle) => stats.not_bundle += 1,
                Ok(Outcome::Unchanged) => stats.unchanged += 1,
                Err(error) => failed(&mut stats, &path, error),
            }
        } else {
            failed(&mut stats, &path, "目标不是普通文件或文件夹");
        }
    }
    stats
}

#[cfg(feature = "bundle-recompression")]
fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions are reparse points too; do not escape the input tree or enter a cycle.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[cfg(feature = "bundle-recompression")]
enum Outcome {
    Converted,
    NotBundle,
    Unchanged,
}

#[cfg(feature = "bundle-recompression")]
fn convert_file(target: Recompression, path: &Path) -> io::Result<Outcome> {
    use crate::asset_bundle::{ParseError, recompress};
    let codec = match target {
        Recompression::Lz4Hc3 => "LZ4HC3",
        Recompression::Lzma => "LZMA",
    };
    match recompress::needs_conversion(path, target) {
        Err(ParseError::NotABundle) => return Ok(Outcome::NotBundle),
        Err(error) => return Err(io::Error::other(crate::describe(&error))),
        Ok(false) => {
            eprintln!("跳过转换为 {codec}：{}（不含待转换数据）", path.display());
            return Ok(Outcome::Unchanged);
        }
        Ok(true) => {}
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let filename = path
        .file_name()
        .ok_or_else(|| io::Error::other("缺少文件名"))?;
    let source = parent.join(filename);
    let mut backup = tempfile::Builder::new()
        .prefix(".oc2-info-backup-")
        .tempfile_in(&parent)?;
    snapshot(&source, backup.as_file_mut())?;
    let mut staging = tempfile::Builder::new()
        .prefix(".oc2-info-convert-")
        .tempfile_in(&parent)?;
    let original_len = backup.as_file().metadata()?.len();
    if !recompress::convert_file(
        backup.path(),
        staging.as_file_mut(),
        target,
        &|_, _| {},
        &|| true,
    )
    .map_err(|error| io::Error::other(crate::describe(&error)))?
    {
        return Ok(Outcome::Unchanged);
    }
    let output_len = staging.as_file().metadata()?.len();
    replace(&source, backup, staging)?;
    eprintln!(
        "已转换为 {codec}：{}（{} → {} 字节）",
        path.display(),
        original_len,
        output_len
    );
    Ok(Outcome::Converted)
}
