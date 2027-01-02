//! Regular Effects textures. Keep shape, actual image dimensions, and
//! resource type separate from render-target and material annotations.
use super::effect::{Tokens, assignments, num, numbers, value};
use super::*;
use g::TextureViewDimension as View;
use image::{ImageDecoder, RgbaImage, imageops};
use std::io::{Cursor, Read};
use wgpu as g;

#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    pub view: View,
    pub file: Option<PathBuf>,
    pub dims: [Option<u32>; 3],
    pub levels: u32,
    pub(super) color: channels::Color,
}
pub(super) fn format_name(input: &str) -> &str {
    input
        .strip_prefix("D3DFMT_")
        .or_else(|| input.strip_prefix("FMT_"))
        .unwrap_or(input)
}
// Where the device cannot filter, blend or resolve float32 images, preserve
// the channel count when reducing precision. Report the chosen format in the
// program trace so callers can tell whether the request was met exactly.
pub(super) fn compatible_format(fmt: g::TextureFormat, fp32: bool) -> g::TextureFormat {
    use g::TextureFormat::*;
    match fmt {
        R32Float if !fp32 => R16Float,
        Rg32Float if !fp32 => Rg16Float,
        Rgba32Float if !fp32 => Rgba16Float,
        _ => fmt,
    }
}

// Width/Height/Depth form one choice, not successive overrides.
pub(super) fn dimensions(t: Tokens, o: &Options, volume: bool) -> Result<[Option<u32>; 3]> {
    let dims = assignments(t, "Dimensions");
    let ratio = assignments(t, "ViewportRatio");
    let absolute = ["Width", "Height", "Depth"].map(|key| assignments(t, key));
    ensure!(
        usize::from(dims.is_some())
            + usize::from(ratio.is_some())
            + usize::from(absolute.iter().any(Option::is_some))
            <= 1,
        "Dimensions、ViewportRatio と Width/Height/Depth は併用できません"
    );
    ensure!(
        volume || absolute[2].is_none(),
        "Depth は 3D テクスチャ専用です"
    );
    let mut out = [None; 3];
    let size = |v: f32, ratio: bool| -> Result<u32> {
        ensure!(
            v >= 1. && f64::from(v) <= f64::from(u32::MAX) && (ratio || v.fract() == 0.),
            "テクスチャの寸法が不正です"
        );
        Ok(v as u32)
    };
    if let Some(a) = dims.or(ratio) {
        let mut v = numbers(a)?;
        if ratio.is_some() && v.len() == 1 {
            v.push(v[0]);
        }
        ensure!(
            v.len() == 2 || volume && dims.is_some() && v.len() == 3,
            "Dimensions または ViewportRatio の要素数を確認してください"
        );
        let scales = if ratio.is_some() {
            [o.w, o.h, 1]
        } else {
            [1, 1, 1]
        };
        for (i, n) in v.into_iter().enumerate() {
            out[i] = Some(size(n * scales[i] as f32, ratio.is_some())?);
        }
    } else {
        for (i, a) in absolute.into_iter().enumerate() {
            if let Some(a) = a {
                out[i] = Some(size(num(a)?, false)?);
            }
        }
    }
    Ok(out)
}
// A depth/stencil attachment is a single 2D plane. REFERENCE
// also lists int3; accept its neutral third coordinate only.
pub(super) fn depth_dimensions(ann: Tokens, o: &Options) -> Result<(u32, u32)> {
    let [w, h, d] = dimensions(ann, o, true)?;
    ensure!(d.unwrap_or(1) == 1, "深度バッファの奥行きは1です");
    let size = (w.unwrap_or(o.w), h.unwrap_or(o.h));
    ensure!(size.0.min(size.1) != 0, "深度バッファの寸法が範囲外です");
    Ok(size)
}

