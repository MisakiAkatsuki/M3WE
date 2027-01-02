//! The editor and exporter composite onto the same aspect-preserving plate.
//! One reader stays attached to the current local file. Presentation timestamps
//! determine frame coverage even for variable frame-rate sources.
use super::Job;
#[cfg(windows)]
use super::media_mp4::Session;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};
#[cfg(windows)]
use windows::{
    Win32::{Media::MediaFoundation::*, System::Com::StructuredStorage::PROPVARIANT},
    core::{GUID, PCWSTR},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlateLayer {
    pub path: PathBuf,
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    pub scale: f32,
    pub opacity: f32,
    pub cover: bool,
    pub flip: bool,
}
impl Default for PlateLayer {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            visible: true,
            x: 0,
            y: 0,
            scale: 1.,
            opacity: 1.,
            cover: false,
            flip: false,
        }
    }
}

#[derive(Default)]
pub struct Plate {
    path: Option<PathBuf>,
    movie: Option<Movie>,
    still: Option<Arc<RgbaImage>>,
    secondary: Option<(PathBuf, Arc<RgbaImage>)>,
    // Reuse the resized backing image until the movie or gate changes.
    scaled: Option<((Layout, Option<Layout>, bool), Vec<u8>)>,
}
#[derive(Clone, Copy, PartialEq)]
struct Layout {
    stamp: Option<i64>,
    width: u32,
    height: u32,
    center: [f64; 2],
    ratio: f64,
    flip: bool,
    opacity: u16,
    solid: [u8; 3],
}

impl Layout {
    /// Only decoded movie frames are known to be opaque. A still can have
    /// transparent pixels, even when its layer opacity is 100%.
    fn covers_background(&self, image: Option<&RgbaImage>) -> bool {
        self.stamp.is_some() && self.opacity == 255 && image.is_some_and(|src| {
            let half_w = src.width() as f64 * self.ratio * 0.5;
            let half_h = src.height() as f64 * self.ratio * 0.5;
            self.center[0] - half_w <= 0. && self.center[0] + half_w >= self.width as f64
                && self.center[1] - half_h <= 0. && self.center[1] + half_h >= self.height as f64
        })
    }
}

// Keep decoder access and the layer order serial. Each row reads immutable
// source pixels and owns a disjoint part of the composited image.
fn rows(dst: &mut [u8], stride: usize, row: impl Fn(usize, &mut [u8]) + Sync) {
    if dst.len() >= 512 * 1024 && let Some(pool) = crate::scene::frame_pool() {
        pool.install(|| {
            dst.par_chunks_exact_mut(stride)
                .enumerate()
                .with_min_len((32 * 1024 / stride).max(1))
                .for_each(|(y, line)| row(y, line));
        });
    } else {
        for (y, line) in dst.chunks_exact_mut(stride).enumerate() {
            row(y, line);
        }
    }
}

/// Only rasterize pixels inside the viewport. A 100x enlarged backdrop must
/// never allocate a 100x intermediate texture.
fn raster(layout: Layout, image: Option<&RgbaImage>, dst: &mut [u8]) {
    let Layout {
        width,
        height,
        center,
        ratio,
        flip,
        opacity,
        ..
    } = layout;
    let Some(src) = image.filter(|_| opacity > 0 && ratio > 0.) else {
        return;
    };
    // Video frames are opaque BGRA. At native scale a one-to-one copy avoids
    // four texture samples and alpha blending for every background pixel.
    if layout.stamp.is_some()
        && opacity == 255
        && !flip
        && ratio == 1.
        && src.dimensions() == (width, height)
        && center == [width as f64 * 0.5, height as f64 * 0.5]
    {
        rows(dst, width as usize * 3, |y, line| {
            let start = y * width as usize * 4;
            for (p, c) in line.chunks_exact_mut(3).zip(src.as_raw()[start..].chunks_exact(4)) {
                p.copy_from_slice(&c[..3]);
            }
        });
        return;
    }
    let axis = |max: u32, center: f64, n: u32, reversed: bool| {
        let near = center - n as f64 * ratio * 0.5;
        let far = center + n as f64 * ratio * 0.5;
        let start = (near.round() as u32).min(max);
        let end = (far.round() as u32).min(max);
        let table = (start..end)
            .map(|i| {
                let t = (i as f64 + 0.5 - near) / ratio;
                let pos =
                    ((if reversed { n as f64 - t } else { t }) - 0.5).clamp(0., n as f64 - 1.);
                let lo = pos as usize;
                (
                    lo,
                    (lo + 1).min(n as usize - 1),
                    ((pos - lo as f64) * 256.).round() as u32,
                )
            })
            .collect::<Vec<_>>();
        (start as usize, table)
    };
    let (x0, xs) = axis(width, center[0], src.width(), flip);
    let (y0, ys) = axis(height, center[1], src.height(), false);
    if xs.is_empty() || ys.is_empty() {
        return;
    }
    let input = src.as_raw();
    let stride = src.width() as usize * 4;
    let output_stride = width as usize * 3;
    let visible = &mut dst[y0 * output_stride..(y0 + ys.len()) * output_stride];
    let opaque = layout.stamp.is_some() && opacity == 255;
    rows(visible, output_stride, |y, row| {
        let (ya, yb, fy) = ys[y];
        let a = &input[ya * stride..(ya + 1) * stride];
        let b = &input[yb * stride..(yb + 1) * stride];
        for ((xa, xb, fx), p) in xs.iter().copied().zip(row[x0 * 3..].chunks_exact_mut(3)) {
            let sample = |k: usize| {
                let r = a[xa * 4 + k] as u32 * (256 - fx) + a[xb * 4 + k] as u32 * fx;
                let s = b[xa * 4 + k] as u32 * (256 - fx) + b[xb * 4 + k] as u32 * fx;
                (r * (256 - fy) + s * fy + 32768) >> 16
            };
            if opaque {
                p.copy_from_slice(&[sample(0) as u8, sample(1) as u8, sample(2) as u8]);
                continue;
            }
            let faded = |k| (sample(k) * opacity as u32 + 127) / 255;
            let inv = 255 - faded(3);
            for k in 0..3 {
                p[k] = (faded(k) + (p[k] as u32 * inv + 127) / 255).min(255) as u8;
            }
        }
    });
}
impl Plate {
    /// Keep the displayed sources alive while a capture is on the GPU. The
    /// worker composites at output size without touching the preview decoder.
    pub(crate) fn snapshot(&self, job: &Job, frame: f32) -> Self {
        let mut frozen = Self {
            path: self.path.clone(),
            still: self.still.clone(),
            secondary: self.secondary.clone(),
            ..Self::default()
        };
        if let Some(movie) = &self.movie {
            let time = f64::from(frame) - f64::from(job.plate_offset);
            if job.plate_visible && time >= 0. {
                let wanted = (time * TICKS as f64 / 30.).round() as i64;
                if movie.current.covers(wanted) {
                    frozen.still = movie.current.stamp.and(movie.current.pixels.clone());
                } else {
                    // A seek advanced the reader. Let the worker load the exact time.
                    frozen.path = None;
                }
            }
        }
        frozen
    }

