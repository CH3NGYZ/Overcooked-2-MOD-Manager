use super::{
    administrator, lock_file, matches_installed_version, protected, retry_io, target, wide,
};
use crate::archive;
use crate::elevation::owned_handle;
use crate::file_metadata::FileIdentity;
use std::fs::File;
use std::io::{self, Seek};
use std::mem::{offset_of, size_of};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::{copy_nonoverlapping, null_mut};
use uuid::Uuid;
use winapi::um::accctrl::SE_FILE_OBJECT;
use winapi::um::aclapi::{GetSecurityInfo, SetSecurityInfo};
use winapi::um::fileapi::{
    CREATE_NEW, CreateFileW, FILE_DISPOSITION_INFO, FILE_RENAME_INFO, SetFileInformationByHandle,
};
use winapi::um::handleapi::INVALID_HANDLE_VALUE;
use winapi::um::minwinbase::{FileDispositionInfo, FileRenameInfo};
use winapi::um::securitybaseapi::GetSecurityDescriptorControl;
use winapi::um::winbase::LocalFree;
use winapi::um::winnt::{
    DACL_SECURITY_INFORMATION, DELETE, FILE_ATTRIBUTE_NORMAL, GENERIC_READ, GENERIC_WRITE,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    SE_DACL_PROTECTED, UNPROTECTED_DACL_SECURITY_INFORMATION, WRITE_DAC, WRITE_OWNER,
};

pub(super) const PAYLOAD: &str = "update-main.exe";

pub(super) struct Payload {
    file: File,
    digest: String,
}

impl Payload {
    #[cfg(test)]
    pub(super) fn fixture(directory: &Path, bytes: &[u8]) -> Self {
        let path = directory.join(PAYLOAD);
        std::fs::write(&path, bytes).unwrap();
        Self {
            file: lock_file(&path).unwrap(),
            digest: archive::sha256_reader(bytes).unwrap(),
        }
    }

    pub(super) fn extract(package: &Path, version: &str, elevated: bool) -> io::Result<Self> {
        let work = package
            .parent()
            .ok_or_else(|| io::Error::other("Missing update work directory"))?;
        let mut command = if elevated {
            administrator::command(package, work)?
        } else {
            let mut command = std::process::Command::new(package);
            command.current_dir(work);
            command
        };
        let path = work.join(PAYLOAD);
        (|| {
            command.args(["/S", "/OC2ExtractUpdate"]);
            let status = retry_io(|| command.spawn())?.wait()?;
            if !status.success() {
                return Err(io::Error::other(format!(
                    "NSIS payload extraction failed: {status}"
                )));
            }
            let file = retry_io(|| lock_file(&path))?;
            protected::single_link(&file)?;
            if !target::manager_image(&path, version) {
                return Err(io::Error::other(
                    "NSIS payload version does not match its signed package",
                ));
            }
            let digest = archive::sha256_reader(&file)?;
            (&file).rewind()?;
            Ok(Self { file, digest })
        })()
    }

    pub(super) fn verify_installed(&self, destination: &Path) -> io::Result<File> {
        let image = lock_file(destination)?;
        protected::single_link(&image)?;
        if archive::sha256_reader(&image)? != self.digest {
            return Err(io::Error::other(
                "Installed EXE differs from the signed NSIS payload",
            ));
        }
        Ok(image)
    }

    pub(super) fn copy_to(&self, path: &Path) -> io::Result<String> {
        super::write_new(path, &mut &self.file)?;
        (&self.file).rewind()?;
        Ok(self.digest.clone())
    }

