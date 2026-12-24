// One AVAssetReader per backdrop worker. Timestamps share the editor's
// 100 ns timebase and are independent of the source frame rate.
unsafe extern "C" {
    fn m3we_movie_open(
        path: *const std::ffi::c_char,
        w: *mut u32,
        h: *mut u32,
    ) -> *mut std::ffi::c_void;
    fn m3we_movie_at(
        p: *mut std::ffi::c_void,
        ticks: i64,
        dst: *mut u8,
        bytes: usize,
        stamp: *mut i64,
        until: *mut i64,
    ) -> i32;
    fn m3we_movie_close(handle: *mut std::ffi::c_void);
}
mod dib_avi;
enum MovieStream {
    Asset(std::ptr::NonNull<std::ffi::c_void>),
    Dib(dib_avi::Reader),
}
struct MovieReader {
    stream: MovieStream,
    width: u32,
    height: u32,
    picture: Option<RgbaImage>,
    next: Option<()>,
    until: i64,
}
impl Drop for MovieReader {
    fn drop(&mut self) {
        if let MovieStream::Asset(handle) = &self.stream {
            unsafe {
                m3we_movie_close(handle.as_ptr());
            }
        }
    }
}
impl MovieReader {
    fn open(path: &Path) -> Result<Self> {
        let local = crate::project::local(path, false)?;
        let mut head = [0u8; 12];
        let mut file = std::fs::File::open(&local)?;
        file.read_exact(&mut head)?;
        ensure!(
            matches!(&head[4..8], b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free")
                || (&head[..4] == b"RIFF" && &head[8..] == b"AVI "),
            "この Mac で再生できるローカル動画を指定してください"
        );
        let name = std::ffi::CString::new(local.as_os_str().as_encoded_bytes())?;
        let (mut width, mut height) = (0, 0);
        let stream = if let Some(asset) = std::ptr::NonNull::new(unsafe {
            m3we_movie_open(name.as_ptr(), &mut width, &mut height)
        }) {
            MovieStream::Asset(asset)
        } else if &head[..4] == b"RIFF" {
            let reader = dib_avi::Reader::open(file)?;
            (width, height) = (reader.width, reader.height);
            MovieStream::Dib(reader)
        } else {
            anyhow::bail!("背景動画を開けません。形式と解像度を確認してください")
        };
        Ok(Self {
            stream,
            width,
            height,
            picture: None,
            next: None,
            until: 0,
        })
    }
    fn at(&mut self, frame: f64) -> Result<(Option<i64>, Option<&RgbaImage>)> {
        let t = (frame * TICKS as f64 / 30.).round() as i64;
        let pix = self
            .picture
            .get_or_insert_with(|| RgbaImage::new(self.width, self.height));
        let mut stamp = 0;
        // Decoder verifies the BGRA stride, aperture and destination length.
        let result = match &mut self.stream {
            MovieStream::Asset(handle) => unsafe {
                m3we_movie_at(
                    handle.as_ptr(),
                    t,
                    pix.as_mut_ptr(),
                    pix.len(),
                    &mut stamp,
                    &mut self.until,
                )
            },
            MovieStream::Dib(reader) => {
                reader.decode(t, pix.as_mut(), &mut stamp, &mut self.until)?
            }
        };
        ensure!(result >= 0, "背景動画を読み込めません");
        self.next = (result == 2).then_some(());
        if result == 0 {
            self.picture = None;
            return Ok((None, None));
        }
        Ok((Some(stamp), self.picture.as_ref()))
    }
}
