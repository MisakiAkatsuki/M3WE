//! Encode using the Windows Media Foundation sink writer on the export thread.
use super::{Job, Pending, media_aac, media_audio::Pcm};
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
        let output = MFT_REGISTER_TYPE_INFO {
            guidMajorType: major,
            guidSubtype: sub,
        };
        let mut items: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: MFTEnumEx returns an owned array of COM references. Release each
        // reference and the array on this thread before dropping the MF session.
        unsafe {
            MFTEnumEx(
                category,
                MFT_ENUM_FLAG_ALL,
                None,
                Some(&output),
                &mut items,
                &mut count,
            )
            .ok()?;
            if !items.is_null() {
                for i in 0..count as usize {
                    std::ptr::drop_in_place(items.add(i));
                }
                CoTaskMemFree(Some(items.cast()));
            }
        }
        Some(count > 0)
    }
    let Ok(_session) = Session::start() else {
        return (None, None);
    };
    (
        registered(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFMediaType_Video,
            MFVideoFormat_H264,
        ),
        registered(
            MFT_CATEGORY_AUDIO_ENCODER,
            MFMediaType_Audio,
            MFAudioFormat_AAC,
        ),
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
    width: usize,
    nv12: Vec<u8>,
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
                &MFVideoFormat_NV12
            },
        )?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, pair(job.fps, 1))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        if compressed {
            mt.SetUINT32(&MF_MT_AVG_BITRATE, mbps * 1_000_000)?;
            mt.SetUINT32(&MF_MT_MPEG2_PROFILE, 100)?;
        } else {
            mt.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)?;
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
// RGB32 via MF's implicit converter can use a different matrix at SD sizes.
// Supply the encoder with limited-range Rec.709 at every output size. The
// input is top-down BGRA. Round once per 2x2 chroma sample to preserve neutrals.
fn to_nv12(bgra: &[u8], width: usize, nv12: &mut [u8]) {
    use rayon::prelude::*;
    let (y, uv) = nv12.split_at_mut(bgra.len() / 4);
    bgra.par_chunks_exact(width * 8)
        .zip(y.par_chunks_exact_mut(width * 2))
        .zip(uv.par_chunks_exact_mut(width))
        .for_each(|((rows, luma), chroma)| {
            let (upper, lower) = rows.split_at(width * 4);
            let (top, bottom) = luma.split_at_mut(width);
            for (x, pair) in chroma.chunks_exact_mut(2).enumerate() {
                let mut rgb = [0i32; 3];
                for (row, dst) in [(upper, &mut *top), (lower, &mut *bottom)] {
                    for i in x * 2..x * 2 + 2 {
                        let b = i32::from(row[i * 4]);
                        let g = i32::from(row[i * 4 + 1]);
                        let r = i32::from(row[i * 4 + 2]);
                        dst[i] = (16 + ((11966 * r + 40254 * g + 4064 * b + 32768) >> 16)) as u8;
                        rgb[0] += r;
                        rgb[1] += g;
                        rgb[2] += b;
                    }
                }
                let [r, g, b] = rgb;
                pair[0] = (128 + ((28784 * b - 22188 * g - 6596 * r + 131072) >> 18)) as u8;
                pair[1] = (128 + ((28784 * r - 26145 * g - 2639 * b + 131072) >> 18)) as u8;
            }
        });
}

#[test]
fn nv12_preserves_rec709_range_orientation_and_chroma() {
    let mut out = [0u8; 6];
    for (bgra, yuv) in [
        ([0, 0, 0, 255], [16, 128, 128]),
        ([255, 255, 255, 255], [235, 128, 128]),
        ([0, 0, 255, 255], [63, 102, 240]),
        ([255, 0, 0, 255], [32, 240, 118]),
    ] {
        to_nv12(&bgra.repeat(4), 2, &mut out);
        let [y, u, v] = yuv;
        assert_eq!(out, [y, y, y, y, u, v]);
    }
    to_nv12(
        &[0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 0, 255],
        2,
        &mut out,
    );
    assert_eq!(out, [63, 173, 32, 16, 128, 128]);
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
                width: job.width as usize,
                nv12: vec![0; (job.width * job.height * 3 / 2) as usize],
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
    pub fn push(&mut self, frame: u32, pixels: &[u8], sound: Option<&[u8]>) -> Result<()> {
        ensure!(pixels.len() == self.bytes, "MP4画素数が一致しません");
        let ticks = |x: u32| x as i64 * 10_000_000 / self.fps as i64;
        let time = ticks(frame);
        let duration = ticks(frame + 1) - time;
        to_nv12(pixels, self.width, &mut self.nv12);
        self.sample(self.video, time, duration, &self.nv12)?;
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
