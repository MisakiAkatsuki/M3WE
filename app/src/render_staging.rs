//! Decoded images belong to one model selection. The chooser and the work
//! view can have different devices, samplers and mip levels, so share only
//! the source pixels. No entries are stored in the document or undo history.
use super::*;
use rayon::prelude::*;
use std::{
    fs::File,
    io::{BufReader, Cursor, Read},
    sync::{OnceLock, atomic::{AtomicBool, AtomicUsize, Ordering}},
    time::SystemTime,
};

type Key = (image::ImageFormat, [u8; 32]);
enum Input {
    Snapshot(Vec<u8>, image::ImageFormat),
    Stream(image::ImageReader<BufReader<File>>),
}

pub(super) struct Source {
    pub(super) key: Option<Key>,
    input: Input,
}

impl Source {
    // Deduplicate the exact snapshot used by the decoder. Large images and
    // replaceable shared toon folders keep their original streaming behavior.
    pub(super) fn open(path: &Path, indexed: bool) -> Option<Self> {
        let reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
        if indexed && let Some(format) = reader.format()
            && let Ok(meta) = std::fs::metadata(path)
            && meta.len() <= 32 << 20
        {
            let mut data = Vec::with_capacity(meta.len() as usize);
            reader.into_inner().take(meta.len() + 1).read_to_end(&mut data).ok()?;
            if data.len() as u64 != meta.len() { return None; }
            let key = crate::model::pmd_digest(&data).map(|digest| (format, digest));
            return Some(Self { key, input: Input::Snapshot(data, format) });
        }
        Some(Self { key: None, input: Input::Stream(reader) })
    }

    pub(super) fn decode(self, max: u32, limit: u64) -> Option<image::RgbaImage> {
        match self.input {
            Input::Snapshot(data, format) => crate::export::decode_rgba(
                image::ImageReader::with_format(Cursor::new(data), format), max, limit),
            Input::Stream(reader) => crate::export::decode_rgba(reader, max, limit),
        }.ok()
    }
}

pub(super) fn has_alpha(image: &image::RgbaImage) -> bool {
    image.as_raw().chunks_exact(4).any(|p| p[3] != 255)
}

pub(super) struct Prepared {
    pub(super) key: Option<Key>,
    pub(super) pixels: image::RgbaImage,
    pub(super) has_alpha: bool,
    stamp: (u64, SystemTime),
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let data = std::fs::metadata(path).ok()?;
    Some((data.len(), data.modified().ok()?))
}

#[derive(Default)]
pub(crate) struct ModelImages {
    files: HashMap<PathBuf, OnceLock<Option<Prepared>>>,
    bytes: AtomicUsize,
}

impl ModelImages {
    pub(crate) fn for_model(model: &Model) -> Arc<Self> {
        let mut set = Self::default();
        for mat in model.materials.iter().filter(|m| m.count != 0) {
            for path in [&mat.texture, &mat.sphere, &mat.toon].into_iter().flatten() {
                set.files.entry(path.clone()).or_default();
            }
        }
        Arc::new(set)
    }

    pub(crate) fn len(&self) -> usize { self.files.len() }

    fn read(&self, path: &Path, max: u32) -> Option<Prepared> {
        let path = crate::project::local(path, false).ok()?;
        let before = stamp(&path)?;
        // Reserve decoded storage before parallel work. Files which cannot
        // be probed or retained still go through the ordinary upload path.
        let (w, h) = image::ImageReader::open(&path).ok()?.with_guessed_format().ok()?
            .into_dimensions().ok()?;
        if w > max || h > max { return None; }
        let bytes = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        if bytes > IMAGE_BUDGET { return None; }
        self.bytes.try_update(Ordering::Relaxed, Ordering::Relaxed,
            |n| n.checked_add(bytes).filter(|&v| v <= TEXTURE_BUDGET)).ok()?;
        let prepared = (|| {
            let source = Source::open(&path, true)?;
            let key = source.key;
            let pixels = source.decode(max, IMAGE_BUDGET as u64)?;
            if pixels.dimensions() != (w,h) || stamp(&path)? != before { return None; }
            Some(Prepared { key, has_alpha: has_alpha(&pixels), pixels, stamp: before })
        })();
        if prepared.is_none() { self.bytes.fetch_sub(bytes, Ordering::Relaxed); }
        prepared
    }

    pub(super) fn get(&self, path: &Path, local: &Path, max: u32) -> Option<&Prepared> {
        let p = self.files.get(path)?.get()?.as_ref()?;
        (p.pixels.width() <= max && p.pixels.height() <= max && p.stamp == stamp(local)?).then_some(p)
    }

