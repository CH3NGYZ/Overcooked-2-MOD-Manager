//! Native OC2ModHub desktop interface.
extern crate gpui_kit as gpui;
mod client;
mod locale;
mod manager;
#[cfg(target_os = "macos")]
pub use client::intercept_quit;
pub use manager::{document_image, migrate_profile, render_thumbnail};
pub mod protocol;
#[cfg(feature = "visual-check")]
pub use manager::visual_check;

use gpui_kit::{prelude::*, *};

const ICON: &[u8] = include_bytes!("../../src/assets/app-icon.png");

/// Use the host's release comparison, including four-part beta tags.
pub type ReleaseOrder = fn(&str, &str) -> Option<std::cmp::Ordering>;

// A scaled laptop display may have fewer than 1280x720 logical pixels.
// Keep the whole frame accessible, including the close and confirm buttons.
fn window_sizes(area: Size<Pixels>) -> (Size<Pixels>, Size<Pixels>) {
    let minimum = size(px(1280.).min(area.width), px(720.).min(area.height));
    let initial = size(
        (area.width * 0.8).max(minimum.width),
        (area.height * 0.8).max(minimum.height),
    );
    (minimum, initial)
}

pub fn run(release_order: ReleaseOrder, install_quit_hook: impl FnOnce() + 'static) {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            install_quit_hook();
            let (minimum, initial) = window_sizes(
                cx.primary_display()
                    .map(|display| display.visible_bounds().size)
                    .unwrap_or_else(|| size(px(1280.), px(720.))),
            );
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("OC2ModHub".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, initial, cx))),
                window_min_size: Some(minimum),
                icon: image::load_from_memory(ICON)
                    .ok()
                    .map(|v| v.into_rgba8().into()),
                ..Default::default()
            };
            let opened = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| manager::Manager::new(window, cx, release_order))
            });
            cx.spawn(async move |cx| {
                if let Err(error) = opened.await {
                    eprintln!("Cannot open OC2ModHub: {error}");
                    cx.update(|cx| finish(cx));
                }
            })
            .detach();
            cx.activate(true);
        });
}

fn finish(cx: &App) {
    #[cfg(target_os = "macos")]
    client::allow_termination();
    cx.quit();
}
