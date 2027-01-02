//! Shared toon numbers are part of the material, even without a Data folder.
//! Keep generated colour ramps out of the file cache and saved projects.
use super::{PaintImage, Uploader, gpu};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ToonSource {
    #[default]
    Automatic,
    Directory(PathBuf),
    Off,
}

impl ToonSource {
    /// A missing shared BMP still has a real texture in the normal renderer.
    /// Only called when no explicit or shared image was selected by fx_ramp.
    #[cfg(feature = "mme-runtime")]
    pub(crate) fn fx_builtin_slot(&self, m: &crate::model::Material) -> Option<u8> {
        (!m.neutral_toon && m.toon.is_none() && *self != Self::Off && m.shared_toon < 10)
            .then_some(m.shared_toon)
    }

    #[cfg(feature = "mme-runtime")]
    pub(crate) fn fx_strip(slot: u8) -> image::RgbaImage {
        strip(slot)
    }

    #[cfg(feature = "mme-runtime")]
    pub(crate) fn fx_ramp(&self, m: &crate::model::Material) -> (Option<PathBuf>, [u8; 4]) {
        if m.neutral_toon {
            return (None, [255; 4]);
        }
        let (shared, shadow) = self.fx_shadow(m.shared_toon);
        (m.toon.clone().or(shared), shadow)
    }

    #[cfg(feature = "mme-runtime")]
    pub(crate) fn fx_shadow(&self, slot: u8) -> (Option<PathBuf>, [u8; 4]) {
        if slot >= 10 || *self == Self::Off {
            return (None, [255; 4]);
        }
        let path = super::shared_path(self.folder(), slot).filter(|p| p.is_file());
        (path, strip(slot).get_pixel(0, 31).0)
    }

    pub(crate) fn new(dir: Option<PathBuf>, auto: bool) -> Self {
        match dir {
            Some(path) => Self::Directory(path),
            None if auto => Self::Automatic,
            None => Self::Off,
        }
    }

    pub(super) fn folder(&self) -> Option<&Path> {
        match self {
            Self::Directory(path) => Some(path),
            _ => None,
        }
    }
}

impl crate::export::Job {
    pub(crate) fn toon_source(&self) -> ToonSource {
        ToonSource::new(self.toon_folder().clone(), self.auto_toon())
    }
}

// One narrow strip per distinct ramp, sampled by the existing toon shader
// for previews, final frames and reflections. Slots 7–10 are neutral.
#[derive(Clone, Default)]
pub(super) struct Ramps([Option<gpu::TextureView>; 6]);

impl Ramps {
    pub(super) fn fallback(
        &mut self,
        uploader: &Uploader,
        source: &ToonSource,
        slot: u8,
        white: &gpu::TextureView,
    ) -> Option<PaintImage> {
        if *source == ToonSource::Off || slot >= 10 {
            return None;
        }
        let view = match self.0.get_mut(slot as usize) {
            Some(view) => view.get_or_insert_with(|| uploader.paint(strip(slot))).clone(),
            None => white.clone(),
        };
        Some(PaintImage { view, has_alpha: false })
    }
}

fn strip(slot: u8) -> image::RgbaImage {
    // Display-space colours. The hard ramps break at N·L = 0. The two soft
    // ramps use a warm shadow and a gold surface with a narrow highlight.
    const SHADOW: [[u8; 3]; 4] = [[205; 3], [245, 225, 225], [154; 3], [248, 239, 235]];
    let mix = |a: [u8; 3], b: [u8; 3], t: f32| {
        std::array::from_fn(|i| {
            let x = t.clamp(0., 1.);
            (a[i] as f32 * (1. - x) + b[i] as f32 * x).round() as u8
        })
    };
    image::RgbaImage::from_fn(1, 32, |_, y| {
        let v = (y as f32 + 0.5) / 32.;
        let [r, g, b] = match slot {
            0..=3 if y >= 16 => SHADOW[slot as usize],
            4 => mix([255; 3], [255, 232, 223], (v - 0.55) * 4.),
            5 => {
                let base = mix([255, 237, 97], [195, 172, 3], (v - 0.67) * 6.);
                mix(base, [255, 252, 225], 1. - (v - 0.31).abs() * 16.)
            }
            _ => [255; 3],
        };
        image::Rgba([r, g, b, 255])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(feature = "mme-runtime")]
    fn fx_fallback_matches_colour_without_a_data_folder() {
        let mut material = crate::model::Material { neutral_toon: false, ..Default::default() };
        for slot in 0..10 {
            material.shared_toon = slot;
            let (path, shadow) = ToonSource::Automatic.fx_ramp(&material);
            assert!(path.is_none());
            assert_eq!(ToonSource::Automatic.fx_builtin_slot(&material), Some(slot));
            assert_eq!(ToonSource::fx_strip(slot).get_pixel(0, 31).0, shadow);
            assert_eq!(ToonSource::Off.fx_builtin_slot(&material), None);
        }
        material.shared_toon = u8::MAX;
        assert_eq!(ToonSource::Automatic.fx_builtin_slot(&material), None);
        material.shared_toon = 1;
        material.neutral_toon = true;
        assert_eq!(ToonSource::Automatic.fx_builtin_slot(&material), None);
        material.neutral_toon = false;
        material.toon = Some("custom.bmp".into());
        assert_eq!(ToonSource::Automatic.fx_builtin_slot(&material), None);
    }

    #[test]
    fn missing_data_and_explicit_off_are_distinct() {
        let mut job = crate::export::Job::default();
        assert_eq!(job.toon_source(), ToonSource::Automatic);
        job.disable_auto_toon = true;
        assert_eq!(job.toon_source(), ToonSource::Off);
        job.shared_toon = Some(PathBuf::from("custom"));
        assert_eq!(job.toon_source().folder(), Some(Path::new("custom")));
    }

    #[test]
    fn shared_slots_have_distinct_light_and_shadow_colours() {
        for slot in 0..4 {
            let ramp = strip(slot);
            assert_eq!(ramp[(0, 15)].0, [255; 4]);
            assert_eq!(ramp[(0, 16)], ramp[(0, 31)]);
            assert_ne!(ramp[(0, 16)].0, [255; 4]);
        }
        assert!(strip(1)[(0, 31)][0] > strip(1)[(0, 31)][2]);
        assert!(strip(4)[(0, 22)][2] > strip(4)[(0, 31)][2]);
        assert!(strip(5)[(0, 9)][2] > strip(5)[(0, 16)][2]);
    }
}
