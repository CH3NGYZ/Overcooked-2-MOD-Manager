use super::{Context, Map, Ref, V, basename, failure, int_of};
use crate::unity_assets::BundleSource;
use base64::Engine;
use image::{DynamicImage, ImageFormat, RgbaImage, imageops};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

struct SharedTextures {
    values: HashMap<String, Arc<RgbaImage>>,
    bytes: usize,
}
fn shared_textures() -> &'static Mutex<SharedTextures> {
    static CACHE: OnceLock<Mutex<SharedTextures>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(SharedTextures {
            values: HashMap::new(),
            bytes: 0,
        })
    })
}
pub(in crate::level_sets) fn clear_shared_textures() {
    if let Ok(mut cache) = shared_textures().lock() {
        cache.values.clear();
        cache.bytes = 0;
    }
}
fn number(m: &Map, k: &str) -> u32 {
    match m.get(k) {
        Some(V::Float(v)) if v.is_finite() && *v >= 0.0 => *v as u32,
        Some(V::UInt64(v)) => u32::try_from(*v).unwrap_or(u32::MAX),
        _ => int_of(m, k).max(0) as u32,
    }
}

fn stream_number(stream: &Map, field: &str) -> Option<usize> {
    match stream.get(field)? {
        V::UInt64(value) => usize::try_from(*value).ok(),
        value => usize::try_from(value.as_i64()?).ok(),
    }
}

impl Context {
    fn shared_texture_key(&self, r: Ref, stream: Option<&BundleSource>) -> Option<String> {
        let document = self.documents.get(r.file)?;
        let (path, node) = document.backing.as_ref()?;
        let stamp = self.source_stamps.get(path)?;
        let stream_stamp = match stream {
            Some(BundleSource(path, node)) => Some((path, node, self.source_stamps.get(path)?)),
            None => None,
        };
        Some(format!(
            "{path:?}|{node:?}|{stamp:?}|{stream_stamp:?}|{}",
            r.id
        ))
    }

