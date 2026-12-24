//! The UI waits for a complete pose and draw. A single worker preempted
//! at either barrier can delay the entire image under CPU contention.
use std::{
    cell::{Cell, RefCell},
    marker::PhantomData,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetThreadPriority, SetThreadPriority,
    THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_NORMAL,
};

static USERS: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    static DEPTH: Cell<usize> = const { Cell::new(0) };
    static WORKER: RefCell<Option<Hint>> = const { RefCell::new(None) };
}

// A hint can only be dropped on the thread where it was obtained.
pub(crate) struct Hint(PhantomData<Rc<()>>);

impl Hint {
    fn acquire() -> Option<Self> {
        DEPTH.with(|depth| {
            if depth.get() == 0 {
                // SAFETY: the pseudo-handle is used only by the calling
                // thread. Respect any priority already assigned by the host.
                unsafe {
                    let thread = GetCurrentThread();
                    if GetThreadPriority(thread) != THREAD_PRIORITY_NORMAL.0 {
                        return None;
                    }
                    SetThreadPriority(thread, THREAD_PRIORITY_ABOVE_NORMAL).ok()?;
                }
            }
            depth.set(depth.get() + 1);
            Some(Self(PhantomData))
        })
    }

    pub(crate) fn for_draw() -> Option<Self> {
        if USERS.load(Ordering::Acquire) == 0 { return None; }
        Self::acquire()
    }
}

impl Drop for Hint {
    fn drop(&mut self) {
        DEPTH.with(|depth| {
            depth.set(depth.get() - 1);
            if depth.get() == 0 {
                // SAFETY: undo only our own successful change, without
                // replacing a different setting applied in the meantime.
                unsafe {
                    let thread = GetCurrentThread();
                    if GetThreadPriority(thread) == THREAD_PRIORITY_ABOVE_NORMAL.0 {
                        let _ = SetThreadPriority(thread, THREAD_PRIORITY_NORMAL);
                    }
                }
            }
        });
    }
}

fn sync_worker() {
    // Resolve rapid stop/restart requests using the latest state at
    // execution time. No synchronous broadcast on Play or Stop.
    WORKER.with_borrow_mut(|slot| {
        if USERS.load(Ordering::Acquire) == 0 {
            *slot = None;
        } else if slot.is_none() {
            *slot = Hint::acquire();
        }
    });
}

pub(crate) struct Playback {
    pool: &'static rayon::ThreadPool,
    _editor: Option<Hint>,
}

impl Playback {
    pub(crate) fn start() -> Option<Self> {
        let pool = crate::scene::frame_pool()?;
        // Leave room for the rest of the system including audio and input.
        if std::thread::available_parallelism().ok()?.get() < 2 * (pool.current_num_threads() + 2) {
            return None;
        }
        if USERS.fetch_add(1, Ordering::AcqRel) == 0 {
            pool.spawn_broadcast(|_| sync_worker());
        }
        Some(Self { pool, _editor: Hint::acquire() })
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        if USERS.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.pool.spawn_broadcast(|_| sync_worker());
        }
    }
}
