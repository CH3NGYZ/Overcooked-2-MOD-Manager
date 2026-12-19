//! Never elevate shell extensions or resolve a user-controlled shortcut target.
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    SLGP_RAWPATH, ShellLink,
};
use windows::core::{HSTRING, Interface, PCWSTR};

fn matches_old(target: &Path, source: &Path) -> bool {
    target.is_absolute()
        && target
            .to_str()
            .zip(source.to_str())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

pub(super) fn repair(source: &Path, destination: &Path) -> windows::core::Result<()> {
    struct Runtime;
    impl Drop for Runtime {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
    let _runtime = Runtime;
    let mut error = None;
    for folder in [&FOLDERID_Programs, &FOLDERID_Desktop] {
        let raw = match unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None) } {
            Ok(raw) => raw,
            Err(reason) => {
                error = Some(reason);
                continue;
            }
        };
        let root = PathBuf::from(unsafe { OsString::from_wide(raw.as_wide()) });
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        let mut candidates = vec![root.join("OC2ModManager.lnk")];
        if folder == &FOLDERID_Programs {
            candidates.push(root.join("OC2 MOD Manager").join("OC2ModManager.lnk"));
        }
        for path in candidates {
            if let Err(reason) = retarget(&path, source, destination) {
                error = Some(reason);
            }
        }
    }
    error.map_or(Ok(()), Err)
}

fn retarget(path: &Path, source: &Path, destination: &Path) -> windows::core::Result<()> {
    let (Some(parent), Some(directory)) = (path.parent(), destination.parent()) else {
        return Ok(());
    };
    let Ok(_pins) = super::protected::pin_local_path(parent) else {
        return Ok(());
    };
    let Ok(file) = super::lock_file(path) else {
        return Ok(());
    };
    if super::protected::single_link(&file).is_err() {
        return Ok(());
    }
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
    let persist: IPersistFile = link.cast()?;
    let name = HSTRING::from(path.as_os_str());
    unsafe { persist.Load(PCWSTR(name.as_ptr()), STGM_READ) }?;
    let mut target = vec![0; 32_768];
    unsafe { link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32) }?;
    let length = target.iter().position(|&unit| unit == 0).unwrap_or(0);
    if !matches_old(Path::new(&OsString::from_wide(&target[..length])), source) {
        return Ok(());
    }
    let exe = HSTRING::from(destination.as_os_str());
    let folder = HSTRING::from(directory.as_os_str());
    unsafe {
        link.SetPath(PCWSTR(exe.as_ptr()))?;
        link.SetWorkingDirectory(PCWSTR(folder.as_ptr()))?;
        link.SetIconLocation(PCWSTR(exe.as_ptr()), 0)?;
        drop(file);
        persist.Save(PCWSTR(name.as_ptr()), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_old_manager_path_is_a_candidate() {
        let old = Path::new(r"C:\Manager\OC2ModManager.exe");
        assert!(matches_old(Path::new(r"C:\manager\OC2ModManager.exe"), old));
        assert!(!matches_old(
            Path::new(r"D:\Manager\OC2ModManager.exe"),
            old
        ));
        assert!(!matches_old(Path::new("OC2ModManager.exe"), old));
        assert!(!matches_old(Path::new(r"C:\Manager\other.exe"), old));
    }
}
