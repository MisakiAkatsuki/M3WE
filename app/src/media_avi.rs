//! Classic RIFF AVI, bottom-up BGR24 + optional interleaved integer PCM.
//! Every part owns a complete header and index; the source clock is shared.
use super::{Job, Pending, media_audio::Pcm};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
    path::Path,
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
};

fn id(b: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*b)
}
fn words(out: &mut impl Write, items: &[u32]) -> std::io::Result<()> {
    for word in items {
        out.write_all(&word.to_le_bytes())?;
    }
    Ok(())
}
struct Avi {
    file: BufWriter<File>,
    pending: Pending,
    stride: usize,
    w: usize,
    h: usize,
    data: Vec<u8>,
    index: Vec<u32>,
    movie_at: u64,
    movie_size: u32,
}
impl Avi {
    pub fn new(path: &Path, job: &Job, first: u32, count: u32, pcm: Option<&Pcm>) -> Result<Self> {
        let pending = Pending::new(path, "avi")?;
        let mut file = BufWriter::new(File::create_new(&pending.path)?);
        let (w, h, fps) = (job.width, job.height, job.fps);
        let stride = (w * 3).next_multiple_of(4);
        let bytes = stride * h;
        let packet = pcm.map_or(0, Pcm::packet);
        let rate = (bytes + packet + 16).saturating_mul(fps);
        let channels = if pcm.is_some() { 2 } else { 1 };
        let flags = if pcm.is_some() { 0x110 } else { 0x10 };
        let hdrl = 4 + 64 + 124 + if pcm.is_some() { 102 } else { 0 };
        words(
            &mut file,
            &[
                id(b"RIFF"),
                0,
                id(b"AVI "),
                id(b"LIST"),
                hdrl,
                id(b"hdrl"),
                id(b"avih"),
                56,
                (1_000_000 + fps / 2) / fps,
                rate,
                0,
                flags,
                count,
                0,
                channels,
                bytes + packet,
                w,
                h,
                0,
                0,
                0,
                0,
                id(b"LIST"),
                116,
                id(b"strl"),
                id(b"strh"),
                56,
                id(b"vids"),
                id(b"DIB "),
                0,
                0,
                0,
                1,
                fps,
                0,
                count,
                bytes,
                u32::MAX,
                0,
                0,
                w | h << 16,
                id(b"strf"),
                40,
                40,
                w,
                h,
                1 | 24 << 16,
                0,
                bytes,
                0,
                0,
                0,
                0,
            ],
        )?;
        if let Some(p) = pcm {
            let block = p.align();
            words(
                &mut file,
                &[
                    id(b"LIST"),
                    94,
                    id(b"strl"),
                    id(b"strh"),
                    56,
                    id(b"auds"),
                    0,
                    0,
                    0,
                    0,
                    block,
                    p.rate * block,
                    0,
                    p.samples(first, first + count),
                    packet,
                    u32::MAX,
                    block,
                    0,
                    0,
                    id(b"strf"),
                    18,
                    1 | p.channels << 16,
                    p.rate,
                    p.rate * block,
                    block | p.bits << 16,
                ],
            )?;
            file.write_all(&[0, 0])?;
        }
        words(&mut file, &[id(b"LIST"), 0, id(b"movi")])?;
        let movie_at = file.stream_position()? - 8;
        Ok(Self {
            file,
            pending,
            stride: stride as usize,
            w: w as usize,
            h: h as usize,
            data: vec![0; bytes as usize],
            index: Vec::new(),
            movie_at,
            movie_size: 4,
        })
    }
    pub fn push(&mut self, bgra: &[u8], audio: Option<&[u8]>) -> Result<()> {
        ensure!(bgra.len() == self.w * self.h * 4, "AVI画素数が一致しません");
        for (row, src) in self
            .data
            .chunks_exact_mut(self.stride)
            .rev()
            .zip(bgra.chunks_exact(self.w * 4))
        {
            for (dst, p) in row.chunks_exact_mut(3).zip(src.chunks_exact(4)) {
                dst.copy_from_slice(&p[..3]);
            }
        }
        for (code, packet) in [(b"00db", Some(self.data.as_slice())), (b"01wb", audio)] {
            let Some(packet) = packet else { continue };
            let size = packet.len() as u32;
            self.index
                .extend_from_slice(&[id(code), 0x10, self.movie_size, size]);
            words(&mut self.file, &[id(code), size])?;
            self.file.write_all(packet)?;
            if size & 1 != 0 {
                self.file.write_all(&[0])?;
            }
            self.movie_size += 8 + size + (size & 1);
        }
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        words(&mut self.file, &[id(b"idx1"), self.index.len() as u32 * 4])?;
        words(&mut self.file, &self.index)?;
        let len = self.file.stream_position()?;
        ensure!(
            len <= i32::MAX as u64,
            "AVI書き出しサイズが上限を超えました"
        );
        self.file.seek(SeekFrom::Start(4))?;
        words(&mut self.file, &[len as u32 - 8])?;
        self.file.seek(SeekFrom::Start(self.movie_at))?;
        words(&mut self.file, &[self.movie_size])?;
        self.file.flush()?;
        drop(self.file);
        self.pending.publish()
    }
}

