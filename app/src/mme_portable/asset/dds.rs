//! Regular DDS resources. Validate all subresource ranges before decoding,
//! then upload one complete mip at a time. The layout of a file is unrelated
//! to the render-target Format annotation.
use super::{View, buffer, byte_len, g, u32le};
use anyhow::{Context, Result, bail, ensure};
use exr::prelude::f16;
use g::TextureFormat as Format;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scalar {
    Un8,
    Sn8,
    Un16,
    Sn16,
    Half,
    Float,
    Uint8,
    Int8,
    Uint16,
    Int16,
    Uint32,
    Int32,
}
use Scalar::*;

impl Scalar {
    fn bytes(self) -> usize {
        match self {
            Un8 | Sn8 | Uint8 | Int8 => 1,
            Un16 | Sn16 | Uint16 | Int16 | Half => 2,
            Float | Uint32 | Int32 => 4,
        }
    }
    // The caller supplies a single component from a validated, complete row.
    fn read(self, bytes: &[u8]) -> f32 {
        match self {
            Un8 => bytes[0] as f32 / 255.,
            Sn8 => (bytes[0] as i8 as f32 / 127.).max(-1.),
            Un16 => u16::from_le_bytes(bytes.try_into().unwrap()) as f32 / 65535.,
            Sn16 => (i16::from_le_bytes(bytes.try_into().unwrap()) as f32 / 32767.).max(-1.),
            Half => f16::from_le_bytes(bytes.try_into().unwrap()).to_f32(),
            Float => f32::from_le_bytes(bytes.try_into().unwrap()),
            Uint8 => bytes[0] as f32,
            Int8 => bytes[0] as i8 as f32,
            Uint16 => u16::from_le_bytes(bytes.try_into().unwrap()) as f32,
            Int16 => i16::from_le_bytes(bytes.try_into().unwrap()) as f32,
            Uint32 => u32::from_le_bytes(bytes.try_into().unwrap()) as f32,
            Int32 => i32::from_le_bytes(bytes.try_into().unwrap()) as f32,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Layout {
    Channels(Scalar, usize),
    Masks(usize, [u32; 4]),
    // BC1..3 use the application's existing block decoder.
    Bc(usize),
    // One or two independent BC4 blocks, including signed BC4/BC5.
    BcChannels(usize, bool),
    Rgb11,
    Rgb9,
}
use Layout::*;

fn masks(bits: u32, values: [u32; 4]) -> Result<Layout> {
    ensure!(matches!(bits, 8 | 16 | 24 | 32), "DDS の色深度が不正です");
    let mut used = 0;
    for mask in values {
        if mask == 0 {
            continue;
        }
        let run = mask >> mask.trailing_zeros();
        ensure!(
            mask & used == 0 && u64::from(mask) >> bits == 0 && run & run.wrapping_add(1) == 0,
            "DDS の色マスクが不正です"
        );
        used |= mask;
    }
    ensure!(used != 0, "DDS の色マスクがありません");
    Ok(Masks((bits / 8) as usize, values))
}

fn legacy(raw: &[u8]) -> Result<Layout> {
    let flags = u32le(raw, 80)?;
    if flags & 4 != 0 {
        return Ok(match &raw[84..88] {
            b"DXT1" => Bc(8),
            b"DXT3" | b"DXT5" => Bc(16),
            b"ATI1" | b"BC4U" => BcChannels(1, false),
            b"ATI2" | b"BC5U" => BcChannels(2, false),
            b"BC4S" => BcChannels(1, true),
            b"BC5S" => BcChannels(2, true),
            // D3D9 numeric FOURCC. The low component is first in memory.
            _ => match u32le(raw, 84)? {
                20 => Masks(3, [0xff0000, 0xff00, 255, 0]),
                21 => dxgi(87)?,
                22 => dxgi(88)?,
                23 => dxgi(85)?,
                24 => Masks(2, [0x7c00, 0x3e0, 31, 0]),
                25 => dxgi(86)?,
                26 => dxgi(115)?,
                27 => Masks(1, [0xe0, 0x1c, 3, 0]),
                28 => dxgi(65)?,
                29 => Masks(2, [0xe0, 0x1c, 3, 0xff00]),
                30 => Masks(2, [0xf00, 0xf0, 15, 0]),
                31 => dxgi(24)?,
                32 => Channels(Un8, 4),
                33 => Masks(4, [255, 0xff00, 0xff0000, 0]),
                34 => Channels(Un16, 2),
                35 => Masks(4, [0x3ff00000, 0xffc00, 0x3ff, 0xc0000000]),
                36 => Channels(Un16, 4),
                50 => Masks(1, [255, 255, 255, 0]),
                51 => Masks(2, [255, 255, 255, 0xff00]),
                52 => Masks(1, [15, 15, 15, 240]),
                60 => Channels(Sn8, 2),
                63 => Channels(Sn8, 4),
                64 => Channels(Sn16, 2),
                81 => Masks(2, [65535, 65535, 65535, 0]),
                110 => Channels(Sn16, 4),
                111 => Channels(Half, 1),
                112 => Channels(Half, 2),
                113 => Channels(Half, 4),
                114 => Channels(Float, 1),
                115 => Channels(Float, 2),
                116 => Channels(Float, 4),
                id => bail!("未対応の DDS FOURCC {id}"),
            },
        });
    }
    let bits = u32le(raw, 88)?;
    let [r, g, b, a] = [
        u32le(raw, 92)?,
        u32le(raw, 96)?,
        u32le(raw, 100)?,
        u32le(raw, 104)?,
    ];
    let alpha = if flags & 1 != 0 { a } else { 0 };
    match flags & (0x40 | 0x20000 | 2 | 0x80000) {
        2 if bits == 8 && a == 255 => Ok(Masks(1, [0, 0, 0, 255])),
        0x20000 if matches!(bits, 8 | 16) && r != 0 && (flags & 1 == 0 || a != 0) => {
            masks(bits, [r, 0, 0, alpha])?;
            Ok(Masks((bits / 8) as usize, [r, r, r, alpha]))
        }
        0x40 if matches!(bits, 16 | 24 | 32) && r != 0 && g != 0 && (flags & 1 == 0 || a != 0) => {
            ensure!(
                b != 0 || (bits == 32 && r == 65535 && g == 0xffff0000 && alpha == 0),
                "DDS の RGB マスクが不正です"
            );
            if b == 0 {
                Ok(Channels(Un16, 2))
            } else {
                masks(bits, [r, g, b, alpha])
            }
        }
        0x80000 => match (bits, r, g, b, a) {
            (16, 255, 65280, 0, 0) => Ok(Channels(Sn8, 2)),
            (32, 65535, 0xffff0000, 0, 0) => Ok(Channels(Sn16, 2)),
            (32, 255, 65280, 0xff0000, 0xff000000) => Ok(Channels(Sn8, 4)),
            _ => bail!("DDS の符号付き成分が不正です"),
        },
        _ => bail!("DDS のピクセル形式を確認してください"),
    }
}

fn dxgi(id: u32) -> Result<Layout> {
    // DXGI R8/R16 is red only, unlike legacy luminance. Keep the file's
    // values for sRGB variants as well (D3D9 sampler sRGB read is separate).
    Ok(match id {
        2 => Channels(Float, 4),
        3 => Channels(Uint32, 4),
        4 => Channels(Int32, 4),
        6 => Channels(Float, 3),
        7 => Channels(Uint32, 3),
        8 => Channels(Int32, 3),
        10 => Channels(Half, 4),
        11 => Channels(Un16, 4),
        12 => Channels(Uint16, 4),
        13 => Channels(Sn16, 4),
        14 => Channels(Int16, 4),
        16 => Channels(Float, 2),
        17 => Channels(Uint32, 2),
        18 => Channels(Int32, 2),
        24 => Masks(4, [0x3ff, 0xffc00, 0x3ff00000, 0xc0000000]),
        26 => Rgb11,
        28 | 29 => Channels(Un8, 4),
        30 => Channels(Uint8, 4),
        31 => Channels(Sn8, 4),
        32 => Channels(Int8, 4),
        34 => Channels(Half, 2),
        35 => Channels(Un16, 2),
        36 => Channels(Uint16, 2),
        37 => Channels(Sn16, 2),
        38 => Channels(Int16, 2),
        41 => Channels(Float, 1),
        42 => Channels(Uint32, 1),
        43 => Channels(Int32, 1),
        49 => Channels(Un8, 2),
        50 => Channels(Uint8, 2),
        51 => Channels(Sn8, 2),
        52 => Channels(Int8, 2),
        54 => Channels(Half, 1),
        56 => Channels(Un16, 1),
        57 => Channels(Uint16, 1),
        58 => Channels(Sn16, 1),
        59 => Channels(Int16, 1),
        61 => Channels(Un8, 1),
        62 => Channels(Uint8, 1),
        63 => Channels(Sn8, 1),
        64 => Channels(Int8, 1),
        65 => Masks(1, [0, 0, 0, 255]),
        67 => Rgb9,
        71 | 72 => Bc(8),
        74 | 75 | 77 | 78 => Bc(16),
        80 | 81 => BcChannels(1, id == 81),
        83 | 84 => BcChannels(2, id == 84),
        85 => Masks(2, [0xf800, 0x7e0, 31, 0]),
        86 => Masks(2, [0x7c00, 0x3e0, 31, 0x8000]),
        87 | 91 => Masks(4, [0xff0000, 0xff00, 255, 0xff000000]),
        88 | 93 => Masks(4, [0xff0000, 0xff00, 255, 0]),
        115 => Masks(2, [0xf00, 0xf0, 15, 0xf000]),
        _ => bail!("未対応の DDS DXGI 形式 {id}"),
    })
}

// All Effects textures bind as float samplers. Prefer compact, directly
// filterable formats. Normalized 16-bit channels require float32 to retain
// their distinct codes when native 16-bit normalized textures are unavailable.
#[derive(Clone, Copy, Debug)]
struct Transfer(Scalar, usize);
impl Transfer {
    fn format(self) -> Format {
        match self {
            Self(Un8, 1) => Format::R8Unorm,
            Self(Un8, 2) => Format::Rg8Unorm,
            Self(Un8, 4) => Format::Rgba8Unorm,
            Self(Half, 1) => Format::R16Float,
            Self(Half, 2) => Format::Rg16Float,
            Self(Half, 4) => Format::Rgba16Float,
            Self(Float, 1) => Format::R32Float,
            Self(Float, 2) => Format::Rg32Float,
            Self(Float, 4) => Format::Rgba32Float,
            _ => unreachable!(),
        }
    }
    fn stride(self) -> usize {
        self.0.bytes() * self.1
    }
    fn write(self, dst: &mut Vec<u8>, rgba: [f32; 4]) -> Result<()> {
        for &v in &rgba[..self.1] {
            ensure!(v.is_finite(), "DDS の色成分に非有限値があります");
            match self.0 {
                Un8 => dst.push((v * 255.).round() as u8),
                Half => {
                    let half = f16::from_f32(v);
                    ensure!(half.is_finite(), "DDS の色成分を半精度で表現できません");
                    dst.extend_from_slice(&half.to_le_bytes());
                }
                Float => dst.extend_from_slice(&v.to_le_bytes()),
                _ => unreachable!(),
            }
        }
        Ok(())
    }
}

impl Layout {
    fn block(self) -> (usize, usize) {
        match self {
            Channels(s, n) => (1, s.bytes() * n),
            Masks(n, _) => (1, n),
            Rgb11 | Rgb9 => (1, 4),
            Bc(n) => (4, n),
            BcChannels(n, _) => (4, n * 8),
        }
    }
    fn transfer(self, fp32: bool) -> Transfer {
        let wide = if fp32 { Float } else { Half };
        match self {
            Channels(s, n) => Transfer(
                match s {
                    Un8 => Un8,
                    Half | Uint8 | Int8 => Half,
                    _ => wide,
                },
                if n == 3 { 4 } else { n },
            ),
            Bc(_) => Transfer(Un8, 4),
            BcChannels(n, _) => Transfer(wide, n),
            Masks(_, m)
                if m.iter()
                    .all(|v| matches!(v.count_ones(), 0 | 1 | 2 | 4 | 8)) =>
            {
                Transfer(Un8, 4)
            }
            Rgb11 | Rgb9 => Transfer(Half, 4),
            Masks(..) => Transfer(wide, 4),
        }
    }
    fn pixel(self, p: &[u8]) -> [f32; 4] {
        let mut out = [0., 0., 0., 1.];
        if let Channels(s, n) = self {
            for (v, b) in out[..n].iter_mut().zip(p.chunks_exact(s.bytes())) {
                *v = s.read(b);
            }
            return out;
        }
        let mut buf = [0; 4];
        buf[..p.len()].copy_from_slice(p);
        let word = u32::from_le_bytes(buf);
        match self {
            Masks(_, masks) => {
                for (v, mask) in out.iter_mut().zip(masks) {
                    if mask != 0 {
                        let shift = mask.trailing_zeros();
                        *v = ((word & mask) >> shift) as f32 / (mask >> shift) as f32;
                    }
                }
            }
            Rgb11 => {
                // Unsigned 5-bit exponents share the half-float bias.
                for (i, (offset, bits)) in
                    [(0u32, 11u32), (11, 11), (22, 10)].into_iter().enumerate()
                {
                    let v = (word >> offset) & ((1u32 << bits) - 1);
                    out[i] = f16::from_bits((v << (15 - bits)) as u16).to_f32();
                }
            }
            Rgb9 => {
                let scale = 2f32.powi((word >> 27) as i32 - 24);
                for (i, v) in out[..3].iter_mut().enumerate() {
                    *v = ((word >> (9 * i)) & 511) as f32 * scale;
                }
            }
            _ => unreachable!(),
        }
        out
    }
}

struct Level<'a> {
    size: [u32; 3],
    pitch: usize,
    faces: Vec<&'a [u8]>,
}
pub(super) struct Dds<'a> {
    header: &'a [u8],
    layout: Layout,
    transfer: Transfer,
    opaque: bool,
    // Preserve compact source rows for decoding and resizing. Legacy D3D9
    // R and RG lack the zero padding defined by the DX10 container.
    storage: Transfer,
    levels: Vec<Level<'a>>,
}

impl<'a> Dds<'a> {
    pub(super) fn read(raw: &'a [u8], view: View, fp32: bool) -> Result<Self> {
        ensure!(
            raw.len() >= 128
                && raw.starts_with(b"DDS ")
                && u32le(raw, 4)? == 124
                && u32le(raw, 76)? == 32,
            "DDS ヘッダーが不正です"
        );
        let (w, h, d) = (u32le(raw, 16)?, u32le(raw, 12)?, u32le(raw, 24)?);
        let flags = u32le(raw, 8)?;
        let caps = u32le(raw, 112)?;
        let count = u32le(raw, 28)?.max(1);
        let extended = u32le(raw, 80)? & 4 != 0 && &raw[84..88] == b"DX10";
        let (layout, volume, cube, opaque, header) = if extended {
            let dim = u32le(raw, 132)?;
            let mode = u32le(raw, 144)?;
            let cube = u32le(raw, 136)? & 4 != 0;
            ensure!(
                u32le(raw, 140)? == 1
                    && (matches!(dim, 3 | 4) || dim == 2 && h == 1)
                    && (!cube || dim == 3)
                    && matches!(mode, 0 | 1 | 3),
                "DDS の次元・配列・アルファ指定が不正です"
            );
            (dxgi(u32le(raw, 128)?)?, dim == 4, cube, mode == 3, 148)
        } else {
            let cube = caps & 0x200 != 0;
            ensure!(
                caps & 0xfc00 == if cube { 0xfc00 } else { 0 },
                "DDS のキューブ面指定が不正です"
            );
            (legacy(raw)?, caps & 0x200000 != 0, cube, false, 128)
        };
        ensure!(
            cube == (view == View::Cube)
                && volume == (view == View::D3)
                && (!cube || w == h)
                && if volume { d != 0 } else { d <= 1 },
            "DDS と ResourceType が異なります"
        );
        ensure!(
            w.min(h) > 0 && count <= w.max(h).max(d).ilog2() + 1,
            "DDS の寸法またはミップ数が不正です"
        );
        let transfer = layout.transfer(fp32);
        let storage = if !extended && matches!(layout, Channels(_, 1 | 2)) {
            Transfer(transfer.0, 4)
        } else {
            transfer
        };
        let (block, unit) = layout.block();
        let faces = if cube { 6 } else { 1 };
        let mut levels = Vec::new();
        // Even a malformed u32 x u32 x u32 volume with 16-byte pixels
        // and a full mip chain fits in u128. Validate before slicing.
        let mut tight = 0u128;
        let mut padded = 0u128;
        for i in 0..count {
            let (width, height) = ((w >> i).max(1), (h >> i).max(1));
            let depth = if volume { (d >> i).max(1) } else { faces };
            byte_len([width, height, depth], transfer.stride())?;
            let row = (width as usize)
                .div_ceil(block)
                .checked_mul(unit)
                .context("DDS の行幅が不正です")?;
            let pitch = if i == 0 && flags & 8 != 0 {
                u32le(raw, 20)? as usize
            } else {
                row
            };
            ensure!(pitch >= row, "DDS の行幅が不足しています");
            let rows = (height as usize).div_ceil(block) as u128 * u128::from(depth);
            tight += pitch as u128 * rows;
            padded += if i == 0 {
                pitch
            } else {
                pitch
                    .checked_next_multiple_of(4)
                    .context("DDS の行幅が不正です")?
            } as u128
                * rows;
            levels.push(Level {
                size: [width, height, depth],
                pitch,
                faces: Vec::new(),
            });
        }
        let payload = &raw[header..];
        ensure!(
            tight <= payload.len() as u128,
            "DDS に面またはミップが不足しています"
        );
        // DDS stores the top pitch only. Some older writers align every
        // scanline to a DWORD. Only infer that layout for an exact match.
        if block == 1
            && flags & 8 != 0
            && levels[0].pitch
                == (w as usize * unit)
                    .checked_next_multiple_of(4)
                    .context("DDS の行幅が不正です")?
            && padded != tight
            && padded == payload.len() as u128
        {
            for l in &mut levels[1..] {
                l.pitch = l
                    .pitch
                    .checked_next_multiple_of(4)
                    .context("DDS の行幅が不正です")?;
            }
        }
        let mut pos = header;
        // A cube has a mip chain per face. A volume groups Z slices by mip.
        for _ in 0..faces {
            for l in &mut levels {
                let len = l
                    .pitch
                    .checked_mul((l.size[1] as usize).div_ceil(block))
                    .context("DDS の面サイズが不正です")?;
                let depth = if volume { l.size[2] as usize } else { 1 };
                let end = len
                    .checked_mul(depth)
                    .and_then(|v| pos.checked_add(v))
                    .context("DDS のオフセットが不正です")?;
                l.faces.push(
                    raw.get(pos..end)
                        .context("DDS に面またはミップが不足しています")?,
                );
                pos = end;
            }
        }
        Ok(Self {
            header: &raw[..header],
            storage,
            layout,
            transfer,
            opaque,
            levels,
        })
    }
    pub(super) fn size(&self) -> [u32; 3] {
        self.levels[0].size
    }
    pub(super) fn format(&self) -> Format {
        self.storage.format()
    }