    /// Poll the one decoder shared by the viewport and camera monitor. A seek
    /// never waits on the UI thread, even when undo reopens an earlier movie.
    pub(crate) fn preview_time(
        &mut self,
        job: &Job,
        frame: f32,
        playing: bool,
    ) -> Result<Option<f32>> {
        if !(job.use_plate && job.plate_visible || job.style.screen_mode == 3) {
            return Ok(Some(frame));
        }
        let Some(path) = job.plate.as_deref().filter(|p| Self::is_movie(p)) else {
            return Ok(Some(frame));
        };
        if self.path.as_deref() != Some(path) {
            self.movie = Some(Movie::start(path)?);
            self.path = Some(path.to_owned());
            self.still = None;
            self.scaled = None;
        }
        if let Some(movie) = &mut self.movie {
            return movie.preview_time(frame, job.plate_offset, playing);
        }
        Ok(Some(frame))
    }

    pub(crate) fn for_scene(job: &Job, frame: u32) -> Result<Self> {
        let mut plate = Self::default();
        if job.use_plate || job.style.screen_mode == 3 {
            plate.prepare(job)?;
            if let Some(movie) = &mut plate.movie {
                movie.at(f64::from(frame) - f64::from(job.plate_offset))?;
            }
        }
        Ok(plate)
    }
    /// True when the latest background composite used a decoded video frame.
    /// Reading a separate in-scene screen texture does not count.
    pub(crate) fn visible_video(&self) -> bool {
        self.scaled.as_ref().is_some_and(|((primary, _, _), _)| {
            primary.stamp.is_some() && primary.ratio > 0. && primary.opacity > 0
        })
    }
    pub(crate) fn is_movie(path: &Path) -> bool {
        path.extension().is_some_and(|ext| {
            ["mp4", "avi", "m4v", "mov", "wmv", "mkv"]
                .iter()
                .any(|name| ext.eq_ignore_ascii_case(name))
        })
    }
    /// Verify replacement media independently of the current cache. A broken
    /// reference never replaces the last working image or decoder.
    pub(crate) fn checked_replacement(path: &Path, image_slot: bool, frame: f64) -> Result<Self> {
        let mut replacement = Self::default();
        if image_slot {
            replacement.secondary = Some((path.to_owned(), Arc::new(Self::still_image(path)?)));
        } else {
            replacement.load(Some(path))?;
            if let Some(movie) = &mut replacement.movie
                && frame > 0.
            {
                movie.at(frame)?;
            }
        }
        Ok(replacement)
    }

