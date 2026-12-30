use crate::protocol::{Message, Request, read_frame, write_frame};
use async_channel::Receiver;
use std::io::{self, BufReader, BufWriter};
use std::sync::mpsc::{self, Sender};

#[cfg(target_os = "macos")]
static QUIT: std::sync::Mutex<Option<async_channel::WeakSender<Message>>> =
    std::sync::Mutex::new(None);

// AppKit asks synchronously, including for Quit in the Dock. Defer to the
// same draft check and guarded host shutdown as the close button. A weak
// sender is important here: host EOF must still close the input channel.
#[cfg(target_os = "macos")]
pub fn intercept_quit() -> bool {
    let Some(sender) = QUIT
        .lock()
        .ok()
        .and_then(|channel| channel.as_ref()?.upgrade())
    else {
        return false;
    };
    let event = Message::Event {
        name: "app-quit-requested".into(),
        value: serde_json::Value::Null,
    };
    match sender.try_send(event) {
        Ok(()) => true,
        Err(async_channel::TrySendError::Full(event)) => {
            std::thread::spawn(move || {
                let _ = sender.send_blocking(event);
            });
            true
        }
        Err(_) => false,
    }
}

#[cfg(target_os = "macos")]
pub fn allow_termination() {
    if let Ok(mut channel) = QUIT.lock() {
        *channel = None;
    }
}

pub fn connect() -> (Sender<Request>, Receiver<Message>) {
    let (requests, outgoing) = mpsc::channel();
    let (incoming, messages) = async_channel::bounded(128);
    #[cfg(target_os = "macos")]
    if let Ok(mut channel) = QUIT.lock() {
        *channel = Some(incoming.downgrade());
    }
    std::thread::spawn(move || {
        let mut writer = BufWriter::new(io::stdout().lock());
        for request in outgoing {
            if write_frame(&mut writer, &request).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let mut reader = BufReader::new(io::stdin().lock());
        while let Ok(message) = read_frame(&mut reader) {
            if incoming.send_blocking(message).is_err() {
                break;
            }
        }
    });
    (requests, messages)
}
