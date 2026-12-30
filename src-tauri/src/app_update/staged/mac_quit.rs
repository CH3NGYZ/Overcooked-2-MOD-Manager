//! Extend each desktop process's delegate for Quit actions that bypass window close.
//! AppKit caches which delegate methods exist, so reattach the same instance
//! after adding the optional selector.

use objc2::runtime::{AnyObject, AnyProtocol, Bool, Imp, Sel};
use objc2::{MainThreadMarker, ffi, sel};
use objc2_app_kit::{NSApp, NSApplication, NSApplicationTerminateReply};
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter};

static APP: OnceLock<AppHandle> = OnceLock::new();

type ShouldTerminate =
    extern "C-unwind" fn(&AnyObject, Sel, &NSApplication) -> NSApplicationTerminateReply;

pub(crate) fn install(app: &AppHandle) -> tauri::Result<()> {
    if APP.get().is_some() {
        return Ok(());
    }
    install_hook(should_terminate)?;
    let _ = APP.set(app.clone());
    Ok(())
}

pub(crate) fn install_renderer() -> tauri::Result<()> {
    install_hook(renderer_should_terminate)
}

fn install_hook(handler: ShouldTerminate) -> tauri::Result<()> {
    let main_thread = MainThreadMarker::new()
        .ok_or_else(|| std::io::Error::other("macOS quit hook requires the main thread"))?;
    let native_app = NSApp(main_thread);
    let delegate = native_app
        .delegate()
        .ok_or_else(|| std::io::Error::other("macOS application delegate is missing"))?;
    let object: &AnyObject = delegate.as_ref();
    let class = object.class();
    let selector = sel!(applicationShouldTerminate:);
    if class.instance_method(selector).is_some() {
        return Err(std::io::Error::other("macOS delegate already handles quit requests").into());
    }
    let protocol = AnyProtocol::get(c"NSApplicationDelegate")
        .ok_or_else(|| std::io::Error::other("macOS application delegate protocol is missing"))?;
    let method =
        unsafe { ffi::protocol_getMethodDescription(protocol, selector, Bool::NO, Bool::YES) };
    if method.types.is_null()
        || !unsafe {
            ffi::class_addMethod(
                std::ptr::from_ref(class).cast_mut(),
                selector,
                std::mem::transmute::<ShouldTerminate, Imp>(handler),
                method.types,
            )
        }
        .as_bool()
    {
        return Err(std::io::Error::other("cannot register the macOS quit hook").into());
    }
    native_app.setDelegate(None);
    native_app.setDelegate(Some(&delegate));
    Ok(())
}

extern "C-unwind" fn renderer_should_terminate(
    _delegate: &AnyObject,
    _selector: Sel,
    _sender: &NSApplication,
) -> NSApplicationTerminateReply {
    if oc2_native::intercept_quit() {
        NSApplicationTerminateReply::TerminateCancel
    } else {
        NSApplicationTerminateReply::TerminateNow
    }
}

extern "C-unwind" fn should_terminate(
    _delegate: &AnyObject,
    _selector: Sel,
    _sender: &NSApplication,
) -> NSApplicationTerminateReply {
    if let Some(app) = APP.get()
        && let Err(error) = app.emit("app-quit-requested", ())
    {
        log::error!("无法请求关闭管理器：{error}");
    }
    NSApplicationTerminateReply::TerminateCancel
}
