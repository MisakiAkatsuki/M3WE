//! Geometry and shading data for compositing, in the output camera's pixels.
//! Numerical maps never go through color conversion or beauty premultiplication.
use super::*;
use rayon::prelude::*;
use std::{
    io::{BufWriter, Write},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderMap {
    Normal,
    WorldNormal,
    Depth,
    DepthExr,
    Albedo,
    ObjectId,
    MaterialId,
    Uv,
    Position,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MapOutput {
    pub passes: Vec<RenderMap>,
    pub near: f32,
    pub far: f32,
}
impl Default for MapOutput {
    fn default() -> Self {
        Self {
            passes: vec![],
            near: 0.,
            far: 100.,
        }
    }
}
impl MapOutput {
    pub(crate) fn check(&self) -> Result<()> {
        let mut used = std::collections::HashSet::new();
        ensure!(
            self.passes.iter().all(|p| used.insert(*p)),
            "同じマップが重複しています"
        );
        ensure!(
            self.near.is_finite()
                && self.far.is_finite()
                && self.near >= 0.
                && self.far > self.near,
            "デプスの遠点は近点より大きな値を指定してください"
        );
        Ok(())
    }
}
impl RenderMap {
    pub(super) fn group(self) -> u32 {
        match self {
            Self::Normal | Self::Depth | Self::DepthExr => 0,
            Self::ObjectId | Self::MaterialId => 1,
            Self::Position => 2,
            Self::Uv => 3,
            Self::WorldNormal => 4,
            Self::Albedo => 5,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::WorldNormal => "world_normal",
            Self::Depth => "depth",
            Self::DepthExr => "depth_z",
            Self::Albedo => "albedo",
            Self::ObjectId => "object_id",
            Self::MaterialId => "material_id",
            Self::Uv => "uv",
            Self::Position => "position",
        }
    }
    pub(super) fn extension(self) -> &'static str {
        match self {
            Self::DepthExr | Self::Uv | Self::Position => "exr",
            _ => "png",
        }
    }
    pub(super) fn path(
        self,
        job: &Job,
        path: &Path,
        frame: u32,
        digits: usize,
        folder: bool,
    ) -> PathBuf {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let (key, ext) = (self.name(), self.extension());
        if job.still() {
            return path.with_file_name(format!("{stem}_{key}.{ext}"));
        }
        let dir = if folder {
            path.join("maps")
        } else {
            path.with_file_name(format!("{stem}_maps"))
        };
        dir.join(key).join(format!("{key}_{frame:0digits$}.{ext}"))
    }
}

type Samples = Arc<Vec<[f32; 4]>>;
#[derive(Default)]
pub(super) struct MapCache(Option<(u32, Samples)>);
pub(super) struct Data {
    samples: Samples,
    width: u32,
    height: u32,
    layer: RenderMap,
    near: f32,
    far: f32,
}
impl MapCache {
    pub(super) fn read(
        &mut self,
        surface: &mut Surface,
        poses: &[scene::Pose],
        settings: &MapOutput,
        layer: RenderMap,
    ) -> Result<Data> {
        let (width, height) = (surface.width, surface.height);
        let group = layer.group();
        if self.0.as_ref().is_none_or(|(id, _)| *id != group) {
            self.0 = None;
            let raw = if let Some(r) = surface.renderer.as_mut() {
                r.surface_map(poses, width, height, group)?
            } else {
                vec![[0.; 4]; width as usize * height as usize]
            };
            self.0 = Some((group, Arc::new(raw)));
        }
        Ok(Data {
            samples: self.0.as_ref().unwrap().1.clone(),
            width,
            height,
            layer,
            near: settings.near,
            far: settings.far,
        })
    }
}
fn color_id(id: u32) -> [u8; 4] {
    // An odd multiplier permutes all 24-bit IDs. Black is reserved for 0.
    let n = id.wrapping_mul(0x9e3779);
    [
        (n >> 16) as u8,
        (n >> 8) as u8,
        n as u8,
        if id == 0 { 0 } else { 255 },
    ]
}
fn byte(v: f32) -> u8 {
    (v.clamp(0., 1.) * 255.).round() as u8
}

impl Data {
    fn depth(&self, z: f32) -> f32 {
        if z <= 0. {
            0.
        } else {
            ((self.far - z) / (self.far - self.near)).clamp(0., 1.)
        }
    }
    fn color(&self, p: [f32; 4]) -> [u8; 4] {
        let [x, y, z, a] = p;
        use RenderMap::*;
        match self.layer {
            Depth | DepthExr => {
                let l = byte(self.depth(a));
                [l, l, l, 255]
            }
            _ if a <= 0. => [0; 4],
            Normal | WorldNormal => [
                byte(x * 0.5 + 0.5),
                byte(y * 0.5 + 0.5),
                byte(z * 0.5 + 0.5),
                255,
            ],
            Albedo => [byte(x), byte(y), byte(z), byte(a)],
            ObjectId => color_id(x as u32),
            MaterialId => color_id(y as u32),
            Uv => [byte(x.rem_euclid(1.)), byte(y.rem_euclid(1.)), 0, 255],
            Position => [
                byte(x / 40. + 0.5),
                byte(y / 40. + 0.5),
                byte(z / 40. + 0.5),
                255,
            ],
        }
    }
    fn rgba(&self, preview: bool) -> Vec<u8> {
        let mut out = vec![0; self.samples.len() * 4];
        out.par_chunks_mut(4)
            .zip(self.samples.par_iter())
            .for_each(|(dst, &p)| {
                let [r, g, b, a] = self.color(p);
                if preview {
                    let pre = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
                    dst.copy_from_slice(&[pre(b), pre(g), pre(r), a]);
                } else {
                    dst.copy_from_slice(&[r, g, b, a]);
                }
            });
        out
    }
    pub(super) fn preview(&self) -> Vec<u8> {
        self.rgba(true)
    }
    /// Unmapped, positive camera-space Z. Zero is reserved for an empty pixel.
    /// Independent of the grayscale preview, for compositors comparing depths.
    pub(super) fn camera_depth(&self) -> Vec<u8> {
        let mut dst = Vec::with_capacity(self.samples.len() * 4);
        for p in self.samples.iter() {
            dst.extend_from_slice(&p[3].max(0.).to_le_bytes());
        }
        dst
    }
    pub(super) fn save(&self, path: &Path) -> Result<()> {
        use exr::prelude::{Encoding, Image, SpecificChannels, Vec2, WritableImage};
        use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
        let mut writer = BufWriter::new(fs::File::create_new(path)?);
        let (w, h) = (self.width, self.height);
        let size = (w as usize, h as usize);
        match self.layer {
            RenderMap::Depth => {
                let depth: Vec<u16> = self
                    .samples
                    .par_iter()
                    .map(|p| (self.depth(p[3]) * 65535.).round() as u16)
                    .collect();
                PngEncoder::new(&mut writer).write_image(
                    bytemuck::cast_slice(&depth),
                    w,
                    h,
                    ExtendedColorType::L16,
                )?;
            }
            RenderMap::DepthExr => {
                let channels = SpecificChannels::build()
                    .with_channel("R")
                    .with_channel("G")
                    .with_channel("B")
                    .with_channel("Z")
                    .with_pixel_fn(|Vec2(x, y): Vec2<usize>| {
                        let z = self.samples[x + y * size.0][3];
                        (z, z, z, z)
                    });
                Image::from_encoded_channels(size, Encoding::FAST_LOSSLESS, channels)
                    .write()
                    .to_buffered(&mut writer)?;
            }
            RenderMap::Position | RenderMap::Uv => {
                let channels = SpecificChannels::rgba(|Vec2(x, y): Vec2<usize>| {
                    let [r, g, b, a] = self.samples[x + y * size.0];
                    (r, g, b, a)
                });
                Image::from_encoded_channels(size, Encoding::FAST_LOSSLESS, channels)
                    .write()
                    .to_buffered(&mut writer)?;
            }
            _ => PngEncoder::new(&mut writer).write_image(
                &self.rgba(false),
                w,
                h,
                ExtendedColorType::Rgba8,
            )?,
        }
        writer.flush()?;
        Ok(())
    }
}
