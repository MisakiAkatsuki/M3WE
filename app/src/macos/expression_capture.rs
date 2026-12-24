//! Diagnostic output only. Request a single verified M3WE window by number.
use anyhow::{Context, Result, ensure};
use image::{ImageFormat, RgbaImage, imageops};
use std::{fs::File, io::{Cursor, Write}, path::Path};

fn write_png(path: &Path, image: &RgbaImage) -> Result<()> {
    let mut data = Cursor::new(Vec::new());
    image.write_to(&mut data, ImageFormat::Png)?;
    File::create_new(path)?.write_all(data.get_ref())?;
    Ok(())
}

pub(crate) fn save_editor(window: &tauri::WebviewWindow, path: &Path) -> Result<()> {
    let (tx,rx) = std::sync::mpsc::sync_channel(1);
    let target = window.clone();
    window.run_on_main_thread(move || {
        unsafe extern "C" { fn m3we_window_number(window: *mut std::ffi::c_void) -> i64; }
        // Only a visible NSWindow in this application's window list is accepted.
        let id = target.ns_window().map(|w| unsafe { m3we_window_number(w) });
        let _ = tx.send(id);
    })?;
    let id = rx.recv_timeout(std::time::Duration::from_secs(5))??;
    ensure!(id > 0, "編集画面を確認できません");
    unsafe extern "C" {
        fn m3we_snapshot(number: i64, count: *mut usize) -> *mut u8;
    }
    let mut size = 0;
    // The bridge returns a malloc'ed PNG of this process's own editor window.
    // The worker, never the AppKit main thread, waits for the system capture.
    let encoded = unsafe {
        let bytes = m3we_snapshot(id, &mut size);
        ensure!(!bytes.is_null(), "M3WE の画面を撮影できません。macOS 14.4 以降でウィンドウを表示してください");
        let result = std::slice::from_raw_parts(bytes, size).to_vec();
        libc::free(bytes.cast());
        result
    };
    let image = image::load_from_memory_with_format(&encoded, ImageFormat::Png)?.into_rgba8();
    ensure!(image.pixels().any(|p| p != image.get_pixel(0,0)), "画面の描画を待ってください");
    // Preserve the color profile embedded by the native encoder.
    File::create_new(path)?.write_all(&encoded)?;
    Ok(())
}

fn label(sheet: &mut RgbaImage, s: &str, x: u32, y: u32, width: u32, size: u32, accent: bool) -> Result<()> {
    let mask = crate::title::caption(s, size)?;
    let raw = mask.pixels.chunks_exact(4).map(|p| p[0]).collect();
    let gray = image::GrayImage::from_raw(mask.width,mask.height,raw).context("文字を描画できません")?;
    let factor = (1. / mask.scale).min(width as f32 / mask.width as f32);
    let gray = imageops::resize(&gray,(mask.width as f32*factor).round().max(1.) as u32,
        (mask.height as f32*factor).round().max(1.) as u32,imageops::FilterType::Triangle);
    let color = if accent { [111, 198, 251] } else { [237, 240, 246] };
    let baseline = y.saturating_sub(gray.height()/2);
    for (i,j,alpha) in gray.enumerate_pixels() {
        if let Some(pixel) = sheet.get_pixel_mut_checked(x+i,baseline+j) {
            let a = u32::from(alpha[0]);
            for c in 0..3 { pixel[c] = ((a*color[c] + (255-a)*u32::from(pixel[c]))/255) as u8; }
        }
    }
    Ok(())
}

pub(crate) fn comparison(images: &[RgbaImage], titles: &[String; 6], model: &str, path: &Path) -> Result<()> {
    ensure!(images.len()==6 && images.iter().all(|i| i.width()>0 && i.width()==i.height()),
            "比較用には6枚の正方形の画像を指定してください");
    let mut sheet = RgbaImage::from_pixel(1148,884,image::Rgba([26,29,34,255]));
    label(&mut sheet, "表情の比較", 16, 28, 144, 23, false)?;
    label(&mut sheet, model, 160, 28, 960, 19, false)?;
    for (i, (image, title)) in images.iter().zip(titles).enumerate() {
        let x = 20 + (i as u32 % 3)*374;
        let y = 56 + (i as u32 / 3)*418;
        let preview = imageops::resize(image,360,360,imageops::FilterType::Triangle);
        imageops::overlay(&mut sheet,&preview,x.into(),y.into());
        label(&mut sheet,&format!("{} F", i*10),x,y+382,56,17,true)?;
        label(&mut sheet,title,x+58,y+382,300,18,false)?;
    }
    write_png(path,&sheet)
}
