//! AVAssetWriter owns the private staging file until the last sample is committed.
use super::{Format, Job, Pending, media_audio::Pcm};
use anyhow::{Context, Result, ensure};
use std::{ffi::{CString, c_char, c_void}, path::Path, ptr::NonNull};

unsafe extern "C" {
    fn m3we_writer_open(path: *const c_char, width: u32, height: u32, fps: u32, mbps: u32,
        hz: u32, channels: u32, profile: u32) -> *mut c_void;
    fn m3we_writer_ready(writer: *mut c_void, video: bool, audio: bool, audio_first: bool) -> u32;
    fn m3we_writer_video(writer: *mut c_void, frame: u32, pixels: *const u8, last: bool) -> bool;
    fn m3we_writer_audio(writer: *mut c_void, pcm: *const u8, len: usize, last: bool) -> bool;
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
    count: u32,
    next_audio: u32,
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
        let count = job.count();
        Ok(Self {
            writer, bytes: job.width as usize * job.height as usize * 4, pending,
            count, next_audio: if pcm.is_some() { 0 } else { count },
        })
    }

    pub fn push(&mut self, frame: u32, pixels: &[u8], mut sound: Option<&mut Pcm>) -> Result<()> {
        ensure!(pixels.len() == self.bytes && frame < self.count, "動画のフレームが不正です");
        let ptr = self.writer.0.as_ptr();
        let last = frame + 1 == self.count;
        let mut video = true;
        // Keep just this frame and one PCM packet in memory. End each input
        // as soon as it runs out so the other input can drain on the last call.
        while video || (last && self.next_audio < self.count) {
            let audio = self.next_audio < self.count;
            // Both append calls copy the data before returning.
            match unsafe { m3we_writer_ready(ptr, video, audio, self.next_audio < frame) } {
                1 => {
                    ensure!(unsafe { m3we_writer_video(ptr, frame, pixels.as_ptr(), last) },
                        "映像を書き込めません（フレーム {frame}）");
                    video = false;
                }
                2 => {
                    let n = self.next_audio;
                    let packet = sound.as_deref_mut().context("音声が見つかりません")?.read(n)?;
                    ensure!(unsafe { m3we_writer_audio(ptr, packet.as_ptr(), packet.len(), n + 1 == self.count) },
                        "音声を書き込めません（フレーム {n}）");
                    self.next_audio += 1;
                }
                _ => anyhow::bail!("動画の書き出しに失敗しました（フレーム {frame}）"),
            }
        }
        Ok(())
    }
    pub fn finish(self) -> Result<()> {
        ensure!(unsafe { m3we_writer_finish(self.writer.0.as_ptr()) }, "動画を確定できません");
        drop(self.writer);
        self.pending.publish()
    }
}

#[test]
fn movie_audio_drains_when_video_backpressures() -> Result<()> {
    use std::fs;
    let root = std::env::temp_dir().join(format!("M3WE-movie-audio-{}", std::process::id()));
    let wav = Pending::new(&root, "wav")?;
    // One stereo sample is enough: Pcm pads the rest of the timeline with silence.
    fs::write(&wav.path, b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\x04\0\0\0\0\0\0\0")?;
    for format in [Format::Prores4444, Format::Prores422Hq, Format::Mp4] {
        let job = Job {
            format, start: 0, end: 149, width: 320, height: 180, fps: 30,
            audio: Some(wav.path.clone()), ..Default::default()
        };
        let movie = Pending::new(&root, format.ext())?;
        let mut pcm = Pcm::new(&wav.path, &job)?;
        let mut writer = Mp4::new(&movie.path, &job, Some(&pcm))?;
        let mut frame = vec![255; writer.bytes];
        for n in 0..job.count() {
            frame[0] = n as u8;
            writer.push(n, &frame, Some(&mut pcm))?;
        }
        assert_eq!(writer.next_audio, job.count());
        writer.finish()?;
        assert!(fs::metadata(&movie.path)?.len() > 0);
    }
    Ok(())
}
