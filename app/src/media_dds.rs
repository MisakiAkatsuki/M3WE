//! Local image input shared by model paints, backdrops and comparison images.
//! Read the top surface of a 2D DDS, including partial edge blocks and BC1
//! cutouts. The caller chooses the maximum dimensions and decoded byte budget.
//! Layout: https://learn.microsoft.com/windows/win32/direct3ddds/dds-header
use anyhow::{Result, bail, ensure};
use image::{ImageFormat, ImageReader, RgbaImage};
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub(crate) fn read_rgba(path: &Path, side: u32, bytes: u64) -> Result<RgbaImage> {
    decode_rgba(ImageReader::open(path)?.with_guessed_format()?, side, bytes)
}

pub(crate) fn decode_rgba(
    mut src: ImageReader<impl std::io::BufRead + Seek>,
    side: u32,
    bytes: u64,
) -> Result<RgbaImage> {
    if src.format() == Some(ImageFormat::Dds) {
        return dds(src.into_inner(), side, bytes);
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(bytes);
    src.limits(limits);
    Ok(src.decode()?.into_rgba8())
}

enum Format {
    Packed(u32, [u32; 4]),
    Bc(u8),
}

fn decode_block(mode: u8, block: &[u8; 16]) -> [u8; 64] {
    let a = u16::from_le_bytes([block[8], block[9]]);
    let b = u16::from_le_bytes([block[10], block[11]]);
    let color = |v: u16| {
        [
            ((v >> 11) * 255 + 15) / 31,
            (((v >> 5) & 63) * 255 + 31) / 63,
            ((v & 31) * 255 + 15) / 31,
        ]
    };
    let (lo, hi) = (color(a), color(b));
    let cutout = mode == 1 && a <= b;
    let palette = [
        lo,
        hi,
        std::array::from_fn(|i| {
            if cutout {
                (lo[i] + hi[i]) / 2
            } else {
                (2 * lo[i] + hi[i]) / 3
            }
        }),
        std::array::from_fn(|i| if cutout { 0 } else { (lo[i] + 2 * hi[i]) / 3 }),
    ];
    let indices = word(block, 12);
    let alphas = u64::from_le_bytes(block[..8].try_into().unwrap());
    let mut lut = [block[0], block[1], 0, 0, 0, 0, 0, 255];
    if mode == 3 {
        let steps = if block[0] > block[1] { 7 } else { 5 };
        for j in 1..steps {
            lut[j + 1] =
                ((usize::from(block[0]) * (steps - j) + usize::from(block[1]) * j) / steps) as u8;
        }
    }
    let mut tile = [0; 64];
    for (i, px) in tile.chunks_exact_mut(4).enumerate() {
        let k = ((indices >> (i * 2)) & 3) as usize;
        let color = palette[k];
        px[..3].copy_from_slice(&color.map(|v| v as u8));
        px[3] = match mode {
            1 if cutout && k == 3 => 0,
            2 => ((alphas >> (i * 4)) & 15) as u8 * 17,
            3 => lut[((alphas >> (16 + i * 3)) & 7) as usize],
            _ => 255,
        };
    }
    tile
}
fn word(data: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap())
}
fn dds(mut src: impl Read + Seek, side: u32, bytes: u64) -> Result<RgbaImage> {
    let mut head = [0; 128];
    src.read_exact(&mut head)?;
    let field = |p| word(&head, p);
    ensure!(
        &head[..4] == b"DDS " && field(4) == 124 && field(76) == 32,
        "DDS ヘッダーが不正です"
    );
    let (w, h) = (field(16), field(12));
    ensure!(
        w.min(h) > 0 && w.max(h) <= side && u64::from(w) * u64::from(h) <= bytes / 4,
        "DDS のサイズが大きすぎます"
    );
    ensure!(
        field(24) <= 1 && field(112) & 0x20fe00 == 0,
        "DDS は 2D 画像を指定してください"
    );
    let format = if field(80) & 4 == 0 {
        ensure!(field(80) & 0x40 != 0, "DDS に RGB データがありません");
        let alpha = if field(80) & 1 != 0 { field(104) } else { 0 };
        Format::Packed(field(88), [field(92), field(96), field(100), alpha])
    } else {
        match &head[84..88] {
            b"DXT1" => Format::Bc(1),
            b"DXT3" => Format::Bc(2),
            b"DXT5" => Format::Bc(3),
            b"DX10" => {
                let mut extra = [0; 20];
                src.read_exact(&mut extra)?;
                let mode = word(&extra, 16) & 7;
                ensure!(
                    word(&extra, 4) == 3
                        && word(&extra, 8) & 4 == 0
                        && word(&extra, 12) == 1
                        && matches!(mode, 0 | 1 | 3),
                    "DDS は単一の 2D 画像を指定してください"
                );
                let id = word(&extra, 0);
                let alpha = if mode == 3 || matches!(id, 88 | 93) {
                    0
                } else {
                    0xff000000
                };
                match id {
                    28 | 29 => Format::Packed(32, [255, 0xff00, 0xff0000, alpha]),
                    87 | 88 | 91 | 93 => Format::Packed(32, [0xff0000, 0xff00, 255, alpha]),
                    71 | 72 => Format::Bc(1),
                    74 | 75 => Format::Bc(2),
                    77 | 78 => Format::Bc(3),
                    _ => bail!("未対応の DDS 形式です (DXGI {id})"),
                }
            }
            _ => bail!("DDS は RGB、RGBA、BC1、BC2、BC3 に対応しています"),
        }
    };
    let first = src.stream_position()?;
    let end = src.seek(SeekFrom::End(0))?;
    src.seek(SeekFrom::Start(first))?;
    let available = end.saturating_sub(first);
    match format {
        Format::Packed(bits, masks) => {
            ensure!(
                matches!(bits, 16 | 24 | 32) && masks[..3].iter().all(|&m| m != 0),
                "DDS の色深度または色マスクが不正です"
            );
            let n = bits / 8;
            let stride = if field(8) & 8 == 0 { w * n } else { field(20) };
            ensure!(
                stride >= w * n && u64::from(stride) * u64::from(h) <= available,
                "DDS の画像データが不足しています"
            );
            let mut used = 0;
            for mask in masks {
                let k = mask.checked_shr(mask.trailing_zeros()).unwrap_or(0);
                ensure!(
                    used & mask == 0 && u64::from(mask) >> bits == 0 && k & k.wrapping_add(1) == 0,
                    "DDS の色マスクが不正です"
                );
                used |= mask;
            }
            let mut rgba = RgbaImage::new(w, h);
            let mut scan = vec![0; (w * n) as usize];
            for row in rgba.as_mut().chunks_exact_mut(w as usize * 4) {
                src.read_exact(&mut scan)?;
                for (pixel, b) in row.chunks_exact_mut(4).zip(scan.chunks_exact(n as usize)) {
                    let mut p = [0; 4];
                    p[..b.len()].copy_from_slice(b);
                    let value = u32::from_le_bytes(p);
                    for (out, mask) in pixel.iter_mut().zip(masks) {
                        *out = if mask == 0 {
                            255
                        } else {
                            let v = u64::from(value & mask);
                            ((v * 255 + u64::from(mask) / 2) / u64::from(mask)) as u8
                        };
                    }
                }
                if stride > w * n {
                    src.seek(SeekFrom::Current(i64::from(stride - w * n)))?;
                }
            }
            Ok(rgba)
        }
        Format::Bc(mode) => {
            let n = if mode == 1 { 8usize } else { 16 };
            let cols = w.div_ceil(4);
            let rows = h.div_ceil(4);
            ensure!(
                u64::from(cols) * u64::from(rows) * n as u64 <= available,
                "DDS の圧縮ブロックが不足しています"
            );
            let mut rgba = RgbaImage::new(w, h);
            let mut block = [0u8; 16];
            for y in 0..rows {
                for x in 0..cols {
                    src.read_exact(&mut block[16 - n..])?;
                    let tile = decode_block(mode, &block);
                    let len = (w - x * 4).min(4) as usize * 4;
                    for j in 0..(h - y * 4).min(4) {
                        let off = ((y as usize * 4 + j as usize) * w as usize + x as usize * 4) * 4;
                        let start = j as usize * 16;
                        rgba.as_mut()[off..off + len].copy_from_slice(&tile[start..start + len]);
                    }
                }
            }
            Ok(rgba)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn header(w: u32, h: u32) -> Vec<u8> {
        let mut v = vec![0; 128];
        v[..4].copy_from_slice(b"DDS ");
        for (k, n) in [(4, 124), (12, h), (16, w), (76, 32)] {
            v[k..k + 4].copy_from_slice(&n.to_le_bytes());
        }
        v
    }

    #[test]
    fn dds_packed_565_uses_declared_pitch_and_checks_truncation() {
        let mut d = header(1, 2);
        for (k, v) in [
            (8, 8u32),
            (20, 4),
            (80, 0x40),
            (88, 16),
            (92, 0xf800),
            (96, 0x7e0),
            (100, 31),
        ] {
            d[k..k + 4].copy_from_slice(&v.to_le_bytes());
        }
        d.extend([0, 248, 12, 12, 31, 0, 34, 34]);
        assert_eq!(
            dds(Cursor::new(&d), 2, 8).unwrap().into_raw(),
            [255, 0, 0, 255, 0, 0, 255, 255]
        );
        d.pop();
        assert!(dds(Cursor::new(&d), 2, 8).is_err());
    }

    #[test]
    fn dds_trimmed_blocks_preserve_transparency() {
        for (mode, code) in [(1, b"DXT1"), (2, b"DXT3"), (3, b"DXT5")] {
            let mut d = header(3, 1);
            d[80] = 4;
            d[84..88].copy_from_slice(code);
            match mode {
                2 => d.extend([0xf0, 8, 0, 0, 0, 0, 0, 0]),
                3 => d.extend([0, 255, 8, 1, 0, 0, 0, 0]),
                _ => {}
            }
            // The first three pixels use palette entries 3, 1, 0.
            d.extend([0, 0, 0, 248, 7, 0, 0, 0]);
            let data = dds(Cursor::new(&d), 3, 12).unwrap().into_raw();
            assert_eq!(data.len(), 12);
            assert_eq!(data[3], 0);
            assert_eq!(&data[4..8], &[255, 0, 0, 255]);
            assert_eq!(
                data[11],
                match mode {
                    2 => 136,
                    3 => 153,
                    _ => 255,
                }
            );
        }
    }
}
