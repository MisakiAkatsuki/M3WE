//! Capacity estimates are advisory for compressed media. Only a known lower
//! bound can stop a job. Free space is queried on the actual destination volume.
use super::{Format, Job, MatteMode, Scene, media_audio};
use std::path::Path;

#[derive(serde::Serialize, Clone, Copy, Debug)]
pub(crate) struct Space {
    pub bytes: u64,
    pub free: Option<u64>,
    pub short: bool,
    pub estimate: bool,
}

impl Space {
    pub(crate) fn new(folder: Option<&Path>, bytes: u64, minimum: u64, estimate: bool) -> Self {
        Self::at(folder.and_then(free_space), bytes, minimum, estimate)
    }
    fn at(free: Option<u64>, bytes: u64, minimum: u64, estimate: bool) -> Self {
        Self {
            free,
            bytes,
            short: free.is_some_and(|n| n < minimum.max(1)),
            estimate,
        }
    }
    pub(crate) fn check(&self, english: bool) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.short,
            "{}",
            if english {
                "Not enough free space. Free up space or choose another destination."
            } else {
                "保存先の空き容量が不足しています。空き容量を増やすか、別の保存先を選択してください。"
            }
        );
        Ok(())
    }
}

#[cfg(windows)]
fn free_space(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::PCWSTR};
    if !folder.is_absolute() {
        return None;
    }
    let wide: Vec<_> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    // SAFETY: null-terminated directory and a writable u64 for the caller's quota.
    unsafe {
        GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut available), None, None).ok()?;
    }
    Some(available)
}

#[cfg(target_os = "macos")]
fn free_space(folder: &Path) -> Option<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    if !folder.is_absolute() {
        return None;
    }
    let dir = CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut volume = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: statfs initializes volume on success. Use unprivileged free blocks.
    let volume = unsafe {
        if libc::statfs(dir.as_ptr(), volume.as_mut_ptr()) != 0 {
            return None;
        }
        volume.assume_init()
    };
    Some(volume.f_bavail.saturating_mul(u64::from(volume.f_bsize)))
}

impl Job {
    pub(crate) fn storage(&self, scene: &Scene, folder: Option<&Path>) -> Space {
        let (w, h) = self.size(scene);
        let n = u64::from(self.count());
        let frames = u64::from(self.fps.max(1));
        let pixels = u64::from(w).saturating_mul(h.into()).saturating_mul(n);
        let sound = self.scene_sound() || self.audio.is_some();
        // Audio for movies is trimmed to the range, AE packages copy the whole track.
        let audio = if sound {
            n.saturating_mul(192000).div_ceil(frames)
        } else {
            0
        };
        let script = if self.ae {
            let controls = u64::from(self.ae_data.camera)
                + if self.ae_data.models {
                    scene.actors.len() as u64
                } else {
                    0
                }
                + if self.ae_data.lights {
                    scene.rig.lights.len() as u64
                } else {
                    0
                };
            16384u64.saturating_add(n.saturating_mul(controls.max(1)).saturating_mul(192))
        } else {
            0
        };
        if self.script_only() {
            return Space::new(folder, script, 1, true);
        }
        let passes = self
            .mattes
            .iter()
            .filter(|(_, mode)| *mode != MatteMode::None)
            .count()
            + self.shadow_mattes.layers(scene).len();
        // Use raw sample sizes for lossless layers. Compression depends on the image.
        let channels = self
            .maps
            .passes
            .iter()
            .map(|m| if m.extension() == "exr" { 16u64 } else { 4 })
            .sum::<u64>()
            + 4 * passes as u64;
        let mut minimum = 0;
        let base = match self.format {
            Format::Mp4 => {
                let rate =
                    u64::from(self.video_mbps()) * 1_000_000 + if sound { 192_000 } else { 0 };
                n.saturating_mul(rate)
                    .div_ceil(8 * frames)
                    .saturating_add(4096)
            }
            Format::Prores4444 | Format::Prores422Hq => {
                // Approximate profile rates at 1080p30. Include room for the
                // alpha plane and, on Windows, both files during audio remux.
                let mbps = if self.format == Format::Prores422Hq {
                    220
                } else if self.transparent {
                    500
                } else {
                    330
                };
                let bits = pixels.saturating_mul(mbps);
                let full = bits
                    .div_ceil(498)
                    .saturating_add(audio)
                    .saturating_add(4096);
                if cfg!(windows) && sound {
                    full.saturating_mul(2)
                } else {
                    full
                }
            }
            Format::Avi => {
                let packet = if self.scene_sound() {
                    48000u64.div_ceil(frames) * 4
                } else {
                    self.audio
                        .as_deref()
                        .and_then(|path| media_audio::packet_size(path, self.fps).ok())
                        .map(u64::from)
                        .unwrap_or(0)
                };
                let (header, frame) = Self::avi_size(w, h, packet);
                let parts = n.div_ceil(u64::from(self.frames_for_packet(scene, packet)).max(1));
                minimum = Self::avi_size(w, h, 0).1.saturating_mul(n);

                frame
                    .saturating_mul(n)
                    .saturating_add(header.saturating_mul(parts))
            }
            Format::Bmp => {
                minimum = (u64::from(w) * 3)
                    .next_multiple_of(4)
                    .saturating_mul(h.into())
                    .saturating_mul(n);
                minimum.saturating_add(54 * n)
            }
            Format::Exr => pixels.saturating_mul(16),
            Format::Jpeg => pixels,
            _ => pixels.saturating_mul(4),
        };
        let wav = if self.ae {
            self.audio
                .as_ref()
                .and_then(|p| p.metadata().ok())
                .map_or(0, |m| m.len().max(audio))
        } else {
            0
        };
        let bytes = base
            .saturating_add(pixels.saturating_mul(channels))
            .saturating_add(script)
            .saturating_add(wav);
        Space::new(folder, bytes, minimum, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compressed_estimate_is_not_a_limit() {
        assert!(!Space::at(Some(20), 500, 1, true).short);
        assert!(Space::at(Some(20), 500, 21, true).short);
        assert!(!Space::at(None, 500, 500, false).short);
    }
    #[test]
    fn maps_scale_with_range_and_output_not_preview() {
        let scene = crate::scene::new_project();
        let mut job = Job {
            format: Format::Png,
            sequence: true,
            width: 640,
            height: 360,
            start: 5,
            end: 34,
            fps: 30,
            ..Default::default()
        };
        let size = job.storage(&scene, None);
        assert_eq!(size.bytes, 640 * 360 * 4 * 30);
        job.maps.passes.push(super::super::RenderMap::Normal);
        assert_eq!(job.storage(&scene, None).bytes, size.bytes * 2);
        job.fps = 60;
        assert_eq!(job.storage(&scene, None).bytes, size.bytes * 4);
    }
}
