use crate::elevation::wide;
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::null_mut;
use winapi::shared::sddl::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use winapi::um::accctrl::SE_FILE_OBJECT;
use winapi::um::aclapi::GetSecurityInfo;
use winapi::um::combaseapi::CoTaskMemFree;
use winapi::um::fileapi::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, GetDriveTypeW, GetFileInformationByHandle,
    GetFinalPathNameByHandleW,
};
use winapi::um::knownfolders::{FOLDERID_LocalAppData, FOLDERID_ProgramFiles};
use winapi::um::minwinbase::SECURITY_ATTRIBUTES;
use winapi::um::securitybaseapi::{
    GetAce, GetAclInformation, GetSecurityDescriptorControl, IsWellKnownSid,
};
use winapi::um::shlobj::{KF_FLAG_DEFAULT_PATH, SHGetKnownFolderPath};
use winapi::um::winbase::{
    DRIVE_FIXED, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, LocalFree,
};
use winapi::um::winnt::{
    ACCESS_ALLOWED_ACE, ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, ACE_HEADER,
    ACL_SIZE_INFORMATION, AclSizeInformation, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION,
    DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_DELETE_CHILD, FILE_GENERIC_READ,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FILE_WRITE_ATTRIBUTES,
    FILE_WRITE_EA, GENERIC_ALL, GENERIC_WRITE, INHERIT_ONLY_ACE, OBJECT_INHERIT_ACE,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, READ_CONTROL, SE_DACL_PROTECTED,
    WRITE_DAC, WRITE_OWNER, WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid,
    WinCreatorOwnerSid, WinLocalSystemSid,
};

const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
pub(super) const PRIVATE: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;RC;;;OW)";
pub(super) const EVENTS: &str = "O:BAD:P(A;;GA;;;SY)(A;;GA;;;BA)";

pub(crate) struct Root {
    path: PathBuf,
    _directories: Vec<File>,
}

impl Root {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

fn default_folder(id: &winapi::shared::guiddef::GUID) -> io::Result<PathBuf> {
    let mut raw = null_mut();
    let result = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT_PATH, null_mut(), &mut raw) };
    if result < 0 || raw.is_null() {
        return Err(denied("Cannot locate the Windows default directory"));
    }
    let path = unsafe { wide_string(raw) };
    unsafe { CoTaskMemFree(raw.cast()) };
    path.map(PathBuf::from)
}

pub(super) fn local_app_data() -> io::Result<PathBuf> {
    default_folder(&FOLDERID_LocalAppData)
}

