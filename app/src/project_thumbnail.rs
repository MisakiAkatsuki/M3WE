//! Project previews have a bounded, self-contained prefix so file browsers
//! never need to resolve a scene, open its assets, or read its full history.
use super::{Document, SaveSnapshot};
use crate::assembly::{self, Reel, Source};
use anyhow::Context;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    ExtendedColorType, ImageEncoder, RgbaImage, codecs::png::PngEncoder, imageops::FilterType,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const LIMIT: usize = 320 * 1024;

/// Stored once, in the root settings. Slot 0 is the edited sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Cover {
    pub scene: u32,
    pub frame: u32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Mode {
    #[default]
    Current,
    Cover,
    Scenes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Options {
    pub enabled: bool,
    pub mode: Mode,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: Mode::Current,
        }
    }
}

pub(crate) fn fit((w, h): (u32, u32), longest: u32) -> (u32, u32) {
    let max = w.max(h).max(1);
    let round = |n: u32| {
        ((u64::from(n) * u64::from(max.min(longest)) + u64::from(max) / 2) / u64::from(max)).max(1)
            as u32
    };
    (round(w), round(h))
}

pub(crate) fn encode(mut image: RgbaImage) -> Option<String> {
    if image.width() == 0 || image.height() == 0 {
        return None;
    }
    let mut side = 640;
    loop {
        let size = fit(image.dimensions(), side);
        if size != image.dimensions() {
            image = image::imageops::resize(&image, size.0, size.1, FilterType::Triangle);
        }
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(&image, size.0, size.1, ExtendedColorType::Rgba8)
            .ok()?;
        if bytes.len() <= LIMIT {
            return Some(STANDARD.encode(bytes));
        }
        if side <= 160 {
            return None;
        }
        side = side * 3 / 4;
    }
}

/// Keep the command-line preview and the save worker on the same frame and
/// aspect ratio. Always work on a private copy of the output settings.
pub(crate) fn render(
    scene: &super::Scene,
    mut job: crate::export::Job,
    cache: &mut crate::physics::Cache,
    frame: u32,
) -> anyhow::Result<RgbaImage> {
    (job.width, job.height) = fit(job.size(scene), 640);
    job.format = crate::export::Format::Png;
    job.scale = 1;
    job.start = frame;
    job.end = frame;
    job.ae = false;
    job.sequence = false;
    job.transparent = false;
    job.audio = None;
    job.mattes.clear();
    job.maps.passes.clear();
    job.shadow_mattes = Default::default();
    let mut image = if job.reel.is_some() {
        let size = job.size(scene);
        let bytes = crate::export::sequence_render::thumbnail(scene, &job, frame as f32, size)?;
        RgbaImage::from_raw(size.0, size.1, bytes)
            .ok_or_else(|| anyhow::anyhow!("サムネイルの画像サイズが一致しません"))?
    } else {
        crate::export::preview_layer(scene, &job, cache, 0, None, None, None, |_| true)?.pixels
    };
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(image)
}

impl Document {
    fn slot(&self, id: u32) -> Option<&Self> {
        if id == self.assembly.as_ref().map_or(1, |a| a.timeline.active) {
            Some(self)
        } else {
            self.assembly.as_ref()?.scenes.get(&id).map(Box::as_ref)
        }
    }

    // Read the captured settings, never an earlier file at the destination
    // or the editor's next active tab.
    fn preview_source(&self) -> anyhow::Result<Source> {
        let doc = self;
        let settings = &doc.settings;
        let mut job = settings.job.clone();
        job.reel = None;
        // Use registered keys and baked motion. Never resimulate a long
        // timeline just to generate an icon.
        job.simulate_still = false;
        job.physics.mode = crate::physics::Mode::Off;
        let mut scene = super::Scene {
            actors: Vec::with_capacity(doc.actors.len()),
            rig: doc.rig.clone(),
            draw_order: settings.draw_order.clone(),
            calculation_order: settings.calculation_order.clone(),
            camera: doc.camera.clone(),
            lights: doc.lights.clone(),
            shadows: doc.shadows.clone(),
            wind: job.physics.forces.take_track(),
            width: doc.width,
            height: doc.height,
            end: doc.end,
        };
        for (slot, source) in doc.actors.iter().enumerate() {
            let mut model = super::model::load(&super::mesh(&source.path)?)?;
            model.link_images(&source.texture_links);
            model.actor_guid = settings.actor_guids.get(slot).cloned();
            scene.actors.push(super::Actor {
                model,
                motion: source.motion.clone(),
                accessory: source
                    .accessory
                    .iter()
                    .map(|saved| saved.key.clone())
                    .collect(),
            });
        }
        crate::parenting::validate(&scene)?;
        crate::clips::validate(&scene, &settings.clips)?;
        Ok(Source {
            scene,
            job,
            cache: settings.cache.clone(),
        })
    }

