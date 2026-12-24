//! A short, cancellable sleep until the next animation sample. A timed
//! channel wait can overshoot by most of a frame on Windows. The editor
//! arms one high-resolution kernel timer while playing. Other windows and
//! the machine-wide timer resolution are left alone.
use super::Mail;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{Arc, mpsc::{self, Receiver, RecvTimeoutError, TryRecvError}},
    time::{Duration, Instant},
};
use windows::{core::PCWSTR, Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    System::Threading::{
        CreateEventW, CreateWaitableTimerExW, SetEvent, SetWaitableTimer, WaitForMultipleObjects,
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS,
    },
}};

#[derive(Clone)]
pub(super) struct Inbox {
    sender: mpsc::Sender<Mail>,
    // A single reader drains the FIFO. Multiple wakeups may be coalesced.
    wake: Option<Arc<OwnedHandle>>,
}

pub(super) fn channel() -> (Inbox, Receiver<Mail>) {
    let (sender, rx) = mpsc::channel();
    // SAFETY: both calls use unnamed handles with default security, no
    // inheritance. Ownership of each successful result transfers once.
    let wake = unsafe {
        CreateEventW(None, false, false, PCWSTR::null()).ok()
            .map(|h| Arc::new(OwnedHandle::from_raw_handle(h.0)))
    };
    (Inbox { sender, wake }, rx)
}

impl Inbox {
    pub(super) fn send(&self, mail: Mail) -> Result<(), mpsc::SendError<Mail>> {
        self.sender.send(mail)?;
        if let Some(event) = &self.wake {
            // SAFETY: our sender owns an Arc for the duration of this call.
            let _ = unsafe { SetEvent(HANDLE(event.as_raw_handle())) };
        }
        Ok(())
    }
}

pub(super) struct Clock(Option<OwnedHandle>);

impl Clock {
    pub(super) fn new() -> Self {
        // Pre-1803 systems do not have high-resolution waitable timers.
        // SAFETY: the successful anonymous handle is owned until Drop.
        Self(unsafe {
            CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0).ok().map(|h| OwnedHandle::from_raw_handle(h.0))
        })
    }

    pub(super) fn receive(&self, tx: &Inbox, rx: &Receiver<Mail>, deadline: Instant)
        -> Result<Mail, RecvTimeoutError> {
        let fallback = || rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        let (Some(timer), Some(event)) = (&self.0, &tx.wake) else {return fallback()};
        let handles = [HANDLE(event.as_raw_handle()), HANDLE(timer.as_raw_handle())];
        loop {
            // Always check the queue first, even if a previous wake was
            // consumed outside playback. A concurrent send signals the event
            // after queueing and cannot be lost between this check and wait.
            match rx.try_recv() {
                Ok(msg) => return Ok(msg),
                Err(TryRecvError::Disconnected) => return Err(RecvTimeoutError::Disconnected),
                Err(TryRecvError::Empty) => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {return Err(RecvTimeoutError::Timeout)}
            // Relative due times are negative and expressed in 100 ns units.
            let due = -(left.as_nanos().div_ceil(100).min(i64::MAX as u128) as i64);
            // Bound the fallback even on a timer/device failure.
            let bound = (left + Duration::from_millis(3)).as_millis().min(2000) as u32;
            // SAFETY: the stack arguments and both owned handles live through
            // the synchronous wait. There is no callback or periodic timer.
            let status = unsafe {
                if SetWaitableTimer(handles[1], &due, 0, None, None, false).is_err() {
                    return fallback();
                }
                WaitForMultipleObjects(&handles, false, bound)
            };
            if status == WAIT_OBJECT_0 {continue}
            if status.0 == WAIT_OBJECT_0.0 + 1 {return Err(RecvTimeoutError::Timeout)}
            return fallback();
        }
    }
}
