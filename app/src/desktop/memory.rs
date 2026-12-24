//! A temporary ceiling for the editor. Neither the requested quality nor a
//! project or export Job ever stores this state.
use super::Editor;
use std::time::{Duration, Instant};

const PERIOD: Duration = Duration::from_secs(2);
const MIB: u64 = 1 << 20;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, PartialOrd, Ord)]
enum Pressure {
    #[default]
    Normal,
    Hold,
    Low,
    Critical,
}

fn classify(available: u64, reserve: u64) -> Pressure {
    if available < reserve / 2 {
        Pressure::Critical
    } else if available < reserve {
        Pressure::Low
    } else if available < reserve.saturating_mul(2) {
        Pressure::Hold
    } else {
        Pressure::Normal
    }
}

fn gpu_pressure(budget: Option<(u64, u64)>) -> Pressure {
    match budget {
        None | Some((0, _)) => Pressure::Normal,
        Some((bytes, used)) => {
            let reserve = (bytes / 8).max(128 * MIB).min(bytes / 4);
            classify(bytes.saturating_sub(used), reserve)
        }
    }
}

#[cfg(any(windows, test))]
fn ram_pressure(total: u64, available: u64) -> Pressure {
    if total == 0 {
        return Pressure::Normal;
    }
    classify(
        available,
        (total / 12).clamp(384 * MIB, 1536 * MIB).min(total / 4),
    )
}

#[cfg(windows)]
fn system_pressure() -> Pressure {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut info = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the size field names this initialized, writable structure.
    if unsafe { GlobalMemoryStatusEx(&mut info) }.is_ok() {
        ram_pressure(info.ullTotalPhys, info.ullAvailPhys)
            .max(ram_pressure(info.ullTotalPageFile, info.ullAvailPageFile))
    } else {
        Pressure::Normal
    }
}

#[cfg(target_os = "macos")]
fn system_pressure() -> Pressure {
    unsafe extern "C" {
        fn m3we_memory_pressure() -> u32;
    }
    // The native callback only publishes an atomic flag.
    match unsafe { m3we_memory_pressure() } {
        2 => Pressure::Critical,
        1 => Pressure::Low,
        _ => Pressure::Normal,
    }
}

#[derive(Default)]
pub(super) struct PreviewMemory {
    next: Option<Instant>,
    limit: u32,
    clear_samples: u8,
}

impl PreviewMemory {
    pub(super) fn cap(&self, requested: u32) -> u32 {
        if self.limit == 0 {
            requested
        } else if requested < 720 {
            self.limit
        } else {
            self.limit.min(requested)
        }
    }

    pub(super) fn active(&self) -> bool {
        self.limit != 0
    }

    fn update(&mut self, pressure: Pressure) {
        // Reduce immediately. Only sustained headroom restores one step at a
        // time, so reallocating a target can't cause per-frame oscillation.
        match pressure {
            Pressure::Critical => self.limit = 960,
            Pressure::Low if !self.active() => self.limit = 1440,
            Pressure::Normal if self.active() => {
                self.clear_samples += 1;
                if self.clear_samples < 3 {
                    return;
                }
                self.limit = if self.limit == 960 { 1440 } else { 0 };
            }
            _ => {}
        }
        self.clear_samples = 0;
    }
}

impl Editor {
    pub(super) fn maintain_preview_memory(&mut self) -> Option<Duration> {
        if self.bench.is_some() || self.tabs.is_empty() {
            return None;
        }
        let gpu = self.gpu.as_mut()?;
        let now = Instant::now();
        if let Some(next) = self.memory.next
            && next > now
        {
            return Some(next - now);
        }
        self.memory.next = Some(now + PERIOD);
        let budget = gpu.preview_budget();
        let previous = self.memory.limit;
        self.memory
            .update(gpu_pressure(budget).max(system_pressure()));
        gpu.limit_preview_cache(self.memory.active(), budget);
        if self.memory.active() {
            // Release only bounded preview resources. Keep the live pose,
            // authored physics, undo data, and both sides of a dissolve.
            let d = &self.tabs[self.index];
            self.sequence_player
                .trim_preview(d.output.reel.as_ref(), self.last_frame);
        }
        if previous != self.memory.limit {
            if self.play.is_none() && self.shot.is_some() && self.rect.valid() {
                self.recompose = true;
            }
            self.send_state();
        }
        Some(PERIOD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_budget_boundaries_and_missing_counters() {
        let gpu = |used| gpu_pressure(Some((4096 * MIB, used * MIB)));
        assert_eq!(gpu_pressure(None), Pressure::Normal);
        assert_eq!(gpu_pressure(Some((0, 1024 * MIB))), Pressure::Normal);
        assert_eq!(gpu(3072), Pressure::Normal);
        assert_eq!(gpu(3584), Pressure::Hold);
        assert_eq!(gpu(3585), Pressure::Low);
        assert_eq!(gpu(3841), Pressure::Critical);
        assert_eq!(gpu(5000), Pressure::Critical);
        assert_eq!(ram_pressure(0, 0), Pressure::Normal);
        assert_eq!(ram_pressure(8192 * MIB, 600 * MIB), Pressure::Low);
        assert_eq!(ram_pressure(8192 * MIB, 300 * MIB), Pressure::Critical);
        assert_eq!(ram_pressure(128 * 1024 * MIB, 4096 * MIB), Pressure::Normal);
    }

    #[test]
    fn pressure_falls_back_immediately_and_recovers_without_changing_preferences() {
        use Pressure::*;
        let mut memory = PreviewMemory::default();
        assert_eq!(memory.cap(0), 0);
        memory.update(Low);
        assert_eq!((memory.cap(960), memory.cap(4096)), (960, 1440));
        memory.update(Critical);
        for signal in [Low, Normal, Normal, Hold, Normal, Normal] {
            memory.update(signal);
            assert_eq!(memory.cap(0), 960);
        }
        memory.update(Normal);
        assert_eq!(memory.cap(0), 1440);
        for _ in 0..3 {
            memory.update(Normal);
        }
        assert_eq!((memory.cap(0), memory.cap(4096)), (0, 4096));
    }
}