    pub(super) fn publish(
        &self,
        destination: &Path,
        previous: Option<File>,
        elevated: bool,
    ) -> io::Result<()> {
        let directory = destination
            .parent()
            .ok_or_else(|| io::Error::other("Missing NSIS destination"))?;
        let temporary = directory.join(format!(".oc2-update-{}.tmp", Uuid::new_v4()));
        let preserve = elevated && previous.is_some();
        let descriptor = preserve
            .then(|| protected::Descriptor::new(protected::PRIVATE))
            .transpose()?;
        let mut security = descriptor.as_ref().map(protected::Descriptor::attributes);
        let rights = if preserve { WRITE_DAC | WRITE_OWNER } else { 0 };
        let mut staged = retry_io(|| {
            let handle = unsafe {
                CreateFileW(
                    wide(temporary.as_os_str()).as_ptr(),
                    GENERIC_READ | GENERIC_WRITE | DELETE | rights,
                    0,
                    security.as_mut().map_or(null_mut(), |attrs| attrs),
                    CREATE_NEW,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(File::from(owned_handle(handle)?))
        })?;
        let result = (|| {
            (&self.file).rewind()?;
            io::copy(&mut &self.file, &mut staged)?;
            staged.sync_all()?;
            staged.rewind()?;
            if archive::sha256_reader(&staged)? != self.digest {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Staged EXE differs from signed payload",
                ));
            }
            let expected = previous.as_ref().map(FileIdentity::from_file).transpose()?;
            if let Some(original) = previous.as_ref().filter(|_| preserve) {
                preserve_access(original, &staged)?;
            }
            drop(previous);
            retry_io(|| {
                if expected.is_some() && FileIdentity::capture(destination)? != expected {
                    return Err(io::Error::other(
                        "The original EXE was replaced during installation",
                    ));
                }
                rename(&staged, destination, expected.is_some())
            })
        })();
        if result.is_err() {
            let _ = remove_by_handle(&staged);
        }
        result?;
        drop(staged);
        Ok(())
    }
}

pub(super) fn verify_package(path: &Path, version: &str) -> Result<(), String> {
    let _package = lock_file(path).map_err(super::start_error)?;
    if !matches_installed_version(path, version)
        || ["OC2DeferredUpdate", "OC2UpdatePayload"]
            .into_iter()
            .any(|key| crate::file_metadata::read_version_string(path, key).as_deref() != Some("1"))
    {
        return Err("update.formatUnsupported".into());
    }
    Ok(())
}

