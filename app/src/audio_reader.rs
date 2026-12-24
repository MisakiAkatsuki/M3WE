//! Read local compressed audio with the same Windows runtime as movie export.
//! A probe negotiates PCM without reading the whole song on the UI thread.
use super::super::media_mp4::Session;
use anyhow::{Context, Result, ensure};
use std::{io::Write, os::windows::ffi::OsStrExt, path::Path};
use windows::{Win32::Media::MediaFoundation::*, core::PCWSTR};

const STREAM: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

#[cfg(test)]
#[test]
fn compressed_audio_mp3_preview_and_wav_export() -> Result<()> {
    use std::fs;
    let root = std::env::temp_dir().join(format!("m3we-mp3-{}", std::process::id()));
    fs::create_dir(&root)?;
    let path = root.join("テスト.MP3");
    let dest = root.join("copy.wav");
    let result = (|| -> Result<()> {
        // MPEG-1 Layer III, 128 kbps, 44.1 kHz. Zero side information:
        // no coded spectral data, so every channel decodes as silence.
        let mut frame = [0; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        fs::write(&path, frame.repeat(40))?;
        let (samples, rate, info) = super::decode_audio(&path)?;
        assert_eq!(rate, 44100);
        assert!(samples.len() > 30_000 && info.contains("MP3"));
        assert_eq!(super::packet_size(&path, 30)?, 5880);
        super::write_wav(&path, &mut fs::File::create_new(&dest)?)?;
        let (copy, hz, _) = super::decode_audio(&dest)?;
        assert_eq!((hz, copy), (rate, samples));
        Ok(())
    })();
    let _ = fs::remove_file(dest);
    let _ = fs::remove_file(path);
    let _ = fs::remove_dir(root);
    result
}
pub(super) struct Reader {
    reader: IMFSourceReader,
    timeline: Option<std::path::PathBuf>,
    _session: Session,
    pub rate: u32,
    pub channels: u32,
}

impl Reader {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        ensure!(
            super::audio_extension(&ext),
            "対応する音声ファイルを指定してください"
        );
        let path = crate::project::local(path, false)?;
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let session = Session::start()?;
        // SAFETY: the byte stream is read-only and local. The reader and all
        // sample buffers are released on this thread before MF shuts down.
        unsafe {
            let bytes = MFCreateFile(
                MF_ACCESSMODE_READ,
                MF_OPENMODE_FAIL_IF_NOT_EXIST,
                MF_FILEFLAGS_NONE,
                PCWSTR(name.as_ptr()),
            )?;
            let reader = MFCreateSourceReaderFromByteStream(&bytes, None).with_context(|| {
                format!("この環境で {ext} を開けません。音声形式を確認してください")
            })?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader
                .SetStreamSelection(STREAM, true)
                .context("音声トラックがありません")?;
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            reader
                .SetCurrentMediaType(STREAM, None, &out)
                .with_context(|| format!("この環境で {ext} の音声をデコードできません"))?;
            let (rate, channels) = Self::format(&reader)?;
            Ok(Self {
                reader,
                timeline: (ext=="m4a").then_some(path),
                _session: session,
                rate,
                channels,
            })
        }
    }

    fn format(reader: &IMFSourceReader) -> Result<(u32, u32)> {
        // SAFETY: query only the negotiated audio type of the live reader.
        unsafe {
            let ty = reader.GetCurrentMediaType(STREAM)?;
            let rate = ty.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
            let channels = ty.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?;
            ensure!(
                ty.GetGUID(&MF_MT_SUBTYPE)? == MFAudioFormat_PCM
                    && ty.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)? == 16
                    && matches!(channels, 1 | 2)
                    && (4_000..=384_000).contains(&rate)
                    && ty.GetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT)? == channels * 2,
                "モノラルまたはステレオの音声を指定してください"
            );
            Ok((rate, channels))
        }
    }

    pub(super) fn decode(&self) -> Result<Vec<u8>> {
        let mut pcm = Vec::new();
        let stride = self.channels as usize * 2;
        let mut empty = 0;
        loop {
            let (mut flags, mut sample) = (0, None);
            // SAFETY: a synchronous read fills the local flags and COM handle.
            unsafe {
                self.reader.ReadSample(
                    STREAM,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )?
            };
            ensure!(
                flags & MF_SOURCE_READERF_ERROR.0 as u32 == 0,
                "音声をデコードできません"
            );
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                ensure!(
                    Self::format(&self.reader)? == (self.rate, self.channels),
                    "途中で音声形式が変わるファイルには対応していません"
                );
            }
            let before = pcm.len();
            if let Some(sample) = sample {
                // SAFETY: check the byte count before locking. Each lock is
                // released before the sample is dropped, including on mismatch.
                unsafe {
                    let buffer = sample.ConvertToContiguousBuffer()?;
                    let len = buffer.GetCurrentLength()? as usize;
                    ensure!(
                        len % stride == 0 && len + pcm.len() <= super::MAX_SAMPLES * stride,
                        "音声の長さまたは形式を確認してください"
                    );
                    if len > 0 {
                        pcm.try_reserve(len)?;
                        let (mut ptr, mut used) = (std::ptr::null_mut(), 0);
                        buffer.Lock(&mut ptr, None, Some(&mut used))?;
                        let valid = !ptr.is_null() && used as usize == len;
                        if valid {
                            pcm.extend_from_slice(std::slice::from_raw_parts(ptr, len));
                        }
                        buffer.Unlock()?;
                        ensure!(valid, "音声のデータ長が一致しません");
                    }
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            empty = if before == pcm.len() { empty + 1 } else { 0 };
            ensure!(empty < 256, "音声サンプルを取得できません");
        }
        ensure!(!pcm.is_empty(), "音声サンプルがありません");
        if let Some(path) = &self.timeline
            && let Ok(range) = super::super::media_aac::play_range(path, self.rate, pcm.len()/stride)
        {
            pcm.copy_within(range.start*stride..range.end*stride, 0);
            pcm.truncate(range.len()*stride);
        }
        Ok(pcm)
    }

    pub(super) fn write_wav(&self, dest: &mut impl Write) -> Result<()> {
        let pcm = self.decode()?;
        let len = u32::try_from(pcm.len())?;
        dest.write_all(b"RIFF")?;
        dest.write_all(&(len + 36).to_le_bytes())?;
        dest.write_all(b"WAVEfmt \x10\0\0\0\x01\0")?;
        dest.write_all(&(self.channels as u16).to_le_bytes())?;
        dest.write_all(&self.rate.to_le_bytes())?;
        dest.write_all(&(self.rate * self.channels * 2).to_le_bytes())?;
        dest.write_all(&(self.channels as u16 * 2).to_le_bytes())?;
        dest.write_all(b"\x10\0data")?;
        dest.write_all(&len.to_le_bytes())?;
        dest.write_all(&pcm)?;
        Ok(())
    }
}