// Overlap bottom-up BGR conversion and disk writes with the next GPU frame.
// A rendezvous limits ownership to one frame here and one being drawn.
struct Frame {
    pixels: Vec<u8>,
    masks: Vec<Pending>,
}

pub(super) struct AviWriter {
    sender: Option<SyncSender<Frame>>,
    worker: Option<JoinHandle<Result<()>>>,
}

impl AviWriter {
    pub(super) fn start(path: &Path, job: &Job, pcm: Option<Pcm>, limit: u32) -> Result<Self> {
        let (sender, receiver) = mpsc::sync_channel(0);
        let path = path.to_owned();
        let job = job.clone();
        let worker = thread::Builder::new()
            .name("m3we-avi".into())
            .spawn(move || encode(&path, &job, pcm, limit, receiver))?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(worker),
        })
    }

    pub(super) fn push(&mut self, pixels: Vec<u8>, masks: Vec<Pending>) -> Result<()> {
        let sender = self.sender.as_ref()
            .context("動画の書き出しは終了しました")?;
        if sender.send(Frame { pixels, masks }).is_err() {
            // Preserve the encoder's original error, including destination conflicts.
            self.join()?;
            bail!("動画の書き出しが中断されました");
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<()> {
        self.join()
    }

    fn join(&mut self) -> Result<()> {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            worker.join()
                .map_err(|_| anyhow::anyhow!("動画の書き出しが中断されました"))??;
        }
        Ok(())
    }
}

impl Drop for AviWriter {
    fn drop(&mut self) {
        // A failed render or a cancelled export must release pending files
        // before the user retries the same destination.
        let _ = self.join();
    }
}

fn encode(
    path: &Path,
    job: &Job,
    mut pcm: Option<Pcm>,
    limit: u32,
    receiver: Receiver<Frame>,
) -> Result<()> {
    let count = job.count();
    let mut avi = None;
    for n in 0..count {
        let Frame { pixels, masks } = receiver.recv()
            .context("動画の書き出しを中止しました")?;
        let audio = pcm.as_mut().map(|a| a.read(n)).transpose()?;
        if avi.is_none() {
            let part = if count > limit {
                path.join(format!("part_{:06}.avi", n / limit + 1))
            } else {
                path.to_path_buf()
            };
            avi = Some(Avi::new(&part, job, n, limit.min(count - n), pcm.as_ref())?);
        }
        avi.as_mut().unwrap().push(&pixels, audio.as_deref())?;
        if (n + 1) % limit == 0 || n + 1 == count {
            avi.take().unwrap().finish()?;
        }
        for mask in masks {
            mask.publish()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use super::super::Format;

    #[test]
    fn avi_aborts_incomplete_parts_and_reports_write_errors() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "M3WE-video-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&root)?;
        let job = Job {
            width: 3,
            height: 2,
            end: 2,
            format: Format::Avi,
            ..Job::default()
        };
        let path = root.join("single.avi");
        let mut writer = AviWriter::start(&path, &job, None, 3)?;
        writer.push(vec![0; 24], vec![])?;
        drop(writer);
        assert_eq!(fs::read_dir(&root)?.count(), 0);

        let mut writer = AviWriter::start(&path, &job, None, 3)?;
        writer.push(vec![0; 23], vec![])?;
        let err = writer.push(vec![0; 24], vec![]).unwrap_err();
        assert!(err.to_string().contains("AVI画素数"));
        assert_eq!(fs::read_dir(&root)?.count(), 0);

        let first = root.join("part_000001.avi");
        let second = root.join("part_000002.avi");
        let mut writer = AviWriter::start(&root, &job, None, 2)?;
        writer.push(vec![1; 24], vec![])?;
        writer.push(vec![2; 24], vec![])?;
        fs::write(&second, b"existing")?;
        writer.push(vec![3; 24], vec![])?;
        assert!(writer.finish().is_err());
        assert!(first.is_file());
        assert_eq!(fs::read(&second)?, b"existing");
        fs::remove_file(first)?;
        fs::remove_file(second)?;
        fs::remove_dir(root)?;
        Ok(())
    }
}
