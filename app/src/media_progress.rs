//! Small snapshots shared by the exporter and the editor. Neither the
//! high-resolution pixels nor a queue of old previews cross this boundary.
use super::{Job, MatteMode, PixelLayout, Scene};
use image::RgbaImage;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) enum Event<'a> {
    Preparing { warmup: u32, limit: u32 },
    Physics(u32),
    Pose,
    Matte(usize, usize),
    Shadow(usize),
    Map(usize),
    Main,
    Encoding(&'a [u8], PixelLayout),
    Finishing,
    Complete,
}

#[derive(Default, Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) enum Stage {
    #[default]
    Preparing,
    Physics(u32, u32),
    Main,
    Matte(usize),
    Encoding,
    Finishing,
    Complete,
}

impl Stage {
    pub(crate) fn accepts_cancel(self) -> bool {
        !matches!(self, Self::Finishing | Self::Complete)
    }
}

#[derive(Default, Copy, Clone)]
pub(crate) struct Snapshot {
    pub stage: Stage,
    pub ordinal: u32,
    pub frame: f32,
    pub percent: u32,
    pub part: u32,
    pub parts: u32,
}
pub(crate) struct Thumbnail {
    pub pixels: RgbaImage,
    pub frame: f32,
}

pub(crate) struct Feed {
    visible: AtomicBool,
    latest: Mutex<(Snapshot, Option<Thumbnail>)>,
}
impl Default for Feed {
    fn default() -> Self {
        Self {
            visible: AtomicBool::new(true),
            latest: Default::default(),
        }
    }
}
impl Feed {
    pub fn visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }
    pub fn set_visible(&self, show: bool) {
        self.visible.store(show, Ordering::Relaxed);
        if !show {
            self.latest.lock().unwrap_or_else(|e| e.into_inner()).1 = None;
        }
    }
    // A status request must not take the preview thumbnail from the editor.
    pub(crate) fn snapshot(&self) -> Snapshot {
        self.latest.lock().unwrap_or_else(|e| e.into_inner()).0
    }
    pub fn poll(&self) -> (Snapshot, Option<Thumbnail>) {
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        (latest.0, latest.1.take())
    }
}

