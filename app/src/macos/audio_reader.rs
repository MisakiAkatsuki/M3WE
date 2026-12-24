use anyhow::{Result, ensure, Context};
use std::{ffi::{CString, c_char, c_void}, io::Write, path::Path, ptr::NonNull};

unsafe extern "C" {
    fn m3we_decode_open(path: *const c_char, hz: *mut u32, channels: *mut u32) -> *mut c_void;
    fn m3we_decode_read(handle: *mut c_void, buffer: *mut u8, bytes: u32, channels: u32) -> i32;
    fn m3we_decode_close(handle: *mut c_void);
}

pub(super) struct Reader {
    stream: NonNull<c_void>,
    pub rate: u32,
    pub channels: u32,
}
impl Drop for Reader {
    fn drop(&mut self) { unsafe { m3we_decode_close(self.stream.as_ptr()); } }
}
impl Reader {
    pub(super) fn open(path: &Path) -> Result<Self> {
        ensure!(super::audio_extension(&crate::project::extension(path)), "対応する音声ファイルを指定してください");
        let local = crate::project::local(path, false)?;
        let url = CString::new(local.as_os_str().as_encoded_bytes())?;
        let (mut rate, mut channels) = (0, 0);
        let stream = NonNull::new(unsafe { m3we_decode_open(url.as_ptr(), &mut rate, &mut channels) })
            .context("この Mac で音声を開けません。モノラルまたはステレオの音声を指定してください")?;
        Ok(Self { stream, rate, channels })
    }

    pub(super) fn decode(&self) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        let stride = 2 * self.channels as usize;
        let mut packet = vec![0u8; 16384 * stride];
        loop {
            // The decoder is owned on this thread, and cannot exceed packet.len().
            let n = unsafe { m3we_decode_read(self.stream.as_ptr(), packet.as_mut_ptr(),
                packet.len() as u32, self.channels) };
            ensure!(n >= 0 && n as usize <= packet.len(), "音声の読み込みに失敗しました");
            if n == 0 { break; }
            ensure!(data.len() + n as usize <= super::MAX_SAMPLES * stride, "音声が長すぎます");
            data.try_reserve(n as usize)?;
            data.extend_from_slice(&packet[..n as usize]);
        }
        ensure!(!data.is_empty(), "音声サンプルがありません");
        Ok(data)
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