    /// Transfer the other layer without reopening its decoder or copying pixels.
    /// An existing main image can move to the overlay when adding a movie.
    pub(crate) fn reuse_other_layer(
        &mut self,
        previous: &mut Self,
        main: Option<&PlateLayer>,
        image: Option<&PlateLayer>,
    ) {
        if self.secondary.is_some() {
            if previous.path.as_ref() == main.map(|layer| &layer.path) {
                self.path = previous.path.take();
                self.movie = previous.movie.take();
                self.still = previous.still.take();
            }
        } else if let Some(layer) = image {
            if previous
                .secondary
                .as_ref()
                .is_some_and(|(path, _)| *path == layer.path)
            {
                self.secondary = previous.secondary.take();
            } else if previous.path.as_ref() == Some(&layer.path) {
                self.secondary = previous
                    .still
                    .take()
                    .map(|image| (layer.path.clone(), image));
            }
        }
    }
    pub fn screen(
        &mut self,
        job: &Job,
        frame: f32,
        gpu: &mut crate::render::Renderer,
    ) -> Result<()> {
        if !gpu.has_screen() {
            return Ok(());
        }
        // A stage screen can use a hidden movie, but never a still image.
        // Leave a visible still in the compositor cache and clear stale video.
        let Some(path) = job.plate.as_deref().filter(|p| Self::is_movie(p)) else {
            gpu.monitor_movie(None);
            return Ok(());
        };
        self.load(Some(path))?;
        let image = match &mut self.movie {
            Some(movie) => movie.at(frame as f64 - job.plate_offset as f64)?.1,
            None => None,
        };
        gpu.monitor_movie(image);
        Ok(())
    }
    pub(super) fn load(&mut self, path: Option<&Path>) -> Result<()> {
        if self.path.as_deref() == path {
            return Ok(());
        }
        // A change to the video must not evict the independent still layer.
        self.path = None;
        self.movie = None;
        self.still = None;
        self.scaled = None;
        let Some(path) = path else { return Ok(()) };
        if Self::is_movie(path) {
            self.movie = Some(
                Movie::open(path)
                    .with_context(|| format!("背景動画を開けません ({})", path.display()))?,
            );
        } else {
            self.still = Some(Arc::new(Self::still_image(path)?));
        }
        self.path = Some(path.to_owned());
        Ok(())
    }
    pub(super) fn still_image(path: &Path) -> Result<RgbaImage> {
        let mut image = super::read_rgba(path, 16384, 512 << 20)?;
        // Premultiply first to avoid halos from RGB in fully transparent pixels.
        for p in image.as_mut().chunks_exact_mut(4) {
            p.swap(0, 2);
            let a = p[3] as u16;
            for v in &mut p[..3] {
                *v = ((*v as u16 * a + 127) / 255) as u8;
            }
        }
        Ok(image)
    }
    pub(super) fn prepare(&mut self, job: &Job) -> Result<()> {
        let primary = job.plate.as_deref().filter(|path| {
            job.use_plate && job.plate_visible
                || job.style.screen_mode == 3 && Self::is_movie(path)
        });
        self.load(primary)?;
        let overlay = job
            .still_plate
            .as_ref()
            .filter(|v| v.visible && job.use_plate)
            .map(|v| &v.path);
        if self.secondary.as_ref().map(|p| &p.0) != overlay {
            self.secondary = if let Some(path) = overlay {
                Some((path.clone(), Arc::new(Self::still_image(path)?)))
            } else {
                None
            };
            self.scaled = None;
        }
        Ok(())
    }
    /// Use the decoder's premultiplied BGRA directly. Images are uploaded
    /// only when the still or the video presentation timestamp changes.
    pub(crate) fn preview_sources<'a>(&'a mut self,job:&Job,at:f32)
        ->Result<[(Option<i64>,Option<&'a RgbaImage>);2]> {
        self.prepare(job)?;
        let primary=if !job.use_plate||!job.plate_visible{(None,None)}
            else if let Some(movie)=&mut self.movie{movie.at(at as f64-job.plate_offset as f64)?}
            else{(None,self.still.as_deref())};
        let secondary=self.secondary.as_ref().map(|p|p.1.as_ref());
        Ok([primary,(None,secondary)])
    }
    pub(crate) fn background(
        &mut self,
        job: &Job,
        at: f32,
        width: u32,
        height: u32,
        gate: [f32; 2],
    ) -> Result<&[u8]> {
        ensure!(width.max(height) <= 16384 && width.min(height) > 0, "背景の描画範囲が不正です");
        self.prepare(job)?;
        let (stamp, source) = if !job.plate_visible {
            (None, None)
        } else if let Some(video) = &mut self.movie {
            video.at(at as f64 - job.plate_offset as f64)?
        } else {
            (None, self.still.as_deref())
        };
        let gw = gate[0].clamp(1., width as f32) as f64;
        let gh = gate[1].clamp(1., height as f32) as f64;
        let base = |i: usize, dim: u32, fallback: f64| {
            if job.plate_base[i] > 0 {
                job.plate_base[i] as f64
            } else if dim > 0 {
                dim as f64
            } else {
                fallback
            }
        };
        let [r, g, b] = job.background;
        let layout = |src: Option<&RgbaImage>, stamp: Option<i64>, layer: &PlateLayer| {
            let center = [
                width as f64 * 0.5 + gw * layer.x as f64 / base(0, job.width, gw),
                height as f64 * 0.5 + gh * layer.y as f64 / base(1, job.height, gh),
            ];
            let ratio = src.map_or(0., |src| {
                let x = gw / src.width() as f64;
                let y = gh / src.height() as f64;
                let fit = if layer.cover { x.max(y) } else { x.min(y) };
                fit * layer.scale.clamp(0.01, 100.) as f64
            });
            Layout {
                stamp,
                width,
                height,
                center,
                ratio,
                flip: layer.flip,
                opacity: (layer.opacity.clamp(0., 1.) * 255.).round() as u16,
                solid: [b, g, r],
            }
        };
        let primary = layout(
            source,
            stamp,
            &PlateLayer {
                x: job.plate_x,
                y: job.plate_y,
                scale: job.plate_scale,
                cover: job.plate_cover,
                opacity: job.plate_opacity,
                flip: job.plate_flip,
                ..Default::default()
            },
        );
        let second = self.secondary.as_ref().map(|p| p.1.as_ref());
        let overlay = job
            .still_plate
            .as_ref()
            .filter(|v| v.visible)
            .map(|v| layout(second, None, v));
        let key = (primary, overlay, job.still_on_top);
        if self.scaled.as_ref().is_none_or(|p| p.0 != key) {
            let mut bg = self.scaled.take().map(|p| p.1).unwrap_or_default();
            bg.resize(width as usize * height as usize * 3, 0);
            if !primary.covers_background(source) {
                for pixel in bg.chunks_exact_mut(3) {
                    pixel.copy_from_slice(&primary.solid);
                }
                if let Some(extra) = overlay.filter(|_| !job.still_on_top) {
                    raster(extra, second, &mut bg);
                }
            }
            raster(primary, source, &mut bg);
            if let Some(extra) = overlay.filter(|_| job.still_on_top) {
                raster(extra, second, &mut bg);
            }
            self.scaled = Some((key, bg));
        }
        Ok(&self.scaled.as_ref().unwrap().1)
    }
    pub fn compose(
        &mut self,
        job: &Job,
        at: f32,
        width: u32,
        height: u32,
        gate: [f32; 2],
        pixels: &mut [u8],
    ) -> Result<()> {
        ensure!(pixels.len() == 4 * width as usize * height as usize, "背景の描画範囲が不正です");
        let bg = self.background(job, at, width, height, gate)?;
        rows(pixels, width as usize * 4, |y, row| {
            let base = y * width as usize * 3;
            for (p, c) in row.chunks_exact_mut(4).zip(bg[base..].chunks_exact(3)) {
                if p[3] == 255 {
                    continue;
                }
                if p[3] == 0 && p[..3] == [0, 0, 0] {
                    p[..3].copy_from_slice(c);
                } else {
                    let inv = 255 - p[3] as u16;
                    for k in 0..3 {
                        p[k] = p[k].saturating_add(((c[k] as u16 * inv + 127) / 255) as u8);
                    }
                }
                p[3] = 255;
            }
        });
        Ok(())
    }
    pub(crate) fn alone(
        &mut self,
        job: &Job,
        at: f32,
        width: u32,
        height: u32,
        gate: [f32; 2],
    ) -> Result<Vec<u8>> {
        ensure!(
            width.min(height) > 0 && u64::from(width) * u64::from(height) <= 33_554_432,
            "背景の出力サイズを確認してください"
        );
        let mut result = vec![0; width as usize * height as usize * 4];
        if job.use_plate {
            self.compose(job, at, width, height, gate, &mut result)?;
        } else if !job.transparent || !job.format.alpha() {
            result.fill(255);
        }
        Ok(result)
    }
}

