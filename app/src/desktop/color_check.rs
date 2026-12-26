//! Read-only frame inspection. Measurements use the original straight RGBA
//! bytes. Only the in-memory proof image gets the viewport display transform.
use crate::render::present::DisplayColor;
use anyhow::{Context, Result, ensure};
use image::{ImageEncoder, RgbaImage, codecs::png::PngEncoder};
use std::{fs::File, io::BufReader, path::Path};
use tauri::ipc::Response;

#[cfg(target_os = "macos")]
fn profile(color: DisplayColor) -> Result<Vec<u8>> {
    unsafe extern "C" {
        fn m3we_display_profile(color: u32, dst: *mut u8, capacity: usize) -> usize;
    }
    let mut data = vec![0; 256 * 1024];
    // SAFETY: dst is writable for capacity bytes. The synchronous call never
    // retains the pointer and returns zero if the profile does not fit.
    let n = unsafe { m3we_display_profile(color as u32, data.as_mut_ptr(), data.len()) };
    ensure!(n > 0 && n <= data.len(), "確認用の色空間を取得できません");
    data.truncate(n);
    Ok(data)
}

// Match the SDR surface in present.wgsl. The small transfer tables avoid
// repeated powers per pixel on full-size reference frames.
#[cfg(any(windows, test))]
fn proof_sdr(image: &mut RgbaImage, color: DisplayColor) {
    if color == DisplayColor::Srgb {
        return;
    }
    let encode = |v: f32| {
        let v = v.clamp(0., 1.);
        let code = if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (code * 255.).round() as u8
    };
    if color == DisplayColor::Rec709 {
        let lut: [u8; 256] = std::array::from_fn(|n| {
            let c = n as f32 / 255.;
            encode(if c < 0.081 {
                c / 4.5
            } else {
                ((c + 0.099) / 1.099).powf(1. / 0.45)
            })
        });
        for p in image.pixels_mut() {
            for c in &mut p.0[..3] {
                *c = lut[*c as usize];
            }
        }
        return;
    }
    let lut: [f32; 256] = std::array::from_fn(|n| {
        let c = n as f32 / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    for p in image.pixels_mut() {
        let [r, g, b, _] = p.0.map(|v| lut[v as usize]);
        p[0] = encode(1.22494018 * r - 0.22494018 * g);
        p[1] = encode(-0.04205695 * r + 1.04205695 * g);
        p[2] = encode(-0.01963755 * r - 0.07863605 * g + 1.09827360 * b);
    }
}

pub(super) fn packet(
    mut image: RgbaImage,
    frame: u32,
    color: DisplayColor,
    measure: bool,
) -> Result<Vec<u8>> {
    let (w, h) = image.dimensions();
    ensure!(
        crate::export::valid_output_size(w.into(), h.into()),
        "画像の大きさを確認してください"
    );
    // The F5 reference keeps its 12-byte header and PNG. Only a transient
    // inspector request includes full resolution pixels before the proof.
    let mut bytes = Vec::with_capacity(12 + if measure { image.len() } else { 0 });
    for v in [frame, w, h] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    if measure {
        bytes.extend_from_slice(image.as_raw());
        let (pw, ph) = crate::project::thumbnail::fit((w, h), 2048);
        if (pw, ph) != (w, h) {
            image = image::imageops::resize(&image, pw, ph, image::imageops::FilterType::Triangle);
        }
    }
    #[cfg(windows)]
    proof_sdr(&mut image, color);
    let encoder = PngEncoder::new(&mut bytes);
    #[cfg(target_os = "macos")]
    let encoder = {
        let mut e = encoder;
        if color != DisplayColor::Srgb {
            e.set_icc_profile(profile(color)?)?;
        }
        e
    };
    encoder.write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(bytes)
}

fn read_png(path: &Path, color: DisplayColor) -> Result<Vec<u8>> {
    let path = crate::project::local(path, false)?;
    ensure!(
        crate::project::extension(&path) == "png",
        "PNG画像を選んでください"
    );
    let file = File::open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 160 << 20,
        "160 MiB 以下のPNG画像を選んでください"
    );
    let mut reader = image::ImageReader::with_format(BufReader::new(file), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(320 << 20);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (w, h) = image::ImageDecoder::dimensions(&decoder);
    ensure!(
        crate::export::valid_output_size(w.into(), h.into()),
        "PNG画像の画素数が上限を超えています"
    );
    let image = image::DynamicImage::from_decoder(decoder)?.into_rgba8();
    packet(image, 0, color, true)
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum Source {
    Frame,
    Png { profile: DisplayColor, english: bool },
}

/// Accept only an explicit native chooser selection. Never take a file path
/// from the WebView and never persist a reference to the comparison image.
pub(super) async fn compare_png(
    window: tauri::WebviewWindow,
    profile: DisplayColor,
    english: bool,
) -> Result<Response, String> {
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<u8>> {
        let title = if english {
            "Compare with an exported PNG"
        } else {
            "比較するPNG画像を選択"
        };
        let Some(path) = rfd::FileDialog::new()
            .set_parent(&window)
            .set_title(title)
            .add_filter("PNG", &["png"])
            .pick_file()
        else {
            return Ok(Vec::new());
        };
        read_png(&path, profile)
    })
    .await
    .context("比較画像を開けませんでした")
    .and_then(|r| r);
    result.map(Response::new).map_err(|e| if english {
        "Could not open the PNG. Use a file up to 160 MiB, 8192 px per side and 33,554,432 pixels in total.".to_string()
    } else {
        format!("PNG画像を開けませんでした。各辺8192 px、合計33,554,432画素以内の画像を指定してください。{e}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageDecoder, Rgba};
    use std::io::Cursor;

    #[test]
    fn proof_changes_display_only_and_reference_header_stays_compatible() -> Result<()> {
        let img = RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                Rgba([176, 101, 61, 255])
            } else {
                Rgba([16, 29, 205, 32])
            }
        });
        let plain = packet(img.clone(), 81, DisplayColor::Srgb, false)?;
        assert_eq!(&plain[..12], &[81, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(image::load_from_memory(&plain[12..])?.into_rgba8(), img);
        for profile in [
            DisplayColor::Srgb,
            DisplayColor::DisplayP3,
            DisplayColor::Rec709,
        ] {
            let bytes = packet(img.clone(), 81, profile, true)?;
            assert_eq!(&bytes[..12], &plain[..12]);
            assert_eq!(&bytes[12..20], img.as_raw());
            let mut decoder = image::codecs::png::PngDecoder::new(Cursor::new(&bytes[20..]))?;
            assert_eq!(decoder.dimensions(), (2, 1));
            #[cfg(target_os = "macos")]
            assert_eq!(
                decoder.icc_profile()?.is_some(),
                profile != DisplayColor::Srgb
            );
        }
        Ok(())
    }

    #[test]
    fn sdr_proof_preserves_neutrals_and_alpha() {
        let mut pixels = RgbaImage::from_fn(256, 1, |x, _| Rgba([x as u8; 4]));
        let initial = pixels.clone();
        proof_sdr(&mut pixels, DisplayColor::DisplayP3);
        assert_eq!(pixels, initial);
        proof_sdr(&mut pixels, DisplayColor::Rec709);
        assert_eq!(pixels[(0, 0)].0, [0; 4]);
        assert_eq!(pixels[(255, 0)].0, [255; 4]);
        assert_eq!(pixels[(128, 0)].0, [140, 140, 140, 128]);
        let mut rgb = RgbaImage::from_pixel(1, 1, Rgba([176, 101, 61, 32]));
        proof_sdr(&mut rgb, DisplayColor::DisplayP3);
        let [r, g, b, a] = rgb[(0, 0)].0;
        assert!(r > 176 && g < 101 && b < 61 && a == 32);
    }

    #[test]
    fn measuring_keeps_every_pixel_when_display_is_reduced() -> Result<()> {
        let image = RgbaImage::from_pixel(4096, 4, Rgba([253, 0, 2, 255]));
        let proof = packet(image.clone(), 8, DisplayColor::Srgb, true)?;
        let end = 12 + image.len();
        assert_eq!(&proof[12..end], image.as_raw());
        assert_eq!(image::load_from_memory(&proof[end..])?.width(), 2048);
        Ok(())
    }
}
