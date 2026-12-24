//! Track-local controls. All edits still pass through the same document
//! selection, clip projection and interpolation commands as the full graph.
use super::*;

impl Document {
    // Only change the initial view when there is motion to work with.
    // An empty model still needs the full list in order to create its first key.
    pub(crate) fn start_key_workspace(&mut self) {
        if self.timeline.filter == Filter::All
            && self
                .filter_targets(Filter::Keys)
                .iter()
                .any(|t| t.frame_count(&self.scene) != 0)
        {
            self.timeline.filter = Filter::Keys;
        }
    }
}
