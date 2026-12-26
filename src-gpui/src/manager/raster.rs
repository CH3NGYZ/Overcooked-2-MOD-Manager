//! Rasterize labels and diagrams with the same font fallback on both platforms.
//! A document can never authorize loading a local file or an embedded image.
use image::{ImageFormat, ImageReader, Limits, imageops};
use resvg::{tiny_skia, usvg};
use std::io::Cursor;
use std::sync::{Arc, LazyLock};

static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut db = usvg::fontdb::Database::new();
    db.load_system_fonts();
    for family in [
        "PingFang SC",
        "Microsoft YaHei",
        "Noto Sans CJK SC",
        "Segoe UI",
        "Helvetica",
        "DejaVu Sans",
    ] {
        if db
            .faces()
            .any(|face| face.families.iter().any(|(name, _)| name == family))
        {
            db.set_sans_serif_family(family);
            break;
        }
    }
    Arc::new(db)
});

pub(super) fn tree(svg: &str) -> Option<usvg::Tree> {
    let options = usvg::Options {
        fontdb: FONTS.clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    usvg::Tree::from_str(svg, &options).ok()
}

// Keep a full page of figures small enough to display on a laptop. Only a
// normalized PNG crosses the host pipe, never XML or animated image frames.
const WIDTH: u32 = 1200;
const HEIGHT: u32 = 1600;

pub(super) fn vector(svg: &str) -> Option<Vec<u8>> {
    let svg = tree(svg)?;
    let size = svg.size();
    let scale = (WIDTH as f32 / size.width())
        .min(HEIGHT as f32 / size.height())
        .min(3.);
    let mut pixels = tiny_skia::Pixmap::new(
        ((size.width() * scale).ceil() as u32).clamp(1, WIDTH),
        ((size.height() * scale).ceil() as u32).clamp(1, HEIGHT),
    )?;
    resvg::render(
        &svg,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixels.as_mut(),
    );
    pixels.encode_png().ok()
}

pub fn document_image(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") {
        if bytes.len() > 512 * 1024 {
            return None;
        }
        return vector(std::str::from_utf8(bytes).ok()?);
    }
    let format = image::guess_format(bytes).ok()?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return None;
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(64 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    let mut image = reader.decode().ok()?;
    if image.width() > WIDTH || image.height() > HEIGHT {
        image = image.resize(WIDTH, HEIGHT, imageops::FilterType::Triangle);
    }
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_dimensions_are_bounded_and_svg_references_are_not_resolved() {
        let bytes = document_image(br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4000" height="40">
          <image width="4000" height="40" xlink:href="file:///missing.png"/>
          <rect x="0" y="0" height="40" width="40" fill="red"/>
        </svg>"#).unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (WIDTH, 12));
        assert_eq!(image.get_pixel(3, 4).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(400, 4).0, [0; 4]);
        assert!(document_image(&bytes).is_some());
        assert!(document_image(b"<html>invalid</html>").is_none());
        assert!(document_image(b"GIF89a").is_none());
    }
}