impl Map {
    pub fn read(ty: &str, ann: Tokens, o: &Options, file: Option<PathBuf>) -> Result<Self> {
        let actual = match ty.to_ascii_lowercase().as_str() {
            "texture2d" => "2D",
            "texture3d" => "3D",
            "texturecube" => "CUBE",
            "texture" => "",
            _ => bail!("不明なテクスチャ型 {ty}"),
        };
        let kind = value(ann, "ResourceType").to_ascii_uppercase();
        ensure!(
            actual.is_empty() || kind.is_empty() || kind == actual,
            "ResourceType とテクスチャ型が異なります"
        );
        let view = match if kind.is_empty() {
            actual
        } else {
            kind.as_str()
        } {
            "" | "2D" => View::D2,
            "3D" => View::D3,
            "CUBE" => View::Cube,
            _ => bail!("不明な ResourceType {kind}"),
        };
        let mut dims = dimensions(ann, o, view == View::D3)?;
        if view == View::Cube {
            ensure!(
                dims[0].is_none() || dims[1].is_none() || dims[0] == dims[1],
                "キューブマップは正方形の6面です"
            );
            let side = dims[0].or(dims[1]);
            dims = [side, side, Some(6)];
        }
        let levels = assignments(ann, "MipLevels")
            .or_else(|| assignments(ann, "Levels"))
            .map(num)
            .transpose()?
            .unwrap_or(0.);
        ensure!(
            levels.fract() == 0. && levels >= 0. && f64::from(levels) <= f64::from(u32::MAX),
            "MipLevels を確認してください"
        );
        // Ordinary raster files decode to RGBA8. DDS selects its actual
        // representation in Pool::load from the verified file bytes.
        let color = if file.is_some() {
            channels::Color::parse("A8B8G8R8")?
        } else {
            channels::Color::parse(&value(ann, "Format").to_ascii_uppercase())?
        };
        Ok(Self {
            view,
            file,
            dims,
            color,
            levels: levels as u32,
        })
    }
    pub fn size(&self, source: [u32; 3]) -> [u32; 3] {
        [
            self.dims[0].unwrap_or(source[0]),
            self.dims[1].unwrap_or(source[1]),
            match self.view {
                View::Cube => 6,
                View::D3 => self.dims[2].unwrap_or(source[2]),
                _ => 1,
            },
        ]
    }
}

fn u32le(bytes: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes
            .get(i..)
            .and_then(|tail| tail.get(..4))
            .context("画像のヘッダーが短すぎます")?
            .try_into()?,
    ))
}

// All sizes here are byte counts for one contiguous CPU allocation.
// Texture dimensions are checked separately, after any explicit resizing.
pub(super) fn byte_len(size: [u32; 3], stride: usize) -> Result<usize> {
    ensure!(!size.contains(&0), "画像の寸法が不正です");
    size.into_iter()
        .try_fold(stride, |n, v| n.checked_mul(v as usize))
        .filter(|&n| n <= isize::MAX as usize)
        .context("画像をメモリ上に展開できないサイズです")
}

fn buffer(len: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .context("画像用メモリを確保できません")?;
    Ok(bytes)
}

fn check_size(view: View, [w, h, n]: [u32; 3], limits: &g::Limits) -> Result<()> {
    let side = if view == View::D3 {
        limits.max_texture_dimension_3d
    } else {
        limits.max_texture_dimension_2d
    };
    ensure!(
        w.min(h).min(n) > 0
            && w.max(h) <= side
            && match view {
                View::D3 => n <= side,
                View::Cube => w == h && n == 6 && n <= limits.max_texture_array_layers,
                View::D2 => n == 1,
                _ => false,
            },
        "GPU で使用できないテクスチャ寸法です ({w} × {h} × {n}, {view:?}, 最大辺 {side})"
    );
    Ok(())
}

// Ask the backend for the actual resource. Catch allocation failure before
// an invalid texture can be used to create a view or a bind group.
pub(super) fn checked_gpu<T>(device: &g::Device, name: &str, create: impl FnOnce() -> T) -> Result<T> {
    device.push_error_scope(g::ErrorFilter::Validation);
    device.push_error_scope(g::ErrorFilter::OutOfMemory);
    let value = create();
    let memory = pollster::block_on(device.pop_error_scope());
    let validation = pollster::block_on(device.pop_error_scope());
    if let Some(e) = memory {
        bail!("FX の {name} に必要な GPU メモリを確保できません。\n{e}");
    }
    if let Some(e) = validation {
        bail!("FX の {name} をこの GPU に作成できません。\n{e}");
    }
    Ok(value)
}

pub(super) fn allocate(device: &g::Device, desc: &g::TextureDescriptor<'_>) -> Result<g::Texture> {
    let name = format!("画像 {} ({}×{} {:?})", desc.label.unwrap_or_default(), desc.size.width, desc.size.height, desc.format);
    checked_gpu(device, &name, || device.create_texture(desc))
}