// Keep the MF reader, samples, and COM session on one thread for their entire
// lifetime. Only owned pixel buffers cross threads. There is exactly one
// outstanding request, including when an export seeks backwards.
struct Movie {
    requests: mpsc::Sender<(f64, Option<RgbaImage>)>,
    frames: mpsc::Receiver<Result<Decoded>>,
    current: Decoded,
    pending: bool,
}

#[derive(Default)]
struct Decoded {
    requested: Option<i64>,
    stamp: Option<i64>,
    until: i64,
    pixels: Option<Arc<RgbaImage>>,
    has_next: bool,
}

impl Decoded {
    fn covers(&self, wanted: i64) -> bool {
        self.requested == Some(wanted)
            || self.stamp.is_some_and(|start| start <= wanted && wanted < self.until)
            // A decoder-confirmed end of stream covers the remaining blank
            // interval too. The initial, empty cache must still request frame 0.
            || (self.stamp.is_none() && !self.has_next && self.until > 0 && wanted >= self.until)
    }
}

impl Movie {
    fn open(path: &Path) -> Result<Self> {
        let mut movie = Self::start(path)?;
        movie.at(0.)?;
        Ok(movie)
    }

    fn start(path: &Path) -> Result<Self> {
        let (requests, work) = mpsc::channel();
        let (frames, replies) = mpsc::channel();
        let path = path.to_owned();
        // Dropping Movie closes the request channel. The decoder releases its
        // own resources without joining from the UI, including on cancellation.
        std::thread::Builder::new()
            .name("M3WE backdrop".into())
            .spawn(move || {
                let mut reader = match MovieReader::open(&path) {
                    Ok(reader) => reader,
                    Err(error) => {
                        let _ = frames.send(Err(error));
                        return;
                    }
                };
                while let Ok((frame, reuse)) = work.recv() {
                    reader.picture = reuse;
                    match reader.at(frame).map(|(stamp, _)| stamp) {
                        Ok(stamp) => {
                            let decoded = Decoded {
                                requested: Some((frame * TICKS as f64 / 30.).round() as i64),
                                stamp,
                                until: reader.until,
                                pixels: reader.picture.take().map(Arc::new),
                                has_next: reader.next.is_some(),
                            };
                            if frames.send(Ok(decoded)).is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            let _ = frames.send(Err(error));
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            requests,
            frames: replies,
            current: Decoded::default(),
            pending: false,
        })
    }

    fn at(&mut self, scene_frame: f64) -> Result<(Option<i64>, Option<&RgbaImage>)> {
        if scene_frame < 0. {
            return Ok((None, None));
        }
        self.prepare(scene_frame, true)?;
        let image = self.current.stamp.and(self.current.pixels.as_deref());
        Ok((self.current.stamp, image))
    }

    fn preview_time(&mut self, frame: f32, offset: i32, playing: bool) -> Result<Option<f32>> {
        let previous = self.current.requested;
        if self.prepare(f64::from(frame) - f64::from(offset), false)? {
            return Ok(Some(frame));
        }
        // If playback outruns decoding, present the newly arrived frame at its
        // own time while the latest request is in flight. Evaluate the 3D scene
        // at exactly that time too. Paused seeks only accept the target frame.
        if playing
            && self.current.requested != previous
            && self.current.stamp.is_some()
            && let Some(t) = self.current.requested
        {
            let ready = (t as f64 * 30. / TICKS as f64 + f64::from(offset)) as f32;
            let stamp =
                ((f64::from(ready) - f64::from(offset)) * TICKS as f64 / 30.).round() as i64;
            if ready >= 0. && ready < frame && self.current.covers(stamp) {
                return Ok(Some(ready));
            }
        }
        Ok(None)
    }

    fn prepare(&mut self, scene_frame: f64, wait: bool) -> Result<bool> {
        if scene_frame < 0. {
            return Ok(true);
        }
        let wanted = (scene_frame * TICKS as f64 / 30.).round() as i64;
        if !self.current.covers(wanted) {
            let mut reuse = None;
            if self.pending {
                let next = if wait {
                    self.receive()?
                } else {
                    match self.frames.try_recv() {
                        Ok(result) => result?,
                        Err(mpsc::TryRecvError::Empty) => return Ok(false),
                        Err(mpsc::TryRecvError::Disconnected) => {
                            anyhow::bail!("背景動画の読み込みに失敗しました")
                        }
                    }
                };
                self.pending = false;
                if next.covers(wanted) || (!wait && next.stamp.is_some() && next.until <= wanted) {
                    // Only recycle a buffer after any simultaneous captures release it.
                    reuse = std::mem::replace(&mut self.current, next).pixels.and_then(Arc::into_inner);
                } else {
                    // A seek overtook the one-frame lookahead. Never display
                    // that result at a different presentation timestamp.
                    reuse = next.pixels.and_then(Arc::into_inner);
                }
            }
            if !self.current.covers(wanted) {
                if self.requests.send((scene_frame, reuse.take())).is_err() {
                    // The worker delivers an open error before closing its queue.
                    if let Ok(Err(error)) = self.frames.try_recv() {
                        return Err(error);
                    }
                    anyhow::bail!("背景動画の読み込みに失敗しました");
                }
                if !wait {
                    self.pending = true;
                    return Ok(false);
                }
                self.current = self.receive()?;
            }
            // Keep one additional image at most and recycle the prior buffer.
            // On a normal play-through the decoder overlaps rendering and compositing.
            if self.current.has_next && self.current.stamp.is_some() {
                let next = self.current.until;
                let frame = next as f64 * 30. / TICKS as f64;
                if self.requests.send((frame, reuse)).is_ok() {
                    self.pending = true;
                }
            }
        }
        Ok(true)
    }

    fn receive(&self) -> Result<Decoded> {
        self.frames
            .recv()
            .context("背景動画の読み込みに失敗しました")?
    }
}

#[cfg(target_os = "macos")]
include!("macos/movie.rs");

#[cfg(windows)]
struct VideoOrigin { start: i128, scale: i128 }

#[cfg(windows)]
impl VideoOrigin {
    // Some MP4 sources expose the positive composition offset for reordered
    // frames even though an edit makes sample zero the first visible frame.
    // Correct only an exact match. In particular, do not erase a real gap.
    fn matching(first: i64, (start,scale): (u64,u32)) -> Option<Self> {
        let (start,scale) = (i128::from(start), i128::from(scale));
        (first > 0 && start > 0 && scale > 0 &&
            (i128::from(first)*scale - start*i128::from(TICKS)).abs() <= scale)
            .then_some(Self { start, scale })
    }

    fn presentation_time(&self, time: i64) -> i64 {
        // Reconstruct media units before subtracting. Simply subtracting two
        // truncated 100ns times can put a cut one tick after its frame.
        let ticks = i128::from(TICKS);
        let sample = (i128::from(time) * self.scale + ticks/2) / ticks;
        let stamp = ((sample-self.start) * ticks + self.scale/2) / self.scale;
        stamp.clamp(0,i128::from(i64::MAX)) as i64
    }
}

#[cfg(windows)]
struct MovieReader {
    next: Option<(i64, IMFSample)>,
    origin: Option<VideoOrigin>,
    reader: IMFSourceReader,
    _session: Session,
    width: u32,
    height: u32,
    // RGB32 can include padding to a whole H.264 macroblock. Keep the
    // display aperture separate from the dimensions of the locked buffer.
    coded: [u32; 2],
    crop: [u32; 2],
    negotiated: bool,
    stride: i32,
    duration: i64,
    stream_end: Option<i64>,
    current: Option<i64>,
    until: i64,
    picture: Option<RgbaImage>,
}
#[cfg(windows)]
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const TICKS: i64 = 10_000_000;
#[cfg(windows)]
impl MovieReader {
    fn open(path: &Path) -> Result<Self> {
        // Reject streams, playlists and remote URLs before invoking the source resolver.
        let absolute = std::path::absolute(path)?;
        let name = absolute
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        ensure!(
            name.len() > 4 && name[1] == 58 && name[2] == 92 && !name[2..].contains(&58),
            "PC 内の背景動画を指定してください"
        );
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        let root = [name[0], 58, 92, 0];
        // SAFETY: root is a NUL-terminated drive root.
        ensure!(
            matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6),
            "PC 内の背景動画を指定してください"
        );
        let mut magic = [0u8; 12];
        std::fs::File::open(&absolute)?.read_exact(&mut magic)?;
        ensure!(
            &magic[4..8] == b"ftyp"
                || &magic[4..8] == b"moov"
                || &magic[4..8] == b"mdat"
                || (&magic[..4] == b"RIFF" && &magic[8..] == b"AVI ")
                || magic[..4] == [0x1a, 0x45, 0xdf, 0xa3]
                || magic[..4] == [0x30, 0x26, 0xb2, 0x75],
            "背景動画のヘッダーが不正です"
        );
        let session = Session::start()?;
        // SAFETY: All COM interfaces live on the current thread and are dropped
        // before Session. name remains valid for the synchronous open.
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.context("背景動画の初期化に失敗しました")?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let reader = MFCreateSourceReaderFromURL(PCWSTR(name.as_ptr()), &attrs)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let original = reader.GetCurrentMediaType(VIDEO)?;
            let size = original.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((size >> 32) as u32, size as u32);
            ensure!(
                super::valid_output_size(u64::from(width), u64::from(height)),
                "背景動画の画像サイズは各辺 1～8192 px、合計 33,554,432 画素以内です"
            );
            let rate = original.GetUINT64(&MF_MT_FRAME_RATE)?;
            let fps = (rate >> 32) as f64 / (rate as u32) as f64;
            ensure!(
                (0.001..=1000.).contains(&fps),
                "背景動画のフレームレートが不正です"
            );
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &out)?;
            let resolved = reader.GetCurrentMediaType(VIDEO)?;
            ensure!(
                resolved.GetUINT64(&MF_MT_FRAME_SIZE)? == size,
                "背景動画の解像度が一致しません"
            );
            let stride = resolved
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|v| v as i32)
                .unwrap_or(-(width as i32 * 4));
            ensure!(
                stride.unsigned_abs() >= width * 4
                    && stride.unsigned_abs() as u64 * height as u64 <= i32::MAX as u64,
                "背景動画の行サイズが不正です"
            );
            // MF can reject a seek beyond the presentation with MF_E_INVALID_POSITION.
            // A project may legitimately continue long after its background ends.
            let stream_end = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|v| {
                    windows::Win32::System::Com::StructuredStorage::PropVariantToUInt64(&v).ok()
                })
                .and_then(|v| i64::try_from(v).ok())
                .filter(|&end| end > 0);
            let mut movie = Self {
                reader,
                _session: session,
                next: None,
                origin: None,
                width,
                height,
                coded: [width, height],
                crop: [0, 0],
                negotiated: false,
                stride,
                duration: (TICKS as f64 / fps).round() as i64,
                stream_end,
                current: None,
                until: 0,
                picture: None,
            };
            movie.advance()?;
            ensure!(movie.next.is_some(), "背景動画に映像フレームがありません");
            if let Some((first,_)) = &mut movie.next
                && *first > 0 && matches!(&magic[4..8], b"ftyp"|b"moov"|b"mdat")
                && let Ok(edit) = super::media_aac::video_edit(&absolute)
                && let Some(origin) = VideoOrigin::matching(*first, edit)
            {
                *first = 0;
                movie.origin = Some(origin);
            }
            Ok(movie)
        }
    }
    fn advance(&mut self) -> Result<()> {
        self.next = None;
        for _ in 0..64 {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            // SAFETY: Sync reader. All out parameters point to initialized locals.
            unsafe {
                self.reader.ReadSample(
                    VIDEO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )?;
            }
            ensure!(
                flags & MF_SOURCE_READERF_ERROR.0 as u32 == 0,
                "背景動画の読み込みに失敗しました"
            );
            if flags
                & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0
                    | MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED.0) as u32
                != 0
            {
                // H.264 decoders can announce the negotiated format again on
                // the first sample. Check the actual RGB layout before using it.
                // SAFETY: The reader and returned media type stay on this COM thread.
                let (subtype, size, stride, crop) = unsafe {
                    let media = self.reader.GetCurrentMediaType(VIDEO)?;
                    let mut crop = [0, 0];
                    for attribute in [MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_GEOMETRIC_APERTURE] {
                        let mut raw = [0u8; size_of::<MFVideoArea>()];
                        let mut used = 0;
                        if media.GetBlob(&attribute, &mut raw, Some(&mut used)).is_ok()
                            && used as usize == raw.len()
                        {
                            // MFVideoArea consists solely of integer fields.
                            let area = raw.as_ptr().cast::<MFVideoArea>().read_unaligned();
                            if area.Area.cx == self.width as i32
                                && area.Area.cy == self.height as i32
                            {
                                crop = [area.OffsetX.value as u32, area.OffsetY.value as u32];
                                break;
                            }
                        }
                    }
                    (
                        media.GetGUID(&MF_MT_SUBTYPE)?,
                        media.GetUINT64(&MF_MT_FRAME_SIZE)?,
                        media
                            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                            .map(|s| s as i32)
                            .unwrap_or(self.stride),
                        crop,
                    )
                };
                let coded = [(size >> 32) as u32, size as u32];
                let fits = |v: u32, n: u32, offset: u32| {
                    (v == n || v == n.next_multiple_of(16)) && offset <= v - n
                };
                ensure!(
                    subtype == MFVideoFormat_RGB32
                        && fits(coded[0], self.width, crop[0])
                        && fits(coded[1], self.height, crop[1])
                        && stride.unsigned_abs() >= coded[0] * 4
                        && u64::from(stride.unsigned_abs()) * u64::from(coded[1])
                            <= i32::MAX as u64
                        && (!self.negotiated
                            || (self.coded == coded && self.crop == crop && self.stride == stride)),
                    "背景動画の映像形式が変化しました ({}×{} / {} → {}×{} / {})",
                    self.width,
                    self.height,
                    self.stride,
                    size >> 32,
                    size as u32,
                    stride
                );
                self.coded = coded;
                self.crop = crop;
                self.stride = stride;
            }
            if let Some(sample) = sample {
                self.negotiated = true;
                if let Some(origin) = &self.origin {
                    time = origin.presentation_time(time);
                }
                self.next = Some((time, sample));
                return Ok(());
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(());
            }
        }
        anyhow::bail!("背景動画の次の映像フレームを取得できません")
    }
    fn at(&mut self, scene_frame: f64) -> Result<(Option<i64>, Option<&RgbaImage>)> {
        if scene_frame < 0. {
            return Ok((None, None));
        }
        let wanted = (scene_frame * TICKS as f64 / 30.).round() as i64;
        if let Some(end) = self.stream_end.filter(|&end| wanted >= end) {
            self.current = None;
            self.next = None;
            self.until = end;
            return Ok((None, None));
        }
        if self.next.is_none() && wanted >= self.until {
            return Ok((None, None));
        }
        // The last decoded image was handed off. If a seek asks for
        // the same interval again the returned buffer may contain other pixels.
        if self.current.is_some() && wanted < self.until
            || self.next.is_none()
            || wanted.saturating_sub(self.until) > TICKS
        {
            // SAFETY: GUID_NULL denotes 100ns media time, carried in VT_I8.
            let seek = unsafe {
                self.reader
                    .SetCurrentPosition(&GUID::default(), &PROPVARIANT::from(wanted))
            };
            match seek {
                Ok(()) => {
                    self.current = None;
                    self.next = None;
                    self.until = wanted;
                    self.advance()?;
                }
                // Duration can be absent or include a longer audio track.
                // Keep the pending sample and advance to the real video end.
                Err(e)
                    if e.code() == MF_E_INVALID_POSITION
                        && self.next.as_ref().is_some_and(|s| s.0 <= wanted) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let mut skipped = 0u32;
        while self.next.as_ref().is_some_and(|s| s.0 <= wanted) {
            ensure!(skipped < 8192, "背景動画のキーフレーム間隔が長すぎます");
            skipped += 1;
            let (time, sample) = self.next.take().unwrap();
            self.advance()?;
            self.current = Some(time);
            self.until = self.next.as_ref().map(|v| v.0).unwrap_or_else(|| {
                // SAFETY: sample is a live IMFSample owned on this thread.
                time.saturating_add(
                    unsafe { sample.GetSampleDuration() }
                        .ok()
                        .filter(|n| *n > 0)
                        .unwrap_or(self.duration),
                )
            });
            if self.next.is_none() {
                self.stream_end = Some(self.until);
            }
            if self.until > wanted {
                self.read_pixels(&sample)?;
            }
        }
        if self
            .current
            .is_some_and(|t| wanted >= t && wanted < self.until)
        {
            Ok((self.current, self.picture.as_ref()))
        } else {
            Ok((None, None))
        }
    }
    fn read_pixels(&mut self, sample: &IMFSample) -> Result<()> {
        let (w, h) = (self.width as usize, self.height as usize);
        let pitch = self.stride.unsigned_abs() as usize;
        let row = 4 * w;
        let skip = self.crop[0] as usize * 4;
        let first = if self.stride > 0 {
            self.crop[1] as usize
        } else {
            self.coded[1] as usize - h - self.crop[1] as usize
        };
        let picture = self
            .picture
            .get_or_insert_with(|| RgbaImage::new(self.width, self.height));
        let mut start = std::ptr::null_mut();
        let mut length = 0;
        // SAFETY: The locked range is checked before reading. Copy one row at
        // a time in display order, then unlock before exposing the image.
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            buffer.Lock(&mut start, None, Some(&mut length))?;
            if start.is_null() || (length as usize) < (first + h - 1) * pitch + skip + row {
                buffer.Unlock()?;
                anyhow::bail!("背景動画のフレームが途中で切れています")
            }
            for (y, dst) in picture.as_mut().chunks_exact_mut(row).enumerate() {
                let offset = (first + if self.stride > 0 { y } else { h - 1 - y }) * pitch + skip;
                std::ptr::copy_nonoverlapping(start.add(offset), dst.as_mut_ptr(), row);
            }
            buffer.Unlock()?;
        }
        for p in picture.as_mut().chunks_exact_mut(4) {
            p[3] = 255
        }
        Ok(())
    }
}
#[cfg(test)]
mod movie_tests {
    use super::{Movie, TICKS};

