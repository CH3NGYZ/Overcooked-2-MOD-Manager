//! Original miniature kitchen robots for the tutorial. Exercise the same
//! indexed geometry, texture lookup and rotation path as a real chef preview.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{f32::consts::PI, sync::LazyLock};

const SHELL: u32 = 0;
const CERAMIC: u32 = 1;
const GLASS: u32 = 2;
const LIGHT: u32 = 3;
const TRIM: u32 = 4;
const STEEL: u32 = 5;
const COLORS: u32 = 6;

#[derive(Default)]
struct Model {
    vertices: Vec<[f32; 8]>,
    indices: Vec<u32>,
}

impl Model {
    fn oval(&mut self, at: [f32; 3], radius: [f32; 3], color: u32) {
        const ROWS: u32 = 10;
        const COLUMNS: u32 = 18;
        let base = self.vertices.len() as u32;
        for row in 0..=ROWS {
            let (height, width) = (PI * (row as f32 / ROWS as f32 - 0.5)).sin_cos();
            for i in 0..COLUMNS {
                let (sin, cos) = (2. * PI * i as f32 / COLUMNS as f32).sin_cos();
                let dir = [width * cos, height, width * sin];
                let [x, y, z] = std::array::from_fn(|j| at[j] + dir[j] * radius[j]);
                let normal: [f32; 3] = std::array::from_fn(|j| dir[j] / radius[j]);
                let length = normal.iter().map(|v| v * v).sum::<f32>().sqrt();
                let [nx, ny, nz] = normal.map(|x| x / length);
                self.vertices
                    .push([x, y, z, nx, ny, nz, color as f32 / (COLORS - 1) as f32, 0.]);
                if row > 0 {
                    let a = base + (row - 1) * COLUMNS + i;
                    let b = base + (row - 1) * COLUMNS + (i + 1) % COLUMNS;
                    self.indices
                        .extend([a, b, a + COLUMNS, b, b + COLUMNS, a + COLUMNS]);
                }
            }
        }
    }

    fn robot(hat: &str) -> Self {
        let mut body = Self::default();
        body.oval([0., 0.36, 0.], [0.70, 0.56, 0.59], SHELL);
        body.oval([0., 0.34, 0.27], [0.61, 0.44, 0.385], STEEL);
        body.oval([0., 0.34, 0.325], [0.575, 0.398, 0.37], GLASS);
        body.oval([0., -0.52, 0.], [0.475, 0.46, 0.37], CERAMIC);
        body.oval([0., -0.21, 0.], [0.45, 0.105, 0.36], TRIM);
        for side in [-1., 1.] {
            body.oval([side * 0.20, 0.36, 0.661], [0.065, 0.115, 0.039], LIGHT);
            body.oval([side * 0.675, 0.36, 0.], [0.11, 0.2, 0.195], STEEL);
            body.oval([side * 0.726, 0.36, 0.], [0.078, 0.144, 0.14], TRIM);
            body.oval([side * 0.49, -0.47, 0.], [0.145, 0.256, 0.155], STEEL);
            body.oval([side * 0.61, -0.58, 0.14], [0.178, 0.19, 0.19], SHELL);
            body.oval([side * 0.239, -0.99, 0.046], [0.217, 0.135, 0.265], STEEL);
            body.oval([side * 0.10, -0.46, 0.356], [0.036; 3], SHELL);
            body.oval([side * 0.10, -0.64, 0.342], [0.036; 3], SHELL);
        }
        if hat == "hat:None" {
            return body;
        }
        if hat == "hat:Baseballcap" {
            body.oval([0., 0.804, 0.], [0.618, 0.32, 0.515], SHELL);
            body.oval([0., 0.78, 0.44], [0.45, 0.044, 0.396], TRIM);
            body.oval([0., 1.116, 0.], [0.06, 0.04, 0.06], TRIM);
            return body;
        }
        if hat == "hat:Citrus" {
            body.oval([0., 0.96, 0.], [0.326, 0.308, 0.326], TRIM);
            body.oval([0.15, 1.25, 0.], [0.185, 0.049, 0.095], SHELL);
            return body;
        }
        // A scalloped toque and a coloured band.
        body.oval([0., 0.91, -0.01], [0.494, 0.287, 0.461], CERAMIC);
        body.oval([0., 0.835, -0.01], [0.492, 0.085, 0.459], TRIM);
        for x in [-0.285, 0.285] {
            body.oval([x, 1.14, -0.01], [0.30, 0.253, 0.367], CERAMIC);
        }
        body.oval([0., 1.23, 0.07], [0.342, 0.30, 0.356], CERAMIC);
        body
    }

    fn bytes(&self) -> Vec<u8> {
        self.vertices
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .chain(self.indices.iter().flat_map(|v| v.to_le_bytes()))
            .collect()
    }
}

fn model(hat: &str) -> (&'static str, &'static Model) {
    static TOQUE: LazyLock<Model> = LazyLock::new(|| Model::robot("hat:"));
    static NONE: LazyLock<Model> = LazyLock::new(|| Model::robot("hat:None"));
    static CAP: LazyLock<Model> = LazyLock::new(|| Model::robot("hat:Baseballcap"));
    static CITRUS: LazyLock<Model> = LazyLock::new(|| Model::robot("hat:Citrus"));
    match hat {
        "hat:None" => ("hat:None", &NONE),
        "hat:Baseballcap" => ("hat:Baseballcap", &CAP),
        "hat:Citrus" => ("hat:Citrus", &CITRUS),
        _ => ("hat:", &TOQUE),
    }
}

pub(super) fn scene(id: &str, hat: &str) -> Value {
    let (mesh, model) = model(hat);
    json!({"meshes":[{"vertex_count":model.vertices.len(),"index_count":model.indices.len(),
        "geometry_asset":mesh,"texture_asset":id}]})
}

fn asset(id: &str) -> Option<Vec<u8>> {
    if id.starts_with("hat:") {
        return Some(model(id).1.bytes());
    }
    let (shell, trim) = match id {
        "a" => (0x439afa, 0xffb334),
        "b" => (0xff8545, 0xf7416c),
        "c" => (0x58c598, 0xff9d35),
        _ => return None,
    };
    let colors: [u32; COLORS as usize] = [shell, 0xf3f8ff, 0x102137, 0x9ef9ff, trim, 0x445571];
    let texture = image::RgbaImage::from_fn(COLORS, 1, |x, _| {
        let [_, r, g, b] = colors[x as usize].to_be_bytes();
        image::Rgba([r, g, b, 255])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    texture.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

pub(super) fn read(id: &str) -> Value {
    json!(asset(id).map(|bytes| STANDARD.encode(bytes)))
}

pub(super) fn thumbnail(id: &str, hat: &str) -> Value {
    json!(crate::render_thumbnail(&scene(id, hat), asset).map(|bytes| STANDARD.encode(bytes)))
}
