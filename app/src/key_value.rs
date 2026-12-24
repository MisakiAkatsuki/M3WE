//! Values on the selected keys, independent of the pose at the playhead.
use crate::edit::Document;

impl Document {
    pub(super) fn key_value_for_input(&self) -> f32 {
        // A multi-key offset starts at zero. Only inspect the whole selection
        // when the user actually opens that field.
        if self.sel.len() != 1 { return 0.; }
        self.target.selected_bounds(&self.scene, &self.sel, self.axis)
            .map_or(0., |(v, _)| v * self.key_value_factor())
    }
    fn key_value_factor(&self) -> f32 {
        if self.graph_unit(self.axis) == "%" { 100. } else { 1. }
    }
}
