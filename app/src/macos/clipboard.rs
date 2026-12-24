use anyhow::{Result, ensure};
use image::RgbaImage;
unsafe extern "C" {
    fn m3we_clipboard_sequence() -> u32;
    fn m3we_clipboard_png(bytes: *const u8, len: usize, expected: u32) -> bool;
}

pub(crate) fn sequence() -> u32 {
    unsafe { m3we_clipboard_sequence() }
}

pub(crate) fn write(_pixels: &RgbaImage, png: &[u8], expected: u32) -> Result<()> {
    // NSData copies this slice before the synchronous call returns.
    ensure!(expected != 0 && unsafe { m3we_clipboard_png(png.as_ptr(), png.len(), expected) },
        "画像の準備中にクリップボードが変更されたか、画像をコピーできませんでした");
    Ok(())
}
