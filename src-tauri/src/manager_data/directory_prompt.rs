use super::{handoff, notice};
use crate::display_path::display_path;
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::LazyLock,
};
use windows::{
    Win32::{
        Foundation::ERROR_CANCELLED,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        },
        UI::{
            Controls::{
                TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_WARNING_ICON,
                TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TaskDialogIndirect,
            },
            Shell::{
                FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, FOS_NODEREFERENCELINKS,
                FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
                SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::IDCANCEL,
        },
    },
    core::{HRESULT, PCWSTR},
};

static MESSAGES: LazyLock<serde_json::Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../src/locale/tools/dataDirectoryNative.json"
    ))
    .expect("bundled configuration directory translations")
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Issue {
    Unsafe,
    InvalidSelection,
    Unavailable,
    InvalidReplacement,
    RecoveryBlocked,
}

pub(super) enum Choice {
    Directory(PathBuf),
    Retry,
    Cancel,
}

fn message(key: &str, language: &str) -> &'static str {
    MESSAGES[key][language]
        .as_str()
        .expect("complete configuration directory translations")
}

const PICK_FOLDER: i32 = 100;
const RETRY: i32 = 101;
const START_FRESH: i32 = 102;

impl Issue {
    fn copy(self) -> (&'static str, &'static str, &'static [(i32, &'static str)]) {
        match self {
            Self::Unsafe => ("unsafeTitle", "unsafeBody", &[(PICK_FOLDER, "choose")]),
            Self::InvalidSelection => ("invalidTitle", "invalidBody", &[(PICK_FOLDER, "choose")]),
            Self::Unavailable => (
                "unavailableTitle",
                "unavailableBody",
                &[(RETRY, "retry"), (PICK_FOLDER, "chooseAnother")],
            ),
            Self::InvalidReplacement => (
                "invalidTitle",
                "invalidReplacementBody",
                &[(PICK_FOLDER, "chooseAnother"), (RETRY, "retry")],
            ),
            Self::RecoveryBlocked => ("recoveryTitle", "recoveryBody", &[]),
        }
    }
}

pub(super) fn choose(source: &Path, issue: Issue) -> Choice {
    let language = notice::system_language().unwrap_or("en");
    let (title, body, actions) = issue.copy();
    let title = message(title, language);
    let body = format!("{}\n\n{}", message(body, language), display_path(source));
    if actions.is_empty() {
        handoff::show_error(&format!("{title}\n\n{body}"));
        return Choice::Cancel;
    }
    let picker_title = if matches!(issue, Issue::Unavailable | Issue::InvalidReplacement) {
        "chooseAnother"
    } else {
        "choose"
    };
    loop {
        match show(title, &body, actions, actions[0].0, language) {
            PICK_FOLDER => match pick_folder(message(picker_title, language)) {
                Ok(path) => return Choice::Directory(path),
                Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => (),
                Err(error) => {
                    eprintln!(
                        "Could not open configuration directory picker: {}",
                        error.code()
                    );
                    handoff::show_error(message("pickerFailed", language));
                    return Choice::Cancel;
                }
            },
            RETRY => return Choice::Retry,
            _ => return Choice::Cancel,
        }
    }
}

pub(super) fn confirm_fresh(root: &Path) -> bool {
    let language = notice::system_language().unwrap_or("en");
    let title = message("freshTitle", language);
    let body = format!(
        "{}\n\n{}",
        message("freshBody", language),
        display_path(root)
    );
    show(
        title,
        &body,
        &[(START_FRESH, "startFresh")],
        IDCANCEL.0,
        language,
    ) == START_FRESH
}

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value).encode_wide().chain(Some(0)).collect()
}

fn show(title: &str, body: &str, actions: &[(i32, &str)], default: i32, language: &str) -> i32 {
    let title_wide = wide(title);
    let body_wide = wide(body);
    let labels: Vec<_> = actions
        .iter()
        .map(|(_, key)| wide(message(key, language)))
        .collect();
    let buttons: Vec<_> = actions
        .iter()
        .zip(&labels)
        .map(|((id, _), label)| TASKDIALOG_BUTTON {
            nButtonID: *id,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect();
    let app_name = wide(crate::APP_DISPLAY_NAME);
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        pszWindowTitle: PCWSTR(app_name.as_ptr()),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszMainInstruction: PCWSTR(title_wide.as_ptr()),
        pszContent: PCWSTR(body_wide.as_ptr()),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: default,
        ..Default::default()
    };
    let mut selected = 0;
    if let Err(error) = unsafe { TaskDialogIndirect(&config, Some(&mut selected), None, None) } {
        eprintln!(
            "Could not show configuration directory prompt: {}",
            error.code()
        );
        handoff::show_error(&format!("{title}\n\n{body}"));
        return IDCANCEL.0;
    }
    selected
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn pick_folder(title: &str) -> windows::core::Result<PathBuf> {
    let title = wide(title);
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let _apartment = Apartment;
        let picker: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let options = picker.GetOptions()?
            | FOS_PICKFOLDERS
            | FOS_FORCEFILESYSTEM
            | FOS_PATHMUSTEXIST
            | FOS_NODEREFERENCELINKS
            | FOS_DONTADDTORECENT;
        picker.SetOptions(options)?;
        picker.SetTitle(PCWSTR(title.as_ptr()))?;
        picker.Show(None)?;
        let path = picker.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let directory = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        Ok(directory)
    }
}
