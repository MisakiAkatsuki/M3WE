//! Explorer file associations only. The normal command line, export workers,
//! and requests for a new window never try to reuse a process.
use super::{Mail, clock::Inbox};
use std::{
    cell::RefCell,
    ffi::OsString,
    hash::{DefaultHasher, Hash, Hasher},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, LRESULT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM},
        System::{DataExchange::COPYDATASTRUCT, Threading::*},
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, PCWSTR, PWSTR, w},
};

const MARKER: PCWSTR = w!("studio.m3we.editor.open.v1");
const OPEN: usize = 0x4D335701;
thread_local! {
    // The main thread owns the startup mutex until the receiver is installed.
    static START:RefCell<Option<OwnedHandle>>=const {RefCell::new(None)};
}

fn lock_startup(exe: &Path) {
    let mut key = DefaultHasher::new();
    exe.hash(&mut key);
    let id: Vec<_> = format!("Local\\M3WE.open.{:x}\0", key.finish())
        .encode_utf16()
        .collect();
    // SAFETY: id is terminated, the returned handle has one owner.
    unsafe {
        if let Ok(handle) = CreateMutexW(None, false, PCWSTR(id.as_ptr())) {
            let lock = OwnedHandle::from_raw_handle(handle.0);
            if matches!(
                WaitForSingleObject(handle, 5000),
                WAIT_OBJECT_0 | WAIT_ABANDONED
            ) {
                START.set(Some(lock));
            }
        }
    }
}

fn unlock_startup() {
    if let Some(lock) = START.take() {
        // SAFETY: only the thread that acquired the mutex can access START.
        let _ = unsafe { ReleaseMutex(HANDLE(lock.as_raw_handle())) };
    }
}

fn matching_process(hwnd: HWND, exe: &Path) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: only query a top-level peer, no process memory or handles are shared.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return None;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let _process = OwnedHandle::from_raw_handle(h.0);
        let mut buf = vec![0u16; 32768];
        let mut n = buf.len() as u32;
        QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).ok()?;
        let other = OsString::from_wide(&buf[..n as usize]);
        exe.as_os_str().eq_ignore_ascii_case(&other).then_some(pid)
    }
}

fn project_path(value: &str) -> Option<PathBuf> {
    let path = Path::new(value);
    if !path.is_absolute() || value.contains('\0') || crate::project::extension(path) != "m3we" {
        return None;
    }
    crate::project::local(path, false)
        .ok()
        .filter(|p| p.is_file())
}

pub(crate) fn forward(value: &str) -> bool {
    let Some(path) = project_path(value) else {
        return false;
    };
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    lock_startup(&exe);
    let Some(name) = path.to_str().filter(|s| s.len() <= 131072) else {
        return false;
    };
    let mut hosts = Vec::<HWND>::new();
    unsafe extern "system" fn collect(hwnd: HWND, ptr: LPARAM) -> BOOL {
        // SAFETY: EnumWindows is synchronous, ptr points to hosts.
        unsafe {
            if GetPropW(hwnd, MARKER).0 as usize == OPEN {
                (*(ptr.0 as *mut Vec<HWND>)).push(hwnd);
            }
        }
        true.into()
    }
    // SAFETY: WM_COPYDATA copies this bounded UTF-8 buffer during the synchronous
    // send. The message-only sender lets the receiver check our executable.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM((&raw mut hosts) as isize));
        for hwnd in hosts {
            let Some(pid) = matching_process(hwnd, &exe) else {
                continue;
            };
            let Ok(sender) = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                PCWSTR::null(),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            ) else {
                break;
            };
            let _ = AllowSetForegroundWindow(pid);
            let packet = COPYDATASTRUCT {
                dwData: OPEN,
                cbData: name.len() as u32,
                lpData: name.as_ptr().cast_mut().cast(),
            };
            let mut accepted = 0;
            let sent = SendMessageTimeoutW(
                hwnd,
                WM_COPYDATA,
                WPARAM(sender.0 as usize),
                LPARAM((&raw const packet) as isize),
                SMTO_BLOCK | SMTO_ABORTIFHUNG,
                1800,
                Some(&mut accepted),
            );
            let _ = DestroyWindow(sender);
            if sent.0 != 0 && accepted == OPEN {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                unlock_startup();
                return true;
            }
        }
    }
    // A fresh instance is still allowed when another session is unavailable.
    false
}

struct Receiver {
    exe: PathBuf,
    tx: Inbox,
}
unsafe extern "system" fn receive(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: user32 marshals WM_COPYDATA for this callback. Never retain the
    // pointer, invoke a command, or interpret the payload as launch arguments.
    unsafe {
        if msg == WM_COPYDATA && l.0 != 0 {
            let packet = &*(l.0 as *const COPYDATASTRUCT);
            if packet.dwData == OPEN {
                let receiver = &*(data as *const Receiver);
                if packet.lpData.is_null()
                    || !(1..=131072).contains(&packet.cbData)
                    || matching_process(HWND(w.0 as _), &receiver.exe).is_none()
                {
                    return LRESULT(0);
                }
                let bytes =
                    std::slice::from_raw_parts(packet.lpData.cast::<u8>(), packet.cbData as usize);
                if let Ok(name) = std::str::from_utf8(bytes)
                    && let Some(path) = project_path(name)
                    && receiver
                        .tx
                        .send(Mail::Files {
                            paths: vec![path],
                            drop_window: None,
                        })
                        .is_ok()
                {
                    return LRESULT(OPEN as isize);
                }
                return LRESULT(0);
            }
        }
        if msg == WM_NCDESTROY {
            let _ = RemovePropW(hwnd, MARKER);
            let _ = RemoveWindowSubclass(hwnd, Some(receive), id);
            drop(Box::from_raw(data as *mut Receiver));
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

pub(super) fn attach(window: &tauri::WebviewWindow, tx: Inbox) {
    if let (Ok(native), Ok(exe)) = (window.hwnd(), std::env::current_exe()) {
        let hwnd = HWND(native.0);
        let state = Box::into_raw(Box::new(Receiver { exe, tx }));
        // SAFETY: Tauri setup runs on the window thread. The subclass owns
        // state until WM_NCDESTROY, or we reclaim it here if installation fails.
        unsafe {
            if SetWindowSubclass(hwnd, Some(receive), OPEN, state as usize).as_bool() {
                let _ = SetPropW(hwnd, MARKER, Some(HANDLE(OPEN as _)));
            } else {
                drop(Box::from_raw(state));
            }
        }
    }
    unlock_startup();
}

#[cfg(test)]
#[test]
fn shell_rejects_flags_other_formats_and_relative_files() {
    for invalid in [
        "--ae-worker",
        "test.m3we",
        "..\\a.m3we",
        "C:\\test.pmm",
        "C:\\foo.m3we\0.m3we",
    ] {
        assert!(project_path(invalid).is_none());
    }
}
