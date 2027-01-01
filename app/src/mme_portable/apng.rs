//! Seekable APNG and GIF. Index the presentation times, not the decoded canvases.
//! The decoder owns its compositing state between forward reads. A backward
//! seek replays from the start to include disposal and partial-frame updates.
use super::*;
use image::{AnimationDecoder, ImageDecoder, RgbaImage};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::sync::mpsc;
use std::thread;

const CHUNK: usize = 1 << 20;
const MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

fn hash(bytes: &[u8]) -> io::Result<[u8; 32]> {
    crate::model::pmd_digest(bytes).ok_or_else(|| io::Error::other("FX animation digest"))
}

// Keep a single open handle. Validate each block before serving its bytes,
// including when an editor replaces or rewrites a dependency during export.
struct Checked<R> {
    input: R,
    length: u64,
    at: u64,
    cached: Option<u64>,
    bytes: Vec<u8>,
    digests: Vec<[u8; 32]>,
}
impl<R: Read + Seek> Checked<R> {
    fn open(mut input: R, length: u64, record: impl FnOnce(&[u8]) -> Result<()>) -> Result<Self> {
        ensure!(length >= 8, "アニメーションのファイルが短すぎます");
        input.rewind()?;
        let count = usize::try_from(length.div_ceil(CHUNK as u64))?;
        let mut digests = Vec::new();
        digests.try_reserve_exact(count)?;
        let mut bytes = vec![0; length.min(CHUNK as u64) as usize];
        let mut gif = false;
        for i in 0..count {
            let n = (length - i as u64 * CHUNK as u64).min(CHUNK as u64) as usize;
            input.read_exact(&mut bytes[..n])?;
            if i == 0 {
                gif = bytes.starts_with(b"GIF");
            }
            digests.push(hash(&bytes[..n])?);
        }
        // Small dependencies use their usual identity. Keep the established
        // APNG manifest representation, and distinguish a GIF block list.
        if count == 1 {
            record(&bytes)?;
        } else {
            let mut tag = if gif {
                b"M3WE GIF block list\0".to_vec()
            } else {
                b"M3WE APNG block list\0".to_vec()
            };
            tag.try_reserve_exact(
                std::mem::size_of_val(digests.as_slice())
                    .checked_add(8)
                    .context("ブロック数が不正です")?,
            )?;
            tag.extend_from_slice(&length.to_le_bytes());
            tag.extend_from_slice(digests.as_flattened());
            record(&tag)?;
        }
        Ok(Self {
            input,
            length,
            at: 0,
            cached: Some((count - 1) as u64),
            bytes,
            digests,
        })
    }
}
impl<R: Read + Seek> Read for Checked<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.at >= self.length {
            return Ok(0);
        }
        let block = self.at / CHUNK as u64;
        let start = block * CHUNK as u64;
        let size = (self.length - start).min(CHUNK as u64) as usize;
        if self.cached != Some(block) {
            self.cached = None;
            self.input.seek(SeekFrom::Start(start))?;
            self.input.read_exact(&mut self.bytes[..size])?;
            if hash(&self.bytes[..size])? != self.digests[block as usize] {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "アニメーション画像が変更されました。内容を確認して FX を再適用してください。",
                ));
            }
            self.cached = Some(block);
        }
        let offset = (self.at - start) as usize;
        let n = (size - offset).min(out.len());
        out[..n].copy_from_slice(&self.bytes[offset..offset + n]);
        self.at += n as u64;
        Ok(n)
    }
}
impl<R> Seek for Checked<R> {
    fn seek(&mut self, how: SeekFrom) -> io::Result<u64> {
        let pos = match how {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.at.checked_add_signed(d),
            SeekFrom::End(d) => self.length.checked_add_signed(d),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        self.at = pos;
        Ok(pos)
    }
}

struct Index {
    width: u32,
    height: u32,
    ends: Vec<f64>,
}

fn check_frame(w: u32, h: u32, fw: u32, fh: u32, x: u32, y: u32) -> Result<()> {
    ensure!(
        fw > 0
            && fh > 0
            && x.checked_add(fw).is_some_and(|v| v <= w)
            && y.checked_add(fh).is_some_and(|v| v <= h),
        "アニメーションのフレーム範囲が不正です"
    );
    Ok(())
}

fn extend(ends: &mut Vec<f64>, duration: f64) -> Result<()> {
    let start = ends.last().copied().unwrap_or(0.);
    let end = start + duration;
    ensure!(
        end.is_finite() && end > start,
        "アニメーションの時間を表現できません"
    );
    ends.try_reserve(1)?;
    ends.push(end);
    Ok(())
}

// Skip GIF color tables and length-prefixed data sub-blocks. Only the
// timing index is retained; decoding and disposal stay with image::GifDecoder.
fn gif_header(r: &mut impl Read, max: u32) -> Result<Index> {
    fn take<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
        let mut b = [0; N];
        r.read_exact(&mut b)?;
        Ok(b)
    }
    fn skip_table(r: &mut impl Read, flags: u8) -> Result<()> {
        if flags & 0x80 != 0 {
            let mut table = [0; 256 * 3];
            r.read_exact(&mut table[..3 * (2 << (flags & 7))])?;
        }
        Ok(())
    }
    let short = |a, b| u32::from(u16::from_le_bytes([a, b]));
    let [a, b, c, d, flags, _, _] = take(r)?;
    let (width, height) = (short(a, b), short(c, d));
    ensure!(
        width.min(height) > 0 && width.max(height) <= max,
        "GIF の寸法が範囲外です"
    );
    skip_table(r, flags)?;
    let mut ends = Vec::new();
    let mut delay = 0;
    loop {
        match take::<1>(r)?[0] {
            0x3b => break,
            0x21 => match take::<1>(r)?[0] {
                0xf9 => {
                    let [size, _, a, b, _, end] = take(r)?;
                    ensure!(size == 4 && end == 0, "GIF の制御ブロックが不正です");
                    delay = short(a, b);
                    continue;
                }
                0x01 => delay = 0, // plain text consumes the graphic control
                _ => {}
            },
            0x2c => {
                let [a, b, c, d, e, f, g, h, flags] = take(r)?;
                check_frame(
                    width,
                    height,
                    short(e, f),
                    short(g, h),
                    short(a, b),
                    short(c, d),
                )?;
                skip_table(r, flags)?;
                let _code_size = take::<1>(r)?;
                extend(&mut ends, f64::from(delay.max(1)) / 100.)?;
                delay = 0;
            }
            _ => bail!("GIF のブロックが不正です"),
        }
        let mut data = [0; 255];
        loop {
            let [len] = take(r)?;
            if len == 0 {
                break;
            }
            r.read_exact(&mut data[..usize::from(len)])?;
        }
    }
    ensure!(!ends.is_empty(), "画像にフレームがありません");
    Ok(Index {
        width,
        height,
        ends,
    })
}

