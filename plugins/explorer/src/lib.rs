//! Windows Explorer extensions for the embedded project preview.
//! Both handlers run in their shell host and use only its input stream.
#![cfg(windows)]

mod preview;
mod thumbnail;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::io::{self, Read};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl, IStream};
use windows::Win32::UI::Shell::{
    IThumbnailProvider, IThumbnailProvider_Impl,
    PropertiesSystem::{IInitializeWithStream, IInitializeWithStream_Impl},
    WTS_ALPHATYPE, WTSAT_ARGB,
};
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, Ref, Result, implement};

const THUMBNAIL: GUID = GUID::from_u128(0xea1d4cfd_9659_4e2a_82d7_2c8838166013);
const PREVIEW: GUID = GUID::from_u128(0x3e535a86_4fa1_473f_84c5_dc8ce3e63477);
static OBJECTS: AtomicUsize = AtomicUsize::new(0);
static LOCKS: AtomicUsize = AtomicUsize::new(0);

struct Lifetime;
impl Lifetime {
    fn new() -> Self {
        OBJECTS.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for Lifetime {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::Release);
    }
}
#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Ordering::Acquire) == 0 && LOCKS.load(Ordering::Acquire) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    clsid: *const GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { *out = ptr::null_mut() };
    if clsid.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let id = unsafe { *clsid };
    if id != THUMBNAIL && id != PREVIEW {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory {
        preview: id == PREVIEW,
        _alive: Lifetime::new(),
    }
    .into();
    unsafe { factory.query(iid, out) }
}

#[implement(IClassFactory)]
struct Factory {
    preview: bool,
    _alive: Lifetime,
}
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *out = ptr::null_mut() };
        if iid.is_null() {
            return Err(E_POINTER.into());
        }
        if outer.as_ref().is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let object: IInitializeWithStream = if self.preview {
            preview::Handler::new().into()
        } else {
            Thumbnail {
                input: Input::new(),
            }
            .into()
        };
        unsafe { object.query(iid, out).ok() }
    }
    fn LockServer(&self, lock: BOOL) -> Result<()> {
        if lock.as_bool() {
            LOCKS.fetch_add(1, Ordering::Relaxed);
        } else {
            LOCKS
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
                .map_err(|_| E_UNEXPECTED)?;
        }
        Ok(())
    }
}

struct Reader(IStream);
impl Read for Reader {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let n = dst.len().min(u32::MAX as usize) as u32;
        let mut count = 0;
        let status = unsafe { self.0.Read(dst.as_mut_ptr().cast(), n, Some(&mut count)) };
        if status.is_err() || count > n {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(count as usize)
    }
}

struct Input {
    stream: RefCell<Option<IStream>>,
    initialized: Cell<bool>,
    _alive: Lifetime,
}
impl Input {
    fn new() -> Self {
        Self {
            stream: RefCell::new(None),
            initialized: Cell::new(false),
            _alive: Lifetime::new(),
        }
    }
    fn initialize(&self, source: Ref<IStream>) -> Result<()> {
        let stream = source.ok()?;
        if self.initialized.replace(true) {
            return Err(ERROR_ALREADY_INITIALIZED.to_hresult().into());
        }
        self.stream.replace(Some(stream.clone()));
        Ok(())
    }
    fn decode(&self) -> Result<Option<thumbnail::Image>> {
        let stream = self.stream.take().ok_or(CO_E_NOTINITIALIZED)?;
        Ok(thumbnail::read(Reader(stream)))
    }
    fn clear(&self) {
        self.stream.take();
        self.initialized.set(false);
    }
}