    fn texture_stream(&self, r: Ref, name: &str) -> Option<BundleSource> {
        let owner = self.documents[r.file]
            .backing
            .as_ref()
            .map(|(path, _)| path)
            .or(self.info_path.as_ref());
        let candidates = self.streams.get(name)?;
        candidates
            .iter()
            .find(|(path, _)| Some(path) == owner)
            .or_else(|| candidates.last())
            .map(|(path, node)| BundleSource(path.clone(), node.clone()))
    }
    pub(super) fn image(&mut self, r: Ref, max_side: u32) -> Result<(String, u32, u32), String> {
        if let Some(image) = self.images.get(&(r.file, r.id, max_side)) {
            return Ok(image.clone());
        }
        let m = self.object(r)?;
        let rd = match m.get("m_RD") {
            Some(V::Map(rd)) => Some(rd),
            _ => None,
        };
        let (texture_ref, texture, rect, settings) = if let Some(rd) = rd {
            let t = self.resolve(r, rd.get("texture").ok_or_else(failure)?)?;
            (
                t,
                self.object(t)?,
                rd.get("textureRect").cloned(),
                number(rd, "settingsRaw"),
            )
        } else {
            (r, m, None, 0)
        };
        let (width, height) = crate::unity_assets::texture_dimensions(&texture)?;
        let mut raw_stream = None;
        let mut bundle_stream = None;
        if let Some(V::Map(stream)) = texture.get("m_StreamData")
            && stream.contains_key("size")
        {
            let size = stream_number(stream, "size").ok_or_else(failure)?;
            if size > 0 {
                let offset = stream_number(stream, "offset").ok_or_else(failure)?;
                let end = offset.checked_add(size).ok_or_else(failure)?;
                if size > crate::asset_bundle::MAX_BUNDLE_RANGE_BYTES {
                    return Err(failure());
                }
                let path = super::string_of(stream, "path");
                let name = basename(&path);
                if let Some(bytes) = self.raw.get(name) {
                    raw_stream = Some(bytes.get(offset..end).ok_or_else(failure)?);
                } else {
                    let source = self.texture_stream(texture_ref, name).ok_or_else(failure)?;
                    bundle_stream = Some((source, offset, size));
                }
            }
        }
        let cached = self
            .textures
            .get(&(texture_ref.file, texture_ref.id))
            .cloned();
        let shared_key = if cached.is_none() && raw_stream.is_none() {
            self.shared_texture_key(
                texture_ref,
                bundle_stream.as_ref().map(|(source, _, _)| source),
            )
        } else {
            None
        };
        let shared = shared_key.as_ref().and_then(|key| {
            shared_textures()
                .lock()
                .ok()
                .and_then(|cache| cache.values.get(key).cloned())
        });
        let decoded = if let Some(image) = cached.or(shared) {
            image
        } else {
            let inline = texture
                .get("image data")
                .or_else(|| texture.get("image_data"));
            let loaded;
            let data: &[u8] = if let Some(bytes) = raw_stream {
                bytes
            } else if let Some((source, offset, size)) = bundle_stream {
                loaded = crate::unity_assets::read_range(&source, offset, size, &mut self.blocks)?;
                &loaded
            } else if let Some(V::Bytes(bytes)) = inline {
                bytes
            } else {
                &[]
            };
            let decoded = std::sync::Arc::new(crate::unity_assets::decode_texture(&texture, data)?);
            let used: usize = self
                .textures
                .values()
                .map(|image| image.as_raw().len())
                .sum();
            if used + decoded.as_raw().len() <= 64 * 1024 * 1024 {
                self.textures
                    .insert((texture_ref.file, texture_ref.id), decoded.clone());
            }
            if let Some(key) = shared_key {
                if let Ok(mut cache) = shared_textures().lock() {
                    while cache.bytes + decoded.as_raw().len() > 64 * 1024 * 1024 {
                        let Some((old_key, old)) = cache
                            .values
                            .iter()
                            .next()
                            .map(|(key, value)| (key.clone(), value.clone()))
                        else {
                            break;
                        };
                        cache.values.remove(&old_key);
                        cache.bytes = cache.bytes.saturating_sub(old.as_raw().len());
                    }
                    if let Some(old) = cache.values.insert(key, decoded.clone()) {
                        cache.bytes = cache.bytes.saturating_sub(old.as_raw().len());
                    }
                    cache.bytes += decoded.as_raw().len();
                }
            }
            decoded
        };
        let mut image;
        if let Some(V::Map(rect)) = rect {
            let x = number(&rect, "x");
            let y = number(&rect, "y");
            let w = number(&rect, "width");
            let h = number(&rect, "height");
            if w == 0
                || h == 0
                || x.checked_add(w).is_none_or(|n| n > width)
                || y.checked_add(h).is_none_or(|n| n > height)
            {
                return Err(failure());
            }
            image = imageops::crop_imm(decoded.as_ref(), x, height - y - h, w, h).to_image();
            // Unity Sprite packing rotation (bits 2..5), with the crop already converted to top-left coordinates.
            image = match (settings >> 2) & 15 {
                0 => image,
                1 => imageops::flip_horizontal(&image),
                2 => imageops::flip_vertical(&image),
                3 => imageops::rotate180(&image),
                4 => imageops::rotate270(&image),
                _ => return Err(failure()),
            };
        } else {
            image = decoded.as_ref().clone();
        }
        // unityfs::decompress_texture already returns top-left RGBA.
        let (w, h) = image.dimensions();
        let image = DynamicImage::ImageRgba8(image);
        let image = if w > max_side || h > max_side {
            image.thumbnail(max_side, max_side)
        } else {
            image
        };
        let mut out = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut out, ImageFormat::Png)
            .map_err(|_| failure())?;
        if out.get_ref().len() > 8 * 1024 * 1024 {
            return Err(failure());
        }
        let result = (
            format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(out.into_inner())
            ),
            w,
            h,
        );
        if self.images.len() < 1024 {
            self.images.insert((r.file, r.id, max_side), result.clone());
        }
        Ok(result)
    }
}
