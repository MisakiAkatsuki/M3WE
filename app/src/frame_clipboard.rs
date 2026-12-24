use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, HANDLE, HGLOBAL, SetLastError},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
                RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_DIB,
        },
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE},
    },
    core::{Error, Owned, w},
};

// CF_DIB starts at BITMAPINFOHEADER, without the BMP file header.
const HEADER: usize = 40;

fn dib_size(pixels: &RgbaImage) -> Result<usize> {
    let (w, h) = pixels.dimensions();
    ensure!(
        w > 0 && h > 0 && w <= i32::MAX as u32 && h <= i32::MAX as u32,
        "コピーする画像のサイズが不正です"
    );
    let stride = (u64::from(w) * 3 + 3) & !3;
    let len = u32::try_from(stride * u64::from(h)).context("コピーする画像が大きすぎます")?;
    Ok(usize::try_from(u64::from(len) + HEADER as u64)?)
}

// The preview already includes the background. Use opaque, bottom-up BGR
// with DWORD-aligned rows so readers need no alpha or colour masks.
fn fill_dib(pixels: &RgbaImage, zeroed: &mut [u8]) {
    let (header, data) = zeroed.split_at_mut(HEADER);
    header[..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
    header[4..8].copy_from_slice(&pixels.width().to_le_bytes());
    header[8..12].copy_from_slice(&pixels.height().to_le_bytes());
    header[12..14].copy_from_slice(&1u16.to_le_bytes());
    header[14..16].copy_from_slice(&24u16.to_le_bytes());
    header[20..24].copy_from_slice(&(data.len() as u32).to_le_bytes());
    let stride = data.len() / pixels.height() as usize;
    for (row, src) in data.chunks_exact_mut(stride).rev().zip(pixels.rows()) {
        for (bgr, pixel) in row.chunks_exact_mut(3).zip(src) {
            let [r, g, b, _] = pixel.0;
            bgr.copy_from_slice(&[b, g, r]);
        }
    }
}

fn block(size: usize, fill: impl FnOnce(&mut [u8])) -> Result<Owned<HGLOBAL>> {
    ensure!(
        size > 0 && size <= isize::MAX as usize,
        "画像のサイズが不正です"
    );
    // Allocate and fill the final clipboard storage before replacing any data.
    unsafe {
        let memory = Owned::new(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size)?);
        let ptr = GlobalLock(*memory);
        if ptr.is_null() {
            return Err(Error::from_thread()).context("画像用のメモリをロックできません");
        }
        fill(std::slice::from_raw_parts_mut(ptr.cast::<u8>(), size));
        // Unlocking the last lock returns FALSE with ERROR_SUCCESS.
        SetLastError(ERROR_SUCCESS);
        match GlobalUnlock(*memory) {
            Err(e) if e.code().0 == 0 => Ok(memory),
            Err(e) => Err(e).context("画像用のメモリのロックを解除できません"),
            Ok(()) => anyhow::bail!("画像用のメモリがロックされたままです"),
        }
    }
}

fn publish(format: u32, block: Owned<HGLOBAL>) -> Result<()> {
    unsafe { SetClipboardData(format, Some(HANDLE(block.0)))? };
    // Only a successful SetClipboardData transfers ownership to Windows.
    std::mem::forget(block);
    Ok(())
}

pub(crate) fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub(crate) fn write(pixels: &RgbaImage, png: &[u8], expected: u32) -> Result<()> {
    ensure!(expected != 0, "クリップボードの更新番号を取得できません");
    let format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    if format == 0 {
        return Err(Error::from_thread()).context("クリップボードに PNG 形式を登録できません");
    }
    let png = block(png.len(), |dst| dst.copy_from_slice(png))?;
    let dib = block(dib_size(pixels)?, |dst| fill_dib(pixels, dst))?;

    // The worker owns this message-only window for the whole transfer. A null
    // owner would leave the clipboard without an owner after EmptyClipboard.
    let owner = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!(""),
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .context("クリップボードの所有ウィンドウを作成できません")?;
    let result = match unsafe { OpenClipboard(Some(owner)) } {
        Err(e) => Err(e).context("クリップボードを開けません"),
        Ok(()) => {
            let copy = (|| -> Result<()> {
                ensure!(
                    sequence() == expected,
                    "処理中にクリップボードが更新されたため、画像のコピーを中止しました"
                );
                unsafe { EmptyClipboard() }.context("クリップボードを空にできません")?;
                publish(format, png).context("PNG 画像をコピーできません")?;
                publish(u32::from(CF_DIB.0), dib).context("DIB 画像をコピーできません")
            })();
            let close = unsafe { CloseClipboard() }.context("クリップボードを閉じられません");
            copy.and(close)
        }
    };
    let destroy = unsafe { DestroyWindow(owner) }.context("コピー用ウィンドウを閉じられません");
    result.and(destroy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_dib_is_bottom_up_bgr_with_padded_rows() -> Result<()> {
        let pixels = RgbaImage::from_raw(
            2,
            2,
            vec![1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255],
        )
        .unwrap();
        let mut bytes = vec![0; dib_size(&pixels)?];
        fill_dib(&pixels, &mut bytes);
        // Exercise the exact movable-memory allocation and final unlock without
        // opening the system clipboard or changing its contents.
        let _block = block(bytes.len(), |dst| fill_dib(&pixels, dst))?;
        assert_eq!(
            &bytes[..16],
            &[40, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 1, 0, 24, 0]
        );
        assert_eq!(&bytes[16..24], &[0, 0, 0, 0, 16, 0, 0, 0]);
        assert_eq!(
            &bytes[40..],
            &[9, 8, 7, 12, 11, 10, 0, 0, 3, 2, 1, 6, 5, 4, 0, 0]
        );
        Ok(())
    }
}
