//! Unfinished Range bytes live apart from installable temporary files. A fresh
//! probe must identify the same representation before any saved range is used.
use crate::file_metadata::FileIdentity;
use crate::mod_changes::transaction::{has_single_link, validate_path};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

const MAX_RECORD_BYTES: u64 = 64 * 1024;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(3);
type Ranges = BTreeMap<u64, u64>;

#[derive(Default)]
struct Active {
    closing: bool,
    files: HashMap<PathBuf, Weak<Mutex<Partial>>>,
}
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

pub(crate) fn save_before_exit() {
    if let Ok(mut active) = ACTIVE.lock()
        && let Some(active) = active.as_mut()
    {
        active.closing = true;
        for file in active.files.values().filter_map(Weak::upgrade) {
            if let Ok(mut file) = file.lock() {
                file.save();
                file.closing = true;
            }
        }
    }
}

pub(super) fn version(url: &reqwest::Url, total: u64, etag: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(total.to_le_bytes());
    // These GitHub asset paths identify the blob; their query holds expiring credentials.
    let resource = if url.scheme() == "https"
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        ) {
        url.as_str().split('?').next().unwrap()
    } else {
        url.as_str()
    };
    hash.update(resource.as_bytes());
    hash.update([0]);
    hash.update(etag);
    format!("{:x}", hash.finalize())
}

pub(super) struct Output {
    plain: Option<File>,
    partial: Option<Arc<Mutex<Partial>>>,
}

impl Output {
    pub(super) fn open(
        target: &Path,
        url: &str,
        total: u64,
        version: Option<&str>,
    ) -> io::Result<Self> {
        if let Some(partial) = version.and_then(|version| open_partial(target, url, total, version))
        {
            return Ok(Self {
                plain: None,
                partial: Some(partial),
            });
        }
        let file = File::create(target)?;
        file.set_len(total)?;
        Ok(Self {
            plain: Some(file),
            partial: None,
        })
    }

    pub(super) fn restored(&self) -> Ranges {
        self.partial
            .as_ref()
            .map(|file| file.lock().unwrap().ranges.clone())
            .unwrap_or_default()
    }

    pub(super) fn write(&mut self, start: u64, bytes: &[u8]) -> io::Result<()> {
        if let Some(file) = self.plain.as_mut() {
            return write_at(file, start, bytes);
        }
        let mut partial = self.partial.as_ref().unwrap().lock().unwrap();
        if partial.closing {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        write_at(partial.file.as_mut().unwrap(), start, bytes)?;
        insert_range(&mut partial.ranges, start, start + bytes.len() as u64);
        partial.dirty = true;
        if partial
            .last_save
            .is_none_or(|last| last.elapsed() >= CHECKPOINT_INTERVAL)
        {
            partial.save();
        }
        Ok(())
    }

    pub(super) fn discard(&mut self) {
        if let Some(partial) = self.partial.as_ref() {
            partial.lock().unwrap().discard();
        }
    }

    pub(super) fn finish(mut self, target: &Path) -> io::Result<()> {
        if let Some(mut file) = self.plain.take() {
            file.flush()?;
            return file.sync_all();
        }
        let mut partial = self.partial.as_ref().unwrap().lock().unwrap();
        let mut file = partial.file.take().unwrap();
        file.flush()?;
        file.sync_all()?;
        let identity = FileIdentity::from_file(&file)?;
        if FileIdentity::capture(&partial.data)?.as_ref() != Some(&identity)
            || !has_single_link(&file)
        {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        drop(file);
        remove_if_present(&partial.record)?;
        fs::rename(&partial.data, target)
    }
}

fn write_at(file: &mut File, start: u64, bytes: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(start))?;
    file.write_all(bytes)
}

struct Partial {
    data: PathBuf,
    record: PathBuf,
    file: Option<File>,
    identity: FileIdentity,
    version: String,
    ranges: Ranges,
    dirty: bool,
    closing: bool,
    last_save: Option<Instant>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    version: String,
    identity: FileIdentity,
    ranges: Vec<(u64, u64)>,
}

impl Partial {
    fn save(&mut self) {
        if !self.dirty || self.file.is_none() {
            return;
        }
        self.last_save = Some(Instant::now());
        match self.save_record() {
            Ok(()) => self.dirty = false,
            Err(error) => log::debug!("无法写入下载断点缓存：{:?}", error.kind()),
        }
    }

    fn save_record(&self) -> io::Result<()> {
        let record = Record {
            version: self.version.clone(),
            identity: self.identity.clone(),
            ranges: self
                .ranges
                .iter()
                .map(|(&start, &end)| (start, end))
                .collect(),
        };
        let bytes = serde_json::to_vec(&record)?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        self.file.as_ref().unwrap().sync_all()?;
        let mut temp = tempfile::NamedTempFile::new_in(self.record.parent().unwrap())?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.into_temp_path()
            .persist(&self.record)
            .map_err(|error| error.error)
    }

