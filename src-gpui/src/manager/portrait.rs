//! Software rasterization of the host's already skinned triangle buffers.
//! The renderer has no access to Unity files or arbitrary asset paths.
use super::{Value, list, text};
use base64::Engine;
use image::{Rgba, RgbaImage};
use std::collections::HashMap;

pub(super) struct Scene {
    meshes: Vec<Mesh>,
    textures: HashMap<String, RgbaImage>,
}

struct Mesh {
    vertices: Vec<[f32; 8]>,
    indices: Vec<usize>,
    texture: String,
    cutoff: f32,
    mask: Option<[f32; 3]>,
}

fn number(value: &Value) -> Option<f32> {
    let f = value.as_f64()? as f32;
    f.is_finite().then_some(f)
}

fn geometry(source: &Value, bytes: &[u8]) -> Option<Mesh> {
    let n = source["vertex_count"].as_u64()? as usize;
    let count = source["index_count"].as_u64()? as usize;
    if n > 2_000_000 || count > 6_000_000 || count % 3 != 0 || n * 32 + count * 4 != bytes.len() {
        return None;
    }
    let mut vertices = Vec::with_capacity(n);
    for vertex in bytes[..n * 32].as_chunks::<32>().0 {
        let mut v = [0.; 8];
        for (i, bytes) in vertex.as_chunks::<4>().0.iter().enumerate() {
            v[i] = f32::from_le_bytes(*bytes);
        }
        for i in 0..2 {
            v[6 + i] = v[6 + i] * number(&source["texture_scale"][i]).unwrap_or(1.)
                + number(&source["texture_offset"][i]).unwrap_or(0.);
        }
        if !v.iter().all(|v| v.is_finite()) {
            return None;
        }
        vertices.push(v);
    }
    let mut indices = Vec::with_capacity(count);
    for bytes in bytes[n * 32..].as_chunks::<4>().0 {
        let index = u32::from_le_bytes(*bytes) as usize;
        if index >= n {
            return None;
        }
        indices.push(index);
    }
    let params = &source["material_floats"];
    let cutoff = match number(&params["_Mode"]).unwrap_or_default() as i32 {
        1 => number(&params["_Cutoff"]).unwrap_or(0.5).clamp(0., 1.),
        2 | 3 => 0.1,
        _ => 0.,
    };
    let channels = ["R", "G", "B", "A"].map(|k| number(&params[format!("_MaskColor{k}")]));
    let mask = match channels {
        [Some(r), Some(g), Some(b), Some(_)] => Some([r, g, b]),
        _ => None,
    };
    Some(Mesh {
        vertices,
        indices,
        texture: text(&source["texture_asset"]).into(),
        cutoff,
        mask,
    })
}

impl Scene {
    pub(super) fn load(scene: &Value, assets: HashMap<String, String>) -> Option<Self> {
        Self::read(scene, |key| {
            base64::engine::general_purpose::STANDARD
                .decode(assets.get(key)?)
                .ok()
        })
    }

