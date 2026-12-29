use crate::{edit::Document};
use anyhow::{Result, ensure};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows::{Win32::Media::Audio::*, core::PSTR};

#[cfg(windows)]
const HEADER: u32 = std::mem::size_of::<WAVEHDR>() as u32;

// Keep a fixed amount of PCM queued regardless of the clip's length.
#[cfg(windows)]
struct Packet {
    header: Box<WAVEHDR>,
    _samples: Vec<i16>,
}

#[cfg(windows)]
struct Stream {
    handle: HWAVEOUT,
    queue: std::collections::VecDeque<Packet>,
    first: i64,
    limit: usize,
    audition: bool,
    step: f64,
    next: usize,
    total: usize,
}

#[derive(Clone, Copy)]
struct Position {
    origin: f64,
    end: u32,
    offset: i32,
    speed: f64,
    // Audition always plays the exact selected frame, even on a cold device.
    clock: Option<Instant>,
}

impl Position {
    fn source_end(&self, hz: u32, len: usize) -> usize {
        let frames = (self.end as i64 + 1 - self.offset as i64).max(0);
        (frames * hz as i64 / 30).min(len as i64) as usize
    }
    fn bounds(&self, hz: u32, len: usize, now: Instant) -> (i64, f64, usize) {
        let advance = self.clock.map_or(0., |sent| {
            now.saturating_duration_since(sent).as_secs_f64() * self.speed * 30.
        });
        let first = ((self.origin + advance - self.offset as f64) * hz as f64 / 30.) as i64;
        let end = self.source_end(hz, len) as i64;
        let step = hz as f64 * self.speed / 48_000.;
        let total = if end <= 0 || first >= end {
            0
        } else {
            ((end - first) as f64 / step).ceil() as usize
        };
        (first, step, total)
    }
}

// The source slice ends at the requested boundary. Resampling the last
// fraction of a sample must never pull in the following frame.
fn render_pcm(
    source: &[[f32; 2]], first: i64, step: f64, packet: std::ops::Range<usize>,
    total: usize, audition: bool, volume: f32,
) -> Vec<i16> {
    let mut samples = Vec::with_capacity(packet.len() * 2);
    for i in packet {
        let x = first as f64 + i as f64 * step;
        if x < 0. || source.is_empty() {
            samples.extend([0i16; 2]);
            continue;
        }
        let k = (x as usize).min(source.len() - 1);
        let next = (k + 1).min(source.len() - 1);
        // Match the WPF one-millisecond ramps on both ends of one-frame
        // auditions. Regular playback keeps its full level, including loops.
        let gain = if audition {
            let edge = i.min(total - 1 - i);
            volume * (edge.min(48) as f32 / 48.)
        } else {
            volume
        };
        for c in 0..2 {
            let a = source[k][c];
            let v = a + (source[next][c] - a) * x.fract() as f32;
            samples.push((v * gain * 32767.).round() as i16);
        }
    }
    samples
}