    fn picture(&self, frame: u32, reel: Option<Arc<Reel>>) -> anyhow::Result<RgbaImage> {
        let mut source = self.preview_source()?;
        source.job.reel = reel;
        render(&source.scene, source.job, &mut source.cache, frame)
    }

    // A pinned sequence can be parked while a source scene is being edited.
    // Rebuild only the one or two sources visible at the pin, including a dissolve.
    fn sequence_at(&self, frame: u32) -> anyhow::Result<Arc<Reel>> {
        let cuts = &self
            .assembly
            .as_ref()
            .context("シーケンスがありません")?
            .timeline
            .edit
            .cuts;
        let spans = assembly::arrange(cuts, |id| self.slot(id).map(|d| d.end))?;
        let (index, weight) = assembly::locate(&spans, frame as f32)
            .ok_or_else(|| anyhow::anyhow!("代表フレームのカットがありません"))?;
        let mut sources = std::collections::BTreeMap::new();
        let start = index.saturating_sub(usize::from(weight < 1.));
        for span in &spans[start..=index] {
            let id = span.cut.scene;
            if let std::collections::btree_map::Entry::Vacant(entry) = sources.entry(id) {
                entry.insert(Arc::new(
                    self.slot(id)
                        .context("元シーンがありません")?
                        .preview_source()?,
                ));
            }
        }
        Ok(Arc::new(Reel { spans, sources }))
    }

    fn cover_picture(&self, cover: Cover, reel: Option<Arc<Reel>>) -> Option<RgbaImage> {
        let doc = self.slot(cover.scene)?;
        let reel = if cover.scene == 0 {
            Some(match reel {
                Some(reel) => reel,
                None => self.sequence_at(cover.frame).ok()?,
            })
        } else {
            None
        };
        doc.picture(cover.frame, reel).ok()
    }

    fn scene_pictures(&self) -> Option<RgbaImage> {
        let Some(book) = &self.assembly else {
            let frame = self
                .settings
                .cover
                .filter(|c| c.scene == 1 && c.frame <= self.end)
                .map_or(self.settings.frame, |c| c.frame);
            return self.picture(frame, None).ok();
        };
        // Match the scene list, including unused scenes. Repeated cuts must
        // not use up multiple slots. Respect existing cut choices for a scene.
        let spans =
            assembly::arrange(&book.timeline.edit.cuts, |id| self.slot(id).map(|d| d.end)).ok()?;
        let images = book
            .timeline
            .names
            .keys()
            .take(4)
            .filter_map(|&id| {
                let doc = self.slot(id)?;
                let pin = self
                    .settings
                    .cover
                    .filter(|c| c.scene == id)
                    .map(|c| c.frame);
                let cut = spans
                    .iter()
                    .find(|s| s.cut.scene == id && s.cut.thumbnail.is_some())
                    .map(assembly::Span::thumbnail_frame);
                let frame = pin
                    .filter(|&f| f <= doc.end)
                    .or(cut)
                    .unwrap_or(doc.settings.frame);
                doc.picture(frame, None).ok()
            })
            .collect();
        contact_sheet(images)
    }
}