    fn unpack(&self, index: usize) -> Result<Vec<u8>> {
        let l = &self.levels[index];
        let [w, h, _] = l.size;
        let (block, unit) = self.layout.block();
        let row = (w as usize).div_ceil(block) * unit;
        let mut out = buffer(byte_len(l.size, self.transfer.stride())?)?;
        let slice_size = l.pitch * (h as usize).div_ceil(block); // checked by read()
        for slice in l
            .faces
            .iter()
            .flat_map(|face| face.chunks_exact(slice_size))
        {
            match self.layout {
                Bc(_) => {
                    // Present just this subresource as a single 2D DDS to the
                    // shared BC1/2/3 decoder. Remove any block-row padding.
                    let packed = row * h.div_ceil(4) as usize;
                    let mut surface = buffer(
                        self.header
                            .len()
                            .checked_add(packed)
                            .context("DDS 面サイズ")?,
                    )?;
                    surface.extend_from_slice(self.header);
                    for (i, v) in [
                        (12, h),
                        (16, w),
                        (20, u32::try_from(packed).unwrap_or(0)), // optional linear size
                        (24, 0),
                        (28, 1),
                        (112, 0),
                    ] {
                        surface[i..i + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    if surface.len() == 148 {
                        surface[132..136].copy_from_slice(&3u32.to_le_bytes());
                        surface[136..140].fill(0);
                    }
                    for line in slice.chunks_exact(l.pitch) {
                        surface.extend_from_slice(&line[..row]);
                    }
                    let reader = image::ImageReader::with_format(
                        std::io::Cursor::new(surface),
                        image::ImageFormat::Dds,
                    );
                    let mut img = crate::export::decode_rgba(
                        reader,
                        w.max(h),
                        byte_len([w, h, 1], 4)? as u64,
                    )?;
                    if self.opaque {
                        for p in img.pixels_mut() {
                            p.0[3] = 255;
                        }
                    }
                    out.extend_from_slice(&img);
                }
                BcChannels(ch, signed) => {
                    for y in 0..h as usize {
                        let blocks = &slice[y / 4 * l.pitch..];
                        for x in 0..w as usize {
                            let mut rgba = [0., 0., 0., 1.];
                            for (i, v) in rgba[..ch].iter_mut().enumerate() {
                                let k = x / 4 * unit + i * 8;
                                *v = bc4(&blocks[k..k + 8], (y % 4) * 4 + x % 4, signed);
                            }
                            self.transfer.write(&mut out, rgba)?;
                        }
                    }
                }
                format => {
                    let direct = matches!(format, Channels(s, n)
                        if s == Un8 && s == self.transfer.0 && n == self.transfer.1 && (n != 4 || !self.opaque));
                    for line in slice.chunks_exact(l.pitch) {
                        if direct {
                            out.extend_from_slice(&line[..row]);
                            continue;
                        }
                        for p in line[..row].chunks_exact(unit) {
                            let mut rgba = format.pixel(p);
                            if self.opaque {
                                rgba[3] = 1.;
                            }
                            self.transfer.write(&mut out, rgba)?;
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    pub(super) fn upload(
        &self,
        queue: &g::Queue,
        tex: &g::Texture,
        dims: impl Fn(u32) -> [u32; 3],
        max_buffer: u64,
    ) -> Result<()> {
        let mut previous = Vec::new();
        for i in 0..tex.mip_level_count() {
            let size = dims(i);
            let data = if let Some(level) = self.levels.get(i as usize) {
                let src = self.unpack(i as usize)?;
                if level.size == size {
                    src
                } else {
                    self.transfer.resize(&src, level.size, size)?
                }
            } else {
                self.transfer.resize(&previous, dims(i - 1), size)?
            };
            let expanded;
            let bytes = if self.storage.1 > self.transfer.1 {
                let mut ones = Vec::new();
                self.storage.write(&mut ones, [1.; 4])?;
                let padding = &ones[self.transfer.stride()..];
                let mut buf = buffer(byte_len(size, self.storage.stride())?)?;
                for pixel in data.chunks_exact(self.transfer.stride()) {
                    buf.extend_from_slice(pixel);
                    buf.extend_from_slice(padding);
                }
                expanded = buf;
                &expanded
            } else {
                &data
            };
            super::upload(queue, tex, i, size, bytes, max_buffer)?;
            if i + 1 >= self.levels.len() as u32 {
                previous = data;
            }
        }
        Ok(())
    }
}

fn bc4(b: &[u8], i: usize, signed: bool) -> f32 {
    let component = if signed { Sn8 } else { Un8 };
    let a = component.read(&b[..1]);
    let b1 = component.read(&b[1..2]);
    let index = (u64::from_le_bytes(b.try_into().unwrap()) >> (16 + 3 * i)) & 7;
    match index {
        0 => a,
        1 => b1,
        6 if a <= b1 => {
            if signed {
                -1.
            } else {
                0.
            }
        }
        7 if a <= b1 => 1.,
        _ => a + (b1 - a) * (index - 1) as f32 / if a > b1 { 7. } else { 5. },
    }
}

impl Transfer {
    // The generic image resizer clamps float pixels to [0,1]. Use normalized
    // triangle weights here so HDR and signed values survive mip generation
    // and explicit layout changes, including depth changes in a volume.
    fn resize(self, data: &[u8], from: [u32; 3], to: [u32; 3]) -> Result<Vec<u8>> {
        let stride = self.stride();
        ensure!(
            byte_len(from, stride)? == data.len(),
            "DDS の展開量が不正です"
        );
        let len = byte_len(to, stride)?;
        // Shrink first in mixed resizes. Avoid multiplying work along a
        // collapsing axis by the full size of a growing axis.
        let small = std::array::from_fn(|i| from[i].min(to[i]));
        if small != from && small != to {
            return self.resize(&self.resize(data, from, small)?, small, to);
        }
        fn kernel(old: u32, new: u32) -> Result<Vec<Vec<(usize, f32)>>> {
            let scale = f64::from(old) / f64::from(new);
            let radius = scale.max(1.);
            let mut rows = Vec::new();
            rows.try_reserve_exact(new as usize)?;
            for i in 0..new {
                let center = (f64::from(i) + 0.5) * scale - 0.5;
                let start = ((center - radius).floor() + 1.).max(0.) as u32;
                let end = ((center + radius).ceil() as u32).min(old);
                let mut weights = Vec::new();
                weights.try_reserve_exact((end - start) as usize)?;
                for j in start..end {
                    weights.push((
                        j as usize,
                        (1. - (f64::from(j) - center).abs() / radius) as f32,
                    ));
                }
                let total = weights.iter().map(|&(_, w)| f64::from(w)).sum::<f64>();
                ensure!(total.is_finite() && total > 0., "DDS の補間係数が不正です");
                for (_, w) in &mut weights {
                    *w = (f64::from(*w) / total) as f32;
                }
                rows.push(weights);
            }
            Ok(rows)
        }
        let [w, h, d] = from;
        let xs = kernel(w, to[0])?;
        let ys = kernel(h, to[1])?;
        let zs = kernel(d, to[2])?;
        let mut dst = buffer(len)?;
        let source = Channels(self.0, self.1);
        for zs in &zs {
            for ys in &ys {
                for xs in &xs {
                    let mut rgba = [0.; 4];
                    for &(z, wz) in zs {
                        for &(y, wy) in ys {
                            for &(x, wx) in xs {
                                let p = ((z * h as usize + y) * w as usize + x) * stride;
                                let pixel = source.pixel(&data[p..p + stride]);
                                for i in 0..self.1 {
                                    rgba[i] += pixel[i] * (wx * wy * wz);
                                }
                            }
                        }
                    }
                    self.write(&mut dst, rgba)?;
                }
            }
        }
        Ok(dst)
    }
}

#[cfg(test)]
mod tests;
