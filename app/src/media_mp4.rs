//! Encode using the Windows Media Foundation sink writer on the export thread.
use super::{Job, Pending, media_audio::Pcm, media_aac};
use anyhow::{Context, Result, ensure};
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::{
    Win32::{Media::MediaFoundation::*, System::Com::*},
    core::PCWSTR,
};

pub(super) struct Session;
impl Session {
    pub(super) fn start() -> Result<Self> {
        // SAFETY: balance COM and MF on the calling thread. A UI thread may
        // already have an STA. Its existing COM initialization must survive.
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr.0 == 0x80010106u32 as i32 {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?
            } else {
                hr.ok()?
            }
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(e.into());
            }
        }
        Ok(Self)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: Session is dropped after its sink writer on this thread.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}
/// Check the registered transforms without creating a sink or a video file.
pub(crate) fn mp4_components() -> (Option<bool>, Option<bool>) {
    use windows::core::GUID;
    fn registered(category: GUID, major: GUID, sub: GUID) -> Option<bool> {
        let output = MFT_REGISTER_TYPE_INFO { guidMajorType: major, guidSubtype: sub };
        let mut items: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: MFTEnumEx returns an owned array of COM references. Release each
        // reference and the array on this thread before dropping the MF session.
        unsafe {
            MFTEnumEx(category, MFT_ENUM_FLAG_ALL, None, Some(&output), &mut items, &mut count).ok()?;
            if !items.is_null() {
                for i in 0..count as usize {
                    std::ptr::drop_in_place(items.add(i));
                }
                CoTaskMemFree(Some(items.cast()));
            }
        }
        Some(count > 0)
    }
    let Ok(_session) = Session::start() else { return (None, None) };
    (
        registered(MFT_CATEGORY_VIDEO_ENCODER, MFMediaType_Video, MFVideoFormat_H264),
        registered(MFT_CATEGORY_AUDIO_ENCODER, MFMediaType_Audio, MFAudioFormat_AAC),
    )
}

pub(super) struct Mp4 {
    writer: IMFSinkWriter,
    _session: Session,
    pending: Pending,
    video: u32,
    audio: Option<(u32, u32, u64)>,
    fps: u32,
    bytes: usize,
}
fn pair(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}
fn video(job: &Job, compressed: bool) -> windows::core::Result<IMFMediaType> {
    let (w, h) = (job.width, job.height);
    let mbps = job.video_mbps();
    // SAFETY: Media type is owned here. Keys and subtype GUIDs are SDK constants.
    unsafe {
        let mt = MFCreateMediaType()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(
            &MF_MT_SUBTYPE,
            if compressed {
                &MFVideoFormat_H264
            } else {
                &MFVideoFormat_RGB32
            },
        )?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, pair(job.fps, 1))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        if compressed {
            mt.SetUINT32(&MF_MT_AVG_BITRATE, mbps * 1_000_000)?;
            mt.SetUINT32(&MF_MT_MPEG2_PROFILE, 100)?;
        } else {
            mt.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
        }
        Ok(mt)
    }
}
fn sound(p: &Pcm, compressed: bool) -> windows::core::Result<IMFMediaType> {
    // SAFETY: As in video(), use the PCM source format validated by Wave.
    unsafe {
        let mt = MFCreateMediaType()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        mt.SetGUID(
            &MF_MT_SUBTYPE,
            if compressed {
                &MFAudioFormat_AAC
            } else {
                &MFAudioFormat_PCM
            },
        )?;
        mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, p.channels)?;
        mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, p.rate)?;
        mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        mt.SetUINT32(
            &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
            if compressed {
                24000
            } else {
                p.rate * p.channels * 2
            },
        )?;
        if !compressed {
            mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, p.channels * 2)?;
        }
        Ok(mt)
    }
}
impl Mp4 {
    pub fn new(path: &Path, job: &Job, pcm: Option<&Pcm>) -> Result<Self> {
        let pending = Pending::new(path, "mp4")?;
        let name: Vec<_> = pending.path.as_os_str().encode_wide().chain([0]).collect();
        let session = Session::start().context("Windowsのメディア機能を初期化できません")?;
        // SAFETY: name owns a NUL-terminated absolute local path, all interface
        // objects outlive each call. Sink writes into a new private directory.
        unsafe {
            let writer = MFCreateSinkWriterFromURL(PCWSTR(name.as_ptr()), None, None)?;
            let index = writer.AddStream(&video(job, true)?)?;
            let options = MFCreateMediaType()?;
            options.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
            writer
                .SetInputMediaType(index, &video(job, false)?, &options)
                .context("H.264 エンコーダー設定")?;
            let audio = if let Some(p) = pcm {
                let i = writer.AddStream(&sound(p, true)?)?;
                writer
                    .SetInputMediaType(i, &sound(p, false)?, None)
                    .context("AAC エンコーダー設定")?;
                Some((i, p.rate, u64::from(p.samples(0, job.count()))))
            } else {
                None
            };
            writer.BeginWriting()?;
            let output = Self {
                writer,
                _session: session,
                pending,
                video: index,
                audio,
                fps: job.fps,
                bytes: (job.width * job.height * 4) as usize,
            };
            if let (Some((index, rate, _)), Some(pcm)) = (audio, pcm) {
                // A complete AAC packet gives the decoder overlap for the onset.
                let lead = vec![0; (media_aac::LEAD * pcm.align()) as usize];
                output.sample(index, 0, Self::lead_time(rate), &lead)?;
            }
            Ok(output)
        }
    }
    fn lead_time(rate: u32) -> i64 {
        i64::from(media_aac::LEAD) * 10_000_000 / i64::from(rate)
    }
    fn sample(&self, stream: u32, time: i64, duration: i64, bytes: &[u8]) -> Result<()> {
        let size = u32::try_from(bytes.len())?;
        // SAFETY: MFCreateMemoryBuffer allocates at least size bytes. No
        // fallible operations occur between Lock and Unlock.
        unsafe {
            let buf = MFCreateMemoryBuffer(size)?;
            let mut data = std::ptr::null_mut();
            buf.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
            buf.Unlock()?;
            buf.SetCurrentLength(size)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(stream, &sample)?;
        }
        Ok(())
    }
    pub fn push(&self, frame: u32, pixels: &[u8], sound: Option<&[u8]>) -> Result<()> {
        ensure!(pixels.len() == self.bytes, "MP4画素数が一致しません");
        let ticks = |x: u32| x as i64 * 10_000_000 / self.fps as i64;
        let time = ticks(frame);
        let duration = ticks(frame + 1) - time;
        self.sample(self.video, time, duration, pixels)?;
        if let (Some((i, rate, _)), Some(data)) = (self.audio, sound) {
            self.sample(i, Self::lead_time(rate) + time, duration, data)?
        }
        Ok(())
    }
    pub fn finish(self) -> Result<()> {
        // SAFETY: Finalize only once, after BeginWriting and all samples.
        unsafe {
            self.writer.Finalize()?;
        }
        drop(self.writer);
        if let Some((_, rate, samples)) = self.audio {
            media_aac::finish(&self.pending.path, rate, samples)
                .context("MP4の音声の開始と終了を設定できません")?;
        }
        self.pending.publish()
    }
}
