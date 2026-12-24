//! Never elevate shell extensions or resolve a user-controlled shortcut target.
use std::ffi::OsString;
use std::fs;
use std::os::windows::{ffi::OsStringExt, fs::MetadataExt};
use std::path::{Path, PathBuf};
use winapi::um::winnt::FILE_ATTRIBUTE_REPARSE_POINT;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    SLGP_RAWPATH, ShellLink,
};
use windows::core::{HSTRING, Interface, PCWSTR};

fn normalized_path(path: &Path) -> Option<&str> {
    let path = path.to_str()?;
    Some(
        path.strip_prefix(r"\\?\")
            .or_else(|| path.strip_prefix(r"\??\"))
            .unwrap_or(path),
    )
}

fn matches_old(target: &Path, source: &Path) -> bool {
    let Some(target) = normalized_path(target) else {
        return false;
    };
    let Some(source) = normalized_path(source) else {
        return false;
    };
    Path::new(target).is_absolute() && target.eq_ignore_ascii_case(source)
}

const MAX_SHORTCUT_ENTRIES: usize = 2048;
const MAX_SHORTCUT_DEPTH: usize = 8;

fn collect_shortcuts(
    root: &Path,
    depth: usize,
    entries_left: &mut usize,
    shortcuts: &mut Vec<PathBuf>,
) {
    if *entries_left == 0 {
        return;
    }
    let Ok(_pins) = super::protected::pin_local_path(root) else {
        return;
    };
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if *entries_left == 0 {
            return;
        }
        *entries_left -= 1;
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            continue;
        }
        if metadata.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("lnk"))
        {
            if !shortcuts.contains(&path) {
                shortcuts.push(path);
            }
        } else if depth > 0 && metadata.is_dir() {
            collect_shortcuts(&path, depth - 1, entries_left, shortcuts);
        }
    }
}

struct ComApartment(bool);

impl ComApartment {
    fn initialize() -> windows::core::Result<Self> {
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if status == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        status.ok()?;
        Ok(Self(true))
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub(super) fn repair(source: &Path, destination: &Path) -> windows::core::Result<()> {
    let _apartment = ComApartment::initialize()?;
    let mut error = None;
    for (folder, programs) in [(&FOLDERID_Programs, true), (&FOLDERID_Desktop, false)] {
        let raw = match unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None) } {
            Ok(raw) => raw,
            Err(reason) => {
                error = Some(reason);
                continue;
            }
        };
        let root = PathBuf::from(unsafe { OsString::from_wide(raw.as_wide()) });
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        if let Err(reason) = repair_folder(&root, programs, source, destination) {
            error = Some(reason);
        }
    }
    error.map_or(Ok(()), Err)
}