#[cfg(windows)]
impl Stream {
    fn open() -> Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: 1,
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut handle = HWAVEOUT::default();
        let result = unsafe {
            waveOutOpen(
                Some(&mut handle),
                u32::MAX,
                &format,
                None,
                None,
                CALLBACK_NULL,
            )
        };
        ensure!(result == 0, "オーディオ出力を開けません ({result})");
        Ok(Self {
            handle,
            first: 0,
            limit: 0,
            audition: false,
            step: 1.,
            total: 0,
            next: 0,
            queue: Default::default(),
        })
    }
    fn reset(&mut self) {
        self.total = 0;
        self.next = 0;
        if self.queue.is_empty() {
            return;
        }
        unsafe {
            waveOutReset(self.handle);
            for mut packet in self.queue.drain(..) {
                if waveOutUnprepareHeader(self.handle, &mut *packet.header, HEADER) != 0 {
                    // Never free memory still held by the sound driver.
                    std::mem::forget(packet);
                }
            }
        }
    }
    fn begin(&mut self, position: Position, hz: u32, len: usize) {
        self.reset();
        self.limit = position.source_end(hz, len);
        self.audition = position.clock.is_none() && position.origin == position.end as f64;
        (self.first, self.step, self.total) = position.bounds(hz, len, Instant::now());
    }
    fn feed(
        &mut self,
        source: &[[f32; 2]],
        volume: f32,
        generation: &AtomicU64,
        ticket: u64,
    ) -> Result<()> {
        while let Some(front) = self.queue.front_mut() {
            // WinMM retains ownership of queued headers until unprepare succeeds.
            if unsafe { waveOutUnprepareHeader(self.handle, &mut *front.header, HEADER) } != 0 {
                break;
            }
            self.queue.pop_front();
        }
        while self.queue.len() < 4 && self.next < self.total {
            let end = (self.next + 4096).min(self.total);
            let mut samples = render_pcm(&source[..self.limit], self.first, self.step,
                self.next..end, self.total, self.audition, volume);
            // A pending open, seek or scrub may have been cancelled.
            if generation.load(Ordering::Acquire) != ticket {
                return Ok(());
            }
            let mut header = Box::new(WAVEHDR {
                lpData: PSTR(samples.as_mut_ptr().cast()),
                dwBufferLength: (samples.len() * 2) as u32,
                ..Default::default()
            });
            unsafe {
                ensure!(
                    waveOutPrepareHeader(self.handle, &mut *header, HEADER) == 0,
                    "音声バッファを準備できません"
                );
                let status = waveOutWrite(self.handle, &mut *header, HEADER);
                self.queue.push_back(Packet {
                    header,
                    _samples: samples,
                });
                ensure!(status == 0, "音声を再生できません ({status})");
            }
            self.next = end;
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for Stream {
    fn drop(&mut self) {
        self.reset();
        unsafe {
            waveOutClose(self.handle);
        }
    }
}

#[cfg(target_os = "macos")]
include!("macos/stream.rs");

// All WinMM handles, header allocations and PCM conversion belong to this
// thread. Transport changes wake it immediately; normal refills don't depend
// on the UI frame rate. Dropping the sender also wakes a sleeping worker.
struct Output {
    command: mpsc::Sender<(u64, Option<Position>)>,
    errors: mpsc::Receiver<(u64, anyhow::Error)>,
    generation: Arc<AtomicU64>,
    volume: Arc<AtomicU32>,
}

impl Output {
    fn new(samples: Arc<Vec<[f32; 2]>>, hz: u32, gain: f32) -> Result<Self> {
        let (command, incoming) = mpsc::channel::<(u64, Option<Position>)>();
        let (report, errors) = mpsc::channel();
        let output = Self {
            command,
            errors,
            generation: Arc::new(AtomicU64::new(0)),
            volume: Arc::new(AtomicU32::new(gain.to_bits())),
        };
        let generation = output.generation.clone();
        let volume = output.volume.clone();
        std::thread::Builder::new()
            .name("m3we-audio".into())
            .spawn(move || {
                let mut stream = Stream::open().ok();
                let mut ticket = 0;
                loop {
                    let message = if stream.as_ref().is_some_and(|s| s.next < s.total) {
                        match incoming.recv_timeout(Duration::from_millis(35)) {
                            Ok(command) => Some(command),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        let Ok(command) = incoming.recv() else { break };
                        Some(command)
                    };
                    if let Some((id, position)) = message {
                        if generation.load(Ordering::Acquire) != id {
                            continue;
                        }
                        ticket = id;
                        let Some(position) = position else {
                            if let Some(s) = &mut stream {
                                s.reset();
                            }
                            continue;
                        };
                        if stream.is_none() {
                            match Stream::open() {
                                Ok(s) => stream = Some(s),
                                Err(e) => {
                                    let _ = report.send((ticket, e));
                                    continue;
                                }
                            }
                        }
                        if let Some(s) = &mut stream {
                            s.begin(position, hz, samples.len());
                        }
                    }
                    let gain = f32::from_bits(volume.load(Ordering::Relaxed));
                    if let Some(s) = &mut stream
                        && let Err(e) = s.feed(&samples, gain, &generation, ticket)
                    {
                        stream = None;
                        let _ = report.send((ticket, e));
                    }
                }
            })?;
        Ok(output)
    }
    fn set(&self, position: Option<Position>) -> Result<()> {
        let ticket = self
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.command
            .send((ticket, position))
            .map_err(|_| anyhow::anyhow!("オーディオ出力が停止しました"))
    }
    fn check(&self) -> Result<()> {
        while let Ok((ticket, error)) = self.errors.try_recv() {
            if ticket == self.generation.load(Ordering::Acquire) {
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

// Each pair is [low, high] across all channels, including the zero line.
// The same reduction works on stereo samples and on precomputed bins.
pub(crate) type Waveform = Arc<WaveTrace>;

#[derive(Default)]
pub(crate) struct WaveTrace {
    levels: Vec<[f32; 2]>,
    // The timeline and a docked lyric editor can display the same samples
    // at different sizes. Moving a dock invalidates its absolute path.

}

impl WaveTrace {
    pub(crate) fn levels(&self)->&[[f32;2]]{&self.levels}
    pub(crate) fn new(levels: Vec<[f32; 2]>) -> Waveform {
        Arc::new(Self { levels, ..Default::default() })
    }
}

fn peak_range(samples: &[[f32; 2]]) -> [f32; 2] {
    let mut low = 0f32;
    let mut high = 0f32;
    for &[a, b] in samples {
        low = low.min(a).min(b);
        high = high.max(a).max(b);
    }
    [low.max(-1.), high.min(1.)]
}

/// FileQueue can prepare the complete waveform before touching the current tab.
/// Device handles stay on the playback thread.
#[derive(Clone)]
pub(crate) struct Prepared {
    path: PathBuf,
    encoding: Arc<str>,
    samples: Arc<Vec<[f32; 2]>>,
    peaks: Arc<Vec<[f32; 2]>>,
    overview: Waveform,
    hz: u32,
}

type Decode = OnceLock<Result<Prepared, String>>;

impl Prepared {
    pub(crate) fn frame_count(&self) -> u32 {
        (self.samples.len() as u64 * 30).div_ceil(u64::from(self.hz)) as u32
    }
    pub(crate) fn open(path: &Path) -> Result<Self> {
        // Coalesce simultaneous requests from FileQueue and scene activation.
        // A later explicit reload must still see the current contents on disk.
        static JOBS: Mutex<Vec<(PathBuf, Weak<Decode>)>> = Mutex::new(Vec::new());
        let task = {
            let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            jobs.retain(|(_, task)| task.strong_count() != 0);
            if let Some(job) = jobs
                .iter()
                .find(|(p, _)| p == path)
                .and_then(|(_, task)| task.upgrade())
            {
                job
            } else {
                let job = Arc::new(Decode::new());
                jobs.push((path.to_owned(), Arc::downgrade(&job)));
                job
            }
        };
        task.get_or_init(|| Self::decode(path).map_err(|e| e.to_string()))
            .clone()
            .map_err(anyhow::Error::msg)
    }
    fn decode(path: &Path) -> Result<Self> {
        let (samples, hz, encoding) = crate::export::decode_audio(path)?;
        Self::from_pcm(path,samples,hz,encoding)
    }
    pub(crate) fn sequence(edits:Vec<crate::export::AudioEdit>)->Result<Self>{
        let (samples,hz,encoding)=crate::export::decode_sequence(edits)?;
        Self::from_pcm(Path::new(""),samples,hz,encoding)
    }
    fn from_pcm(path:&Path,samples:Vec<[f32;2]>,hz:u32,encoding:String)->Result<Self>{
        ensure!(
            !samples.is_empty() && (4000..=384000).contains(&hz),
            "音声のサンプル数または周波数が不正です"
        );
        let peaks: Vec<_> = samples
            .chunks((hz / 120) as usize)
            .map(peak_range)
            .collect();
        let n = peaks.len();
        let overview = (0..200)
            .map(|i| peak_range(&peaks[n * i / 200..(n * (i + 1)).div_ceil(200)]))
            .collect();
        Ok(Self {
            path: path.into(),
            encoding: encoding.into(),
            samples: Arc::new(samples),
            peaks: Arc::new(peaks),
            overview: WaveTrace::new(overview),
            hz,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Transport {
    end: u32,
    offset: i32,
    speed: f64,
    cycle: u64,
}

pub struct Player {
    envelope: Option<([u32; 4], Waveform)>,
    failed: Option<PathBuf>,
    pub path: Option<PathBuf>,
    pub(crate) encoding: Arc<str>,
    pub samples: Arc<Vec<[f32; 2]>>,
    peaks: Arc<Vec<[f32; 2]>>,
    pub(crate) overview: Waveform,
    pub hz: u32,
    stream: Option<Output>,
    transport: Option<Transport>,
    pub volume: f32,
    pub last: Option<u32>,
    cursor_stamp: Option<(u64, u64)>,
    pub playing: bool,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            path: None,
            encoding: Arc::default(),
            samples: Arc::default(),
            peaks: Arc::default(),
            overview: Arc::default(),
            envelope: None,
            failed: None,
            hz: 0,
            stream: None,
            transport: None,
            volume: 1.,
            last: None,
            cursor_stamp: None,
            playing: false,
        }
    }
}

impl Player {
    pub(crate) fn clear_track(&mut self) {
        // Preview volume belongs to the window, including when visiting a
        // silent tab or detaching its WAV before loading the next one.
        *self = Self { volume: self.volume, ..Self::default() };
    }
    // Bins are aligned to the decoded sample clock. Using exactly 120 bins/s
    // would shift the waveform with respect to the cursor on 44.1 kHz audio.
    pub(crate) fn waveform(
        &mut self,
        left: f32,
        span: f32,
        offset: i32,
        pixels: usize,
    ) -> Waveform {
        let columns = pixels.clamp(1, 8192);
        let id = [
            left.to_bits(),
            span.to_bits(),
            offset as u32,
            columns as u32,
        ];
        if let Some((key, data)) = &self.envelope
            && *key == id
        {
            return data.clone();
        }
        let hop = (self.hz / 120).max(1) as usize;
        let per_frame = self.hz as f64 / 30.;
        let first = (left as f64 - offset as f64) * per_frame;
        let trim = (-(offset as f64) * per_frame).max(0.);
        let step = span as f64 * per_frame / columns as f64;
        let mut levels = Vec::with_capacity(columns);
        for column in 0..columns {
            let start = first + column as f64 * step;
            let stop = first + (column + 1) as f64 * step;
            let value = if stop <= trim || start.max(trim) >= self.samples.len() as f64 {
                [0.; 2]
            } else if step < hop as f64 || self.peaks.is_empty() {
                let i = start.max(trim).floor() as usize;
                let j = (stop.ceil() as usize).min(self.samples.len());
                peak_range(&self.samples[i..j])
            } else {
                let i = start.max(trim).floor() as usize / hop;
                let j = (stop.ceil() as usize).div_ceil(hop).min(self.peaks.len());
                // The first audible bin may straddle the discarded head.
                if (i * hop) < trim.floor() as usize {
                    let end = ((i + 1) * hop).min(self.samples.len());
                    let head = peak_range(&self.samples[trim.floor() as usize..end]);
                    peak_range(&[head, peak_range(&self.peaks[i + 1..j])])
                } else {
                    peak_range(&self.peaks[i..j])
                }
            };
            levels.push(value);
        }
        let data = WaveTrace::new(levels);
        self.envelope = Some((id, data.clone()));
        data
    }
    pub(crate) fn scene_range(&self, doc: &Document) -> Option<WaveRange> {
        let path = doc.output.playback_audio()?;
        let (first, last) = self.range(path, doc.output.offset)?;
        Some(WaveRange { first, last, extends: last > doc.scene.end })
    }
    pub(crate) fn range(&self, path: &Path, offset: i32) -> Option<(u32, u32)> {
        if self.path.as_deref() != Some(path) || self.hz == 0 || self.samples.is_empty() {
            return None;
        }
        let count = (self.samples.len() as u64 * 30).div_ceil(u64::from(self.hz));
        let first = i64::from(offset.max(0));
        let last = i64::from(offset) + count as i64 - 1;
        (first..=1_000_000)
            .contains(&last)
            .then_some((first as u32, last as u32))
    }
    pub(crate) fn install(&mut self, prepared: Prepared) {
        self.stream = None;
        self.transport = None;
        self.playing = false;
        self.last = None;
        self.cursor_stamp = None;
        self.samples = prepared.samples;
        self.envelope = None;
        self.failed = None;
        self.hz = prepared.hz;
        self.encoding = prepared.encoding;
        self.path = Some(prepared.path);
        self.peaks = prepared.peaks;
        self.overview = prepared.overview;
    }
    fn observe_cursor(&mut self, d: &Document) -> bool {
        let last = self.last.replace(d.frame);
        let stamp = (d.mcp_id, d.audition_serial);
        let Some((project, serial)) = self.cursor_stamp.replace(stamp) else {
            return false;
        };
        // Returning to a tab that shares the WAV is not a seek. A playback
        // stop can also restore its start frame without an audition request.
        project == d.mcp_id && (serial != d.audition_serial
            || (self.transport.is_none() && last.is_some_and(|f| f != d.frame)))
    }
    pub(crate) fn sync_native(&mut self,d:&Document,playback:Option<(Instant,f64)>,until:Option<u32>,audition:bool,mute:bool)->Result<()>{
        if mute || self.path.is_none() || self.path.as_deref() != d.output.playback_audio() {
            self.observe_cursor(d);
            self.playing=false;
            self.transport=None;
            self.stream=None;
            return Ok(())
        }
        if self.stream.is_none(){
            if playback.is_none()&&!audition{self.observe_cursor(d);return Ok(())}
            self.stream=Some(Output::new(self.samples.clone(),self.hz,self.volume)?);
        }
        self.stream.as_ref().unwrap().volume.store(self.volume.to_bits(),Ordering::Relaxed);
        self.sync_transport(d,playback,until,audition,Instant::now())
    }
    fn sync_transport(
        &mut self,
        d: &Document,
        playback: Option<(Instant, f64)>,
        once: Option<u32>,
        audition: bool,
        now: Instant,
    ) -> Result<()> {
        let preview = self.observe_cursor(d);
        let output = self.stream.as_ref().unwrap();
        let was_playing = self.playing;
        self.playing = playback.is_some();
        if let Some((begin, start)) = playback {
            let end = once.unwrap_or(d.last);
            // Two frames at 2x can wrap on every 30 Hz tick without the
            // displayed frame ever going backwards. Count full passes using
            // the same unrounded clock used for the initial audio seek.
            let mut origin =
                start + now.saturating_duration_since(begin).as_secs_f64() * d.speed * 30.;
            let mut cycle = 0;
            if d.looped && once.is_none() && origin >= end as f64 + 1. {
                let width = (end.saturating_sub(d.start) + 1) as f64;
                let elapsed = origin - d.start as f64;
                cycle = (elapsed / width).floor() as u64;
                origin = d.start as f64 + elapsed.rem_euclid(width);
            }
            let transport = Transport {
                end,
                offset: d.output.offset,
                speed: d.speed,
                cycle,
            };
            if !was_playing || self.transport != Some(transport) {
                output.set(Some(Position {
                    origin,
                    end,
                    offset: d.output.offset,
                    speed: d.speed,
                    clock: Some(now),
                }))?;
                self.transport = Some(transport);
            }
        } else if audition && self.volume > 0. && preview {
            // A ruler drag can stop playback and seek before the next paint.
            // Setting a new position cancels the old stream in one operation.
            self.transport = None;
            output.set(Some(Position {
                origin: d.frame as f64,
                end: d.frame,
                offset: d.output.offset,
                speed: 1.,
                clock: None,
            }))?;
        } else if self.transport.take().is_some() {
            output.set(None)?;
        }
        output.check()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WaveRange {
    pub first: u32,
    pub last: u32,
    pub extends: bool,
}

impl WaveRange {
    pub(crate) fn label(self, english: bool) -> String {
        let span = format!("{} – {} F", self.first, self.last);
        if !self.extends {
            span
        } else if english {
            format!("{span}  ·  Extend scene")
        } else {
            format!("{span}  ·  最終Fを延長")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Player, Position};
    use anyhow::Result;
    use std::{
        path::Path,
        sync::{Arc, mpsc},
        time::{Duration, Instant},
    };

    #[test]
    fn wav_loop_restarts_at_same_display_frame_and_skips_missed_cycles() -> Result<()> {
        let mut doc = super::Document::new(crate::scene::blank(), None);
        doc.start = 12;
        doc.last = 13;
        doc.frame = 12;
        doc.speed = 2.;
        doc.looped = true;
        doc.output.offset = 3;
        let (command, messages) = mpsc::channel();
        let mut audio = Player {
            stream: Some(super::Output {
                command,
                errors: mpsc::channel().1,
                generation: Default::default(),
                volume: Default::default(),
            }),
            ..Player::default()
        };
        let begin = Instant::now();
        let playback = Some((begin, 12.));
        // At 30 Hz the displayed frame remains 12. A delayed tick should
        // issue just one seek, preserving the fractional time in that pass.
        for (ns, origin) in [(0, 12.), (33_333_334, 12.), (125_000_000, 13.5)] {
            let now = begin + Duration::from_nanos(ns);
            audio.sync_transport(&doc, playback, None, false, now)?;
            let position = messages.try_recv()?.1.unwrap();
            assert!((position.origin - origin).abs() < 0.00001);
            assert_eq!((position.end, position.speed, position.offset), (13, 2., 3));
            audio.sync_transport(&doc, playback, None, false, now)?;
            assert!(messages.try_recv().is_err());
        }
        Ok(())
    }

    #[test]
    fn wav_selection_and_non_looping_playback_stop_without_restarting() -> Result<()> {
        let mut doc = super::Document::new(crate::scene::blank(), None);
        doc.start = 12;
        doc.last = 13;
        doc.frame = 12;
        doc.speed = 2.;
        let (command, messages) = mpsc::channel();
        let mut audio = Player {
            stream: Some(super::Output {
                command,
                errors: mpsc::channel().1,
                generation: Default::default(),
                volume: Default::default(),
            }),
            ..Player::default()
        };
        let begin = Instant::now();
        let playback = Some((begin, 12.));
        let later = begin + Duration::from_millis(100);
        for (looped, once) in [(true, Some(15)), (false, None)] {
            doc.looped = looped;
            audio.sync_transport(&doc, playback, once, true, begin)?;
            assert_eq!(messages.try_recv()?.1.unwrap().end, once.unwrap_or(13));
            audio.sync_transport(&doc, playback, once, true, later)?;
            assert!(messages.try_recv().is_err());
            audio.sync_transport(&doc, None, None, true, later)?;
            assert!(messages.try_recv()?.1.is_none());
            assert!(!audio.playing && audio.transport.is_none());
            audio.sync_transport(&doc, None, None, true, later)?;
            assert!(messages.try_recv().is_err());
        }
        Ok(())
    }

    #[test]
    fn wav_scrub_retriggers_only_explicit_requests_and_interrupts_playback() -> Result<()> {
        let mut doc = super::Document::new(crate::scene::blank(), None);
        doc.output.offset = 3;
        doc.frame = 12;
        doc.last = 60;
        let now = Instant::now();
        let (command, messages) = mpsc::channel();
        let mut audio = Player {
            stream: Some(super::Output {
                command,
                errors: mpsc::channel().1,
                generation: Default::default(),
                volume: Default::default(),
            }),
            ..Player::default()
        };
        let paused = |audio: &mut Player, d: &super::Document| audio.sync_transport(d, None, None, true, now);
        paused(&mut audio, &doc)?;
        assert!(messages.try_recv().is_err());
        doc.scrub(12);
        paused(&mut audio, &doc)?;
        let position = messages.try_recv()?.1.unwrap();
        assert_eq!(position.bounds(48000, 48000, now), (14400, 1., 1600));
        doc.ruler_seek(12);
        paused(&mut audio, &doc)?;
        assert!(messages.try_recv().is_err());
        doc.ruler_seek(13);
        doc.ruler_seek(12);
        paused(&mut audio, &doc)?;
        assert_eq!(messages.try_recv()?.1.unwrap().end, 12);
        audio.sync_transport(&doc, Some((now, 12.)), None, true, now)?;
        assert!(messages.try_recv()?.1.unwrap().clock.is_some());
        doc.ruler_seek(15);
        paused(&mut audio, &doc)?;
        let single = messages.try_recv()?.1.unwrap();
        assert!(single.clock.is_none() && single.end == 15 && single.origin == 15.);
        assert!(audio.transport.is_none() && messages.try_recv().is_err());
        audio.sync_transport(&doc, Some((now, 15.)), None, true, now)?;
        assert!(messages.try_recv()?.1.is_some());
        doc.seek(12);
        paused(&mut audio, &doc)?;
        assert!(messages.try_recv()?.1.is_none());
        doc.scrub(20);
        audio.observe_cursor(&doc); // muted
        paused(&mut audio, &doc)?;
        audio.volume = 0.;
        doc.scrub(21);
        paused(&mut audio, &doc)?;
        audio.volume = 1.;
        paused(&mut audio, &doc)?;
        paused(&mut audio, &super::Document::new(crate::scene::blank(), None))?;
        assert!(messages.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn wav_scrub_has_short_ramps_and_isolated_sample_boundaries() {
        let mut source = vec![[0.5, -0.5]; 8000];
        for (frame, range) in [(3, 0..266), (4, 266..533), (5, 533..800)] {
            let p = Position { origin: frame as f64, end: frame, offset: 3, speed: 1., clock: None };
            let (first, step, total) = p.bounds(8000, source.len(), Instant::now());
            let end = p.source_end(8000, source.len());
            assert_eq!(first as usize..end, range);
            assert_eq!(total, range.len() * 6);
            source[end] = [-1., 1.];
            let cut = &source[..end];
            let pcm = super::render_pcm(cut, first, step, 0..total, total, true, 1.);
            assert_eq!(pcm.len(), total * 2);
            assert_eq!(&pcm[..2], &[0, 0]);
            assert_eq!(&pcm[48..50], &[8192, -8192]);
            assert_eq!(&pcm[96..98], &[16384, -16384]);
            assert_eq!(&pcm[pcm.len() - 2..], &[0, 0]);
            assert_eq!(&pcm[pcm.len() - 50..pcm.len() - 48], &[8192, -8192]);
            let full = super::render_pcm(cut, first, step, 0..total, total, false, 1.);
            assert!(full.chunks_exact(2).all(|pair| pair == [16384, -16384]));
            source[end] = [0.5, -0.5];
        }
    }

    #[test]
    fn wav_clock_catches_up_after_open_but_keeps_audition_exact() {
        let now = Instant::now();
        let later = now + Duration::from_millis(100);
        let position = Position {
            origin: 15.,
            end: 29,
            offset: 3,
            speed: 2.,
            clock: Some(now),
        };
        assert_eq!(position.bounds(48000, 48000, later), (28800, 2., 7200));
        assert_eq!(
            position
                .bounds(48000, 48000, now + Duration::from_secs(1))
                .2,
            0
        );
        let audition = Position {
            end: 15,
            speed: 1.,
            clock: None,
            ..position
        };
        assert_eq!(audition.bounds(48000, 48000, later), (19200, 1., 1600));
    }

    #[test]
    fn waveform_tracks_zoom_and_negative_start_at_44100_hz() {
        let mut player = Player {
            hz: 44100,
            samples: vec![[0.; 2]; 44100 * 2].into(),
            ..Default::default()
        };
        Arc::make_mut(&mut player.samples)[44100][0] = 1.;
        player.peaks = player
            .samples
            .chunks(367)
            .map(super::peak_range)
            .collect::<Vec<_>>()
            .into();
        let peaks = player.waveform(0., 60., -10, 120);
        assert_eq!(peaks.levels[40], [0., 1.]);
        let zoomed = player.waveform(19., 2., -10, 60);
        assert_eq!(zoomed.levels[30], [0., 1.]);
        assert_eq!(zoomed.levels[29], [0.; 2]);
        assert_eq!(player.waveform(19., 2., 0, 60).levels[30], [0.; 2]);
    }

    #[test]
    fn wav_range_previews_extension_and_undo_restores_bounds_and_keys() {
        let path = Path::new("voice.wav");
        let player = Player {
            path: Some(path.into()), hz: 8000,
            samples: vec![[0.; 2]; 32_000].into(),
            ..Default::default()
        };
        let mut doc = super::Document::new(crate::test_scene::scene(), None);
        doc.scene.end = 120;
        doc.start = 15;
        doc.last = 45;
        doc.frame = 36;
        doc.output.audio = Some(path.into());
        doc.output.offset = 18;
        doc.sel = [36].into();
        let keys = doc.keys().frames();
        let range = player.scene_range(&doc).unwrap();
        assert_eq!(range.label(false), "18 – 137 F  ·  最終Fを延長");
        assert_eq!(range.label(true), "18 – 137 F  ·  Extend scene");
        assert!(doc.apply_wave_range(range).contains("120 → 137 F"));
        assert_eq!((doc.start, doc.last, doc.scene.end, doc.frame), (18, 137, 137, 36));
        assert_eq!(doc.keys().frames(), keys);
        doc.history(false);
        assert_eq!((doc.start, doc.last, doc.scene.end, doc.frame), (15, 45, 120, 36));
        assert_eq!(doc.output.offset, 18);
        assert!(doc.sel.contains(&36));
        doc.history(true);
        assert_eq!((doc.start, doc.last, doc.scene.end), (18, 137, 137));
        doc.history(false);
        doc.output.offset = -23;
        let trimmed = player.scene_range(&doc).unwrap();
        assert_eq!(trimmed.label(false), "0 – 96 F");
        doc.apply_wave_range(trimmed);
        assert_eq!((doc.start, doc.last, doc.scene.end, doc.frame), (0, 96, 120, 36));
        doc.output.offset = -120;
        assert!(player.scene_range(&doc).is_none());
        assert_eq!(doc.keys().frames(), keys);
    }

    #[test]
    fn wav_range_accounts_for_partial_frames_and_trim() {
        let path = Path::new("voice.wav");
        let mut player = Player {
            path: Some(path.to_owned()),
            hz: 44100,
            samples: vec![[0.; 2]; 44100 * 4].into(),
            ..Default::default()
        };
        assert_eq!(player.range(path, 18), Some((18, 137)));
        assert_eq!(player.range(path, -23), Some((0, 96)));
        assert_eq!(player.range(path, -120), None);
        Arc::make_mut(&mut player.samples).push([0.; 2]);
        assert_eq!(player.range(path, 0), Some((0, 120)));
    }
}
