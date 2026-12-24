//! Read local, uncompressed AVI when AVFoundation does not expose a video
//! track. Scan bounded RIFF chunks once, then seek straight to the requested
//! DIB. Compressed formats remain the responsibility of AVFoundation.
use super::TICKS;
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    ops::Range,
};

type Tag = [u8; 4];

pub(super) struct Reader {
    file: File,
    frames: Vec<u64>,
    scale: u32,
    rate: u32,
    stride: usize,
    bytes: usize,
    bottom_up: bool,
    buffer: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn read<const N: usize>(file: &mut File, at: u64) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn word(bytes: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap())
}

struct Chunk {
    tag: Tag,
    data: Range<u64>,
}
fn next(file: &mut File, region: &mut Range<u64>, budget: &mut usize) -> Result<Option<Chunk>> {
    if region.is_empty() {
        return Ok(None);
    }
    ensure!(
        *budget > 0 && region.end - region.start >= 8,
        "AVI のチャンクが無効です"
    );
    *budget -= 1;
    let header = read::<8>(file, region.start)?;
    let len = u64::from(word(&header, 4));
    let mut tag = header[..4].try_into().unwrap();
    let mut data = region.start + 8..region.start + 8 + len;
    region.start = data.end + (len & 1);
    ensure!(
        region.start <= region.end,
        "AVI のチャンクが途中で切れています"
    );
    if &tag == b"LIST" {
        ensure!(len >= 4, "AVI のリストが無効です");
        tag = read(file, data.start)?;
        data.start += 4;
    }
    Ok(Some(Chunk { tag, data }))
}

impl Reader {
    pub(super) fn open(mut file: File) -> Result<Self> {
        let header = read::<12>(&mut file, 0)?;
        let end = u64::from(word(&header, 4)) + 8;
        ensure!(
            &header[..4] == b"RIFF" && &header[8..] == b"AVI " && end == file.metadata()?.len(),
            "単一の RIFF AVI ファイルを指定してください"
        );
        let mut budget = 2_100_000;
        let mut top = 12..end;
        let (mut hdrl, mut movi) = (None, None);
        while let Some(chunk) = next(&mut file, &mut top, &mut budget)? {
            match &chunk.tag {
                b"hdrl" => hdrl = Some(chunk.data),
                b"movi" => movi = Some(chunk.data),
                _ => {}
            }
        }
        let mut header = hdrl.context("AVI ヘッダーがありません")?;
        let mut stream = 0u8;
        let mut video = None;
        while let Some(mut list) = next(&mut file, &mut header, &mut budget)? {
            if &list.tag != b"strl" {
                continue;
            }
            let (mut meta, mut fmt) = (None, None);
            while let Some(chunk) = next(&mut file, &mut list.data, &mut budget)? {
                let size = chunk.data.end - chunk.data.start;
                match &chunk.tag {
                    b"strh" if size >= 36 => meta = Some(read::<36>(&mut file, chunk.data.start)?),
                    b"strf" if size >= 40 => fmt = Some(read::<40>(&mut file, chunk.data.start)?),
                    _ => {}
                }
            }
            if let (Some(h), Some(f)) = (meta, fmt)
                && &h[..4] == b"vids"
            {
                video = Some((h, f));
                break;
            }
            stream += 1;
            ensure!(stream < 100, "AVI ストリームの数が多すぎます");
        }
        let (h, f) = video.context("AVI に動画がありません")?;
        let (scale, rate) = (word(&h, 20), word(&h, 24));
        let width = word(&f, 4);
        let signed_height = word(&f, 8) as i32;
        let height = signed_height.unsigned_abs();
        let planes_bits = word(&f, 12);
        let bits = planes_bits >> 16;
        ensure!(
            word(&f, 0) >= 40
                && planes_bits & 0xffff == 1
                && matches!(bits, 24 | 32)
                && word(&f, 16) == 0
                && word(&h, 28) == 0,
            "未対応の AVI 形式です"
        );
        ensure!(
            scale > 0
                && rate > 0
                && u64::from(rate) <= u64::from(scale) * 1000
                && u64::from(scale) <= u64::from(rate) * 600,
            "AVI のフレームレートが無効です"
        );
        ensure!(
            crate::export::valid_output_size(width.into(), height.into()),
            "AVI の解像度が無効です"
        );
        let bytes = (bits / 8) as usize;
        let stride = (width as usize * bytes).next_multiple_of(4);
        let size = stride * height as usize;
        let number = [b'0' + stream / 10, b'0' + stream % 10];
        let mut frames = Vec::new();
        let mut movie = movi.context("AVI にフレームがありません")?;
        // Accept a single rec list level, including interleaved PCM. Do not
        // trust file offsets in idx1 or allocate from a declared frame count.
        let mut record = None;
        loop {
            let region = record.as_mut().unwrap_or(&mut movie);
            let Some(chunk) = next(&mut file, region, &mut budget)? else {
                if record.take().is_some() {
                    continue;
                }
                break;
            };
            if &chunk.tag == b"rec " && record.is_none() {
                record = Some(chunk.data);
            } else if chunk.tag[..2] == number && matches!(&chunk.tag[2..], b"db" | b"dc") {
                ensure!(
                    chunk.data.end - chunk.data.start == size as u64 && frames.len() < 1_000_000,
                    "AVI のフレームサイズまたはフレーム数が無効です"
                );
                frames.push(chunk.data.start);
            }
        }
        ensure!(
            !frames.is_empty() && (word(&h, 32) == 0 || word(&h, 32) as usize == frames.len()),
            "AVI のフレーム数が一致しません"
        );
        Ok(Self {
            file,
            frames,
            scale,
            rate,
            stride,
            bytes,
            bottom_up: signed_height > 0,
            buffer: vec![0; size],
            width,
            height,
        })
    }

