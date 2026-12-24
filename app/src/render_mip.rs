//! RGBA8 downsizing for the texture upload path. The display filter stays
//! identical to image::Triangle, including at the image boundary.
use glam::Vec4;
use image::{RgbaImage, imageops};
use rayon::prelude::*;

// Sampling at the midpoint of two texels gives the four weights 1, 3, 3,
// 1. At either edge one tap falls outside the image; normalize by 7 there.
// Keep the same accumulation order and round only after both dimensions.
#[inline]
fn taps(out: usize, len: usize) -> (usize, &'static [f32]) {
    if out == 0 {
        (0, &[3. / 7., 3. / 7., 1. / 7.])
    } else if out + 1 == len {
        (2 * out - 1, &[1. / 7., 3. / 7., 3. / 7.])
    } else {
        (2 * out - 1, &[0.125, 0.375, 0.375, 0.125])
    }
}

pub(super) fn next(src: &RgbaImage) -> RgbaImage {
    let (w, h) = src.dimensions();
    let (width, height) = ((w / 2).max(1), (h / 2).max(1));
    if w % 2 != 0 || h % 2 != 0 || w < 4 || h < 4 || w * h < 4096 {
        return imageops::resize(src, width, height, imageops::FilterType::Triangle);
    }
    let mut result = RgbaImage::new(width, height);
    let stride = w as usize * 4;
    let row_bytes = width as usize * 4;
    let row = |line: &mut [Vec4], (y, out): (usize, &mut [u8])| {
        let (base, weights) = taps(y, height as usize);
        line.fill(Vec4::ZERO);
        for (dy, &k) in weights.iter().enumerate() {
            let offset = (base + dy) * stride;
            let pixels = src.as_raw()[offset..offset + stride].chunks_exact(4);
            for (dst, p) in line.iter_mut().zip(pixels) {
                *dst += Vec4::new(p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32) * k;
            }
        }
        for (x, pixel) in out.chunks_exact_mut(4).enumerate() {
            let (base, weights) = taps(x, width as usize);
            let mut sum = Vec4::ZERO;
            for (&sample, &k) in line[base..].iter().zip(weights) {
                sum += sample * k;
            }
            pixel.copy_from_slice(&sum.to_array().map(|v| v.round() as u8));
        }
    };
    // A single intermediate row per job avoids a full RGBA32F image.
    let scratch = || vec![Vec4::ZERO; w as usize];
    let bytes: &mut [u8] = result.as_mut();
    if width * height >= 128 * 1024 {
        bytes
            .par_chunks_mut(row_bytes)
            .enumerate()
            .with_min_len((32768 / width as usize).max(1))
            .for_each_init(scratch, |line, part| row(line, part));
    } else {
        let mut line = scratch();
        for part in bytes.chunks_exact_mut(row_bytes).enumerate() {
            row(&mut line, part);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_odd_and_thin_levels_match_triangle_byte_for_byte() {
        for (w, h) in [
            (1024, 514),
            (130, 66),
            (512, 8),
            (5, 8),
            (1, 513),
            (1024, 4),
        ] {
            let mut state = 37_u32;
            let mut src = RgbaImage::from_fn(w, h, |_, _| {
                image::Rgba(std::array::from_fn(|_| {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    (state >> 24) as u8
                }))
            });
            while src.width().max(src.height()) > 1 {
                let actual = next(&src);
                let expected = imageops::resize(
                    &src,
                    (src.width() / 2).max(1),
                    (src.height() / 2).max(1),
                    imageops::FilterType::Triangle,
                );
                assert!(actual == expected, "source {:?}", src.dimensions());
                src = actual;
            }
        }
    }

    #[test]
    #[ignore = "set M3WE_TEST_SCENE to a local textured model"]
    fn profile_texture_levels() -> anyhow::Result<()> {
        use std::{
            collections::BTreeSet,
            time::{Duration, Instant},
        };
        let path = std::env::var_os("M3WE_TEST_SCENE").expect("M3WE_TEST_SCENE");
        let (scene, _) = crate::project::open(path.as_ref())?;
        let paths: BTreeSet<_> = scene
            .actors
            .iter()
            .flat_map(|a| &a.model.materials)
            .flat_map(|m| [&m.texture, &m.sphere, &m.toon])
            .flatten()
            .collect();
        let mut old = Duration::ZERO;
        let mut new = Duration::ZERO;
        let mut levels = 0;
        let mut pixels = 0_u64;
        for path in paths {
            let Ok(path) = crate::project::local(path, false) else {
                continue;
            };
            let Ok(mut src) = crate::export::read_rgba(&path, 8192, 256 << 20) else {
                continue;
            };
            pixels += u64::from(src.width() * src.height());
            while src.width().max(src.height()) > 1 {
                let begin = Instant::now();
                let prior = imageops::resize(
                    &src,
                    (src.width() / 2).max(1),
                    (src.height() / 2).max(1),
                    imageops::FilterType::Triangle,
                );
                old += begin.elapsed();
                let begin = Instant::now();
                let actual = next(&src);
                new += begin.elapsed();
                assert!(actual == prior, "{path:?} source {:?}", src.dimensions());
                src = actual;
                levels += 1;
            }
        }
        assert!(levels > 0);
        println!("{pixels} input pixels, {levels} levels, reference {old:?}, optimized {new:?}");
        Ok(())
    }
}
