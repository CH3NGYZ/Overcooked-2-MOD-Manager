//! Same-directory snapshots, atomic replacement and verified recovery.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek},
    path::Path,
};
use tempfile::NamedTempFile;

pub(super) fn snapshot(path: &Path, backup: &mut File) -> io::Result<()> {
    let (mut source, metadata) = open_source(path)?;
    if metadata.permissions().readonly() {
        return Err(io::Error::other("源文件为只读，保留原文件"));
    }
    // Bound the copy if another process extends the source on Unix.
    if io::copy(&mut (&mut source).take(metadata.len()), backup)? != metadata.len()
        || !same_source(path, &source, &metadata)?
    {
        return Err(source_changed());
    }
    backup.sync_all()
}

pub(super) fn replace(
    path: &Path,
    mut backup: NamedTempFile,
    mut staging: NamedTempFile,
) -> io::Result<()> {
    let original = digest(backup.as_file_mut())?;
    let output = digest(staging.as_file_mut())?;
    let (mut source, metadata) = open_source(path)?;
    let permissions = metadata.permissions();
    if permissions.readonly() {
        return Err(io::Error::other("源文件为只读，保留原文件"));
    }
    staging.as_file().set_permissions(permissions.clone())?;
    staging.as_file().sync_all()?;
    if digest(&mut source)? != original || !same_source(path, &source, &metadata)? {
        return Err(source_changed());
    }
    // Windows requires releasing the read-only sharing guard before replacing the name.
    drop(source);
    staging.persist(path).map_err(|e| e.error)?;
    let Err(cause) = verify(path, output) else {
        return Ok(());
    };

    // Retain the recovery copy until the restored source also passes readback.
    let restored = (|| {
        let mut recovery = tempfile::Builder::new()
            .prefix(".oc2-info-restore-")
            .tempfile_in(
                path.parent()
                    .ok_or_else(|| io::Error::other("缺少父目录"))?,
            )?;
        backup.as_file_mut().rewind()?;
        io::copy(backup.as_file_mut(), recovery.as_file_mut())?;
        recovery.as_file().set_permissions(permissions)?;
        recovery.as_file().sync_all()?;
        recovery.persist(path).map_err(|e| e.error)?;
        verify(path, original)
    })();
    match restored {
        Ok(()) => Err(io::Error::other(format!(
            "替换校验失败，已恢复原文件：{cause}"
        ))),
        Err(error) => {
            let (_, recovery) = backup.keep().map_err(|e| e.error)?;
            Err(io::Error::other(format!(
                "恢复失败；备份保留于 {}：{cause}；{error}",
                recovery.display()
            )))
        }
    }
}

fn source_changed() -> io::Error {
    io::Error::other("转换期间源文件发生变化，拒绝覆盖")
}

fn open_source(path: &Path) -> io::Result<(File, Metadata)> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || super::is_link(&metadata) {
        return Err(source_changed());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !same_source(path, &file, &metadata)? {
        return Err(source_changed());
    }
    Ok((file, metadata))
}

fn same_source(path: &Path, file: &File, expected: &Metadata) -> io::Result<bool> {
    let opened = file.metadata()?;
    let current = fs::symlink_metadata(path)?;
    Ok([opened, current].iter().all(|metadata| {
        metadata.is_file()
            && !super::is_link(metadata)
            && metadata.len() == expected.len()
            && metadata.permissions().readonly() == expected.permissions().readonly()
            && same_stamp(metadata, expected)
    }))
}

#[cfg(windows)]
fn same_stamp(left: &Metadata, right: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    left.creation_time() == right.creation_time()
        && left.last_write_time() == right.last_write_time()
}

#[cfg(unix)]
fn same_stamp(left: &Metadata, right: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

fn verify(path: &Path, expected: [u8; 32]) -> io::Result<()> {
    let (mut file, metadata) = open_source(path)?;
    if digest(&mut file)? != expected || !same_source(path, &file, &metadata)? {
        return Err(io::Error::other("回读内容不一致"));
    }
    Ok(())
}

fn digest(file: &mut File) -> io::Result<[u8; 32]> {
    let length = file.metadata()?.len();
    file.rewind()?;
    let mut hash = Sha256::new();
    if io::copy(&mut file.take(length), &mut hash)? != length {
        return Err(source_changed());
    }
    Ok(hash.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn replacement_is_verified_and_leaves_no_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("info");
        fs::write(&path, b"original").unwrap();
        let mut backup = NamedTempFile::new_in(dir.path()).unwrap();
        snapshot(&path, backup.as_file_mut()).unwrap();
        let mut staging = NamedTempFile::new_in(dir.path()).unwrap();
        staging.write_all(b"converted").unwrap();
        replace(&path, backup, staging).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"converted");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

        let mut backup = NamedTempFile::new_in(dir.path()).unwrap();
        backup.write_all(b"original").unwrap();
        let mut staging = NamedTempFile::new_in(dir.path()).unwrap();
        staging.write_all(b"wrong").unwrap();
        assert!(replace(&path, backup, staging).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"converted");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
