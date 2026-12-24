// The audio worker keeps the same 48 kHz resampler and transport as WinMM.
// Core Audio retains four fixed buffers. The completion callback never calls Rust.
struct Stream {
    queue: std::ptr::NonNull<std::ffi::c_void>,
    first: i64,
    limit: usize,
    audition: bool,
    step: f64,
    next: usize,
    total: usize,
}

unsafe extern "C" {
    fn m3we_audio_open() -> *mut std::ffi::c_void;
    fn m3we_audio_close(p: *mut std::ffi::c_void);
    fn m3we_audio_reset(p: *mut std::ffi::c_void);
    fn m3we_audio_send(p: *mut std::ffi::c_void, pcm: *const i16, count: usize) -> i32;
}

impl Stream {
    fn open() -> Result<Self> {
        let queue = std::ptr::NonNull::new(unsafe { m3we_audio_open() })
            .ok_or_else(|| anyhow::anyhow!("Core Audio の出力を開けません"))?;
        Ok(Self { queue, first: 0, limit: 0, audition: false, step: 1., next: 0, total: 0 })
    }
    fn reset(&mut self) {
        unsafe { m3we_audio_reset(self.queue.as_ptr()); }
        self.total = 0;
        self.next = 0;
    }
    fn begin(&mut self, pos: Position, hz: u32, len: usize) {
        self.reset();
        self.limit = pos.source_end(hz, len);
        self.audition = pos.clock.is_none() && pos.origin == pos.end as f64;
        (self.first, self.step, self.total) = pos.bounds(hz, len, Instant::now());
    }
    fn feed(&mut self, source: &[[f32; 2]], volume: f32, generation: &AtomicU64, ticket: u64) -> Result<()> {
        while self.next < self.total {
            let end = (self.next + 4096).min(self.total);
            let pcm = render_pcm(&source[..self.limit], self.first, self.step,
                self.next..end, self.total, self.audition, volume);
            if generation.load(Ordering::Acquire) != ticket { break; }
            // The worker owns the queue and the slice is copied before return.
            match unsafe { m3we_audio_send(self.queue.as_ptr(), pcm.as_ptr(), pcm.len()) } {
                1 => self.next = end,
                0 => break,
                _ => anyhow::bail!("Core Audio で音声を再生できません"),
            }
        }
        Ok(())
    }
}
impl Drop for Stream {
    fn drop(&mut self) { unsafe { m3we_audio_close(self.queue.as_ptr()); } }
}