pub(super) fn gpu_buffer(device: &g::Device, desc: &g::BufferDescriptor<'_>) -> Result<g::Buffer> {
    ensure!(desc.size <= device.limits().max_buffer_size,
        "{} に {} バイト必要です。この GPU のバッファは {} バイトまでです",
        desc.label.unwrap_or_default(), desc.size, device.limits().max_buffer_size);
    checked_gpu(device, desc.label.unwrap_or("FX buffer"), || device.create_buffer(desc))
}

// wgpu 24 repacks unaligned uploads with u32 row offsets. Bound an
// individual staging copy, never the texture or the sum of resident images.
fn rows_per_write(row: u32, max_buffer: u64) -> Result<u32> {
    let pitch = row
        .checked_next_multiple_of(g::COPY_BYTES_PER_ROW_ALIGNMENT)
        .filter(|&v| v != 0)
        .context("テクスチャの転送行幅が不正です")?;
    let rows = u32::try_from(max_buffer).unwrap_or(u32::MAX) / pitch;
    ensure!(rows > 0, "GPU の転送バッファに1行を格納できません");
    Ok(rows)
}

pub(super) fn upload(
    queue: &g::Queue,
    tex: &g::Texture,
    level: u32,
    [w, h, d]: [u32; 3],
    data: &[u8],
    max_buffer: u64,
) -> Result<()> {
    let stride = tex
        .format()
        .block_copy_size(None)
        .context("テクスチャ形式")?;
    ensure!(
        byte_len([w, h, d], stride as usize)? == data.len(),
        "画像のデータ長が一致しません"
    );
    let row = w
        .checked_mul(stride)
        .context("テクスチャの行幅を表現できません")?;
    let rows = rows_per_write(row, max_buffer)?;
    let mut dst = tex.as_image_copy();
    dst.mip_level = level;
    let mut z = 0;
    while z < d {
        let layers = (rows / h).max(1).min(d - z);
        let mut y = 0;
        while y < h {
            let height = rows.min(h - y);
            let start = (z as usize * h as usize + y as usize) * row as usize;
            let len = height as usize * layers as usize * row as usize;
            dst.origin = g::Origin3d { x: 0, y, z };
            queue.write_texture(
                dst,
                &data[start..start + len],
                g::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
                g::Extent3d {
                    width: w,
                    height,
                    depth_or_array_layers: layers,
                },
            );
            y += height;
        }
        z += layers;
    }
    Ok(())
}

fn decode(
    data: &[u8],
    fmt: Option<image::ImageFormat>,
    dims: [Option<u32>; 3],
    limits: &g::Limits,
) -> Result<RgbaImage> {
    let mut src = image::ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    if src.format().is_none()
        && let Some(f) = fmt
    {
        src.set_format(f)
    }
    let mut bounds = image::Limits::no_limits();
    let side = limits.max_texture_dimension_2d;
    bounds.max_image_width = dims[0].is_none().then_some(side);
    bounds.max_image_height = dims[1].is_none().then_some(side);
    src.limits(bounds);
    let decoder = src.into_decoder()?;
    let (w, h) = decoder.dimensions();
    check_size(
        View::D2,
        [dims[0].unwrap_or(w), dims[1].unwrap_or(h), 1],
        limits,
    )?;
    byte_len(
        [w, h, 1],
        usize::from(decoder.color_type().bytes_per_pixel()).max(4),
    )?;
    let image = image::DynamicImage::from_decoder(decoder)?;
    if matches!(
        image.color(),
        image::ColorType::Rgb32F | image::ColorType::Rgba32F
    ) {
        ensure!(
            image
                .as_bytes()
                .chunks_exact(4)
                .all(|b| f32::from_ne_bytes(b.try_into().unwrap()).is_finite()),
            "画像に非有限の色成分があります"
        );
    }
    Ok(image.into_rgba8())
}