    // An early Add starts the remaining work on the editor side. OnceLock
    // joins a decode already in flight without waiting on any other file.
    fn prepare(&self, max: u32, stopped: &AtomicBool, notify: impl Fn(&Path) + Sync) {
        self.files.par_iter().for_each(|(path, slot)| {
            if stopped.load(Ordering::Relaxed) { return; }
            slot.get_or_init(|| self.read(path, max));
            if !stopped.load(Ordering::Relaxed) { notify(path); }
        });
    }
}

impl Uploader {
    pub(crate) fn with_images(mut self, images: Option<Arc<ModelImages>>) -> Self {
        if let Some(set) = &images {
            set.prepare(self.paint_limit(), &AtomicBool::new(false), |_| {});
        }
        self.staged = images;
        self
    }

    pub(super) fn paint_limit(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d.min(8192)
    }
}

#[test]
fn selection_reuses_decoded_images_only_while_the_source_matches() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("color.png");
    image::RgbaImage::from_pixel(4, 2, image::Rgba([25, 60, 90, 128])).save(&path)?;
    let model = Model {
        materials: vec![crate::model::Material {
            texture: Some(path.clone()), sphere: Some(path.clone()), count: 3, ..Default::default()
        }],
        ..Default::default()
    };
    let set = ModelImages::for_model(&model);
    assert_eq!(set.len(), 1);
    set.prepare(4, &AtomicBool::new(true), |_| panic!("cancelled"));
    assert_eq!(set.bytes.load(Ordering::Relaxed), 0);
    let local = crate::project::local(&path, false)?;
    set.prepare(4, &AtomicBool::new(false), |file| assert_eq!(file, path));
    let first = set.get(&path, &local, 4).unwrap();
    assert!(first.has_alpha);
    set.prepare(4, &AtomicBool::new(false), |_| {});
    assert!(std::ptr::eq(first, set.get(&path, &local, 4).unwrap()));
    assert_eq!(set.bytes.load(Ordering::Relaxed), 4 * 2 * 4);
    assert!(set.get(&path, &local, 2).is_none());
    std::fs::write(&path, b"changed")?;
    assert!(set.get(&path, &local, 4).is_none());
    Ok(())
}

impl Renderer {
    pub(crate) fn upload_geometry(&mut self, models: &[&Model]) -> Result<()> {
        let mut uploader = self.uploader();
        uploader.defer_images = true;
        let data = uploader.prepare(models, self.shared_toon.clone())?;
        ensure!(self.accept_upload(data), "GPU の設定が変更されました");
        Ok(())
    }

    // Multiple completed files can become visible in one draw. Rebind the
    // existing meshes, keeping the view and pose fixed for the whole load.
    pub(crate) fn paint_model(
        &mut self, models: &[&Model], set: &Arc<ModelImages>, stopped: &AtomicBool,
        mut update: impl FnMut(&mut Renderer, usize) -> Result<()>,
    ) -> Result<()> {
        let max = self.uploader().paint_limit();
        std::thread::scope(|scope| {
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new().name("M3WE model images".into()).spawn_scoped(scope, move || {
                set.prepare(max, stopped, |path| { let _ = tx.send(path.to_owned()); });
            })?;
            let mut count = 0;
            let mut overflow = false;
            while let Ok(first) = rx.recv() {
                if stopped.load(Ordering::Relaxed) { return Ok(()); }
                let mut task = self.binding_request(models).context("プレビューの描画設定が変更されました")?;
                task.uploader.staged = Some(set.clone());
                let mut next = (*task.base).clone();
                for path in std::iter::once(first).chain(rx.try_iter()) {
                    count += 1;
                    if overflow { continue; }
                    next.shared_only.remove(&path);
                    let paint = task.uploader.load_paint(&path, &mut next.remaining, Some(&mut next.paints));
                    next.images.insert(path, paint);
                    overflow = next.paints.overflow;
                }
                task.uploader.queue.submit([]);
                if overflow {
                    if count < set.len() { continue; }
                    // Use the same fair per-image reduction as an ordinary
                    // import if the complete set cannot fit at full size.
                    let data = task.uploader.prepare(models, self.shared_toon.clone())?;
                    ensure!(self.accept_upload(data), "GPU の設定が変更されました");
                } else {
                    ensure!(self.accept_toon(task.bind(next)?), "プレビューの材質が変更されました");
                }
                if !stopped.load(Ordering::Relaxed) { update(self, count)?; }
            }
            Ok(())
        })
    }
}
