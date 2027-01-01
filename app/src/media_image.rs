//! The renderer supplies associated BGRA. For FX, keep the straight result
//! through the last conversion, including half-float values for EXR.
use super::{Format, PixelLayout};
use anyhow::{Result, ensure};
use image::{ExtendedColorType as Color, ImageEncoder};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};
pub(super) fn resolve(src: Vec<u8>, w: u32, h: u32, scale: u32) -> Vec<u8> {
    if scale == 1 {
        return src;
    }
    let (width, height, s) = (w as usize, h as usize, scale as usize);
    let stride = 4 * width * s;
    let mut pixels = vec![0u8; 4 * width * height];
    let area = (s * s) as u16;
    for (y, row) in pixels.chunks_exact_mut(width * 4).enumerate() {
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let mut sum = [area / 2; 4];
            for v in 0..s {
                let start = (y * s + v) * stride + x * s * 4;
                for p in src[start..start + s * 4].chunks_exact(4) {
                    for c in 0..4 {
                        sum[c] += p[c] as u16
                    }
                }
            }
            for c in 0..4 {
                pixel[c] = (sum[c] / area) as u8
            }
        }
    }
    pixels
}
fn linear(p: u8, a: u8) -> f32 {
    if a == 0 {
        return 0.;
    }
    let v = (p as f32 / a as f32).min(1.);
    linear_light(v) * (a as f32 / 255.)
}
fn linear_light(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

pub(super) fn float_pixel(bytes: &[u8]) -> [f32; 4] {
    std::array::from_fn(|c| {
        let bits = u16::from_le_bytes([bytes[2 * c], bytes[2 * c + 1]]);
        exr::prelude::f16::from_bits(bits).to_f32()
    })
}

// For BGRA8 inputs, all possible pairs fit in a 128 KiB table,
// including partially transparent edges and additive values above alpha.
// Build it once using exactly the original linearization and half rounding.
fn exr_channels() -> &'static [[exr::prelude::f16; 256]] {
    use exr::prelude::f16;
    static TABLE: std::sync::OnceLock<Box<[[f16; 256]]>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        (0..=u8::MAX)
            .map(|alpha| std::array::from_fn(|p| f16::from_f32(linear(p as u8, alpha))))
            .collect()
    })
}

pub(super) fn save(
    path: &Path,
    format: Format,
    w: u32,
    h: u32,
    bgra: Vec<u8>,
    matte: bool,
) -> Result<()> {
    save_frame(path, format, w, h, bgra, matte, PixelLayout::Premultiplied)
}

pub(super) fn save_frame(
    path: &Path,
    format: Format,
    w: u32,
    h: u32,
    mut bgra: Vec<u8>,
    matte: bool,
    layout: PixelLayout,
) -> Result<()> {
    let float = layout == PixelLayout::Float;
    ensure!(
        !format.movie() && (!float || format == Format::Exr)
            && bgra.len() == w as usize * h as usize * if float { 8 } else { 4 },
        "画像形式または画素数が不正です"
    );
    let mut file = BufWriter::new(File::create_new(path)?);
    if float {
        use exr::prelude::{Encoding, Image, SpecificChannels, Vec2, WritableImage, f16};
        let channels = SpecificChannels::rgba(|Vec2(x, y): Vec2<usize>| {
            let offset = 8 * (x + y * w as usize);
            let [r, g, b, a] = float_pixel(&bgra[offset..offset + 8]);
            let associate = |v| f16::from_f32((linear_light(v) * a).clamp(-65504., 65504.));
            (associate(r), associate(g), associate(b), f16::from_f32(a))
        });
        Image::from_encoded_channels((w as usize, h as usize), Encoding::UNCOMPRESSED, channels)
            .write()
            .to_buffered(&mut file)?;
    } else if format == Format::Exr {
        use exr::prelude::{Encoding, Image, SpecificChannels, Vec2, WritableImage, f16};
        let table = exr_channels();
        let alpha: [f16; 256] = std::array::from_fn(|a| f16::from_f32(a as f32 / 255.));
        let channels = SpecificChannels::rgba(|Vec2(x, y): Vec2<usize>| {
            let offset = 4 * (x + y * w as usize);
            let p = &bgra[offset..offset + 4];
            let row = &table[p[3] as usize];
            (
                row[p[2] as usize],
                row[p[1] as usize],
                row[p[0] as usize],
                alpha[p[3] as usize],
            )
        });
        Image::from_encoded_channels((w as usize, h as usize), Encoding::UNCOMPRESSED, channels)
            .write()
            .to_buffered(&mut file)?;
    } else {
        if format.alpha() {
            for p in bgra.chunks_exact_mut(4) {
                p.swap(0, 2);
                let a = p[3] as u32;
                if matte {
                    p[..3].fill(255)
                } else if layout == PixelLayout::Premultiplied && (1..255).contains(&a) {
                    for c in &mut p[..3] {
                        *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                    }
                }
            }
        } else {
            for i in 0..bgra.len() / 4 {
                let p = 4 * i;
                let [b, g, r] = [bgra[p], bgra[p + 1], bgra[p + 2]];
                bgra[i * 3..i * 3 + 3].copy_from_slice(&[r, g, b]);
            }
            bgra.truncate(w as usize * h as usize * 3);
        }
        use image::codecs::{
            bmp::BmpEncoder, jpeg::JpegEncoder, png::PngEncoder, tga::TgaEncoder, tiff::TiffEncoder,
        };
        match format {
            Format::Png => PngEncoder::new(&mut file).write_image(&bgra, w, h, Color::Rgba8)?,
            Format::Jpeg => {
                JpegEncoder::new_with_quality(&mut file, 98).encode(&bgra, w, h, Color::Rgb8)?
            }
            Format::Bmp => BmpEncoder::new(&mut file).encode(&bgra, w, h, Color::Rgb8)?,
            Format::Tga => TgaEncoder::new(&mut file).encode(&bgra, w, h, Color::Rgba8)?,
            Format::Tiff => TiffEncoder::new(&mut file).write_image(&bgra, w, h, Color::Rgba8)?,
            _ => unreachable!(),
        }
    }
    file.flush()?;
    Ok(())
}

#[test]
fn exr_table_preserves_premultiplied_samples() {
    let table = exr_channels();
    for a in 0..=u8::MAX {
        for c in 0..=u8::MAX {
            let expected = exr::prelude::f16::from_f32(linear(c, a));
            assert_eq!(table[a as usize][c as usize].to_bits(), expected.to_bits());
        }
    }
}