// DIB starts at the information header, without the BMP file header.
fn dib(raw: &[u8], dims: [Option<u32>; 3], limits: &g::Limits) -> Result<RgbaImage> {
    let n = u32le(raw, 0)?;
    ensure!(
        matches!(n, 12 | 40 | 52 | 56 | 108 | 124) && raw.len() >= n as usize,
        "DIB のヘッダーを確認してください"
    );
    let bits = if n == 12 {
        u16::from_le_bytes([raw[10], raw[11]])
    } else {
        u16::from_le_bytes([raw[14], raw[15]])
    };
    let colors = if n == 12 { 0 } else { u32le(raw, 32)? };
    let count = if colors == 0 && bits <= 8 {
        1u32 << bits
    } else {
        colors
    };
    ensure!(
        bits > 8 || count <= 1u32 << bits,
        "DIB の色深度とパレットの件数が一致しません"
    );
    let masks = if n == 40 && u32le(raw, 16)? == 3 {
        12
    } else {
        0
    };
    let size = u32::try_from(raw.len())?
        .checked_add(14)
        .context("BMP のファイル長を表現できません")?;
    let offset = count
        .checked_mul(if n == 12 { 3 } else { 4 })
        .and_then(|bytes| bytes.checked_add(14 + n + masks))
        .filter(|&at| at <= size)
        .context("DIB のパレット領域が不正です")?;
    let mut bmp = buffer(size as usize)?;
    bmp.extend(b"BM");
    bmp.extend(size.to_le_bytes());
    bmp.extend([0; 4]);
    bmp.extend(offset.to_le_bytes());
    bmp.extend(raw);
    decode(&bmp, Some(image::ImageFormat::Bmp), dims, limits)
}

mod dds;

#[derive(Default)]
pub(super) struct Pool {
    entries: HashMap<(usize, String), (g::Texture, g::TextureView)>,
}
impl Pool {
    pub(super) fn load(
        &mut self,
        device: &g::Device,
        queue: &g::Queue,
        compiler: &compiler::Slang,
        id: usize,
        name: &str,
        map: &Map,
    ) -> Result<(g::Texture, g::TextureView)> {
        if let Some(a) = self.entries.get(&(id, name.to_owned())) {
            return Ok(a.clone());
        }
        let limits = device.limits();
        self.entries.try_reserve(1)?;
        let fp32 = device.features().contains(g::Features::FLOAT32_FILTERABLE);
        let raw;
        let (dds, raster) = if let Some(file) = &map.file {
            let mut input = fs::File::open(file)?;
            let len = input.metadata()?.len();
            ensure!(len > 0, "テクスチャのファイルが空です");
            let mut bytes = buffer(usize::try_from(len)?)?;
            input.by_ref().take(len).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 == len && input.read(&mut [0])? == 0,
                "画像の読み込み中に内容が変化しました"
            );
            raw = bytes;
            compiler.identify(file, &raw)?;
            if map.view != View::D2 || raw.starts_with(b"DDS ") {
                (Some(dds::Dds::read(&raw, map.view, fp32)?), None)
            } else {
                let img = if project::extension(file) == "dib" && !raw.starts_with(b"BM") {
                    dib(&raw, map.dims, &limits)?
                } else {
                    decode(
                        &raw,
                        image::ImageFormat::from_path(file).ok(),
                        map.dims,
                        &limits,
                    )?
                };
                drop(raw);
                (None, Some(img))
            }
        } else {
            (None, None)
        };
        let src = dds
            .as_ref()
            .map(dds::Dds::size)
            .or_else(|| raster.as_ref().map(|img| [img.width(), img.height(), 1]));
        let size = map.size(src.unwrap_or([64; 3]));
        let [w, h, n] = size;
        let volume = map.view == View::D3;
        check_size(map.view, size, &limits)?;
        let last = w.max(h).max(if volume { n } else { 1 }).ilog2() + 1;
        let count = if map.levels == 0 {
            last
        } else {
            map.levels.min(last)
        };
        let dims = |i: u32| {
            [
                (w >> i).max(1),
                (h >> i).max(1),
                if volume { (n >> i).max(1) } else { n },
            ]
        };
        let format = dds
            .as_ref()
            .map_or_else(|| compatible_format(map.color.gpu, fp32), dds::Dds::format);
        if src.is_some() {
            let stride = format.block_copy_size(None).context("テクスチャ形式")?;
            byte_len(size, stride as usize)?;
        }
        let tex = allocate(
            device,
            &g::TextureDescriptor {
                label: Some(name),
                size: g::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: n,
                },
                mip_level_count: count,
                sample_count: 1,
                dimension: if volume {
                    g::TextureDimension::D3
                } else {
                    g::TextureDimension::D2
                },
                format,
                usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        )?;
        if let Some(dds) = dds {
            dds.upload(queue, &tex, dims, limits.max_buffer_size)?;
        } else if let Some(mut img) = raster {
            for level in 0..count {
                let [width, height, _] = dims(level);
                if img.dimensions() != (width, height) {
                    // Triangle filtering uses an intermediate row of floating point pixels.
                    byte_len([img.width(), height, 1], 16)?;
                    img = imageops::resize(&img, width, height, imageops::FilterType::Triangle);
                }
                upload(
                    queue,
                    &tex,
                    level,
                    [width, height, 1],
                    &img,
                    limits.max_buffer_size,
                )?;
            }
        }
        let view = tex.create_view(&g::TextureViewDescriptor {
            dimension: Some(map.view),
            ..Default::default()
        });
        self.entries
            .insert((id, name.to_owned()), (tex.clone(), view.clone()));
        Ok((tex, view))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn texture_rules_staging_rows() -> Result<()> {
        let row = 16383 * 16;
        assert_eq!(rows_per_write(row, u64::MAX)?, 16383);
        assert_eq!(rows_per_write(row, 2 * 16384 * 16)?, 2);
        assert!(rows_per_write(u32::MAX, u64::MAX).is_err());
        Ok(())
    }