    #[cfg(windows)]
    #[test]
    fn edited_movie_starts_on_frame_zero_without_delaying_cuts() {
        use super::VideoOrigin;
        let edit = (1024,15360);
        let origin = VideoOrigin::matching(666_666,edit).unwrap();
        for f in [0,1,2,14,15,16,30,45,599] {
            let raw = (f+2)*TICKS/30;
            assert_eq!(origin.presentation_time(raw), (f*TICKS+15)/30);
        }
        assert!(VideoOrigin::matching(0,edit).is_none());
        assert!(VideoOrigin::matching(2*TICKS,edit).is_none());
        assert!(VideoOrigin::matching(333_333,(0,15360)).is_none());
    }

    #[test]
    fn opaque_movie_matches_alpha_composition_at_both_edges_and_native_scale() {
        let src = super::RgbaImage::from_fn(739, 403, |x, y| {
            image::Rgba([x as u8, y as u8, (x ^ y) as u8, 255])
        });
        let mut layout = super::Layout {
            stamp: Some(17), width: 739, height: 403, center: [369.5, 201.5],
            ratio: 1., flip: false, opacity: 255, solid: [19; 3],
        };
        for (x, y, scale, flip) in [
            (369.5, 201.5, 1., false),
            (210.75, 42.5, 1.75, true),
            (500., 264., 0.85, false),
            (8000., 0., 1., true),
        ] {
            layout.ratio = scale;
            layout.center = [x, y];
            layout.flip = flip;
            let mut movie = vec![19; 739 * 403 * 3];
            let mut still = movie.clone();
            super::raster(layout, Some(&src), &mut movie);
            super::raster(super::Layout { stamp: None, ..layout }, Some(&src), &mut still);
            assert!(movie == still, "center {:?} scale {scale}", layout.center);
        }
    }

