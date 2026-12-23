//! ZIP info 候选并行读取与条目分类。

use crate::asset_bundle;
use crate::asset_bundle::LevelSetMetadata;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// 一个待解析的 `info` 目录：ZIP 内目录名 + 该目录下全部候选条目。
pub(super) struct InfoDirectory {
    pub(super) directory: String,
    /// 候选条目：ZIP 条目下标 + 条目名（同一目录可能有多个 `info*`）。
    pub(super) candidates: Vec<(usize, String)>,
}

/// 一个目录的解析结果：成功时带元数据，失败时带最后一次失败原因。
struct InfoOutcome {
    metadata: Option<LevelSetMetadata>,
    last_error: String,
}

/// 并行解析各目录的 `info`，返回按目录名排序的 `(目录名, 元数据)`。
///
/// 目录内仍按候选顺序逐个试解析，取第一个能读出关卡集的 —— 实测「04_前置
/// 地图合集」的 `宜/` 里 `info_yi` 是真关卡集、`info_yil` 只是随包资源，
/// 这个语义不能因为并行而改变。任一目录的全部候选都失败时整体报错（带最后
/// 一次原因），与串行版一致。
pub(super) fn parse_zip_info_directories(
    zip_path: &Path,
    directories: &[InfoDirectory],
    workers: usize,
    strict: bool,
    progress: &(dyn Fn(usize, usize, &str) + Sync),
) -> Result<Vec<(String, LevelSetMetadata)>, String> {
    let total = directories.len();
    if total == 0 {
        return Ok(Vec::new());
    }
    let workers = workers.clamp(1, total);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let finished = std::sync::atomic::AtomicUsize::new(0);
    let outcomes: Vec<std::sync::Mutex<Option<InfoOutcome>>> =
        (0..total).map(|_| std::sync::Mutex::new(None)).collect();
    crate::concurrency::run_queue(
        workers,
        || {
            /*
             * 每个线程各自打开一份 ZIP：`ZipArchive` 的读句柄不是 `Sync`，
             * 共用一份就得加锁，等于把并行又串回去。中央目录只读一遍，
             * 代价远小于解析一个 `info`。
             */
            let archive = match fs::File::open(zip_path)
                .map_err(|error| error.to_string())
                .and_then(|file| {
                    zip::ZipArchive::new(file).map_err(|error| {
                        crate::locale_tag::with_params(
                            "archive.zipReadFailed",
                            &[("reason", &error.to_string())],
                        )
                    })
                }) {
                Ok(archive) => Some(archive),
                Err(reason) => {
                    log::warn!(
                        "ZIP 读取句柄打开失败，识别将整体失败：文件={}，原因={}",
                        zip_path.display(),
                        reason
                    );
                    None
                }
            };
            archive
        },
        || {
            let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            (index < total).then_some(index)
        },
        |archive, &index| {
            let directory = &directories[index];
            let mut outcome = InfoOutcome {
                metadata: None,
                last_error: String::new(),
            };
            for (entry_index, entry_name) in &directory.candidates {
                /*
                 * 进度在**开始读这一份**时上报：同一目录有多个候选时
                 * `done` 不变、`current` 换成下一个 `info` 文件名，
                 * 用户能看出在重试而不是卡住。
                 */
                progress(
                    finished.load(std::sync::atomic::Ordering::Relaxed),
                    total,
                    entry_name,
                );
                let Some(archive) = archive.as_mut() else {
                    outcome.last_error = "archive.zipReadFailed".to_string();
                    break;
                };
                match read_zip_metadata(archive, *entry_index) {
                    Ok(parsed) => {
                        outcome.metadata = Some(parsed);
                        break;
                    }
                    Err(reason) => {
                        log::debug!(
                            "候选 info 读取或解析失败，继续试下一个：目录={}，条目={}，原因={}",
                            directory.directory,
                            entry_name,
                            reason
                        );
                        outcome.last_error = reason;
                    }
                }
            }
            outcome
        },
        |index, outcome| {
            finished.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            *outcomes[index].lock().unwrap_or_else(|e| e.into_inner()) =
                Some(outcome.unwrap_or_else(|| InfoOutcome {
                    metadata: None,
                    last_error: "metadataRead.taskFailed".into(),
                }));
        },
    );
    let mut parsed = Vec::with_capacity(total);
    for (index, directory) in directories.iter().enumerate() {
        let outcome = outcomes[index]
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .unwrap_or_else(|| InfoOutcome {
                metadata: None,
                last_error: String::new(),
            });
        match outcome.metadata {
            Some(metadata) => parsed.push((directory.directory.clone(), metadata)),
            /*
             * `strict` 是历史形态的语义：ZIP 里任何一张卡读不出来都整体报错，
             * 用户看到的是「这个包有问题」而不是「悄悄少了几张」。
             *
             * BepInEx 表层包相反：`levels/` 下可能有作者留下的备份目录、说明
             * 用的 `info_*`，它们本来就不是关卡集，不能因此让整包进不来。
             */
            None if !strict => {
                log::warn!(
                    "ZIP 内目录没有可识别的 info，跳过：目录={}，原因={}",
                    directory.directory,
                    outcome.last_error
                );
            }
            None => {
                return Err(crate::locale_tag::with_params(
                    "levelSet.zipInfoInvalid",
                    &[("reason", &outcome.last_error)],
                ));
            }
        }
    }
    Ok(parsed)
}

fn read_zip_metadata(
    archive: &mut zip::ZipArchive<fs::File>,
    index: usize,
) -> Result<LevelSetMetadata, String> {
    let entry = archive.by_index(index).map_err(|error| error.to_string())?;
    let length = usize::try_from(entry.size()).map_err(|error| error.to_string())?;
    read_entry_metadata(entry, length).map_err(|error| error.to_string())
}