// BGRA in, BGRA out. Sample four points in each output pixel's footprint
// instead of traversing a full 4K/8K frame. Composite premultiplied alpha on
// the checker only in this independent thumbnail, never in encoder input.
fn thumbnail(src: &[u8], (width, height): (u32, u32), layout: PixelLayout) -> RgbaImage {
    let ratio = (440. / width as f64).min(248. / height as f64).min(1.);
    let w = ((width as f64 * ratio).round() as u32).max(1);
    let h = ((height as f64 * ratio).round() as u32).max(1);
    let mut picture = RgbaImage::new(w, h);
    let pair =
        |i: u32, n: u32, extent: u32| [1, 3].map(|q| (((4 * i + q) * n) / (4 * extent)) as usize);
    let horizontal = (0..w).map(|x| pair(x, width, w)).collect::<Vec<_>>();
    // Convert only the thumbnail taps, never an entire floating-point frame.
    let sample = |index: usize| -> [u8; 4] {
        if layout == PixelLayout::Float {
            let [r, g, b, a] = super::media_image::float_pixel(&src[8 * index..][..8]);
            return [b * a, g * a, r * a, a].map(|c| (c * 255.).round() as u8);
        }
        let mut p: [u8; 4] = src[4 * index..][..4].try_into().unwrap();
        if layout == PixelLayout::Straight {
            let a = u16::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
        p
    };
    let stride = width as usize;
    for (y, row) in picture.rows_mut().enumerate() {
        let [top, bottom] = pair(y as u32, height, h).map(|i| i * stride);
        for (x, (pixel, &[left, right])) in row.zip(&horizontal).enumerate() {
            let taps = [top + left, top + right, bottom + left, bottom + right].map(sample);
            let average = |c: usize| -> u16 {
                (taps.iter().map(|p| u16::from(p[c])).sum::<u16>() + 2) / 4
            };
            let gray = if (x / 10 + y / 10) % 2 == 0 { 106 } else { 133 };
            let checker = (gray * (255 - average(3)) + 127) / 255;
            pixel.0 = [0, 1, 2, 3].map(|c| {
                if c == 3 {
                    255
                } else {
                    (average(c) + checker).min(255) as u8
                }
            });
        }
    }
    picture
}

pub(crate) struct Reporter<'a> {
    feed: &'a Feed,
    job: &'a Job,
    scene: &'a Scene,
    limit: u32,
    warmup: u32,
    mattes: usize,
    next_picture: Instant,
}
impl<'a> Reporter<'a> {
    pub fn new(feed: &'a Feed, job: &'a Job, scene: &'a Scene) -> Self {
        let mattes = job.mattes.iter().filter(|m| m.1 != MatteMode::None).count()
            +job.shadow_mattes.layers(scene).len()+job.maps.passes.len();
        Self {
            feed,
            scene,
            job,
            limit: u32::MAX,
            warmup: 0,
            mattes,
            next_picture: Instant::now(),
        }
    }
    pub fn publish(&mut self, n: u32, count: u32, event: Event<'_>) {
        let index = n.min(count.saturating_sub(1));
        let frame = self.job.at(self.scene, index);
        let mut picture = None;
        let (stage, extra) = match event {
            Event::Preparing { warmup, limit } => {
                self.limit = limit.max(1);
                self.warmup = warmup;
                (Stage::Preparing, 0)
            }
            Event::Physics(f) => (Stage::Physics(f, self.warmup), 0),
            Event::Pose => (Stage::Main, 0),
            Event::Matte(index, done) => (Stage::Matte(index + 1), done),
            Event::Shadow(done) => (Stage::Main,done),
            Event::Main => (Stage::Main, self.mattes-self.job.maps.passes.len()),
            Event::Map(i) => (Stage::Main,self.mattes-self.job.maps.passes.len()+i+1),
            Event::Encoding(src, layout) => {
                if self.feed.visible() && (n + 1 == count || Instant::now() >= self.next_picture) {
                    let pixels = thumbnail(src, self.job.size(self.scene), layout);
                    picture = Some(Thumbnail { frame, pixels });
                    self.next_picture = Instant::now() + Duration::from_millis(300);
                }
                (Stage::Encoding, self.mattes)
            }
            Event::Finishing => (Stage::Finishing, 0),
            Event::Complete => (Stage::Complete, 0),
        };
        let per_frame = 1 + self.mattes as u64;
        let total = self.warmup as u64 + count as u64 * per_frame;
        let done = match stage {
            Stage::Preparing => 0,
            Stage::Physics(at, _) => at as u64,
            _ => self.warmup as u64 + n as u64 * per_frame + extra as u64,
        };
        let percent = if stage == Stage::Complete {
            100
        } else {
            (done * 100 / total.max(1)).min(99) as u32
        };
        let mut latest = self.feed.latest.lock().unwrap_or_else(|e| e.into_inner());
        latest.0 = Snapshot {
            stage,
            ordinal: index + 1,
            frame,
            percent,
            part: index / self.limit + 1,
            parts: count.div_ceil(self.limit),
        };
        if picture.is_some() && self.feed.visible() {
            latest.1 = picture;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_progress_keeps_only_latest_precodec_frame() {
        let scene = crate::scene::blank();
        let job = Job {
            format: crate::export::Format::Avi,
            width: 640,
            height: 360,
            start: 35,
            end: 36,
            fps: 60,
            mattes: vec![(0, MatteMode::Visible)],
            ..Job::default()
        };
        let count = job.count();
        assert_eq!(count, 4);
        let feed = Feed::default();
        let mut r = Reporter::new(&feed, &job, &scene);
        r.publish(
            0,
            count,
            Event::Preparing {
                warmup: 35,
                limit: 2,
            },
        );
        r.publish(0, count, Event::Physics(30));
        let physics = feed.poll().0;
        assert_eq!(physics.stage, Stage::Physics(30, 35));
        assert_eq!(physics.percent, 30 * 100 / (35 + 4 * 2));
        r.publish(0, count, Event::Matte(0, 0));
        assert_eq!(feed.poll().0.stage, Stage::Matte(1));
        let pixels = [37, 20, 81, 255].repeat(640 * 360);
        r.publish(0, count, Event::Encoding(&pixels, PixelLayout::Premultiplied));
        let first = feed.poll().1.unwrap();
        assert_eq!(first.pixels.dimensions(), (440, 248));
        assert_eq!(first.pixels.get_pixel(0, 0).0, [37, 20, 81, 255]);
        assert_eq!(first.frame, 35.);
        r.next_picture = Instant::now() + Duration::from_secs(60);
        r.publish(1, count, Event::Encoding(&pixels, PixelLayout::Premultiplied));
        assert!(feed.poll().1.is_none());
        feed.set_visible(false);
        r.next_picture = Instant::now();
        r.publish(2, count, Event::Encoding(&pixels, PixelLayout::Premultiplied));
        assert!(feed.poll().1.is_none());
        feed.set_visible(true);
        r.next_picture = Instant::now() + Duration::from_secs(60);
        r.publish(3, count, Event::Encoding(&pixels, PixelLayout::Premultiplied));
        r.publish(count, count, Event::Finishing);
        let (state, picture) = feed.poll();
        assert_eq!(picture.unwrap().frame, 36.5);
        assert_eq!((state.part, state.parts), (2, 2));
        assert_eq!(state.percent, 99);
        r.publish(count, count, Event::Complete);
        let (state, picture) = feed.poll();
        assert_eq!(state.percent, 100);
        assert!(picture.is_none());
    }
}
