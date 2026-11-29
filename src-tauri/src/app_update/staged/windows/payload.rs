use super::{administrator, lock_file, matches_installed_version, protected, wide};
use crate::archive;
use crate::elevation::owned_handle;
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
            let status = command.args(["/S", "/OC2ExtractUpdate"]).status()?;
            if !status.success() {
                return Err(io::Error::other(format!(
                    "NSIS payload extraction failed: {status}"
                )));
            }
            let file = lock_file(&path)?;
            if !matches_installed_version(&path, version) {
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

    pub(super) fn replace(&self, destination: &Path, previous: File) -> io::Result<()> {
        let directory = destination
            .parent()
            .ok_or_else(|| io::Error::other("Missing NSIS destination"))?;
        let temporary = directory.join(format!(".oc2-update-{}.tmp", Uuid::new_v4()));
        let descriptor = protected::Descriptor::new(protected::PRIVATE)?;
        let handle = unsafe {
            CreateFileW(
                wide(temporary.as_os_str()).as_ptr(),
                GENERIC_READ | GENERIC_WRITE | DELETE | WRITE_DAC | WRITE_OWNER,
                0,
                &mut descriptor.attributes(),
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut staged = File::from(owned_handle(handle)?);
        let result = (|| {
            io::copy(&mut &self.file, &mut staged)?;
            staged.sync_all()?;
            preserve_access(&previous, &staged)?;
            drop(previous);
            rename_over(&staged, destination)
        })();
        if result.is_err() {
            let mut disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
            unsafe {
                SetFileInformationByHandle(
                    staged.as_raw_handle().cast(),
                    FileDispositionInfo,
                    (&mut disposition as *mut FILE_DISPOSITION_INFO).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                );
            }
        }
        result
    }
}

pub(super) fn verify_package(path: &Path, version: &str) -> Result<(), String> {
    let _package = lock_file(path).map_err(super::start_error)?;
    if !super::installer::supports_background(path, "exe")
        || !matches_installed_version(path, version)
        || crate::file_metadata::read_version_string(path, "OC2UpdatePayload").as_deref()
            != Some("1")
    {
        return Err("update.deferredUnsupported".into());
    }
    Ok(())
}

fn rename_over(file: &File, destination: &Path) -> io::Result<()> {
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
        (*data).ReplaceIfExists = 1;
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
    fn replacement_keeps_only_the_verified_exe_and_blocks_an_open_target() {
        let work = tempfile::tempdir().unwrap();
        let destination = work.path().join("管理器 with spaces.exe");
        let payload_path = work.path().join(PAYLOAD);
        let staged = work.path().join("stage.tmp");
        fs::write(&destination, b"old bytes").unwrap();
        fs::write(&payload_path, b"signed new bytes").unwrap();
        let payload = Payload {
            file: lock_file(&payload_path).unwrap(),
            digest: archive::sha256_reader(&b"signed new bytes"[..]).unwrap(),
        };
        assert!(payload.verify_installed(&destination).is_err());
        payload.copy_to(&staged).unwrap();
        let staged_file = fs::OpenOptions::new()
            .access_mode(GENERIC_READ | WRITE_DAC | WRITE_OWNER | DELETE)
            .share_mode(0)
            .open(&staged)
            .unwrap();
        let original = lock_file(&destination).unwrap();
        preserve_access(&original, &staged_file).unwrap();
        assert!(rename_over(&staged_file, &destination).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"old bytes");
        drop(original);
        rename_over(&staged_file, &destination).unwrap();
        drop(staged_file);
        let installed = payload.verify_installed(&destination).unwrap();
        assert!(fs::write(&destination, b"different bytes").is_err());
        drop(installed);
        assert_eq!(fs::read(&destination).unwrap(), b"signed new bytes");
        assert!(!staged.exists());
    }
}
