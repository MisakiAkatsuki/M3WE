//! File operations and independent snapshots used by the background writers.
use std::{path::PathBuf, time::Instant};
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Vmd, CameraVmd, Vpd, Pmm, PmmCopy, Vac, CreditText, SaveSelection,
    Delete, Copy, Paste, All, Record,
    RenderJob, Png, Sequence(bool),
}

#[path = "file_queue.rs"]
pub(crate) mod file_queue;
pub struct Stats {
    pub path: PathBuf,
    pub compat: bool,
    pub begin: Instant,
    pub first: Option<f64>,
    // The playhead can advance while the viewport still holds its previous image.
    pub(crate) preview: Box<crate::playback_report::PreviewIntervals>,
    pub timestamps: Vec<f64>,
    pub sample_frames: Vec<f32>,
    pub advance_ms: f64,
    pub sample_costs: Vec<f64>,
    /// Wall time to the prepared image (including layout for a deferred
    /// preview), per callback, grouped by playback second.
    pub render_samples: Vec<Vec<f64>>,
    pub inactive_updates: Vec<usize>,
    pub handler_ms: f64,
    pub preview_ready_ms: f64,
    pub shown: usize,
    pub frames: u32,
    pub last: u32,
}