fn info(w: u32, h: u32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[implement(IInitializeWithStream, IThumbnailProvider)]
struct Thumbnail {
    input: Input,
}
impl IInitializeWithStream_Impl for Thumbnail_Impl {
    fn Initialize(&self, stream: Ref<IStream>, _: u32) -> Result<()> {
        self.input.initialize(stream)
    }
}
impl IThumbnailProvider_Impl for Thumbnail_Impl {
    fn GetThumbnail(&self, cx: u32, out: *mut HBITMAP, alpha: *mut WTS_ALPHATYPE) -> Result<()> {
        if out.is_null() || alpha.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *out = HBITMAP::default();
            *alpha = WTS_ALPHATYPE::default();
        }
        if cx == 0 {
            return Err(E_INVALIDARG.into());
        }
        let image = self.input.decode()?.ok_or(E_FAIL)?;
        let longest = image.width.max(image.height);
        let size = cx.min(longest);
        let scale = |v: u32| ((v * size + longest / 2) / longest).max(1);
        let (w, h) = (scale(image.width), scale(image.height));
        let mut data = ptr::null_mut();
        let bitmap =
            unsafe { CreateDIBSection(None, &info(w, h), DIB_RGB_COLORS, &mut data, None, 0)? };
        if data.is_null() {
            unsafe {
                let _ = DeleteObject(bitmap.into());
            }
            return Err(E_OUTOFMEMORY.into());
        }
        // Average premultiplied pixels so fine lines survive small icon sizes.
        let dst =
            unsafe { std::slice::from_raw_parts_mut(data.cast::<u8>(), (w * h * 4) as usize) };
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0u32; 4];
                let mut count = 0;
                for sy in y * image.height / h..(y + 1) * image.height / h {
                    for sx in x * image.width / w..(x + 1) * image.width / w {
                        let index = ((sy * image.width + sx) * 4) as usize;
                        for c in 0..4 {
                            sum[c] += u32::from(image.bgra[index + c]);
                        }
                        count += 1;
                    }
                }
                let offset = ((y * w + x) * 4) as usize;
                for c in 0..4 {
                    dst[offset + c] = ((sum[c] + count / 2) / count) as u8;
                }
            }
        }
        unsafe {
            *out = bitmap;
            *alpha = WTSAT_ARGB;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        System::Ole::IOleWindow,
        UI::{
            Shell::{IPreviewHandler, SHCreateMemStream},
            WindowsAndMessaging::*,
        },
    };
    use windows::core::w;

    fn start(class: GUID, bytes: &[u8]) -> Result<IInitializeWithStream> {
        unsafe {
            let mut object = ptr::null_mut();
            DllGetClassObject(&class, &IClassFactory::IID, &mut object).ok()?;
            let factory = IClassFactory::from_raw(object);
            let init: IInitializeWithStream = factory.CreateInstance(None)?;
            let stream = SHCreateMemStream(Some(bytes)).ok_or(E_FAIL)?;
            init.Initialize(&stream, 0)?;
            assert!(init.Initialize(&stream, 0).is_err());
            Ok(init)
        }
    }
    #[test]
    fn shell_stream_thumbnail_and_preview() -> Result<()> {
        let sample = thumbnail::tests::file(640, 360);
        unsafe {
            let thumb: IThumbnailProvider = start(THUMBNAIL, &sample)?.cast()?;
            let mut image = HBITMAP::default();
            let mut alpha = WTS_ALPHATYPE::default();
            thumb.GetThumbnail(96, &mut image, &mut alpha)?;
            assert_eq!(alpha, WTSAT_ARGB);
            let mut bits = BITMAP::default();
            assert_ne!(
                GetObjectW(
                    image.into(),
                    size_of::<BITMAP>() as i32,
                    Some(ptr::from_mut(&mut bits).cast())
                ),
                0
            );
            assert_eq!(
                (bits.bmWidth, bits.bmHeight, bits.bmBitsPixel),
                (96, 54, 32)
            );
            assert_eq!(
                std::slice::from_raw_parts(bits.bmBits.cast::<u8>(), 4),
                &[126, 40, 20, 128]
            );
            DeleteObject(image.into()).ok()?;
            let missing: IThumbnailProvider = start(THUMBNAIL, b"no preview")?.cast()?;
            assert!(
                missing.GetThumbnail(64, &mut image, &mut alpha).is_err() && image.is_invalid()
            );
            let parent = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                640,
                480,
                None,
                None,
                None,
                None,
            )?;
            let preview: IPreviewHandler = start(PREVIEW, &sample)?.cast()?;
            let pane: IOleWindow = preview.cast()?;
            let mut area = RECT {
                left: 10,
                top: 10,
                right: 490,
                bottom: 280,
            };
            preview.SetWindow(parent, &area)?;
            preview.DoPreview()?;
            let child = pane.GetWindow()?;
            assert_eq!(GetParent(child)?, parent);
            let mut client = RECT::default();
            GetClientRect(child, &mut client)?;
            assert_eq!((client.right, client.bottom), (480, 270));
            area.right = 160;
            preview.SetRect(&area)?;
            GetClientRect(child, &mut client)?;
            assert_eq!((client.right, client.bottom), (150, 270));
            preview.Unload()?;
            assert!(!IsWindow(Some(child)).as_bool());
            let init: IInitializeWithStream = preview.cast()?;
            init.Initialize(&SHCreateMemStream(Some(b"no preview")).ok_or(E_FAIL)?, 0)?;
            preview.DoPreview()?;
            DestroyWindow(parent)?;
            assert!(pane.GetWindow().is_err());
            preview.Unload()?;
            assert_eq!(DllCanUnloadNow(), S_FALSE);
        }
        assert_eq!(DllCanUnloadNow(), S_OK);
        Ok(())
    }
}