fn header<R: Read + Seek>(r: &mut R, length: u64, max: u32) -> Result<Index> {
    r.rewind()?;
    let mut magic = [0; 8];
    r.read_exact(&mut magic)?;
    ensure!(&magic == MAGIC, "PNG の識別子を確認してください");
    let mut dims = None;
    let mut count = None;
    let mut ends = Vec::new();
    let mut at = 8u64;
    while at < length {
        let mut head = [0; 8];
        r.read_exact(&mut head)?;
        let n = u32::from_be_bytes(head[..4].try_into().unwrap());
        at = at
            .checked_add(u64::from(n) + 12)
            .context("PNG のオフセットが不正です")?;
        ensure!(
            n <= i32::MAX as u32 && at <= length,
            "PNG のチャンク長が不正です"
        );
        let kind = &head[4..];
        ensure!(dims.is_some() || kind == b"IHDR", "IHDR がありません");
        match kind {
            b"IHDR" => {
                ensure!(dims.is_none() && n == 13, "IHDR が不正です");
                let mut d = [0; 8];
                r.read_exact(&mut d)?;
                let w = u32::from_be_bytes(d[..4].try_into().unwrap());
                let h = u32::from_be_bytes(d[4..].try_into().unwrap());
                ensure!(
                    w != 0 && h != 0 && w.max(h) <= max,
                    "APNG の寸法が範囲外です"
                );
                dims = Some((w, h));
            }
            b"acTL" => {
                ensure!(count.is_none() && n == 8, "acTL が不正です");
                let mut d = [0; 4];
                r.read_exact(&mut d)?;
                let frames = u32::from_be_bytes(d) as usize;
                ensure!(frames != 0, "APNG のフレーム数を確認してください");
                count = Some(frames);
            }
            b"fcTL" => {
                ensure!(
                    n == 26 && ends.len() < count.unwrap_or(0),
                    "fcTL が不正です"
                );
                let mut d = [0; 26];
                r.read_exact(&mut d)?;
                let ticks = u16::from_be_bytes([d[20], d[21]]);
                let rate = u16::from_be_bytes([d[22], d[23]]);
                let (width, height) = dims.context("IHDR")?;
                let at = |i| u32::from_be_bytes(d[i..i + 4].try_into().unwrap());
                check_frame(width, height, at(4), at(8), at(12), at(16))?;
                let duration = if ticks == 0 {
                    0.01
                } else {
                    f64::from(ticks) / f64::from(if rate == 0 { 100 } else { rate })
                };
                extend(&mut ends, duration)?;
            }
            b"IEND" => {
                ensure!(
                    n == 0 && !ends.is_empty() && count == Some(ends.len()),
                    "APNG のフレーム数が一致しません"
                );
                let (width, height) = dims.context("IHDR")?;
                return Ok(Index {
                    width,
                    height,
                    ends,
                });
            }
            _ => {}
        }
        r.seek(SeekFrom::Start(at))?;
    }
    bail!("PNG に IEND がありません")
}