// Preserve the entire output frame, even for projects with mixed aspect ratios.
fn contact_sheet(mut images: Vec<RgbaImage>) -> Option<RgbaImage> {
    if images.len() <= 1 {
        return images.pop();
    }
    let first = &images[0];
    let (cols, rows) = if images.len() > 2 {
        (2, 2)
    } else if first.width() >= first.height() {
        (1, 2)
    } else {
        (2, 1)
    };
    let (w, h) = fit((first.width() * cols, first.height() * rows), 640);
    let (cw, ch) = ((w / cols).max(4), (h / rows).max(4));
    let mut sheet = RgbaImage::from_pixel(cw * cols, ch * rows, image::Rgba([28, 32, 39, 255]));
    let count = images.len();
    for (i, image) in images.into_iter().enumerate() {
        let i = i as u32;
        let tile = image::DynamicImage::ImageRgba8(image)
            .thumbnail(cw - 2, ch - 2)
            .into_rgba8();
        let x = if count == 3 && i == 2 {
            cw / 2
        } else {
            (i % cols) * cw
        };
        let y = (i / cols) * ch;
        image::imageops::replace(
            &mut sheet,
            &tile,
            (x + (cw - tile.width()) / 2).into(),
            (y + (ch - tile.height()) / 2).into(),
        );
    }
    Some(sheet)
}

impl SaveSnapshot {
    pub(crate) fn set_cover(&mut self, cover: Option<Cover>) {
        self.0.settings.cover = cover;
    }

    // Only the current-frame mode (or an unassigned cover) may sample the
    // live viewport. A disabled thumbnail must not even schedule a GPU read.
    pub(crate) fn reads_viewport(&self, options: Options) -> bool {
        options.enabled
            && (options.mode == Mode::Current
                || (options.mode == Mode::Cover && self.0.settings.cover.is_none()))
    }

