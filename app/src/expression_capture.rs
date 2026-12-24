//! Local PNG outputs for the expression diagnostic. Never read the desktop DC.
use anyhow::{Context, Result, bail, ensure};
use image::{ImageFormat, RgbaImage, imageops};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    fs::File,
    io::{Cursor, Write},
    path::Path,
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, RECT},
        Graphics::Gdi::{
            ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
            CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
            DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC,
            DeleteObject, DrawTextW, FW_NORMAL, FW_SEMIBOLD, GdiFlush, HDC, HGDIOBJ,
            OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow},
        UI::WindowsAndMessaging::{GetClientRect, GetWindowThreadProcessId, IsIconic},
    },
    core::w,
};

// Encode before opening the destination. Existing files are never replaced.
fn write_png(path: &Path, image: &RgbaImage) -> Result<()> {
    let mut data = Cursor::new(Vec::new());
    image.write_to(&mut data, ImageFormat::Png)?;
    let mut file = File::create_new(path)
        .with_context(|| format!("PNGを新規作成できません　{}", path.display()))?;
    file.write_all(data.get_ref())?;
    Ok(())
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

// Only used with owned bitmaps and fonts. Deselect before deleting, even on error.
struct Selection<'a> {
    dc: &'a MemoryDc,
    previous: HGDIOBJ,
    object: HGDIOBJ,
}

impl MemoryDc {
    fn select(&self, object: HGDIOBJ) -> Result<Selection<'_>> {
        ensure!(!object.is_invalid(), "GDIオブジェクトを作成できません");
        let previous = unsafe { SelectObject(self.0, object) };
        if previous.is_invalid() {
            unsafe {
                let _ = DeleteObject(object);
            }
            bail!("GDIオブジェクトを選択できません");
        }
        Ok(Selection {
            dc: self,
            previous,
            object,
        })
    }
}

impl Drop for Selection<'_> {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc.0, self.previous);
            let _ = DeleteObject(self.object);
        }
    }
}

/// Draw into a private, top-down BGRX bitmap. Never expose its memory past the
/// GDI object's lifetime, and finish all queued draws before reading the bytes.
fn raster(
    width: i32,
    height: i32,
    draw: impl FnOnce(&MemoryDc) -> Result<()>,
) -> Result<RgbaImage> {
    ensure!(width > 0 && height > 0, "画像のサイズが無効です");
    let bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|&n| n <= isize::MAX as usize)
        .context("画像サイズが大きすぎます")?;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let handle = unsafe { CreateCompatibleDC(None) };
    ensure!(!handle.is_invalid(), "描画用メモリDCを作成できません");
    let dc = MemoryDc(handle);
    let mut bits = std::ptr::null_mut();
    let bitmap =
        unsafe { CreateDIBSection(Some(dc.0), &info, DIB_RGB_COLORS, &mut bits, None, 0)? };
    let _bitmap = dc.select(bitmap.into())?;
    ensure!(!bits.is_null(), "画像メモリを取得できません");
    // 32 bpp requires no padding between scanlines. Initialize the whole buffer,
    // including the reserved byte which GDI does not guarantee to write.
    let pixels = bits.cast::<u8>();
    unsafe {
        for pixel in std::slice::from_raw_parts_mut(pixels, bytes).chunks_exact_mut(4) {
            pixel.copy_from_slice(&[38, 32, 27, 255]);
        }
    }
    draw(&dc)?;
    ensure!(unsafe { GdiFlush() }.as_bool(), "画像の描画に失敗しました");
    let mut rgba = unsafe { std::slice::from_raw_parts(pixels, bytes) }.to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    RgbaImage::from_raw(width as u32, height as u32, rgba).context("画像を作成できません")
}

