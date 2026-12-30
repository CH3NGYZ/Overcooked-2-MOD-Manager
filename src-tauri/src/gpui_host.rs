//! GPUI and Tao both own the platform's main event loop. Keep the existing
//! single-instance, updater and verification windows in the host. The same
//! executable starts a renderer with two private, inherited pipes.
mod catalog;
mod dispatch;
mod document;
#[cfg(all(test, windows))]
mod lifecycle_tests;
mod map_status;
mod profile;
mod publish;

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
    launch(
        app,
        Command::new(std::env::current_exe()?).arg(RENDERER_ARG),
    )
}

pub(crate) fn keep_host_alive(_: &AppHandle, event: tauri::RunEvent) {
    // Closing the last auxiliary webview must not end the GPUI session. The
    // renderer and the guarded exit command own the host's lifetime instead.
    if let tauri::RunEvent::ExitRequested {
        code: None, api, ..
    } = event
    {
        api.prevent_exit();
    }
}

fn launch(app: &AppHandle, command: &mut Command) -> io::Result<()> {
    let mut child = command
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
        let mut crash = crate::commands::logs::RendererCrash::default();
        while let Ok(request) = read_frame::<Request>(&mut reader) {
            if !crash.observe(&request) {
                dispatch::dispatch(handle.clone(), request, output.clone());
            }
        }
        for subscription in subscriptions {
            handle.unlisten(subscription);
        }
        drop(output);
        let status = crash.wait(&mut child);
        handle.state::<Renderer>().0.store(false, Ordering::Release);
        let failed = match status {
            Ok(status) if status.success() => {
                log::info!("GPUI 子进程已正常退出");
                false
            }
            Ok(status) => {
                log::warn!("GPUI 子进程异常退出：{status}");
                true
            }
            Err(error) => {
                log::warn!("无法等待 GPUI 子进程退出：{error}");
                true
            }
        };
        crate::commands::system::exit_renderer_session(handle, failed);
    });
    Ok(())
}
