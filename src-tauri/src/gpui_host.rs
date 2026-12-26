//! GPUI and Tao both own the platform's main event loop. Keep the existing
//! single-instance, updater and verification windows in the host. The same
//! executable starts a renderer with two private, inherited pipes.
mod catalog;
mod dispatch;
mod document;
mod map_status;
mod profile;
mod publish;
mod thumbnails;

pub(crate) use profile::PreviousInstall;

use oc2_native::protocol::{Message, RENDERER_ARG, Request, read_frame, write_frame};
use std::{
    io::{self, BufReader, BufWriter},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use tauri::{AppHandle, Listener, Manager, Runtime};

type Output = mpsc::Sender<Message>;

struct Renderer(AtomicBool);

pub(crate) fn active<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<Renderer>()
        .is_some_and(|state| state.0.load(Ordering::Acquire))
}

pub(crate) fn start(app: &AppHandle) -> io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg(RENDERER_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut writer = BufWriter::new(child.stdin.take().unwrap());
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let (output, messages) = mpsc::channel();
    app.manage(Renderer(AtomicBool::new(true)));
    let mut subscriptions = vec![];
    for name in [
        "manager-activate",
        "app-quit-requested",
        "game-state-changed",
        "data-provider-changed",
        "local-mods-changed",
        "mod-change-recovery-changed",
        "recycle-bin-changed",
        "level-sets-changed",
        "level-set-scan-progress",
        "level-set-zip-progress",
        "level-set-compression-progress",
        "developer-assets-changed",
        "preferred-ip-status",
        "diychef-files-changed",
    ] {
        let output = output.clone();
        subscriptions.push(app.listen(name, move |event| {
            if let Ok(value) = serde_json::from_str(event.payload()) {
                let _ = output.send(Message::Event {
                    name: name.into(),
                    value,
                });
            }
        }));
    }

    // Disk operations, channel callbacks and the UI thread must never block
    // behind a full OS pipe. Only this thread performs writes.
    std::thread::spawn(move || {
        for message in messages {
            if write_frame(&mut writer, &message).is_err() {
                break;
            }
        }
    });
    let handle = app.clone();
    std::thread::spawn(move || {
        while let Ok(request) = read_frame::<Request>(&mut reader) {
            dispatch::dispatch(handle.clone(), request, output.clone());
        }
        for subscription in subscriptions {
            handle.unlisten(subscription);
        }
        drop(output);
        let status = child.wait();
        // Normal exit is owned by commands::system::exit_app. Never leave
        // an invisible manager behind if the renderer stops unexpectedly.
        log::warn!("GPUI 窗口意外退出，尝试打开兼容界面：{status:?}");
        #[cfg(target_os = "macos")]
        let _ = handle.set_activation_policy(tauri::ActivationPolicy::Regular);
        // WebView2 construction must not synchronously wait on the Tao event
        // loop from within one of its own callbacks. Keep observers alive
        // through the transition until the replacement window exists.
        let restored = crate::main_webview::create(&handle);
        handle.state::<Renderer>().0.store(false, Ordering::Release);
        if let Err(error) = restored {
            log::error!("无法恢复管理器窗口：{error}");
            crate::request_guarded_exit(handle);
            return;
        }
        crate::set_initial_window_size(&handle);
        crate::present_startup_window(&handle);
    });
    Ok(())
}