    fn discard(&mut self) {
        self.dirty = false;
        drop(self.file.take());
        let _ = fs::remove_file(&self.record);
        let _ = fs::remove_file(&self.data);
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // Keep the live cache lease until the final checkpoint is finished.
        if let Some(partial) = self.partial.as_ref()
            && let Ok(mut partial) = partial.lock()
        {
            partial.save();
            if partial.ranges.is_empty() && partial.file.is_some() {
                partial.discard();
            }
        }
    }
}

fn open_partial(
    target: &Path,
    url: &str,
    total: u64,
    version: &str,
) -> Option<Arc<Mutex<Partial>>> {
    let root = target.parent()?.join("range-resume");
    validate_path(&root).ok()?;
    fs::create_dir_all(&root).ok()?;
    let key = format!("{:x}", Sha256::digest(url.as_bytes()));
    let data = root.join(format!("{key}.part"));
    let record = root.join(format!("{key}.json"));
    let mut active = ACTIVE.lock().ok()?;
    let active = active.get_or_insert_with(Active::default);
    active.files.retain(|_, file| file.strong_count() != 0);
    if active.closing || active.files.contains_key(&data) {
        return None;
    }
    let partial = load_or_create(data.clone(), record, total, version).ok()?;
    let partial = Arc::new(Mutex::new(partial));
    active.files.insert(data, Arc::downgrade(&partial));
    Some(partial)
}

fn load_or_create(
    data: PathBuf,
    record: PathBuf,
    total: u64,
    version: &str,
) -> io::Result<Partial> {
    for path in [&data, &record] {
        validate_path(path).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        if fs::symlink_metadata(path).is_ok_and(|meta| !meta.is_file()) {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
    }
    let restored = (|| {
        let ranges = read_record(&record, total, version)?;
        let file = OpenOptions::new().read(true).write(true).open(&data).ok()?;
        let identity = FileIdentity::from_file(&file).ok()?;
        (identity == ranges.identity
            && file.metadata().ok()?.len() == total
            && has_single_link(&file))
        .then(|| (file, identity, ranges.ranges.into_iter().collect()))
    })();
    let (file, identity, ranges) = if let Some(restored) = restored {
        restored
    } else {
        // Retire the old record before replacing the file it described.
        remove_if_present(&record)?;
        remove_if_present(&data)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&data)?;
        file.set_len(total)?;
        let identity = FileIdentity::from_file(&file)?;
        (file, identity, Ranges::new())
    };
    Ok(Partial {
        data,
        record,
        file: Some(file),
        identity,
        version: version.to_owned(),
        ranges,
        dirty: false,
        closing: false,
        last_save: None,
    })
}

fn read_record(path: &Path, total: u64, version: &str) -> Option<Record> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return None;
    }
    let record: Record = serde_json::from_slice(&bytes).ok()?;
    (record.version == version
        && !record.ranges.is_empty()
        && record.ranges.as_slice() != [(0, total)]
        && record
            .ranges
            .iter()
            .all(|&(start, end)| start < end && end <= total)
        && record.ranges.windows(2).all(|pair| pair[0].1 < pair[1].0))
    .then_some(record)
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn insert_range(ranges: &mut Ranges, start: u64, mut end: u64) {
    let start = ranges
        .range(..start)
        .next_back()
        .filter(|&(_, &left_end)| left_end == start)
        .map_or(start, |(&left, _)| left);
    if let Some(right) = ranges.remove(&end) {
        end = right;
    }
    ranges.insert(start, end);
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://example.test/asset";
    const TOTAL: u64 = 16;
    const CHILD_ROOT: &str = "OC2_TEST_CHECKPOINT_EXIT_ROOT";

    #[test]
    fn normal_exit_saves_bytes_written_since_the_last_periodic_checkpoint() {
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let target = PathBuf::from(root).join("test-output");
            let mut output = Output::open(&target, URL, TOTAL, Some("fixture")).unwrap();
            output.write(0, b"abcd").unwrap();
            // The first write saved one range; the second must be saved by exit.
            let record = output
                .partial
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .record
                .clone();
            output.write(8, b"ijkl").unwrap();
            assert_eq!(
                read_record(&record, TOTAL, "fixture").unwrap().ranges,
                [(0, 4)]
            );
            save_before_exit();
            std::process::exit(0);
        }
        let directory = tempfile::tempdir().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "archive::transfer::checkpoint::tests::normal_exit_saves_bytes_written_since_the_last_periodic_checkpoint",
                "--exact",
            ])
            .env(CHILD_ROOT, directory.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let target = directory.path().join("test-output");
        let mut resumed = Output::open(&target, URL, TOTAL, Some("fixture")).unwrap();
        assert_eq!(resumed.restored(), Ranges::from([(0, 4), (8, 12)]));
        resumed.write(4, b"efgh").unwrap();
        resumed.write(12, b"mnop").unwrap();
        resumed.finish(&target).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"abcdefghijklmnop");
        assert_eq!(
            fs::read_dir(directory.path().join("range-resume"))
                .unwrap()
                .count(),
            0
        );
    }
}