    #[test]
    fn texture_rules_device_dimensions() -> Result<()> {
        let opt = Options {
            w: 1024,
            h: 768,
            ..Default::default()
        };
        let tokens = effect::lex("int Width = 16384 ; int Height = 1 ; int MipLevels = 15 ;");
        let map = Map::read("texture2D", &tokens, &opt, None)?;
        assert_eq!(map.levels, 15);
        assert_eq!(depth_dimensions(&tokens, &opt)?, (16384, 1));
        let mut limits = g::Limits {
            max_texture_dimension_2d: 16384,
            max_texture_dimension_3d: 4096,
            ..Default::default()
        };
        let size = map.size([1; 3]);
        check_size(map.view, size, &limits)?;
        check_size(View::D3, [1, 1, 2049], &limits)?;
        limits.max_texture_dimension_2d = 8192;
        assert!(check_size(map.view, size, &limits).is_err());
        limits.max_texture_array_layers = 5;
        assert!(check_size(View::Cube, [1, 1, 6], &limits).is_err());
        for invalid in ["0", "-1", "1.5", "NaN", "inf", "4294967296"] {
            assert!(dimensions(&["Width", "=", invalid], &opt, false).is_err());
            if invalid != "0" {
                assert!(Map::read("texture2D", &["Levels", "=", invalid], &opt, None).is_err());
            }
        }
        assert!(byte_len([u32::MAX; 3], 16).is_err());
        assert_eq!(byte_len([16384, 16384, 1], 4)?, 1 << 30);
        Ok(())
    }

    #[test]
    fn texture_rules_dib_table_and_resize() -> Result<()> {
        let mut raw = vec![0u8; 40 + 65537 * 4];
        for (i, v) in [
            (0, 40u32),
            (4, 1),
            (8, 1),
            (12, (24 << 16) | 1),
            (32, 65537),
        ] {
            raw[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        raw.extend([0, 255, 0, 0]);
        let limits = g::Limits::default();
        assert_eq!(dib(&raw, [None; 3], &limits)?.as_raw(), &[0, 255, 0, 255]);
        raw[32..36].fill(255);
        assert!(dib(&raw, [None; 3], &limits).is_err());
        raw[14] = 8;
        raw[32..36].copy_from_slice(&257u32.to_le_bytes());
        assert!(dib(&raw, [None; 3], &limits).is_err());

        let src = RgbaImage::new(8193, 1);
        let mut buf = Cursor::new(Vec::new());
        src.write_to(&mut buf, image::ImageFormat::Png)?;
        assert!(decode(buf.get_ref(), None, [None; 3], &limits).is_err());
        assert_eq!(
            decode(buf.get_ref(), None, [Some(4), None, None], &limits)?.width(),
            8193
        );
        Ok(())
    }

    #[test]
    fn texture_rules_file_decoding() -> Result<()> {
        use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
        for fmt in [ImageFormat::Bmp, ImageFormat::Tga, ImageFormat::Jpeg] {
            let color = [217u8, 69, 23];
            let source = DynamicImage::ImageRgb8(RgbImage::from_pixel(11, 7, Rgb(color)));
            let mut buf = Cursor::new(Vec::new());
            source.write_to(&mut buf, fmt)?;
            let image = decode(buf.get_ref(), Some(fmt), [None; 3], &g::Limits::default())?;
            assert_eq!(image.dimensions(), (11, 7));
            let tolerance = if fmt == ImageFormat::Jpeg { 2 } else { 0 };
            for px in image.pixels() {
                for (a, b) in px.0.iter().zip(color) {
                    assert!(a.abs_diff(b) <= tolerance, "{fmt:?} {px:?}");
                }
                assert_eq!(px.0[3], 255);
            }
        }
        Ok(())
    }
}
