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

fn encode(mut image: RgbaImage) -> Option<String> {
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

impl SaveSnapshot {
    pub(crate) fn set_thumbnail(&mut self, image: RgbaImage) {
        self.0.settings.thumbnail = encode(image);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{HEADER, Settings, decode_document, encode_document, snapshot};
    use std::io::Read;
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