fn repair_folder(
    root: &Path,
    programs: bool,
    source: &Path,
    destination: &Path,
) -> windows::core::Result<()> {
    let mut candidates = vec![root.join("OC2ModManager.lnk")];
    let depth = if programs {
        candidates.push(root.join("OC2 MOD Manager").join("OC2ModManager.lnk"));
        MAX_SHORTCUT_DEPTH
    } else {
        0
    };
    // shortcut: bound discovery of renamed links; revisit if custom trees exceed the limit.
    let mut entries_left = MAX_SHORTCUT_ENTRIES;
    collect_shortcuts(root, depth, &mut entries_left, &mut candidates);
    let mut error = None;
    for path in candidates {
        if let Err(reason) = retarget(&path, source, destination) {
            error = Some(reason);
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

    const ARGUMENTS: &str = "--profile fixture";

    fn create_link(path: &Path, target: &Path) {
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.unwrap();
        let persist: IPersistFile = link.cast().unwrap();
        let name = HSTRING::from(path.as_os_str());
        let exe = HSTRING::from(target.as_os_str());
        let folder = HSTRING::from(target.parent().unwrap().as_os_str());
        let arguments = HSTRING::from(ARGUMENTS);
        unsafe {
            link.SetPath(PCWSTR(exe.as_ptr())).unwrap();
            link.SetWorkingDirectory(PCWSTR(folder.as_ptr())).unwrap();
            link.SetIconLocation(PCWSTR(exe.as_ptr()), 3).unwrap();
            link.SetArguments(PCWSTR(arguments.as_ptr())).unwrap();
            persist.Save(PCWSTR(name.as_ptr()), true).unwrap();
        }
    }

    fn assert_link(path: &Path, target: &Path, icon_index: i32) {
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.unwrap();
        let persist: IPersistFile = link.cast().unwrap();
        let name = HSTRING::from(path.as_os_str());
        let mut buffer = vec![0; 32_768];
        let read = |text: &[u16]| {
            OsString::from_wide(&text[..text.iter().position(|&unit| unit == 0).unwrap()])
        };
        let assert_path = |field: &str, text: &[u16], expected: &Path| {
            let actual = read(text);
            assert!(
                matches_old(Path::new(&actual), expected),
                "{path:?}: {field} was {actual:?}, expected {expected:?}"
            );
        };
        unsafe {
            persist.Load(PCWSTR(name.as_ptr()), STGM_READ).unwrap();
            link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
                .unwrap();
        }
        assert_path("target", &buffer, target);
        unsafe { link.GetWorkingDirectory(&mut buffer) }.unwrap();
        assert_path("working directory", &buffer, target.parent().unwrap());
        let mut index = -1;
        unsafe { link.GetIconLocation(&mut buffer, &mut index) }.unwrap();
        assert_path("icon path", &buffer, target);
        assert_eq!(index, icon_index, "{path:?}: icon index");
        unsafe { link.GetArguments(&mut buffer) }.unwrap();
        assert_eq!(
            read(&buffer).to_str(),
            Some(ARGUMENTS),
            "{path:?}: arguments"
        );
    }

    #[test]
    fn repairs_renamed_desktop_and_nested_program_links_without_touching_unrelated_links() {
        let _apartment = ComApartment::initialize().unwrap();
        // The directory pin compares against the native DOS path returned by Windows.
        let work = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("verification");
        fs::create_dir_all(&work).unwrap();
        let temporary = tempfile::Builder::new()
            .prefix("lnk-")
            .tempdir_in(work)
            .unwrap();
        let root = temporary.path();
        super::super::protected::pin_local_path(root).unwrap_or_else(|error| {
            panic!("cannot pin shortcut fixture directory {root:?}: {error}")
        });
        let nested = root.join("tools").join("games");
        let source = root.join("old").join("OC2ModManager.exe");
        let destination = root.join("new").join("OC2ModManager.exe");
        let unrelated = root.join("other.exe");
        for executable in [&source, &destination, &unrelated] {
            fs::create_dir_all(executable.parent().unwrap()).unwrap();
            fs::write(executable, b"fixture; never executed").unwrap();
        }
        fs::create_dir_all(&nested).unwrap();
        let desktop_link = root.join("My OC2.LNK");
        let menu_link = nested.join("OC2 Favorites.lnk");
        let unrelated_link = root.join("Other.lnk");
        create_link(&desktop_link, &source);
        create_link(&menu_link, &source);
        create_link(&unrelated_link, &unrelated);
        assert_link(&desktop_link, &source, 3);
        let initial_menu = fs::read(&menu_link).unwrap();
        let initial_unrelated = fs::read(&unrelated_link).unwrap();

        repair_folder(root, false, &source, &destination).unwrap();
        assert_link(&desktop_link, &destination, 0);
        assert_eq!(fs::read(&menu_link).unwrap(), initial_menu);
        repair_folder(root, true, &source, &destination).unwrap();
        assert_link(&menu_link, &destination, 0);
        assert_eq!(fs::read(&unrelated_link).unwrap(), initial_unrelated);
    }

    #[test]
    fn only_the_exact_old_manager_path_is_a_candidate() {
        let old = Path::new(r"C:\Manager\OC2ModManager.exe");
        assert!(matches_old(Path::new(r"C:\manager\OC2ModManager.exe"), old));
        assert!(matches_old(
            Path::new(r"\\?\C:\manager\OC2ModManager.exe"),
            old
        ));
        assert!(matches_old(
            old,
            Path::new(r"\??\C:\manager\OC2ModManager.exe")
        ));
        assert!(!matches_old(
            Path::new(r"D:\Manager\OC2ModManager.exe"),
            old
        ));
        assert!(!matches_old(Path::new("OC2ModManager.exe"), old));
        assert!(!matches_old(Path::new(r"C:\Manager\other.exe"), old));
    }
}