type Request = (usize, mpsc::SyncSender<Result<RgbaImage>>);
pub(super) struct Player {
    requests: Option<mpsc::SyncSender<Request>>,
    worker: Option<thread::JoinHandle<()>>,
    pub(super) width: u32,
    pub(super) height: u32,
}
impl Drop for Player {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Player {
    pub(super) fn open<R: Read + Seek + Send + 'static>(
        input: R,
        length: u64,
        max: u32,
        record: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<(Self, Vec<f64>)> {
        let mut source = Checked::open(input, length, record)?;
        let mut magic = [0; 8];
        source.read_exact(&mut magic)?;
        let png = &magic == MAGIC;
        let Index {
            width,
            height,
            ends,
        } = if png {
            header(&mut source, length, max)?
        } else {
            ensure!(
                matches!(&magic[..6], b"GIF87a" | b"GIF89a"),
                "ANIMATEDTEXTURE には APNG または GIF を指定してください"
            );
            source.seek(SeekFrom::Start(6))?;
            gif_header(&mut source, max)?
        };
        asset::byte_len([width, height, 1], 4)?;
        width.checked_mul(4).context("画像の行幅が不正です")?;
        let mut limits = image::Limits::no_limits();
        limits.max_image_width = Some(width);
        limits.max_image_height = Some(height);
        let (tx, rx) = mpsc::sync_channel::<Request>(0);
        // image::Frames isn't Send. Create and advance it on a single worker;
        // no queued frames, reopens, or background reads while paused.
        let worker = thread::Builder::new()
            .name("mme-animation".into())
            .spawn(move || {
                let mut next = rx.recv().ok();
                while next.is_some() {
                    let mut pos = 0usize;
                    let run = (|| -> Result<()> {
                        source.rewind()?;
                        let input = BufReader::new(&mut source);
                        let mut frames = if png {
                            let decoder =
                                image::codecs::png::PngDecoder::with_limits(input, limits.clone())?;
                            ensure!(decoder.is_apng()?, "アニメーションPNGを指定してください");
                            decoder.apng()?.into_frames()
                        } else {
                            let mut decoder = image::codecs::gif::GifDecoder::new(input)?;
                            decoder.set_limits(limits.clone())?;
                            decoder.into_frames()
                        };
                        while let Some((i, reply)) = next.as_ref() {
                            if *i < pos {
                                break;
                            }
                            for _ in pos..*i {
                                frames.next().context("FX animation frame")??;
                            }
                            let frame = frames.next().context("FX animation frame")??.into_buffer();
                            ensure!(
                                frame.dimensions() == (width, height),
                                "アニメーションの寸法が変わりました"
                            );
                            pos = *i + 1;
                            let _ = reply.send(Ok(frame));
                            next = rx.recv().ok();
                        }
                        Ok(())
                    })();
                    if let Err(e) = run
                        && let Some((_, reply)) = next.take()
                    {
                        let _ = reply.send(Err(e));
                        next = rx.recv().ok();
                    }
                }
            })?;
        Ok((
            Self {
                requests: Some(tx),
                worker: Some(worker),
                width,
                height,
            },
            ends,
        ))
    }
    pub(super) fn at(&self, i: usize) -> Result<RgbaImage> {
        let (tx, rx) = mpsc::sync_channel(0);
        self.requests
            .as_ref()
            .context("FX animation")?
            .send((i, tx))
            .map_err(|_| anyhow::anyhow!("FX animation decoder stopped"))?;
        rx.recv().context("FX animation decoder")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Cursor;

    fn sample() -> Vec<u8> {
        let src = include_str!("../../scripts/mme-time.mjs");
        let png = src
            .split_once("put('clock.png',Buffer.from('")
            .unwrap()
            .1
            .split_once('\'')
            .unwrap()
            .0;
        STANDARD.decode(png).unwrap()
    }

    #[test]
    fn gif_seek_beyond_old_frame_limit() -> Result<()> {
        let mut data = b"GIF89a\x01\0\x01\0\x80\0\0\xff\0\0\0\xff\0".to_vec();
        for i in 0..=16_384 {
            data.extend_from_slice(b"\x21\xf9\x04\0\x01\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02");
            data.extend([if i == 16_384 { 0x4c } else { 0x44 }, 1, 0]);
        }
        data.push(0x3b);
        let len = data.len() as u64;
        let (player, ends) = Player::open(Cursor::new(data.clone()), len, 1, |bytes| {
            assert_eq!(bytes, data);
            Ok(())
        })?;
        assert_eq!(ends.len(), 16_385);
        assert_eq!(super::index(&ends, 163.845), 16_384);
        assert_eq!(player.at(16_384)?.as_raw(), &[0, 255, 0, 255]);
        assert_eq!(player.at(0)?.as_raw(), &[255, 0, 0, 255]);
        data[19 + 8 + 5] = 2;
        assert!(Player::open(Cursor::new(data), len, 1, |_| Ok(())).is_err());
        Ok(())
    }

    #[test]
    fn gif_variable_delays() -> Result<()> {
        let src = include_str!("../../scripts/mme-time.mjs");
        let gif = src
            .split_once("put('clock.gif',Buffer.from('")
            .unwrap()
            .1
            .split_once('\'')
            .unwrap()
            .0;
        let data = STANDARD.decode(gif)?;
        let len = data.len() as u64;
        let (player, ends) = Player::open(Cursor::new(data), len, 4, |_| Ok(()))?;
        assert_eq!(ends.len(), 3);
        for (i, t) in [(2, 0.3), (0, 0.), (1, 0.1)] {
            assert_eq!(super::index(&ends, t), i);
            assert!(player.at(i)?.pixels().all(|p| p.0[i] == 255));
        }
        Ok(())
    }

    #[test]
    fn apng_seek_and_block_changes() -> Result<()> {
        let bytes = sample();
        let (player, ends) = Player::open(
            Cursor::new(bytes.clone()),
            bytes.len() as u64,
            16,
            |actual| {
                ensure!(actual == bytes, "input");
                Ok(())
            },
        )?;
        assert_eq!((player.width, player.height), (4, 4));
        assert_eq!(ends.len(), 3);
        for (v, t) in ends.iter().zip([0.1, 0.3, 0.5]) {
            assert!((*v - t).abs() < 1e-6);
        }
        for i in [2, 0, 1, 2, 1] {
            let frame = player.at(i)?;
            assert!(frame.pixels().all(|p| p.0[i] == 255
                && p.0[(i + 1) % 3] == 0
                && p.0[(i + 2) % 3] == 0
                && p.0[3] == 255));
        }
        let mut data = Checked::open(Cursor::new(vec![0u8; CHUNK + 4]), CHUNK as u64 + 4, |_| {
            Ok(())
        })?;
        data.input.get_mut()[100] = 12;
        assert_eq!(
            data.read(&mut [0; 10]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        Ok(())
    }

    #[test]
    #[ignore = "Streams a virtual GiB through the integrity checks and PNG decoder"]
    fn apng_decodes_frame_beyond_one_gib() -> Result<()> {
        const PADDING: u64 = 1 << 30;
        const BLOCK: usize = 64 << 10;

        struct Padded {
            head: Vec<u8>,
            chunk: Vec<u8>,
            tail: Vec<u8>,
            pos: u64,
        }
        impl Seek for Padded {
            fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
                let len = self.head.len() as u64 + PADDING + self.tail.len() as u64;
                self.pos = match from {
                    SeekFrom::Start(p) => Some(p),
                    SeekFrom::Current(d) => self.pos.checked_add_signed(d),
                    SeekFrom::End(d) => len.checked_add_signed(d),
                }
                .ok_or(io::ErrorKind::InvalidInput)?;
                Ok(self.pos)
            }
        }
        impl Read for Padded {
            fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
                let mut bytes = match self.pos.checked_sub(self.head.len() as u64) {
                    None => &self.head[self.pos as usize..],
                    Some(p) if p < PADDING => &self.chunk[(p % BLOCK as u64) as usize..],
                    Some(p) => self.tail.get((p - PADDING) as usize..).unwrap_or_default(),
                };
                let n = bytes.read(dst)?;
                self.pos += n as u64;
                Ok(n)
            }
        }

        // Insert complete private ancillary chunks between IDAT and the
        // second fcTL. The compressed data and APNG sequence numbers stay intact.
        let mut head = sample();
        let mut offset = MAGIC.len();
        loop {
            let size = u32::from_be_bytes(head[offset..offset + 4].try_into()?);
            let kind = &head[offset + 4..offset + 8];
            offset += size as usize + 12;
            if kind == b"IDAT" {
                break;
            }
        }
        let tail = head.split_off(offset);
        assert_eq!(&tail[4..8], b"fcTL");
        let mut chunk = vec![0; BLOCK];
        chunk[..4].copy_from_slice(&((BLOCK - 12) as u32).to_be_bytes());
        chunk[4..8].copy_from_slice(b"mmEt");
        let mut crc = flate2::Crc::new();
        crc.update(&chunk[4..BLOCK - 4]);
        chunk[BLOCK - 4..].copy_from_slice(&crc.sum().to_be_bytes());
        assert_eq!(PADDING % BLOCK as u64, 0);

        let mut stream = Padded {
            head,
            chunk,
            tail,
            pos: 0,
        };
        let length = stream.seek(SeekFrom::End(0))?;
        let (player, ends) = Player::open(stream, length, 16, |tag| {
            assert!(tag.len() < BLOCK);
            Ok(())
        })?;
        assert_eq!(ends.len(), 3);
        assert!((ends[1] - 0.3).abs() < 1e-6);
        let frame = player.at(1)?;
        assert_eq!(frame.dimensions(), (4, 4));
        assert!(frame.pixels().all(|p| p.0 == [0, 255, 0, 255]));
        Ok(())
    }

    // Virtual extended stream. No multi-gigabyte allocation or temporary
    // file. The interleaved data bodies are skipped by the timing index.
    #[test]
    fn apng_index_uses_64_bit_positions() -> Result<()> {
        struct Sparse {
            data: Vec<u8>,
            offset: u64,
            hole_start: u64,
            hole_len: u64,
        }
        impl Seek for Sparse {
            fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
                let SeekFrom::Start(at) = p else {
                    return Err(io::ErrorKind::Unsupported.into());
                };
                self.offset = at;
                Ok(at)
            }
        }
        impl Read for Sparse {
            fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
                let p = if self.offset < self.hole_start {
                    self.offset
                } else {
                    let rel = self.offset - self.hole_start;
                    if rel < self.hole_len {
                        let at = (rel % self.block()) as usize;
                        let n = (&self.chunk()[at..]).read(dst)?;
                        self.offset += n as u64;
                        return Ok(n);
                    }
                    self.offset - self.hole_len
                };
                let n = (&self.data[p as usize..]).read(dst)?;
                self.offset += n as u64;
                Ok(n)
            }
        }
        impl Sparse {
            fn chunk(&self) -> [u8; 8] {
                *b"\x60\0\0\0fdAT"
            }
            fn block(&self) -> u64 {
                0x60000000 + 12
            }
        }
        let data = sample();
        let hole_start = (data.windows(4).position(|p| p == b"fdAT").unwrap() - 4) as u64;
        let mut file = Sparse {
            data,
            offset: 0,
            hole_start,
            hole_len: 0,
        };
        file.hole_len = 45 * file.block();
        let n = file.data.len() as u64 + file.hole_len;
        assert!(n > 64 << 30);
        assert_eq!(header(&mut file, n, 16)?.ends.len(), 3);
        assert!(header(&mut file, n - 1, 16).is_err());
        Ok(())
    }
}
