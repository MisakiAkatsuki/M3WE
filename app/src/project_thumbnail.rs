//! Project previews have a bounded, self-contained prefix so file browsers
//! never need to resolve a scene, open its assets, or read its full history.
use super::SaveSnapshot;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    ExtendedColorType, ImageEncoder, RgbaImage, codecs::png::PngEncoder, imageops::FilterType,
};

const LIMIT: usize = 320 * 1024;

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

impl SaveSnapshot {
    // Only manual saves ask for a preview. Read the captured motion and settings,
    // never an earlier file at the destination or the editor's next active tab.
    fn render_saved(
        &self,
        reel: Option<std::sync::Arc<crate::assembly::Reel>>,
    ) -> anyhow::Result<RgbaImage> {
        // Save All uses a worker per tab. Bound the extra geometry, decoders and
        // GPU surfaces to one scene without making the UI clone any meshes.
        static SLOT: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
        let doc = &self.0;
        let settings = &doc.settings;
        let mut job = settings.job.clone();
        job.reel = reel;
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
        render(&scene, job, &mut settings.cache.clone(), settings.frame)
    }

    pub(crate) fn add_save_preview(
        &mut self,
        read: Option<impl FnOnce() -> anyhow::Result<RgbaImage>>,
        reel: Option<std::sync::Arc<crate::assembly::Reel>>,
    ) {
        // An unavailable surface or an optional renderer failure must not
        // abort the save worker and leave the tab permanently busy.
        self.0.settings.thumbnail = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            read.and_then(|get| get().ok())
                .or_else(|| self.render_saved(reel).ok())
                .and_then(encode)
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
            scope.spawn(|| first.add_save_preview(None::<PreviewRead>, None));
            other.add_save_preview(Some(|| anyhow::bail!("stale frame")), None);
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
        doc.add_save_preview(None::<PreviewRead>, Some(reel.into()));
        assert_eq!(picture(&doc)?.get_pixel(0, 0).0, [38, 156, 92, 255]);
        Ok(())
    }

    #[test]
    fn ready_readback_wins_and_thumbnail_failure_never_reuses_an_image() -> anyhow::Result<()> {
        let mut saved = snapshot(&crate::scene::blank(), Settings::default())?;
        saved.add_save_preview(
            Some(|| Ok(RgbaImage::from_pixel(9, 6, image::Rgba([5, 9, 13, 255])))),
            None,
        );
        assert_eq!(picture(&saved)?.dimensions(), (9, 6));
        // A frame outside the saved range cannot be rendered. The underlying
        // animation remains intact and a previous image is never substituted.
        saved.0.settings.frame = saved.0.end + 1;
        saved.add_save_preview(None::<PreviewRead>, None);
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
    fn thumbnail_keeps_aspect_including_portrait_and_tiny_output() {
        assert_eq!(fit((1920, 1080), 640), (640, 360));
        assert_eq!(fit((1080, 1920), 640), (360, 640));
        assert_eq!(fit((1, 8192), 640), (1, 640));
        assert_eq!(fit((90, 121), 640), (90, 121));
        assert!(encode(RgbaImage::new(0, 0)).is_none());
    }
}
