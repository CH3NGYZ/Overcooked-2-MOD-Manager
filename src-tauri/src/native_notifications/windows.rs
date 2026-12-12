use super::Submission;
use crate::file_metadata::FileIdentity;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::{APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::GetCurrentApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{FOLDERID_CommonPrograms, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, SLGP_RAWPATH, ShellLink};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR};

struct Runtime;

impl Drop for Runtime {
    fn drop(&mut self) {
        // Paired with the successful initialization on this worker thread.
        unsafe { RoUninitialize() };
    }
}

fn take_shell_string(value: PWSTR) -> OsString {
    // These APIs return a null-terminated COM-allocated string.
    let text = unsafe { OsString::from_wide(value.as_wide()) };
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    text
}

fn programs_folder(folder: &GUID) -> windows::core::Result<PathBuf> {
    let path = unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None) }?;
    Ok(take_shell_string(path).into())
}

fn link_matches(path: &Path, id: &str, executable: &FileIdentity) -> windows::core::Result<bool> {
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
    let persist: IPersistFile = link.cast()?;
    let path = HSTRING::from(path.as_os_str());
    unsafe { persist.Load(PCWSTR(path.as_ptr()), STGM_READ) }?;
    // Read the target without resolving the link or launching anything.
    let mut target = vec![0; 32_768];
    unsafe { link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32) }?;
    let length = target.iter().position(|&unit| unit == 0).unwrap_or(0);
    if length == 0 {
        return Ok(false);
    }
    let target = PathBuf::from(OsString::from_wide(&target[..length]));
    if !target.is_absolute() || FileIdentity::capture(&target).ok().flatten().as_ref() != Some(executable) {
        return Ok(false);
    }
    let properties: IPropertyStore = link.cast()?;
    let mut value = unsafe { properties.GetValue(&PKEY_AppUserModel_ID) }?;
    let text = unsafe { PropVariantToStringAlloc(&value) }.map(take_shell_string);
    unsafe { PropVariantClear(&mut value) }?;
    Ok(text? == id)
}

fn has_installed_shortcut(id: &str, product: &str) -> bool {
    let Some(executable) = std::env::current_exe().ok().and_then(|path| FileIdentity::capture(&path).ok().flatten()) else {
        return false;
    };
    let shortcut = format!("{product}.lnk");
    [&FOLDERID_Programs, &FOLDERID_CommonPrograms]
        .into_iter()
        .filter_map(|folder| programs_folder(folder).ok())
        .flat_map(|path| walkdir::WalkDir::new(path).min_depth(1).follow_root_links(false))
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file() && entry.file_name().to_str().is_some_and(|name| name.eq_ignore_ascii_case(&shortcut)))
        .any(|entry| link_matches(entry.path(), id, &executable).unwrap_or(false))
}

fn submit_toast(id: &str, title: &str, body: &str) -> windows::core::Result<Submission> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
    let _runtime = Runtime;
    let mut length = 0;
    let notifier = match unsafe { GetCurrentApplicationUserModelId(&mut length, None) } {
        ERROR_INSUFFICIENT_BUFFER if length > 1 => ToastNotificationManager::CreateToastNotifier()?,
        APPMODEL_ERROR_NO_PACKAGE if has_installed_shortcut(id, title) => {
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(id))?
        }
        _ => return Ok(Submission::Unavailable),
    };
    if notifier.Setting()? != NotificationSetting::Enabled {
        return Ok(Submission::Unavailable);
    }
    notifier.Show(&ToastNotification::CreateToastNotification(&toast_content(title, body)?)?)?;
    Ok(Submission::Accepted)
}

fn toast_content(title: &str, body: &str) -> windows::core::Result<XmlDocument> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(
        "<toast><visual><binding template=\"ToastGeneric\"><text/><text/></binding></visual></toast>",
    ))?;
    let texts = xml.GetElementsByTagName(&HSTRING::from("text"))?;
    texts.Item(0)?.SetInnerText(&HSTRING::from(title))?;
    texts.Item(1)?.SetInnerText(&HSTRING::from(body))?;
    Ok(xml)
}

pub(super) fn submit(id: &str, title: &str, body: &str) -> Submission {
    submit_toast(id, title, body).unwrap_or_else(|error| {
        log::warn!("Windows 系统通知提交失败：{}", error.code());
        Submission::Failed
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_preserves_text_instead_of_interpreting_markup() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
        let _runtime = Runtime;
        let body = "C:\\配置\\a & b <文件>\n下一行";
        let xml = toast_content("MOD & 地图", body).unwrap();
        let texts = xml.GetElementsByTagName(&HSTRING::from("text")).unwrap();
        assert_eq!(texts.Item(0).unwrap().InnerText().unwrap(), "MOD & 地图");
        assert_eq!(texts.Item(1).unwrap().InnerText().unwrap(), body);
    }
}
