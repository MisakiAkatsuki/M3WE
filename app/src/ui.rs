//! Editor operations shared by desktop commands, project I/O and automation.
use crate::{scene, track::Target};
use std::path::PathBuf;

#[path = "actor_tools.rs"]
pub(crate) mod actor_tools;
#[path = "assign.rs"]
pub mod assign;
#[path = "expression_batch.rs"]
pub(crate) mod batch;
#[path = "bone_pick.rs"]
pub(crate) mod bone_pick;
#[path = "bone_sets.rs"]
pub mod bone_sets;
#[path = "dynamics_panel.rs"]
pub(crate) mod dynamics_panel;
#[path = "direction.rs"]
pub(crate) mod direction;
#[path = "ease_library.rs"]
pub mod ease_library;
#[path = "expression_controls.rs"]
pub(crate) mod faces;
#[path = "info.rs"]
mod info;

#[path = "output_tools.rs"]
pub mod output_tools;
#[path = "pmd_panel.rs"]
pub(crate) mod pmd_panel;
#[path = "project_strip.rs"]
mod project_strip;
pub(crate) use project_strip::ProjectCaptions;
#[path = "surface_panel.rs"]
pub mod surface_panel;
#[path = "view_tools.rs"]
pub(crate) mod view_tools;
#[path = "rotation_ring.rs"]
pub(crate) mod rotation_ring;

pub(crate) fn playback_frame(next: u64, current: u32, start: u32, last: u32, looping: bool) -> (u32, bool) {
    if next <= u64::from(last) {
        return (next as u32, false);
    }
    if !looping {
        return (last, current == last);
    }
    let span = u64::from(last - start) + 1;
    (start + ((next - u64::from(start)) % span) as u32, false)
}

#[cfg(test)]
mod transport_tests {
    use super::playback_frame;

    #[test]
    fn late_playback_displays_the_out_point_once_before_returning() {
        // The selection can end before the project's ordinary loop start.
        assert_eq!(playback_frame(93, 88, 100, 90, false), (90, false));
        assert_eq!(playback_frame(94, 90, 100, 90, false), (90, true));
        assert_eq!(playback_frame(90, 89, 60, 90, false), (90, false));
        assert_eq!(playback_frame(91, 90, 60, 90, false), (90, true));
        assert_eq!(playback_frame(93, 88, 60, 90, true), (62, false));
        assert_eq!(playback_frame(66, 60, 60, 60, true), (60, false));
    }
}