    fn stamp(&self, index: usize) -> i64 {
        let rate = u128::from(self.rate);
        ((index as u128 * u128::from(self.scale) * TICKS as u128 + rate / 2) / rate) as i64
    }

    pub(super) fn decode(
        &mut self,
        t: i64,
        dest: &mut [u8],
        stamp: &mut i64,
        until: &mut i64,
    ) -> Result<i32> {
        *until = self.stamp(self.frames.len());
        if t < 0 || t >= *until {
            return Ok(0);
        }
        // Find the interval using the same rounded clock as forward playback.
        let mut left = 0;
        let mut right = self.frames.len();
        while left + 1 < right {
            let mid = (left + right) / 2;
            if self.stamp(mid) <= t {
                left = mid
            } else {
                right = mid
            }
        }
        *stamp = self.stamp(left);
        *until = self.stamp(left + 1);
        self.file.seek(SeekFrom::Start(self.frames[left]))?;
        self.file.read_exact(&mut self.buffer)?;
        let width = self.width as usize;
        ensure!(
            dest.len() == width * self.height as usize * 4,
            "AVI の出力サイズが一致しません"
        );
        for (y, row) in dest.chunks_exact_mut(width * 4).enumerate() {
            let pos = if self.bottom_up {
                self.height as usize - 1 - y
            } else {
                y
            };
            let src = &self.buffer[pos * self.stride..pos * self.stride + width * self.bytes];
            for (pixel, bgr) in row.chunks_exact_mut(4).zip(src.chunks_exact(self.bytes)) {
                pixel[..3].copy_from_slice(&bgr[..3]);
                pixel[3] = 255;
            }
        }
        Ok(if left + 1 < self.frames.len() { 2 } else { 1 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{Format, Job, media_avi::AviWriter};
    use std::fs;

    #[test]
    fn avi_writer_roundtrip_with_padding_seek_and_eof() -> Result<()> {
        let path = std::env::temp_dir().join(format!("m3we-{}.avi", uuid::Uuid::new_v4()));
        let job = Job {
            format: Format::Avi,
            width: 3,
            height: 2,
            start: 0,
            end: 1,
            fps: 30,
            ..Job::default()
        };
        let mut writer = AviWriter::start(&path, &job, None, 2)?;
        let bgra: Vec<u8> = (0..6).flat_map(|i| [7 + i, 21 + i, 120 + i, 255]).collect();
        writer.push(bgra.clone(), Vec::new())?;
        writer.push(vec![0; 24], Vec::new())?;
        writer.finish()?;
        let mut reader = Reader::open(File::open(&path)?)?;
        let (mut stamp, mut until) = (0, 0);
        let mut frame = vec![0; 24];
        assert_eq!(
            reader.decode(333_333, &mut frame, &mut stamp, &mut until)?,
            1
        );
        assert_eq!((stamp, until), (333_333, 666_667));
        assert!(frame.chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
        assert_eq!(
            reader.decode(666_667, &mut frame, &mut stamp, &mut until)?,
            0
        );
        assert_eq!(reader.decode(0, &mut frame, &mut stamp, &mut until)?, 2);
        assert_eq!(frame, bgra);
        drop(reader);
        let mut data = fs::read(&path)?;
        let at = data.windows(4).position(|w| w == b"00db").unwrap();
        data[at + 4..at + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        fs::write(&path, &data)?;
        assert!(Reader::open(File::open(&path)?).is_err());
        fs::remove_file(path)?;
        Ok(())
    }
}
