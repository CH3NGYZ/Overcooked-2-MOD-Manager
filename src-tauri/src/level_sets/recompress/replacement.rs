use crate::file_metadata::FileIdentity;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::path::Path;

pub(in crate::level_sets) const MAX_BUNDLE_BYTES: u64 = 512 * 1024 * 1024;

pub(super) fn open_existing(path: &Path, writable: bool) -> io::Result<(File, FileIdentity)> {
    let expected = FileIdentity::capture(path)?.ok_or(io::ErrorKind::NotFound)?;
    if writable && fs::symlink_metadata(path)?.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut options = OpenOptions::new();
    options.read(true).write(writable);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use winapi::um::winbase::FILE_FLAG_OPEN_REPARSE_POINT;
        use winapi::um::winnt::FILE_SHARE_READ;
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if FileIdentity::from_file(&file)? != expected || !is_current(path, &file, &expected) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((file, expected))
}

pub(super) fn is_current(path: &Path, file: &File, identity: &FileIdentity) -> bool {
    file.metadata().is_ok_and(|metadata| metadata.is_file())
        && crate::mod_changes::transaction::has_single_link(file)
        && FileIdentity::capture(path).ok().flatten().as_ref() == Some(identity)
}

pub(super) fn hash(path: &Path) -> io::Result<Vec<u8>> {
    digest(&mut File::open(path)?)
}

pub(super) fn digest(file: &mut File) -> io::Result<Vec<u8>> {
    file.rewind()?;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            break;
        }
        digest.update(&buf[..count]);
    }
    Ok(digest.finalize().to_vec())
}

pub(super) fn verified_backup(path: &Path, expected: &[u8]) -> io::Result<File> {
    let (mut file, _) = open_existing(path, false)?;
    if digest(&mut file)? != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "rollback backup hash mismatch",
        ));
    }
    file.rewind()?;
    Ok(file)
}

pub(super) fn stage_copy(
    parent: &Path,
    mut source: impl Read,
    expected: &[u8],
) -> Result<tempfile::TempPath, String> {
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    io::copy(&mut source, staged.as_file_mut()).map_err(|error| error.to_string())?;
    staged
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    if hash(staged.path()).map_err(|error| error.to_string())? != expected {
        return Err("staged bundle hash mismatch".into());
    }
    Ok(staged.into_temp_path())
}

fn checked_target(
    path: &Path,
    expected_identity: &FileIdentity,
    expected_hash: &[u8],
) -> io::Result<(File, std::fs::Permissions)> {
    let (mut target, identity) = open_existing(path, true)?;
    if &identity != expected_identity
        || digest(&mut target)? != expected_hash
        || !is_current(path, &target, expected_identity)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let permissions = target.metadata()?.permissions();
    Ok((target, permissions))
}

pub(super) fn atomic_replace(
    path: &Path,
    identity: &mut FileIdentity,
    current_hash: &mut Vec<u8>,
    staged: &Path,
    replacement_hash: &[u8],
) -> Result<(), String> {
    if staged.parent() != path.parent() {
        return Err("replacement staging file is not on the target volume".into());
    }
    let staged_identity = FileIdentity::capture(staged)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "replacement staging file disappeared".to_string())?;
    if hash(staged).map_err(|error| error.to_string())? != replacement_hash {
        return Err("replacement staging file changed".into());
    }
    let (target, permissions) =
        checked_target(path, identity, current_hash).map_err(|error| error.to_string())?;
    drop(target);
    fs::set_permissions(staged, permissions).map_err(|error| error.to_string())?;
    let (target, permissions) =
        checked_target(path, identity, current_hash).map_err(|error| error.to_string())?;
    fs::set_permissions(staged, permissions).map_err(|error| error.to_string())?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(staged)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())?;
    drop(target);

    let renamed = crate::mod_changes::transaction::durable_rename(staged, path, true);
    let published = open_existing(path, false)
        .and_then(|(mut file, actual)| {
            if actual != staged_identity || digest(&mut file)? != replacement_hash {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(())
        })
        .is_ok();
    if published {
        *identity = staged_identity;
        *current_hash = replacement_hash.to_vec();
    }
    renamed?;
    if !published {
        return Err(super::recovery::SOURCE_CHANGED.into());
    }
    Ok(())
}

