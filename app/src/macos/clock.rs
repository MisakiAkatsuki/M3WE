//! Keep edits and transport control interruptible during playback.
use super::Mail;
use std::{sync::mpsc::{self, Receiver, RecvTimeoutError}, time::Instant};

pub(super) type Inbox = mpsc::Sender<Mail>;

pub(super) fn channel() -> (Inbox, Receiver<Mail>) { mpsc::channel() }

pub(super) struct Clock;
impl Clock {
    pub(super) fn new() -> Self { Self }

    pub(super) fn receive(&self, _: &Inbox, rx: &Receiver<Mail>, deadline: Instant)
        -> Result<Mail, RecvTimeoutError>
    {
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    }
}