pub(super) fn root(create: bool) -> io::Result<Option<Root>> {
    let program_files = default_folder(&FOLDERID_ProgramFiles)?;
    let mut directories = pin_directories(&program_files, None)?;
    let path = program_files.join("OC2ModManager-UpdateAttempts");
    if create {
        let descriptor = Descriptor::new(PRIVATE)?;
        let created = unsafe {
            CreateDirectoryW(
                wide(path.as_os_str()).as_ptr(),
                &mut descriptor.attributes(),
            )
        };
        if created == 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
    }
    match pin(&path, true, false, true, None) {
        Ok(handle) => directories.push(handle),
        Err(error) if !create && error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    Ok(Some(Root {
        path,
        _directories: directories,
    }))
}

pub(super) fn pin_directories(path: &Path, account: Option<&str>) -> io::Result<Vec<File>> {
    let handles = pin_chain(path, |part| pin(part, true, part != path, false, account))?;
    crate::file_metadata::write_volume(path)
        .map_err(|error| io::Error::other(format!("Unverified update volume: {error:?}")))?;
    Ok(handles)
}

pub(super) fn pin_local_path(path: &Path) -> io::Result<Vec<File>> {
    // Repair reads the running image, not a listing or the ACL of every ancestor.
    pin_chain(path, |part| {
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_TRAVERSE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(part)?;
        super::check_type(&file, true)?;
        Ok(file)
    })
}

fn pin_chain(path: &Path, open: impl Fn(&Path) -> io::Result<File>) -> io::Result<Vec<File>> {
    let mut chain = path.ancestors().collect::<Vec<_>>();
    chain.reverse();
    let root = chain.first().filter(|root| {
        let mut parts = root.components();
        matches!(parts.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
            && parts.next() == Some(Component::RootDir)
            && parts.next().is_none()
    }).ok_or_else(|| denied("Update path is not on a local drive"))?;
    if unsafe { GetDriveTypeW(wide(root.as_os_str()).as_ptr()) } != DRIVE_FIXED
        || path.components().any(|component| match component {
            Component::Prefix(_) | Component::RootDir => false,
            Component::Normal(name) => name.to_str().is_none_or(|name| {
                name.ends_with(['.', ' '])
                    || name.contains([':', '"', '<', '>', '|', '?', '*', '\r', '\n', '\0'])
            }),
            _ => true,
        })
    {
        return Err(denied("Update path is not a fixed, ordinary drive path"));
    }
    let handles = chain
        .into_iter()
        .map(open)
        .collect::<io::Result<Vec<_>>>()?;
    let directory = handles
        .last()
        .ok_or_else(|| denied("Missing directory handle"))?;
    let mut buffer = vec![0u16; 32_768];
    let length = unsafe {
        GetFinalPathNameByHandleW(
            directory.as_raw_handle().cast(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    let resolved = String::from_utf16(&buffer[..length]).map_err(io::Error::other)?;
    if !resolved
        .strip_prefix(r"\\?\")
        .zip(path.to_str())
        .is_some_and(|(resolved, path)| resolved.eq_ignore_ascii_case(path))
    {
        return Err(denied("Update path uses a redirected drive or alias"));
    }
    Ok(handles)
}

pub(super) fn pin_file(path: &Path, account: Option<&str>) -> io::Result<File> {
    let file = pin(path, false, false, false, account)?;
    single_link(&file)?;
    Ok(file)
}

pub(super) fn single_link(file: &File) -> io::Result<()> {
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { info.assume_init() }.nNumberOfLinks != 1 {
        return Err(denied("Update target has multiple hard links"));
    }
    Ok(())
}

fn pin(
    path: &Path,
    directory: bool,
    ancestor: bool,
    private: bool,
    account: Option<&str>,
) -> io::Result<File> {
    let access = if directory {
        READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_TRAVERSE
    } else {
        FILE_GENERIC_READ
    };
    let flags = FILE_FLAG_OPEN_REPARSE_POINT
        | if directory {
            FILE_FLAG_BACKUP_SEMANTICS
        } else {
            0
        };
    let sharing = FILE_SHARE_READ | if directory { FILE_SHARE_WRITE } else { 0 };
    let file = OpenOptions::new()
        .access_mode(access)
        .custom_flags(flags)
        .share_mode(sharing)
        .open(path)?;
    super::check_type(&file, directory)?;
    verify_acl(&file, ancestor, private, account)?;
    Ok(file)
}

fn verify_acl(file: &File, ancestor: bool, private: bool, account: Option<&str>) -> io::Result<()> {
    let (mut owner, mut dacl) = (null_mut(), null_mut());
    let mut descriptor = Descriptor(null_mut());
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor.0,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    if owner.is_null() || dacl.is_null() || !trusted(owner, private, account) {
        return Err(denied("Update path owner or DACL is not trusted"));
    }
    if private {
        let (mut control, mut revision) = (0, 0);
        if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0
            || control & SE_DACL_PROTECTED == 0
        {
            return Err(denied("Update work ACL is not protected from inheritance"));
        }
    }
    let mut info = MaybeUninit::<ACL_SIZE_INFORMATION>::uninit();
    if unsafe {
        GetAclInformation(
            dacl,
            info.as_mut_ptr().cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut secure_inheritance = false;
    for index in 0..unsafe { info.assume_init() }.AceCount {
        let mut raw = null_mut();
        if unsafe { GetAce(dacl, index, &mut raw) } == 0 || raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let header = unsafe { &*raw.cast::<ACE_HEADER>() };
        let inherit_only = header.AceFlags & INHERIT_ONLY_ACE != 0;
        if header.AceType == ACCESS_DENIED_ACE_TYPE || (ancestor && inherit_only) {
            continue;
        }
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE
            || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>()
        {
            return Err(denied("Unsupported update ACL entry"));
        }
        let ace = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
        let sid = (&ace.SidStart as *const u32).cast_mut().cast();
        if ace.Mask == READ_CONTROL && unsafe { IsWellKnownSid(sid, WinCreatorOwnerRightsSid) } != 0
        {
            let inheritable = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
            secure_inheritance |= header.AceFlags & inheritable == inheritable;
            continue;
        }
        let creator =
            inherit_only && !private && unsafe { IsWellKnownSid(sid, WinCreatorOwnerSid) } != 0;
        if !creator && !trusted(sid, private, account) && (private || writable(ace.Mask, ancestor))
        {
            return Err(denied(
                "Update path can be modified by an unrelated account",
            ));
        }
    }
    if private && !secure_inheritance {
        return Err(denied(
            "Update work children would inherit implicit owner rights",
        ));
    }
    Ok(())
}

fn writable(mask: u32, ancestor: bool) -> bool {
    let mut writes = GENERIC_ALL
        | GENERIC_WRITE
        | DELETE
        | WRITE_DAC
        | WRITE_OWNER
        | FILE_WRITE_ATTRIBUTES
        | FILE_WRITE_EA
        | FILE_DELETE_CHILD;
    if !ancestor {
        writes |= FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY;
    }
    mask & writes != 0
}

fn trusted(sid: PSID, private: bool, account: Option<&str>) -> bool {
    if unsafe {
        IsWellKnownSid(sid, WinLocalSystemSid) != 0
            || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
    } {
        return true;
    }
    let mut string = null_mut();
    if private || unsafe { ConvertSidToStringSidW(sid, &mut string) } == 0 || string.is_null() {
        return false;
    }
    let trusted = unsafe { wide_string(string) }
        .is_ok_and(|sid| sid == TRUSTED_INSTALLER || account == Some(sid.as_str()));
    unsafe { LocalFree(string.cast()) };
    trusted
}

pub(super) struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    pub(super) fn new(sddl: &str) -> io::Result<Self> {
        let mut descriptor = Self(null_mut());
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(sddl.as_ref()).as_ptr(),
                1,
                &mut descriptor.0,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(descriptor)
    }

    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0.cast()) };
        }
    }
}

unsafe fn wide_string(input: *const u16) -> io::Result<String> {
    let mut length = 0;
    while unsafe { *input.add(length) } != 0 {
        length += 1;
    }
    String::from_utf16(unsafe { std::slice::from_raw_parts(input, length) })
        .map_err(io::Error::other)
}

fn denied(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}

#[cfg(test)]
pub(super) fn create_test_user_directory(path: &Path, account: &str) {
    // CI's TEMP can sit under an unrelated owner or grant write access to other users.
    let descriptor = Descriptor::new(&format!("O:{account}D:P(A;OICI;FA;;;{account})")).unwrap();
    let created = unsafe {
        CreateDirectoryW(
            wide(path.as_os_str()).as_ptr(),
            &mut descriptor.attributes(),
        )
    };
    assert_ne!(created, 0, "{}", io::Error::last_os_error());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_descriptors_are_valid_and_network_paths_are_rejected() {
        assert!(Descriptor::new(PRIVATE).is_ok());
        assert!(Descriptor::new(EVENTS).is_ok());
        assert!(pin_directories(Path::new(r"\\server\share"), None).is_err());
    }

    #[test]
    fn a_per_user_update_target_is_accepted_only_for_its_own_account() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join("install");
        let account = crate::app_update::windows_session::current_account().unwrap();
        create_test_user_directory(&path, &account);
        // Check the fixture directory itself, not TEMP's ancestors.
        pin(&path, true, false, false, Some(&account)).unwrap();
        for account in [Some("S-1-5-7"), None] {
            assert_eq!(
                pin(&path, true, false, false, account).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        assert!(pin_directories(&path, None).is_err());
    }

    #[test]
    fn acl_ancestor_exceptions_do_not_allow_mutating_existing_children() {
        assert!(!writable(FILE_ADD_SUBDIRECTORY, true));
        assert!(writable(FILE_ADD_SUBDIRECTORY, false));
        assert!(writable(FILE_DELETE_CHILD | WRITE_DAC, true));
        assert!(writable(FILE_WRITE_ATTRIBUTES | FILE_WRITE_EA, true));
    }
}
