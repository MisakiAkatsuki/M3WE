use super::*;
use std::ffi::{CStr,CString,c_char};

unsafe extern "C" {
    fn m3we_font_families() -> *mut c_char;
    fn m3we_text_mask(text: *const c_char, font: *const c_char, bold: bool, size: f32,
        spacing: f32, leading: f32, stroke: f32, align: i32, scale: *mut f32,
        width: *mut u32, height: *mut u32, anchor: *mut f32) -> *mut u8;
}

pub(crate) fn fonts() -> Vec<String> {
    // SAFETY: the bridge returns a strdup allocation, or null on failure.
    unsafe {
        let names = m3we_font_families();
        if names.is_null() { return Vec::new() }
        let list = CStr::from_ptr(names).to_string_lossy().lines()
            .filter(|s| !s.starts_with('.') && s.encode_utf16().count() <= 31)
            .map(str::to_owned).collect();
        libc::free(names.cast());
        list
    }
}

pub(super) fn coverage(l: &Layout, mut scale: f32) -> Result<Mask> {
    let (body, family) = (CString::new(l.body.as_str())?, CString::new(l.font.as_str())?);
    let align = match l.align { Align::Left => 0, Align::Center => 1, Align::Right => 2 };
    let (mut width, mut height, mut x) = (0, 0, 0.);
    // SAFETY: Core Text writes exactly width*height bytes into its own calloc
    // allocation, bounded to 4M pixels. Copy before freeing with the same CRT.
    let pixels = unsafe {
        let ptr = m3we_text_mask(body.as_ptr(), family.as_ptr(), l.bold, l.size as f32,
            l.spacing as f32, l.leading as f32, l.stroke as f32, align,
            &mut scale, &mut width, &mut height, &mut x);
        ensure!(!ptr.is_null(), "テキスト画像を作成できません");
        let pixels = std::slice::from_raw_parts(ptr, (width * height) as usize).to_vec();
        libc::free(ptr.cast());
        pixels
    };
    Ok(Mask { pixels, width, height, scale, anchor: [x, height as f32 / 2.] })
}