pub(super) fn remove_by_handle(file: &File) -> io::Result<()> {
    let mut disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle().cast(),
            FileDispositionInfo,
            (&mut disposition as *mut FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn rename(file: &File, destination: &Path, replace: bool) -> io::Result<()> {
    let name = wide(destination.as_os_str());
    let bytes = offset_of!(FILE_RENAME_INFO, FileName) + size_of::<u16>() * name.len();
    let mut storage = vec![
        0usize;
        bytes
            .max(size_of::<FILE_RENAME_INFO>())
            .div_ceil(size_of::<usize>())
    ];
    let data = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*data).ReplaceIfExists = if replace { 1 } else { 0 };
        (*data).FileNameLength = ((name.len() - 1) * size_of::<u16>()) as u32;
        copy_nonoverlapping(
            name.as_ptr(),
            data.cast::<u8>()
                .add(offset_of!(FILE_RENAME_INFO, FileName))
                .cast::<u16>(),
            name.len(),
        );
        if SetFileInformationByHandle(
            file.as_raw_handle().cast(),
            FileRenameInfo,
            data.cast(),
            bytes as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn preserve_access(source: &File, destination: &File) -> io::Result<()> {
    struct Security(PSECURITY_DESCRIPTOR);
    impl Drop for Security {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0.cast()) };
        }
    }
    let value = |status| {
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    };
    let info = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let (mut owner, mut dacl) = (null_mut(), null_mut());
    let mut descriptor = Security(null_mut());
    unsafe {
        value(GetSecurityInfo(
            source.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            info,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor.0,
        ))?;
        let (mut control, mut revision) = (0, 0);
        if owner.is_null()
            || dacl.is_null()
            || GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) == 0
        {
            return Err(io::Error::other(
                "Missing original NSIS target security descriptor",
            ));
        }
        let inheritance = if control & SE_DACL_PROTECTED != 0 {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        value(SetSecurityInfo(
            destination.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            info | inheritance,
            owner,
            null_mut(),
            dacl,
            null_mut(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::windows::fs::OpenOptionsExt};

    #[test]
    fn temporary_occupancy_is_retried_without_displacing_the_old_file() {
        let work = tempfile::tempdir().unwrap();
        let destination = work.path().join("OC2ModManager.exe");
        fs::write(&destination, b"old").unwrap();
        let payload = Payload::fixture(work.path(), b"new");
        let previous = lock_file(&destination).unwrap();
        let occupant = lock_file(&destination).unwrap();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(180));
            drop(occupant);
        });
        payload
            .publish(&destination, Some(previous), false)
            .unwrap();
        worker.join().unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"new");
    }

    #[test]
    fn an_unrelated_uninstaller_uses_the_payload_route_without_executing_the_package() {
        use super::super::installer::apply_and_observe;
        use crate::app_update::receipt::{Attempt, Outcome};
        let work = tempfile::tempdir().unwrap();
        let destination = work.path().join("OC2ModManager.exe");
        let unrelated = work.path().join("uninstall.exe");
        fs::write(&destination, b"old").unwrap();
        fs::write(&unrelated, b"keep").unwrap();
        let payload = Payload::fixture(work.path(), b"new");
        let mut attempt = Attempt::create(
            work.path(),
            &destination,
            &destination,
            "99.1.0",
            "exe",
            true,
        )
        .unwrap();
        let (outcome, details) = apply_and_observe(
            &mut attempt,
            &work.path().join("missing.exe"),
            0,
            Some(&payload),
            lock_file(&destination).unwrap(),
            false,
        );
        assert_eq!(outcome, Outcome::Installed, "{details}");
        assert!(!details.contains("native="));
        assert_eq!(fs::read(destination).unwrap(), b"new");
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
    }

    #[test]
    fn invalid_staged_bytes_or_an_occupied_repair_target_never_replace_the_original() {
        let work = tempfile::tempdir().unwrap();
        let destination = work.path().join("OC2ModManager.exe");
        let source = work.path().join(PAYLOAD);
        fs::write(&destination, b"old bytes").unwrap();
        fs::write(&source, b"new bytes").unwrap();
        let mut payload = Payload {
            file: lock_file(&source).unwrap(),
            digest: "wrong".into(),
        };
        assert!(
            payload
                .publish(&destination, Some(lock_file(&destination).unwrap()), false)
                .is_err()
        );
        assert_eq!(fs::read(&destination).unwrap(), b"old bytes");
        payload.digest = archive::sha256_reader(&b"new bytes"[..]).unwrap();
        assert!(payload.publish(&destination, None, false).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"old bytes");
        payload
            .publish(&destination, Some(lock_file(&destination).unwrap()), false)
            .unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"new bytes");
        assert_eq!(fs::read_dir(work.path()).unwrap().count(), 2);
    }

    #[test]
    fn replacement_keeps_only_the_verified_exe_and_blocks_an_open_target() {
        let work = tempfile::tempdir().unwrap();
        let install = work.path().join("install");
        let account = crate::app_update::windows_session::current_account().unwrap();
        protected::create_test_user_directory(&install, &account);
        let destination = install.join("管理器 with spaces.exe");
        let staged = install.join("stage.tmp");
        fs::write(&destination, b"old bytes").unwrap();
        let payload = Payload::fixture(&install, b"signed new bytes");
        assert!(payload.verify_installed(&destination).is_err());
        payload.copy_to(&staged).unwrap();
        let staged_file = fs::OpenOptions::new()
            .access_mode(GENERIC_READ | WRITE_DAC | WRITE_OWNER | DELETE)
            .share_mode(0)
            .open(&staged)
            .unwrap();
        let original = lock_file(&destination).unwrap();
        preserve_access(&original, &staged_file).unwrap();
        assert!(rename(&staged_file, &destination, true).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"old bytes");
        drop(original);
        rename(&staged_file, &destination, true).unwrap();
        drop(staged_file);
        let installed = payload.verify_installed(&destination).unwrap();
        assert!(fs::write(&destination, b"different bytes").is_err());
        drop(installed);
        assert_eq!(fs::read(&destination).unwrap(), b"signed new bytes");
        assert!(!staged.exists());
    }
}