    #[test]
    fn only_a_full_opaque_video_can_skip_the_lower_layers() {
        let video = super::RgbaImage::from_pixel(2, 1, image::Rgba([10, 20, 30, 255]));
        let mut layout = super::Layout {
            stamp: Some(0), width: 4, height: 2, center: [2., 1.], ratio: 2.,
            flip: true, opacity: 255, solid: [0; 3],
        };
        assert!(layout.covers_background(Some(&video)));
        let mut pixels = [81; 24];
        super::raster(layout, Some(&video), &mut pixels);
        assert!(pixels.chunks_exact(3).all(|p| p == [10, 20, 30]));
        assert!(!layout.covers_background(None));
        layout.center[1] += 1.;
        assert!(!layout.covers_background(Some(&video)));
        layout.center[1] -= 1.;
        layout.opacity = 254;
        assert!(!layout.covers_background(Some(&video)));
        layout.opacity = 255;
        layout.stamp = None;
        assert!(!layout.covers_background(Some(&video)));
    }

    #[test]
    fn screen_only_skips_unavailable_stills_but_visible_layers_require_them() {
        let mut job = super::Job::default();
        job.style.screen_mode = 3;
        job.plate = Some("absent-plate-484.png".into());
        job.use_plate = false;
        job.plate_visible = true;
        let mut plate = super::Plate::for_scene(&job, 0).unwrap();
        assert!(plate.path.is_none());
        job.use_plate = true;
        job.plate_visible = false;
        job.background = [10, 20, 30];
        assert_eq!(plate.alone(&job, 0., 1, 1, [1., 1.]).unwrap(), [30, 20, 10, 255]);
        job.plate_visible = true;
        assert!(plate.prepare(&job).is_err());
    }

