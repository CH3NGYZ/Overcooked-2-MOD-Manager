use super::{
    Attempt, MANAGER_EXECUTABLE, UNAVAILABLE, administrator, authorization, installer_directory,
    lock_file, matches_installed_version, protected, retry_io, start_error,
};
use crate::app_update::windows_session;
use crate::{file_metadata, install_guard};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

pub(super) struct Target {
    pub image: File,
    pub directories: Vec<File>,
}

#[derive(PartialEq, Eq)]
pub(super) struct OriginalImage {
    identity: file_metadata::FileIdentity,
    digest: String,
}

impl OriginalImage {
    pub fn capture(mut image: &File) -> io::Result<Self> {
        use std::io::Seek;
        image.rewind()?;
        Ok(Self {
            identity: file_metadata::FileIdentity::from_file(image)?,
            digest: crate::archive::sha256_reader(image)?,
        })
    }

    pub fn reopen(&self, path: &Path) -> io::Result<File> {
        let file = retry_io(|| lock_file(path))?;
        protected::single_link(&file)?;
        if &Self::capture(&file)? != self {
            return Err(io::Error::other("The original manager has changed"));
        }
        Ok(file)
    }

    pub fn repair_pin(&self, path: &Path) -> io::Result<File> {
        // An exclusive lock can still permit an attribute-only identity check.
        // This never authorizes replacement: retirement rechecks the full digest.
        let file = file_metadata::FileIdentity::open_entry(path)?;
        super::check_type(&file, false)?;
        protected::single_link(&file)?;
        if file_metadata::FileIdentity::from_file(&file)? != self.identity {
            return Err(io::Error::other("The original manager was replaced"));
        }
        Ok(file)
    }
}

pub(super) fn manager_image(path: &Path, version: &str) -> bool {
    matches_installed_version(path, version)
        && file_metadata::read_version_string(path, "ProductName").as_deref()
            == Some("OC2ModManager")
}

fn manager_name(source: &Path) -> Result<(), String> {
    if !source.is_absolute()
        || !source
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(MANAGER_EXECUTABLE))
    {
        return Err("update.formatUnsupported".into());
    }
    Ok(())
}

pub(super) fn safe_location(directory: &Path) -> Result<(), String> {
    install_guard::validate_install_dir(directory)?;
    if directory.parent().is_none() {
        return Err(UNAVAILABLE.into());
    }
    for folder in directory.ancestors() {
        if folder.file_name().is_some_and(|name| {
            ["Overcooked2_Data", "Overcooked! 2", "OC2ModManagerData"]
                .iter()
                .any(|marker| name.eq_ignore_ascii_case(marker))
        }) {
            return Err(UNAVAILABLE.into());
        }
        for marker in ["Overcooked2.exe", "Overcooked2_Data"] {
            match fs::symlink_metadata(folder.join(marker)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(UNAVAILABLE.into()),
            }
        }
    }
    Ok(())
}

fn local_root() -> Result<PathBuf, String> {
    protected::local_app_data().map_err(start_error)
}

fn repair_directories(root: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    (1..=64).map(move |index| {
        if index == 1 {
            root.join("OC2ModManager")
        } else {
            root.join(format!("OC2ModManager-{index}"))
        }
    })
}

// A receipt is not authority to direct the user to a program. Only an existing,
// verified copy in one of our own repair locations can be shown on a later launch.
pub(in crate::app_update) fn installed_repair(path: &Path, version: &str) -> bool {
    let (Ok(root), Ok(account)) = (local_root(), windows_session::current_account()) else {
        return false;
    };
    repair_directories(&root).any(|directory| directory.join(MANAGER_EXECUTABLE) == path)
        && pin_existing(path, version, Some(&account)).is_ok()
}

// An existing directory, even an empty one, is never a repair target. The supervisor
// must still win create_dir after the owner has confirmed this exact path.
fn repair_destination(root: &Path) -> Result<PathBuf, String> {
    safe_location(root)?;
    for directory in repair_directories(root) {
        match fs::symlink_metadata(&directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(directory.join(MANAGER_EXECUTABLE));
            }
            Ok(_) => continue,
            Err(error) => return Err(start_error(error)),
        }
    }
    Err(UNAVAILABLE.into())
}

