//! Opt-in launch diagnostics. Only elapsed times and fixed stage names go
//! to stderr. The editor never writes scene paths, arguments or user data.
use std::{sync::OnceLock, time::Instant};

static START: OnceLock<Instant> = OnceLock::new();

pub(super) fn begin() {
    if std::env::var_os("M3WE_TRACE_STARTUP").is_some() {
        let _ = START.set(Instant::now());
        mark("begin");
    }
}

pub(crate) fn mark(step: &str) {
    if let Some(start) = START.get() {
        let ms = start.elapsed().as_secs_f64() * 1000.;
        if ms < 30000. { eprintln!("startup {ms:.2} {step}"); }
    }
}