pub(super) fn replace(
    target_path: (&Path, &Path),
    output: &Path,
    backup: &Path,
    source_hash: &[u8],
    output_hash: &[u8],
    should_continue: &dyn Fn() -> bool,
) -> Result<bool, String> {
    let (_, path) = target_path;
    if !should_continue() || super::recovery::blocks_conversion(path) {
        return Ok(false);
    }
    let (mut target, mut identity) =
        open_existing(path, true).map_err(|error| error.to_string())?;
    if digest(&mut target).map_err(|error| error.to_string())? != source_hash
        || !is_current(path, &target, &identity)
    {
        return Err("source changed before replacement".into());
    }
    drop(target);
    let original_identity = identity.clone();
    let mut current_hash = source_hash.to_vec();
    let parent = path.parent().ok_or("bundle has no parent directory")?;
    let input = File::open(output).map_err(|error| error.to_string())?;
    let staged = stage_copy(parent, input, output_hash)?;
    if !should_continue() {
        return Ok(false);
    }
    if crate::game::is_game_running(target_path.0) {
        super::set_game_running(true, None);
        return Ok(false);
    }
    let result = atomic_replace(path, &mut identity, &mut current_hash, &staged, output_hash);
    if let Err(error) = result {
        let rollback = if identity != original_identity {
            (|| {
                let original =
                    verified_backup(backup, source_hash).map_err(|error| error.to_string())?;
                let staged = stage_copy(parent, original, source_hash)?;
                atomic_replace(path, &mut identity, &mut current_hash, &staged, source_hash)
            })()
        } else {
            Ok(())
        };
        if let Err(restore_error) = &rollback {
            super::recovery::register(
                target_path,
                backup,
                identity,
                source_hash,
                Some(current_hash),
                restore_error,
            );
        }
        return Err(format!(
            "{error}; rollback={rollback:?}; backup={}",
            backup.display()
        ));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_a_verified_unityfs_conversion_and_preserves_the_backup() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let target = root.join("bundle");
        let output = root.join("converted");
        let backup = root.join("original");
        let data = (0..400_000)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        let original = crate::asset_bundle::recompress::tests::fixture(&data, false);
        let content = crate::asset_bundle::recompress::content_digest(&original).unwrap();
        fs::write(&target, &original).unwrap();
        fs::write(&backup, &original).unwrap();
        let mut converted = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&output)
            .unwrap();
        assert!(
            crate::asset_bundle::recompress::convert_file(
                &target,
                &mut converted,
                crate::asset_bundle::Recompression::Lz4Hc3,
                &|_, _| {},
                &|| true,
            )
            .unwrap()
        );
        converted.sync_all().unwrap();
        drop(converted);
        let original_identity = FileIdentity::capture(&target).unwrap().unwrap();
        let source_hash = hash(&target).unwrap();
        let output_hash = hash(&output).unwrap();

        assert!(
            replace(
                (&root, &target),
                &output,
                &backup,
                &source_hash,
                &output_hash,
                &|| true,
            )
            .unwrap()
        );
        assert!(
            !crate::asset_bundle::recompress::needs_conversion(
                &target,
                crate::asset_bundle::Recompression::Lz4Hc3,
            )
            .unwrap()
        );
        assert_eq!(
            crate::asset_bundle::recompress::content_digest(&fs::read(&target).unwrap()).unwrap(),
            content
        );
        assert_eq!(fs::read(&backup).unwrap(), original);
        assert_ne!(
            FileIdentity::capture(&target).unwrap().unwrap(),
            original_identity
        );
    }

    #[test]
    fn cancellation_before_publication_keeps_the_original_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let target = root.join("bundle");
        let output = root.join("converted");
        let backup = root.join("original");
        fs::write(&target, b"old bundle").unwrap();
        fs::write(&output, b"new bundle").unwrap();
        fs::write(&backup, b"old bundle").unwrap();
        let identity = FileIdentity::capture(&target).unwrap().unwrap();
        let source_hash = hash(&target).unwrap();
        let output_hash = hash(&output).unwrap();
        let checks = std::cell::Cell::new(0);
        let should_continue = || {
            checks.set(checks.get() + 1);
            checks.get() == 1
        };

        assert!(
            !replace(
                (&root, &target),
                &output,
                &backup,
                &source_hash,
                &output_hash,
                &should_continue,
            )
            .unwrap()
        );
        assert_eq!(fs::read(&target).unwrap(), b"old bundle");
        assert_eq!(FileIdentity::capture(&target).unwrap().unwrap(), identity);
    }
}