fn validate_repair(root: &Path, destination: &Path) -> Result<(), String> {
    if destination != repair_destination(root)? {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

pub(super) fn select(source: &Path, kind: &str, elevated: bool) -> Result<PathBuf, String> {
    manager_name(source)?;
    let directory = installer_directory(source)?;
    let version = env!("CARGO_PKG_VERSION");
    let account = windows_session::current_account().map_err(start_error)?;
    let in_place = safe_location(directory).and_then(|()| {
        let writable =
            kind == "exe" && !retry_io(|| authorization::required(source)).unwrap_or(true);
        if elevated && kind == "exe" && !writable {
            return Err(UNAVAILABLE.into());
        }
        pin_existing(source, version, writable.then_some(account.as_str()))
    });
    match (kind, in_place) {
        ("exe" | "msi", Ok(_)) => Ok(source.to_owned()),
        ("exe", Err(reason)) => {
            log::info!("[update] 原位置不适合直接更新，尝试独立用户目录：{reason}");
            let _source = pin_repair_source(source, version, elevated, &account)?;
            repair_path()
        }
        ("msi", Err(reason)) => Err(reason),
        _ => Err("update.formatUnsupported".into()),
    }
}

pub(super) fn pin_existing(
    source: &Path,
    version: &str,
    account: Option<&str>,
) -> Result<Target, String> {
    manager_name(source)?;
    let directory = installer_directory(source)?;
    let directories = retry_io(|| protected::pin_directories(directory, account))
        .map_err(administrator::refused)?;
    let image =
        retry_io(|| protected::pin_file(source, account)).map_err(administrator::refused)?;
    if !manager_image(source, version) {
        return Err(UNAVAILABLE.into());
    }
    Ok(Target { image, directories })
}

fn pin_repair_source(
    source: &Path,
    version: &str,
    elevated: bool,
    account: &str,
) -> Result<Target, String> {
    // No program is elevated from this location. A shared parent isn't writable
    // authority: only the pinned, running image can be retired after verification.
    manager_name(source)?;
    let directories =
        protected::pin_local_path(installer_directory(source)?).map_err(start_error)?;
    let image = retry_io(|| {
        if elevated {
            protected::pin_file(source, Some(account))
        } else {
            lock_file(source)
        }
    })
    .map_err(start_error)?;
    protected::single_link(&image).map_err(start_error)?;
    if !manager_image(source, version) {
        return Err(UNAVAILABLE.into());
    }
    Ok(Target { image, directories })
}

pub(super) fn pin(attempt: &Attempt, elevated: bool) -> Result<Target, String> {
    let directory = installer_directory(&attempt.destination)?;
    let account = windows_session::current_account().map_err(start_error)?;
    if attempt.source == attempt.destination {
        safe_location(directory)?;
        let machine = attempt.installer_type == "msi" || attempt.ordinary_attempt.is_some();
        return pin_existing(
            &attempt.source,
            &attempt.source_version,
            (!machine).then_some(account.as_str()),
        );
    }
    if attempt.installer_type != "exe" || attempt.ordinary_attempt.is_some() {
        return Err(UNAVAILABLE.into());
    }
    let mut target =
        pin_repair_source(&attempt.source, &attempt.source_version, elevated, &account)?;
    let root = local_root()?;
    target
        .directories
        .extend(protected::pin_directories(&root, Some(&account)).map_err(start_error)?);
    validate_repair(&root, &attempt.destination)?;
    Ok(target)
}

pub(super) fn confirm_retarget(attempt: &mut Attempt) -> Result<(), String> {
    super::ensure_process(false)?;
    let root = local_root()?;
    let account = windows_session::current_account().map_err(start_error)?;
    let _parent = protected::pin_directories(&root, Some(&account)).map_err(start_error)?;
    let path = repair_destination(&root)?;
    administrator::confirm_repair(&attempt.source, &path, &attempt.version)?;
    validate_repair(&root, &path)?;
    attempt.retarget(&path)
}

fn repair_path() -> Result<PathBuf, String> {
    let root = local_root()?;
    let account = windows_session::current_account().map_err(start_error)?;
    let _parent = protected::pin_directories(&root, Some(&account)).map_err(start_error)?;
    repair_destination(&root)
}

pub(super) fn create_repair_directory(destination: &Path) -> io::Result<Vec<File>> {
    let directory = installer_directory(destination).map_err(io::Error::other)?;
    let account = windows_session::current_account()?;
    let root = local_root().map_err(io::Error::other)?;
    let _parent = protected::pin_directories(&root, Some(&account))?;
    validate_repair(&root, destination).map_err(io::Error::other)?;
    fs::create_dir(directory)?;
    let pins = protected::pin_directories(directory, Some(&account))?;
    safe_location(directory).map_err(io::Error::other)?;
    if fs::read_dir(directory)?.next().is_some() {
        return Err(io::Error::other("Repair directory is not empty"));
    }
    Ok(pins)
}

pub(super) fn retire(source: &Path, identity: &OriginalImage) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use winapi::um::winbase::FILE_FLAG_OPEN_REPARSE_POINT;
    use winapi::um::winnt::{DELETE, GENERIC_READ};

    retry_io(|| {
        let file = fs::OpenOptions::new()
            .access_mode(DELETE | GENERIC_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(0)
            .open(source)?;
        super::check_type(&file, false)?;
        protected::single_link(&file)?;
        if &OriginalImage::capture(&file)? != identity {
            return Err(io::Error::other("The original manager has changed"));
        }
        super::payload::remove_by_handle(&file)
    })
}

#[cfg(test)]
mod tests;