    pub(super) fn read(
        scene: &Value,
        mut decode: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Option<Self> {
        let mut textures = HashMap::new();
        let mut meshes = vec![];
        let mut budget = 256usize * 1024 * 1024;
        for mesh in list(&scene["meshes"]) {
            let bytes = decode(text(&mesh["geometry_asset"]))?;
            budget = budget.checked_sub(bytes.len() * 2)?;
            let parsed = geometry(mesh, &bytes)?;
            let texture = &parsed.texture;
            if !texture.is_empty() && !textures.contains_key(texture) {
                let bytes = decode(texture)?;
                let reader = image::ImageReader::with_format(
                    std::io::Cursor::new(&bytes),
                    image::ImageFormat::Png,
                );
                let (width, height) = reader.into_dimensions().ok()?;
                if width == 0 || height == 0 || width > 8192 || height > 8192 {
                    return None;
                }
                budget = budget.checked_sub(width as usize * height as usize * 4)?;
                textures.insert(
                    texture.clone(),
                    image::load_from_memory(&bytes).ok()?.into_rgba8(),
                );
            }
            meshes.push(parsed);
        }
        (!meshes.is_empty()).then_some(Self { meshes, textures })
    }

    pub(super) fn render(&self, degrees: f32) -> Option<Vec<u8>> {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (sp, cp) = 0.04_f32.sin_cos();
        let project = |v: &[f32; 8]| {
            let point = |x: f32, y: f32, z: f32| {
                let depth = x * sin + z * cos;
                [x * cos - z * sin, y * cp - depth * sp, depth * cp + y * sp]
            };
            let [x, y, z] = point(v[0], v[1], v[2]);
            let [nx, ny, nz] = point(v[3], v[4], v[5]);
            [x, y, z, nx, ny, nz, v[6], v[7]]
        };
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for vertex in self.meshes.iter().flat_map(|m| &m.vertices) {
            let v = project(vertex);
            for i in 0..2 {
                lo[i] = lo[i].min(v[i]);
                hi[i] = hi[i].max(v[i]);
            }
        }
        let scale = (472. / (hi[0] - lo[0])).min(590. / (hi[1] - lo[1]));
        if !scale.is_finite() || scale <= 0. {
            return None;
        }
        let mut frame = RgbaImage::new(512, 640);
        let mut depths = vec![f32::NEG_INFINITY; 512 * 640];
        let mut work = 60_000_000usize;
        for mesh in &self.meshes {
            let texture = self.textures.get(&mesh.texture);
            let vertices = mesh
                .vertices
                .iter()
                .map(|vertex| {
                    let mut v = project(vertex);
                    v[0] = 256. + (v[0] - (lo[0] + hi[0]) * 0.5) * scale;
                    v[1] = 320. - (v[1] - (lo[1] + hi[1]) * 0.5) * scale;
                    v
                })
                .collect::<Vec<_>>();
            for face in mesh.indices.as_chunks::<3>().0 {
                let (a, b, c) = (vertices[face[0]], vertices[face[1]], vertices[face[2]]);
                let det = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
                if det.abs() < 0.0001 {
                    continue;
                }
                let range = |i: usize, max: u32| {
                    let min = a[i].min(b[i]).min(c[i]) as u32;
                    let end = a[i].max(b[i]).max(c[i]).ceil() as u32;
                    min.min(max)..end.min(max)
                };
                let xs = range(0, 512);
                let ys = range(1, 640);
                work = work.checked_sub(xs.len() * ys.len())?;
                for y in ys {
                    for x in xs.clone() {
                        let (dx, dy) = (x as f32 + 0.5 - c[0], y as f32 + 0.5 - c[1]);
                        let u = ((b[1] - c[1]) * dx + (c[0] - b[0]) * dy) / det;
                        let v = ((c[1] - a[1]) * dx + (a[0] - c[0]) * dy) / det;
                        let w = 1. - u - v;
                        if u < 0. || v < 0. || w < 0. {
                            continue;
                        }
                        let at = |i: usize| u * a[i] + v * b[i] + w * c[i];
                        let d = &mut depths[(y * 512 + x) as usize];
                        if at(2) <= *d {
                            continue;
                        }
                        let mut color = Rgba([218, 218, 218, 255]);
                        if let Some(image) = texture {
                            let tx =
                                (at(6).clamp(0., 1.) * (image.width() - 1) as f32).round() as u32;
                            let ty = ((1. - at(7)).clamp(0., 1.) * (image.height() - 1) as f32)
                                .round() as u32;
                            color = *image.get_pixel(tx, ty);
                        }
                        let alpha = color[3] as f32 / 255.;
                        if alpha < mesh.cutoff {
                            continue;
                        }
                        *d = at(2);
                        let (nx, ny, nz) = (at(3), at(4), at(5));
                        let key = (-0.37 * nx + 0.56 * ny + 0.74 * nz).max(0.);
                        let fill = (0.80 * nx + 0.27 * ny + 0.53 * nz).max(0.);
                        let rim = (0.27 * nx + 0.53 * ny - 0.80 * nz).max(0.);
                        let light = 0.64 + 0.09 * ny + 0.38 * key + 0.16 * fill + 0.22 * rim;
                        for i in 0..3 {
                            let mut channel = color[i] as f32 / 255.;
                            if let Some(mask) = mesh.mask {
                                let m = mask[i].clamp(0., 1.);
                                let tint = if m < 0.5 {
                                    2. * m * channel
                                } else {
                                    1. - 2. * (1. - m) * (1. - channel)
                                };
                                channel = alpha * channel + (1. - alpha) * tint;
                            }
                            color[i] = (channel * light * 255.).clamp(0., 255.) as u8;
                        }
                        color[3] = 255;
                        frame.put_pixel(x, y, color);
                    }
                }
            }
        }
        let mut bytes = std::io::Cursor::new(Vec::new());
        frame.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
        Some(bytes.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_invalid_mesh_data_and_draws_a_depth_tested_triangle() {
        let mesh = json!({"vertex_count":3,"index_count":3});
        let mut bytes = Vec::new();
        for position in [[-1_f32, 0., 0.], [1., 0., 0.], [0., 2., 0.]] {
            for f in position.into_iter().chain([0., 0., 1., 0., 0.]) {
                bytes.extend(f.to_le_bytes());
            }
        }
        for index in [0u32, 1, 2] {
            bytes.extend(index.to_le_bytes());
        }
        let scene = Scene {
            meshes: vec![geometry(&mesh, &bytes).unwrap()],
            textures: HashMap::new(),
        };
        let png = scene.render(-22.).unwrap();
        let frame = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(frame.get_pixel(256, 320)[3], 255);
        assert_eq!(frame.get_pixel(0, 0)[3], 0);
        bytes[104] = 3;
        assert!(geometry(&mesh, &bytes).is_none());
        bytes[104] = 2;
        bytes[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(geometry(&mesh, &bytes).is_none());
        assert!(geometry(&mesh, &[]).is_none());
    }
}
