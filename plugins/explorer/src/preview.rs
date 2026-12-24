use super::{Input, Lifetime, info, thumbnail::Image};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    rc::Rc,
};
use windows::Win32::{
    Foundation::*,
    Globalization::GetUserDefaultUILanguage,
    Graphics::Gdi::*,
    System::{
        Com::IStream,
        Ole::{IObjectWithSite, IObjectWithSite_Impl, IOleWindow, IOleWindow_Impl},
    },
    UI::{
        Input::KeyboardAndMouse::{GetFocus, SetFocus},
        Shell::{
            DefSubclassProc, IPreviewHandler, IPreviewHandler_Impl, IPreviewHandlerFrame,
            IPreviewHandlerVisuals, IPreviewHandlerVisuals_Impl,
            PropertiesSystem::{IInitializeWithStream, IInitializeWithStream_Impl},
            RemoveWindowSubclass, SetWindowSubclass,
        },
        WindowsAndMessaging::*,
    },
};
use windows::core::{BOOL, GUID, IUnknown, Interface, Ref, Result, implement, w};

// The child owns a reference until WM_NCDESTROY, even when Explorer
// removes the preview pane before calling Unload.
struct Pane {
    window: Cell<HWND>,
    image: RefCell<Option<Image>>,
    bg: Cell<COLORREF>,
    fg: Cell<COLORREF>,
    _alive: Lifetime,
}
impl Pane {
    fn refresh(&self) {
        let hwnd = self.window.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }
    fn destroy(&self) {
        let hwnd = self.window.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
    unsafe fn paint(&self, hwnd: HWND) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            if !hdc.is_invalid()
                && GetClientRect(hwnd, &mut r).is_ok()
                && r.right > 0
                && r.bottom > 0
            {
                let bg = self.bg.get();
                let brush = CreateSolidBrush(bg);
                FillRect(hdc, &r, brush);
                let _ = DeleteObject(brush.into());
                if let Some(img) = self
                    .image
                    .try_borrow()
                    .ok()
                    .as_deref()
                    .and_then(Option::as_ref)
                {
                    let w = img.width as i32;
                    let h = img.height as i32;
                    let scale =
                        (f64::from(r.right) / f64::from(w)).min(f64::from(r.bottom) / f64::from(h));
                    let dw = ((scale * f64::from(w)).round() as i32).clamp(1, r.right);
                    let dh = ((scale * f64::from(h)).round() as i32).clamp(1, r.bottom);
                    let mut pixels = img.bgra.clone();
                    let [red, green, blue, _] = bg.0.to_le_bytes();
                    for p in pixels.chunks_exact_mut(4) {
                        if p[3] == 255 {
                            continue;
                        }
                        let t = 255 - u16::from(p[3]);
                        for (c, ch) in [blue, green, red].into_iter().enumerate() {
                            p[c] = p[c].saturating_add(((u16::from(ch) * t + 127) / 255) as u8);
                        }
                    }
                    SetStretchBltMode(hdc, HALFTONE);
                    StretchDIBits(
                        hdc,
                        (r.right - dw) / 2,
                        (r.bottom - dh) / 2,
                        dw,
                        dh,
                        0,
                        0,
                        w,
                        h,
                        Some(pixels.as_ptr().cast()),
                        &info(img.width, img.height),
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                } else {
                    let label = if GetUserDefaultUILanguage() & 1023 == 17 {
                        "プレビュー画像がありません"
                    } else {
                        "No preview available"
                    };
                    let mut text: Vec<_> = label.encode_utf16().collect();
                    SetBkMode(hdc, TRANSPARENT);
                    SetTextColor(hdc, self.fg.get());
                    DrawTextW(
                        hdc,
                        &mut text,
                        &mut r,
                        DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }
            }
            let _ = EndPaint(hwnd, &ps);
        }
    }
}
unsafe extern "system" fn subclass(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let pane = data as *const Pane;
    unsafe {
        match message {
            WM_PAINT => {
                Rc::increment_strong_count(pane);
                let handle = Rc::from_raw(pane);
                handle.paint(hwnd);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_NCDESTROY => {
                let pane = Rc::from_raw(pane);
                pane.window.set(HWND::default());
                let _ = RemoveWindowSubclass(hwnd, Some(subclass), id);
                DefSubclassProc(hwnd, message, w, l)
            }
            _ => DefSubclassProc(hwnd, message, w, l),
        }
    }
}

#[implement(
    IInitializeWithStream,
    IPreviewHandler,
    IPreviewHandlerVisuals,
    IObjectWithSite,
    IOleWindow
)]
pub(super) struct Handler {
    site: RefCell<Option<IUnknown>>,
    parent: Cell<HWND>,
    bounds: Cell<RECT>,
    pane: Rc<Pane>,
    input: Input,
}
impl Handler {
    pub(super) fn new() -> Self {
        Self {
            site: RefCell::new(None),
            parent: Cell::default(),
            bounds: Cell::default(),
            pane: Rc::new(Pane {
                window: Cell::default(),
                image: RefCell::new(None),
                bg: Cell::new(COLORREF(unsafe { GetSysColor(COLOR_WINDOW) })),
                fg: Cell::new(COLORREF(unsafe { GetSysColor(COLOR_WINDOWTEXT) })),
                _alive: Lifetime::new(),
            }),
            input: Input::new(),
        }
    }
}
impl Drop for Handler {
    fn drop(&mut self) {
        self.pane.destroy();
    }
}
impl IInitializeWithStream_Impl for Handler_Impl {
    fn Initialize(&self, stream: Ref<IStream>, _: u32) -> Result<()> {
        self.input.initialize(stream)
    }
}
impl IPreviewHandler_Impl for Handler_Impl {
    fn SetWindow(&self, hwnd: HWND, r: *const RECT) -> Result<()> {
        if r.is_null() {
            return Err(E_POINTER.into());
        }
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return Err(E_INVALIDARG.into());
        }
        let child = self.pane.window.get();
        if !child.is_invalid() && self.parent.get() != hwnd {
            unsafe {
                SetParent(child, Some(hwnd))?;
            }
        }
        self.parent.set(hwnd);
        self.SetRect(r)
    }
    fn SetRect(&self, r: *const RECT) -> Result<()> {
        let r = *unsafe { r.as_ref() }.ok_or(E_POINTER)?;
        self.bounds.set(r);
        let child = self.pane.window.get();
        if !child.is_invalid() {
            unsafe {
                MoveWindow(
                    child,
                    r.left,
                    r.top,
                    r.right.saturating_sub(r.left).max(0),
                    r.bottom.saturating_sub(r.top).max(0),
                    true,
                )?;
            }
            self.pane.refresh();
        }
        Ok(())
    }
    fn DoPreview(&self) -> Result<()> {
        let parent = self.parent.get();
        if parent.is_invalid() || !self.pane.window.get().is_invalid() {
            return Err(E_UNEXPECTED.into());
        }
        self.pane.image.replace(self.input.decode()?);
        unsafe {
            let child = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                Some(parent),
                None,
                None,
                None,
            )?;
            let data = Rc::into_raw(self.pane.clone());
            if !SetWindowSubclass(child, Some(subclass), 1, data as usize).as_bool() {
                drop(Rc::from_raw(data));
                let _ = DestroyWindow(child);
                return Err(E_FAIL.into());
            }
            self.pane.window.set(child);
            self.SetRect(&self.bounds.get())
        }
    }
    fn Unload(&self) -> Result<()> {
        self.pane.destroy();
        self.pane.image.take();
        self.input.clear();
        Ok(())
    }
    fn SetFocus(&self) -> Result<()> {
        let hwnd = self.GetWindow()?;
        unsafe {
            let _ = SetFocus(Some(hwnd));
            if GetFocus() != hwnd {
                return Err(E_FAIL.into());
            }
        }
        Ok(())
    }
    fn QueryFocus(&self) -> Result<HWND> {
        Ok(unsafe { GetFocus() })
    }
    fn TranslateAccelerator(&self, msg: *const MSG) -> Result<()> {
        if msg.is_null() {
            return Err(E_POINTER.into());
        }
        let site = self.site.borrow().clone();
        let frame = site.and_then(|s| s.cast::<IPreviewHandlerFrame>().ok());
        if let Some(frame) = frame {
            let result =
                unsafe { (Interface::vtable(&frame).TranslateAccelerator)(frame.as_raw(), msg) };
            if result == S_OK {
                return Ok(());
            }
            return Err(result.into());
        }
        Err(S_FALSE.into())
    }
}
impl IOleWindow_Impl for Handler_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        let hwnd = self.pane.window.get();
        if hwnd.is_invalid() {
            return Err(E_FAIL.into());
        }
        Ok(hwnd)
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}
impl IObjectWithSite_Impl for Handler_Impl {
    fn SetSite(&self, site: Ref<IUnknown>) -> Result<()> {
        self.site.replace(site.cloned());
        Ok(())
    }
    fn GetSite(&self, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *out = std::ptr::null_mut();
        }
        if iid.is_null() {
            return Err(E_POINTER.into());
        }
        let site = self.site.borrow().clone().ok_or(E_FAIL)?;
        unsafe { site.query(iid, out).ok() }
    }
}
impl IPreviewHandlerVisuals_Impl for Handler_Impl {
    fn SetBackgroundColor(&self, color: COLORREF) -> Result<()> {
        self.pane.bg.set(color);
        self.pane.refresh();
        Ok(())
    }
    fn SetTextColor(&self, color: COLORREF) -> Result<()> {
        self.pane.fg.set(color);
        self.pane.refresh();
        Ok(())
    }
    fn SetFont(&self, _: *const LOGFONTW) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}