    #[test]
    #[ignore = "needs an animated 30 fps test clip with 21 frames"]
    fn movie_lookahead_survives_seeks_and_end_of_stream() -> anyhow::Result<()> {
        let path = std::path::PathBuf::from(std::env::var_os("M3WE_TEST_MOVIE").unwrap());
        let mut movie = Movie::open(&path)?;
        let mut seen = Vec::new();
        // Jump beyond the clip before the reader has observed EOF, then rewind.
        assert!(movie.at(59.)?.1.is_none());
        assert!(movie.at(60.)?.1.is_none());
        for f in 0..21 {
            let (stamp, pixels) = movie.at(f64::from(f))?;
            let stamp = stamp.expect("timestamp");
            assert!((stamp - i64::from(f) * TICKS / 30).abs() <= 1);
            let pixels = pixels.expect("visible").clone();
            seen.push(pixels);
        }
        assert_ne!(seen[0], seen[17], "fixture must move");
        assert!(movie.at(22.)?.1.is_none());
        for f in [9, 1, 17, 4, 5, 6, 18, 0] {
            let (_, image) = movie.at(f as f64)?;
            assert!(image == Some(&seen[f]), "wrong image at frame {f}");
        }
        // Jump again before the previous request has been presented. The
        // preview must settle on the newest frame, including after EOF.
        for (skipped, target) in [(17., 6), (59., 15), (3., 0)] {
            assert!(!movie.prepare(skipped, false)?);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !movie.prepare(target as f64, false)? {
                assert!(std::time::Instant::now() < deadline, "preview stalled");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(movie.current.pixels.as_deref() == Some(&seen[target]));
        }
        // The decoder has requested frame 1. Advance playback to frame 6
        // (scene 8 minus an offset of 2) before presenting that response.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let presented = loop {
            if let Some(frame) = movie.preview_time(8., 2, true)? {
                break frame;
            }
            assert!(std::time::Instant::now() < deadline, "playback stalled");
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert!((presented - 3.).abs() < 0.001);
        assert!(movie.current.pixels.as_deref() == Some(&seen[1]));
        assert!(movie.at(6.)?.1 == Some(&seen[6]));
        Ok(())
    }
}
