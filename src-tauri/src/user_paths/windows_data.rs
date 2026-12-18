//! LocalAppData and explicitly selected data paths share the same rules. Never
//! follow a reparse point or use the program, WebView or bootstrap as data.
use super::DATA_DIRECTORY;
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, Prefix};
use winapi::um::fileapi::GetDriveTypeW;
use winapi::um::winbase::{DRIVE_FIXED, DRIVE_NO_ROOT_DIR, DRIVE_REMOVABLE, DRIVE_UNKNOWN};
use winapi::um::winnt::FILE_ATTRIBUTE_REPARSE_POINT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    Unsafe,
    NotDirectory,
    Unavailable,
}

pub(crate) fn validate(root: &Path, allow_missing_root: bool) -> Result<(), Problem> {
    if root.file_name().is_none_or(|name| name != DATA_DIRECTORY) {
        return Err(Problem::Unsafe);
    }
    let parent = root.parent().ok_or(Problem::Unsafe)?;
    check_parent(parent)?;
    match fs::symlink_metadata(root) {
        Ok(metadata) => {
            check_directory(&metadata)?;
            // An installer may have been pointed at a nonstandard directory.
            for name in [crate::update_migration::MANAGER_EXECUTABLE, "uninstall.exe"] {
                match fs::symlink_metadata(root.join(name)) {
                    Ok(_) => return Err(Problem::Unsafe),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(error) => return Err(path_error(error)),
                }
            }
        }
        Err(error) if allow_missing_root && error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(path_error(error)),
    }
    crate::install_guard::validate_install_dir(root).map_err(|error| match error {
        crate::install_guard::InstallDirectoryError::Forbidden => Problem::Unsafe,
        crate::install_guard::InstallDirectoryError::Unavailable(_) => Problem::Unavailable,
    })
}

fn check_directory(metadata: &fs::Metadata) -> Result<(), Problem> {
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Problem::Unsafe);
    }
    if !metadata.is_dir() {
        return Err(Problem::NotDirectory);
    }
    Ok(())
}

fn check_parent(parent: &Path) -> Result<(), Problem> {
    let mut components = parent.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(Problem::Unsafe);
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(Problem::Unsafe);
    };
    if components.next() != Some(Component::RootDir) {
        return Err(Problem::Unsafe);
    }
    let drive = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    match unsafe { GetDriveTypeW(drive.as_ptr()) } {
        DRIVE_FIXED | DRIVE_REMOVABLE => (),
        DRIVE_UNKNOWN | DRIVE_NO_ROOT_DIR => return Err(Problem::Unavailable),
        _ => return Err(Problem::Unsafe),
    }
    let mut current = Path::new(prefix.as_os_str()).join(Component::RootDir.as_os_str());
    check_directory(&fs::symlink_metadata(&current).map_err(path_error)?)?;
    for component in components {
        let Component::Normal(name) = component else {
            return Err(Problem::Unsafe);
        };
        let bytes = name.as_encoded_bytes();
        if bytes.last().is_some_and(|byte| matches!(byte, b'.' | b' '))
            || bytes.iter().any(|byte| {
                *byte < b' '
                    || matches!(byte, b':' | b'<' | b'>' | b'"' | b'|' | b'?' | b'*' | b'/')
            })
            || Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            || [
                "OC2ModManager",
                "OC2ModManager-bootstrap",
                super::BOOTSTRAP_DIRECTORY,
                "com.ch3ngyz.oc2.modmanager",
            ]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
        {
            return Err(Problem::Unsafe);
        }
        current.push(name);
        check_directory(&fs::symlink_metadata(&current).map_err(path_error)?)?;
    }
    Ok(())
}

fn path_error(error: io::Error) -> Problem {
    use winapi::shared::winerror::{
        ERROR_BAD_PATHNAME, ERROR_CANT_RESOLVE_FILENAME, ERROR_DIRECTORY, ERROR_INVALID_NAME,
        ERROR_INVALID_REPARSE_DATA, ERROR_NOT_A_REPARSE_POINT, ERROR_REPARSE_TAG_INVALID,
        ERROR_REPARSE_TAG_MISMATCH,
    };
    match error.raw_os_error().map(|code| code as u32) {
        Some(
            ERROR_BAD_PATHNAME
            | ERROR_CANT_RESOLVE_FILENAME
            | ERROR_DIRECTORY
            | ERROR_INVALID_NAME
            | ERROR_INVALID_REPARSE_DATA
            | ERROR_NOT_A_REPARSE_POINT
            | ERROR_REPARSE_TAG_INVALID
            | ERROR_REPARSE_TAG_MISMATCH,
        ) => Problem::Unsafe,
        _ => Problem::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_data_leaf_may_be_missing() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().join("chosen");
        let root = parent.join(DATA_DIRECTORY);
        assert_eq!(validate(&root, true), Err(Problem::Unavailable));
        fs::create_dir(&parent).unwrap();
        assert_eq!(validate(&root, true), Ok(()));
        assert_eq!(validate(&root, false), Err(Problem::Unavailable));
        fs::create_dir(&root).unwrap();
        assert_eq!(validate(&root, false), Ok(()));
        assert_eq!(validate(&root.canonicalize().unwrap(), false), Ok(()));
    }

    #[test]
    fn rejects_shortcuts_unc_and_bepinex() {
        let temp = tempfile::tempdir().unwrap();
        for parent in [
            temp.path().join("shortcut.LNK"),
            temp.path().join("BepInEx"),
        ] {
            fs::create_dir(&parent).unwrap();
            assert_eq!(
                validate(&parent.join(DATA_DIRECTORY), true),
                Err(Problem::Unsafe)
            );
        }
        assert_eq!(
            validate(&Path::new(r"\\example\share").join(DATA_DIRECTORY), true),
            Err(Problem::Unsafe)
        );
    }

    #[test]
    fn even_a_default_root_may_not_redirect_to_another_directory() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("unrelated");
        fs::create_dir(&target).unwrap();
        let sentinel = target.join("keep.txt");
        fs::write(&sentinel, b"keep").unwrap();
        for link in [temp.path().join("parent"), temp.path().join(DATA_DIRECTORY)] {
            let status = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&link)
                .arg(&target)
                .output()
                .unwrap();
            assert!(status.status.success());
            let root = if link.ends_with(DATA_DIRECTORY) {
                link.clone()
            } else {
                link.join(DATA_DIRECTORY)
            };
            let result =
                super::super::locate_root_with_default(&temp.path().join("pointer.json"), || {
                    Ok(root)
                });
            fs::remove_dir(&link).unwrap();
            assert!(matches!(
                result,
                Err(super::super::DataRootError::Directory {
                    problem: Problem::Unsafe,
                    ..
                })
            ));
            assert_eq!(fs::read(&sentinel).unwrap(), b"keep");
        }
    }
}
