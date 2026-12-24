//! AVAssetWriter owns the private staging file until the last sample is committed.
use super::{Format, Job, Pending, media_audio::Pcm};
use anyhow::{Context, Result, ensure};
use std::{ffi::{CString, c_char, c_void}, path::Path, ptr::NonNull};

unsafe extern "C" {
    fn m3we_writer_open(path: *const c_char, width: u32, height: u32, fps: u32, mbps: u32,
        hz: u32, channels: u32, profile: u32) -> *mut c_void;
    fn m3we_writer_push(writer: *mut c_void, frame: u32, pixels: *const u8,
        pcm: *const u8, len: usize) -> bool;
    fn m3we_writer_finish(writer: *mut c_void) -> bool;
    fn m3we_writer_close(writer: *mut c_void);
}

struct Writer(NonNull<c_void>);
impl Drop for Writer {
    fn drop(&mut self) { unsafe { m3we_writer_close(self.0.as_ptr()); } }
}

pub(super) struct Mp4 {
    writer: Writer,
    bytes: usize,
    pending: Pending,
}
impl Mp4 {
    pub fn new(path: &Path, job: &Job, pcm: Option<&Pcm>) -> Result<Self> {
        let (profile, codec) = match job.format {
            Format::Prores4444 => (1, "ProRes 4444"),
            Format::Prores422Hq => (2, "ProRes 422 HQ"),
            Format::Mp4 => (0, "H.264 / AAC"),
            _ => anyhow::bail!("動画の形式を確認してください"),
        };
        let pending = Pending::new(path, job.format.ext())?;
        let name = CString::new(pending.path.as_os_str().as_encoded_bytes())?;
        let (hz, channels) = pcm.map_or((0,0),|p|(p.rate,p.channels));
        let ptr = unsafe { m3we_writer_open(name.as_ptr(), job.width, job.height, job.fps,
            job.video_mbps(), hz, channels, profile) };
        let writer = Writer(NonNull::new(ptr).with_context(|| format!("{codec} の書き出しを開始できません"))?);
        Ok(Self { writer, bytes: job.width as usize * job.height as usize * 4, pending })
    }
    pub fn push(&self, frame: u32, pixels: &[u8], sound: Option<&[u8]>) -> Result<()> {
        ensure!(pixels.len() == self.bytes, "動画の画素数が一致しません");
        let pcm = sound.unwrap_or_default();
        // AVFoundation gets independent copies before this call returns.
        ensure!(unsafe { m3we_writer_push(self.writer.0.as_ptr(), frame, pixels.as_ptr(), pcm.as_ptr(), pcm.len()) },
            "動画の書き出しに失敗しました（フレーム {frame}）");
        Ok(())
    }
    pub fn finish(self) -> Result<()> {
        ensure!(unsafe { m3we_writer_finish(self.writer.0.as_ptr()) }, "動画を確定できません");
        drop(self.writer);
        self.pending.publish()
    }
}