pub(crate) fn save_editor(w: &impl HasWindowHandle, path: &Path) -> Result<()> {
    let Ok(RawWindowHandle::Win32(raw)) = HasWindowHandle::window_handle(w).map(|h| h.as_raw())
    else {
        bail!("編集画面のウィンドウを取得できません");
    };
    let hwnd = HWND(raw.hwnd.get() as *mut _);
    let mut owner = 0;
    let mut rect = RECT::default();
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        ensure!(
            owner == std::process::id(),
            "M3WEの編集画面のみ撮影できます"
        );
        ensure!(
            !IsIconic(hwnd).as_bool(),
            "最小化中の編集画面は撮影できません"
        );
        GetClientRect(hwnd, &mut rect)?;
    }
    let image = raster(rect.right - rect.left, rect.bottom - rect.top, |dc| {
        // PW_CLIENTONLY | PW_RENDERFULLCONTENT. windows 0.62 exposes only the former.
        let flags = PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | 2);
        ensure!(
            unsafe { PrintWindow(hwnd, dc.0, flags) }.as_bool(),
            "編集画面を撮影できません"
        );
        Ok(())
    })?;
    // A compositor can report success while returning an empty solid surface.
    let pixels = image.as_raw();
    ensure!(
        pixels.chunks_exact(4).any(|pixel| pixel != &pixels[..4]),
        "編集画面の撮影結果が単色です。画面の描画が完了してから再試行してください。"
    );
    write_png(path, &image)
}

fn label(dc: &MemoryDc, text: &str, area: [i32; 4], size: i32, accent: bool) -> Result<()> {
    let [left, top, right, bottom] = area;
    let mut rect = RECT {
        left,
        top,
        right,
        bottom,
    };
    let mut text: Vec<_> = text
        .chars()
        .take(512)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .encode_utf16()
        .collect();
    if text.is_empty() {
        return Ok(());
    }
    let weight = if accent || size > 18 {
        FW_SEMIBOLD
    } else {
        FW_NORMAL
    };
    let font = unsafe {
        CreateFontW(
            -size,
            0,
            0,
            0,
            weight.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            DEFAULT_PITCH.0 as u32,
            w!("Yu Gothic UI"),
        )
    };
    let _font = dc.select(font.into())?;
    let color = if accent {
        COLORREF(0x72bcff)
    } else {
        COLORREF(0xf8f4f0)
    };
    unsafe {
        SetTextColor(dc.0, color);
        let mode = DT_SINGLELINE | DT_NOPREFIX | DT_VCENTER | DT_END_ELLIPSIS;
        ensure!(
            DrawTextW(dc.0, &mut text, &mut rect, mode) > 0,
            "比較画像に文字を描画できません"
        );
    }
    Ok(())
}

pub(crate) fn comparison(
    images: &[RgbaImage],
    titles: &[String; 6],
    model: &str,
    path: &Path,
) -> Result<()> {
    ensure!(
        images.len() == titles.len(),
        "比較画像には6枚の表情が必要です"
    );
    ensure!(
        images.iter().all(|image| {
            let (width, height) = image.dimensions();
            width != 0 && width == height
        }),
        "比較用の各表情は正方形の画像を指定してください"
    );
    const SIDE: i32 = 360;
    const CAPTION: i32 = 44;
    const TOP: i32 = 56;
    const GAP: i32 = 14;
    const PAD: i32 = 20;
    const WIDTH: i32 = 2 * PAD + 3 * SIDE + 2 * GAP;
    const HEIGHT: i32 = TOP + 2 * (SIDE + CAPTION) + GAP + 6;
    let tile = |i: usize| {
        let x = PAD + (i % 3) as i32 * (SIDE + GAP);
        let y = TOP + (i / 3) as i32 * (SIDE + CAPTION + GAP);
        (x, y)
    };
    let mut sheet = raster(WIDTH, HEIGHT, |dc| {
        ensure!(
            unsafe { SetBkMode(dc.0, TRANSPARENT) } != 0,
            "文字の背景を設定できません"
        );
        label(dc, "表情の比較", [PAD, 0, PAD + 136, TOP], 23, false)?;
        label(dc, model, [PAD + 144, 0, WIDTH - PAD, TOP], 19, false)?;
        for (i, caption) in titles.iter().enumerate() {
            let (x, y) = tile(i);
            let row = y + SIDE;
            label(
                dc,
                &format!("{} F", i * 10),
                [x, row, x + 53, row + CAPTION],
                17,
                true,
            )?;
            label(
                dc,
                caption,
                [x + 58, row, x + SIDE, row + CAPTION],
                18,
                false,
            )?;
        }
        Ok(())
    })?;
    for (i, image) in images.iter().enumerate() {
        let (x, y) = tile(i);
        let preview = imageops::resize(
            image,
            SIDE as u32,
            SIDE as u32,
            imageops::FilterType::Triangle,
        );
        imageops::overlay(&mut sheet, &preview, i64::from(x), i64::from(y));
    }
    write_png(path, &sheet)
}