fn read_entry_metadata(
    entry: impl Read,
    length: usize,
) -> Result<LevelSetMetadata, asset_bundle::ParseError> {
    asset_bundle::parse_level_set_reader(
        SeekableZipInfo {
            entry,
            spool: tempfile::tempfile()?,
            length: length as u64,
            position: 0,
            available: 0,
        },
        length,
    )
}

/// The outer ZIP stream cannot rewind. Mirror only the packed UnityFS bytes
/// the parser reaches; front-table entries still need not inflate the tail.
struct SeekableZipInfo<R> {
    entry: R,
    spool: fs::File,
    length: u64,
    position: u64,
    available: u64,
}

impl<R: Read> Read for SeekableZipInfo<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let wanted = (self.length - self.position).min(buffer.len() as u64) as usize;
        if wanted == 0 {
            return Ok(0);
        }
        if self.position > self.available {
            self.spool.seek(SeekFrom::Start(self.available))?;
            let gap = self.position - self.available;
            let copied = io::copy(&mut (&mut self.entry).take(gap), &mut self.spool)?;
            self.available += copied;
            if copied != gap {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        self.spool.seek(SeekFrom::Start(self.position))?;
        let count = if self.position < self.available {
            let buffered = (self.available - self.position).min(wanted as u64) as usize;
            self.spool.read(&mut buffer[..buffered])?
        } else {
            let count = self.entry.read(&mut buffer[..wanted])?;
            self.spool.write_all(&buffer[..count])?;
            self.available += count as u64;
            // If we reached the end, let the ZIP reader finish its CRC check.
            if self.available == self.length && self.entry.read(&mut [0])? != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            count
        };
        self.position += count as u64;
        Ok(count)
    }
}

impl<R> Seek for SeekableZipInfo<R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let SeekFrom::Start(target) = position else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        if target > self.length {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.position = target;
        Ok(target)
    }
}

/// 是否是 macOS 打包产生的垃圾条目。
pub(super) fn is_junk_entry(name: &str) -> bool {
    name.starts_with("__MACOSX/")
        || name.rsplit('/').next().is_some_and(|file| {
            file == ".DS_Store" || file.starts_with("._") || file == "Thumbs.db"
        })
}

/// 是否是关卡集的 `info` 文件（`info` 或 `info_<集名>`）。
pub(super) fn is_info_file(name: &str) -> bool {
    name == "info" || name.starts_with("info_")
}

/// 把 ZIP 条目名拆成 `(目录, 文件名)`。根目录返回空字符串。
pub(super) fn split_entry(name: &str) -> (String, String) {
    match name.rsplit_once('/') {
        Some((directory, file)) => (directory.to_string(), file.to_string()),
        None => (String::new(), name.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asset_bundle::ParseError;

    #[test]
    fn front_table_inspection_does_not_read_the_external_stream_tail() {
        let cab_offset = asset_bundle::BUNDLE_PREFIX_SIZE as u32;
        let cab_size = 48u32;
        let stream_offset = cab_offset + cab_size;
        let stream_length = 1024 * 1024u32;
        let mut info = vec![0; 16];
        info.extend_from_slice(&2u32.to_be_bytes());
        for size in [stream_offset, stream_length] {
            info.extend_from_slice(&size.to_be_bytes());
            info.extend_from_slice(&size.to_be_bytes());
            info.extend_from_slice(&0u16.to_be_bytes());
        }
        info.extend_from_slice(&2u32.to_be_bytes());
        for (offset, size, name) in [
            (cab_offset, cab_size, "CAB-test"),
            (stream_offset, stream_length, "CAB-test.resS"),
        ] {
            info.extend_from_slice(&u64::from(offset).to_be_bytes());
            info.extend_from_slice(&(size as u64).to_be_bytes());
            info.extend_from_slice(&0u32.to_be_bytes());
            info.extend_from_slice(name.as_bytes());
            info.push(0);
        }
        let mut prefix = b"UnityFS\0\0\0\0\x06".to_vec();
        prefix.extend_from_slice(b"5.x.x\0");
        prefix.extend_from_slice(b"2018.4.0f1\0");
        let metadata_end = prefix.len() + 20 + info.len() + stream_offset as usize;
        let length = metadata_end + stream_length as usize;
        prefix.extend_from_slice(&(length as u64).to_be_bytes());
        prefix.extend_from_slice(&(info.len() as u32).to_be_bytes());
        prefix.extend_from_slice(&(info.len() as u32).to_be_bytes());
        prefix.extend_from_slice(&0x40u32.to_be_bytes());
        prefix.extend(info);
        prefix.resize(metadata_end, 0);

        // The CAB header is beyond the initial prefix. No external-stream bytes exist.
        assert!(matches!(
            read_entry_metadata(prefix.as_slice(), length),
            Err(ParseError::MissingLevelSetInfo)
        ));
    }

    #[cfg(feature = "bundle-recompression")]
    #[test]
    fn end_table_inspection_spools_the_entry_and_reads_its_metadata() {
        let mut state = 1u32;
        let payload: Vec<_> = (0..8192)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        let bytes = asset_bundle::recompress::tests::fixture(&payload, true);
        assert!(bytes.len() > asset_bundle::BUNDLE_PREFIX_SIZE);
        assert!(matches!(
            read_entry_metadata(bytes.as_slice(), bytes.len()),
            Err(ParseError::MissingLevelSetInfo)
        ));
    }
}