    pub(crate) fn add_save_preview(
        &mut self,
        read: Option<impl FnOnce() -> anyhow::Result<RgbaImage>>,
        reel: Option<Arc<Reel>>,
        options: Options,
    ) {
        self.0.settings.thumbnail = None;
        if !options.enabled {
            return;
        }
        // An unavailable surface or an optional renderer failure must not
        // abort the save worker and leave the tab permanently busy.
        self.0.settings.thumbnail = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let doc = &self.0;
            if self.reads_viewport(options)
                && let Some(image) = read.and_then(|get| get().ok())
            {
                return encode(image);
            }
            // Save All uses one worker per tab. Bound the number of active
            // renderers and drop each scene's meshes before loading the next.
            static SLOT: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
            let image = match (options.mode, doc.settings.cover) {
                (Mode::Scenes, _) => doc.scene_pictures(),
                (Mode::Cover, Some(pin)) => doc.cover_picture(pin, reel),
                _ => doc.picture(doc.settings.frame, reel).ok(),
            };
            // Don't substitute an unrelated visible scene for a failed cover.
            image.and_then(encode)
        }))
        .ok()
        .flatten();
    }

    pub(crate) fn set_thumbnail(&mut self, image: RgbaImage) {
        self.0.settings.thumbnail = encode(image);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{HEADER, Settings, decode_document, encode_document, snapshot};
    use std::io::Read;
    type PreviewRead = fn() -> anyhow::Result<RgbaImage>;

    fn picture(saved: &SaveSnapshot) -> anyhow::Result<RgbaImage> {
        let bytes = STANDARD.decode(saved.0.settings.thumbnail.as_ref().expect("saved preview"))?;
        Ok(image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.into_rgba8())
    }

    #[test]
    fn background_and_failed_readback_use_each_snapshots_own_settings() -> anyhow::Result<()> {
        let scene = crate::scene::blank();
        let mut first = Settings::default();
        first.job.width = 900;
        first.job.height = 1800;
        first.job.use_plate = true;
        first.job.background = [13, 84, 221];
        let mut first = snapshot(&scene, first)?;
        let mut other = Settings::default();
        other.job.width = 1920;
        other.job.height = 1080;
        other.job.use_plate = true;
        other.job.background = [234, 144, 51];
        other.job.format = crate::export::Format::Mp4;
        let mut other = snapshot(&scene, other)?;
        let plain = encode_document(&other.0)?;
        std::thread::scope(|scope| {
            scope.spawn(|| first.add_save_preview(None::<PreviewRead>, None, Options::default()));
            other.add_save_preview(
                Some(|| anyhow::bail!("stale frame")),
                None,
                Options::default(),
            );
        });
        let blue = picture(&first)?;
        let orange = picture(&other)?;
        assert_eq!(blue.dimensions(), (320, 640));
        assert_eq!(blue.get_pixel(0, 0).0, [13, 84, 221, 255]);
        assert_eq!(orange.dimensions(), (640, 360));
        assert_eq!(orange.get_pixel(0, 0).0, [234, 144, 51, 255]);
        other.0.settings.thumbnail = None;
        assert_eq!(encode_document(&other.0)?, plain);
        Ok(())
    }

    #[test]
    fn sequence_thumbnail_uses_the_cut_at_the_saved_frame() -> anyhow::Result<()> {
        use crate::assembly::{Cut, Reel, Source, arrange};
        let sources = [(1, [190, 30, 54]), (2, [38, 156, 92])].map(|(id, background)| {
            let mut job = crate::export::Job::default();
            job.background = background;
            job.use_plate = true;
            (
                id,
                Source {
                    scene: crate::scene::blank(),
                    job,
                    cache: Default::default(),
                }
                .into(),
            )
        });
        let reel = Reel {
            sources: sources.into(),
            spans: arrange(&[Cut::new(1, 1), Cut::new(2, 2)], |_| Some(9))?,
        };
        let settings = Settings {
            frame: 12,
            ..Default::default()
        };
        let mut doc = snapshot(&crate::scene::blank(), settings)?;
        doc.add_save_preview(None::<PreviewRead>, Some(reel.into()), Options::default());
        assert_eq!(picture(&doc)?.get_pixel(0, 0).0, [38, 156, 92, 255]);
        Ok(())
    }

    #[test]
    fn ready_readback_wins_and_thumbnail_failure_never_reuses_an_image() -> anyhow::Result<()> {
        let mut saved = snapshot(&crate::scene::blank(), Settings::default())?;
        saved.add_save_preview(
            Some(|| Ok(RgbaImage::from_pixel(9, 6, image::Rgba([5, 9, 13, 255])))),
            None,
            Options::default(),
        );
        assert_eq!(picture(&saved)?.dimensions(), (9, 6));
        // A frame outside the saved range cannot be rendered. The underlying
        // animation remains intact and a previous image is never substituted.
        saved.0.settings.frame = saved.0.end + 1;
        saved.add_save_preview(None::<PreviewRead>, None, Options::default());
        assert!(saved.0.settings.thumbnail.is_none());
        Ok(())
    }

    #[test]
    fn preview_is_a_small_png_at_the_front_and_never_reused() -> anyhow::Result<()> {
        let scene = crate::scene::blank();
        let mut doc = snapshot(&scene, Settings::default())?;
        let plain = encode_document(&doc.0)?;
        assert!(decode_document(&plain)?.settings.thumbnail.is_none());
        let mut seed = 1234_u32;
        let image = RgbaImage::from_fn(640, 640, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            image::Rgba(seed.to_le_bytes())
        });
        doc.set_thumbnail(image);
        let saved = encode_document(&doc.0)?;
        let mut prefix = String::new();
        flate2::read::ZlibDecoder::new(&saved[HEADER..])
            .take(512 * 1024)
            .read_to_string(&mut prefix)?;
        let b64 = prefix
            .strip_prefix("{\"settings\":{\"thumbnail\":\"")
            .unwrap()
            .split_once('"')
            .unwrap()
            .0;
        let bytes = STANDARD.decode(b64)?;
        assert!(bytes.len() <= LIMIT);
        let png = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?;
        assert!(png.width() <= 640 && png.height() == png.width());
        assert_eq!(encode_document(&decode_document(&saved)?)?, plain);
        Ok(())
    }
    #[test]
    fn disabled_previews_drop_the_old_image_without_reading_pixels() -> anyhow::Result<()> {
        let mut doc = snapshot(&crate::scene::blank(), Settings::default())?;
        let plain = encode_document(&doc.0)?;
        let reads = std::cell::Cell::new(0);
        for mode in [Mode::Current, Mode::Cover, Mode::Scenes] {
            doc.set_thumbnail(RgbaImage::new(8, 8));
            let off = Options {
                enabled: false,
                mode,
            };
            assert!(!doc.reads_viewport(off));
            doc.add_save_preview(
                Some(|| {
                    reads.set(reads.get() + 1);
                    Ok(RgbaImage::new(9, 9))
                }),
                None,
                off,
            );
            assert_eq!(plain, encode_document(&doc.0)?);
        }
        assert_eq!(reads.get(), 0);
        Ok(())
    }

    #[test]
    fn grid_uses_distinct_scenes_and_cover_uses_the_selected_scene() -> anyhow::Result<()> {
        use crate::assembly::{Cut, Manifest};
        let sample = |color| {
            let mut settings = Settings::default();
            settings.job.width = 320;
            settings.job.height = 180;
            settings.job.background = color;
            settings.job.use_plate = true;
            let mut scene = crate::scene::blank();
            scene.end = 9;
            snapshot(&scene, settings)
        };
        let colors = [
            [220, 40, 55],
            [12, 146, 51],
            [17, 95, 185],
            [242, 200, 68],
            [63, 42, 51],
        ];
        let mut doc = sample(colors[0])?;
        let mut meta = Manifest::first(false);
        meta.edit.cuts.push(Cut::new(2, 1));
        meta.edit.cuts.push(Cut::new(3, 2));
        let mut others = std::collections::BTreeMap::from([(0, sample([0, 0, 0])?)]);
        others.get_mut(&0).unwrap().0.end = 29;
        for id in 2..=5 {
            meta.names.insert(id, format!("Scene {id}"));
            others.insert(id, sample(colors[id as usize - 1])?);
        }
        doc.attach(meta, others);
        let grid = Options {
            enabled: true,
            mode: Mode::Scenes,
        };
        assert!(!doc.reads_viewport(grid));
        doc.add_save_preview(None::<PreviewRead>, None, grid);
        let sheet = picture(&doc)?;
        let (w, h) = sheet.dimensions();
        assert!(w.max(h) <= 640);
        for (i, (x, y)) in [(1, 1), (3, 1), (1, 3), (3, 3)].into_iter().enumerate() {
            assert_eq!(&sheet.get_pixel(x * w / 4, y * h / 4).0[..3], &colors[i]);
        }
        let pin = Options {
            enabled: true,
            mode: Mode::Cover,
        };
        assert!(doc.reads_viewport(pin));
        doc.set_cover(Some(Cover {
            scene: 99,
            frame: 7,
        }));
        doc.add_save_preview(None::<PreviewRead>, None, pin);
        assert!(doc.0.settings.thumbnail.is_none());
        for (scene, frame, index) in [(5, 7, 4), (0, 24, 1), (0, 15, 0)] {
            doc.set_cover(Some(Cover { scene, frame }));
            assert!(!doc.reads_viewport(pin));
            doc.add_save_preview(None::<PreviewRead>, None, pin);
            assert_eq!(&picture(&doc)?.get_pixel(0, 0).0[..3], &colors[index]);
        }
        Ok(())
    }

    #[test]
    fn grid_keeps_portrait_and_landscape_images_uncropped() {
        let portrait = RgbaImage::from_pixel(160, 320, image::Rgba([0, 128, 255, 255]));
        let wide = RgbaImage::from_pixel(480, 240, image::Rgba([240, 96, 48, 255]));
        let sheet = contact_sheet(vec![portrait, wide]).unwrap();
        let bounds = |color: [u8; 4]| {
            sheet
                .enumerate_pixels()
                .filter(|(_, _, p)| p.0 == color)
                .fold((0, 0, 640, 640), |(r, b, l, t), (x, y, _)| {
                    (r.max(x), b.max(y), l.min(x), t.min(y))
                })
        };
        let (r, b, l, t) = bounds([0, 128, 255, 255]);
        assert!((2 * (r - l + 1)).abs_diff(b - t + 1) <= 1);
        let (r, b, l, t) = bounds([240, 96, 48, 255]);
        assert!((2 * (b - t + 1)).abs_diff(r - l + 1) <= 1);
    }

    #[test]
    fn thumbnail_keeps_aspect_including_portrait_and_tiny_output() {
        assert_eq!(fit((1920, 1080), 640), (640, 360));
        assert_eq!(fit((1080, 1920), 640), (360, 640));
        assert_eq!(fit((1, 8192), 640), (1, 640));
        assert_eq!(fit((90, 121), 640), (90, 121));
        assert!(encode(RgbaImage::new(0, 0)).is_none());
    }
}
