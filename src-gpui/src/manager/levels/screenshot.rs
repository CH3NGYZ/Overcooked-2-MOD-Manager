//! Render the selected wave and its recipes independently of the window size,
//! scroll position and display scale. Never embed bundle data in SVG attributes
//! or let the SVG loader resolve images from the filesystem.
use super::{Image, Sheet, controls::Palette};
use ::image::{ImageFormat, ImageReader, Limits, RgbaImage, imageops};
use resvg::tiny_skia;
use std::{fmt::Write, io::Cursor};

const WIDTH: u32 = 1056;
const MAX_HEIGHT: u32 = 16_384;

fn escape(input: &str) -> String {
    input
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn label(
    svg: &mut String,
    value: &str,
    x: u32,
    mut y: u32,
    width: u32,
    size: u32,
    color: u32,
) -> Option<u32> {
    let mut line = String::new();
    let mut used = 0;
    let mut flush = |line: &str| -> Option<()> {
        y += size + 10;
        if y > MAX_HEIGHT {
            return None;
        }
        write!(svg, r##"<text x="{x}" y="{y}" fill="#{color:06x}" font-size="{size}" font-family="sans-serif">{}</text>"##, escape(line)).ok()
    };
    for ch in value.chars() {
        let step = if ch.is_ascii() && !ch.is_uppercase() {
            size * 3 / 5
        } else {
            size
        };
        if used + step > width || ch == '\n' {
            flush(&line)?;
            line.clear();
            used = 0;
        }
        if !ch.is_control() {
            line.push(ch);
            used += step;
        }
    }
    if !line.is_empty() {
        flush(&line)?;
    }
    Some(y)
}

fn overlay(out: &mut RgbaImage, image: &Image, x: u32, y: u32, w: u32, h: u32) {
    let mut reader = ImageReader::with_format(Cursor::new(image.bytes()), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let Ok(decoded) = reader.decode() else { return };
    let photo = decoded.resize(w, h, imageops::FilterType::Triangle);
    imageops::overlay(
        out,
        &photo,
        i64::from(x + (w - photo.width()) / 2),
        i64::from(y + (h - photo.height()) / 2),
    );
}

pub(super) fn compose(sheet: &Sheet, colors: Palette) -> Option<Vec<u8>> {
    let mut svg = String::new();
    let mut y = label(&mut svg, &sheet.title, 30, 14, WIDTH - 60, 38, colors.text)? + 28;
    let mut photos = vec![];
    if let Some(image) = &sheet.image {
        photos.push((image, 30, y, WIDTH - 60, 380));
        y += 396;
    }
    for (name, value) in &sheet.facts {
        let a = label(&mut svg, name, 30, y, 354, 24, colors.muted)?;
        let b = label(&mut svg, value, 400, y, WIDTH - 430, 24, colors.text)?;
        y = a.max(b) + 18;
        writeln!(
            svg,
            r##"<rect x="30" y="{y}" width="996" height="1" fill="#{:06x}"/>"##,
            colors.line
        )
        .ok()?;
    }
    for (index, recipe) in sheet.recipes.iter().enumerate() {
        y += 14;
        y = label(
            &mut svg,
            &format!("#{}   {}", index + 1, recipe.name),
            30,
            y,
            WIDTH - 60,
            26,
            colors.text,
        )? + 4;
        y = label(
            &mut svg,
            &recipe.summary,
            30,
            y,
            WIDTH - 60,
            21,
            colors.muted,
        )? + 12;
        for row in recipe.icons.chunks(12) {
            if y > MAX_HEIGHT {
                return None;
            }
            for (slot, image) in row.iter().enumerate() {
                photos.push((image, 30 + slot as u32 * 83, y, 76, 76));
            }
            y += 84;
        }
    }
    let height = y + 28;
    if height > MAX_HEIGHT {
        return None;
    }
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{height}"><rect width="100%" height="100%" fill="#{:06x}"/>{svg}</svg>"##,
        colors.card
    );
    let tree = crate::manager::raster::tree(&doc)?;
    let mut buffer = tiny_skia::Pixmap::new(WIDTH, height)?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut buffer.as_mut());
    // The background is opaque, so premultiplied RGB equals the output RGB.
    let mut output = RgbaImage::from_raw(WIDTH, height, buffer.take())?;
    for (image, x, y, w, h) in photos {
        overlay(&mut output, image, x, y, w, h);
    }
    let mut png = Cursor::new(Vec::new());
    output.write_to(&mut png, ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::levels::Recipe;

    #[test]
    fn plain_text_and_wave_details_export_without_a_cover() {
        let input = "厨房 & <image href='file:///test'/> \u{0} #1";
        assert!(!escape(input).contains('<'));
        let sheet = Sheet {
            title: input.into(),
            facts: vec![("Wave 2".into(), "3 × 12s".into())],
            recipes: vec![Recipe {
                name: "Salad".into(),
                summary: "Score 20".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let palette = Palette {
            card: 0xffffff,
            muted: 0x666666,
            text: 0,
            body: 0,
            rail: 0,
            tile: 0,
            line: 0xeeeeee,
            accent: 0,
            danger: 0,
        };
        let png = compose(&sheet, palette).unwrap();
        let image = ::image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(image.width(), WIDTH);
        assert!(image.height() > 150);
        assert!(image.pixels().any(|p| p[0] < 128));
    }
}
