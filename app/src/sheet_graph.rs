//! A second viewport on the active track. The list owns the ruler, time
//! window and row selection. The plot uses the same curves and edit history
//! as the Graph tab, without changing the document's timeline mode.
use super::{Area,Document,Mode,ROW,Target,Timeline};

pub(super) const MIN_HEIGHT: f32 = 4. * ROW;

/// The list keeps its compact row coordinates for selections and scrolling.
/// Only drawing and pointer boundaries cross the space occupied by the plot.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct RowGap {
    pub(super) top: f32,
    pub(super) height: f32,
}

impl RowGap {
    pub(super) fn compact(self, y: f32) -> f32 {
        y - (y - self.top).clamp(0., self.height)
    }
}

#[derive(Default)]
pub(super) struct InlineGraph {
    pub(super) gap: RowGap,
    pub(super) open: bool,
    too_short: bool,
    pub(super) waiting_for_track: bool,
    pub(super) reopen_key: Option<u32>,
    pub(super) height: Option<f32>,
    plot: Option<Area>,
    fitted: Option<(Target, std::ops::Range<usize>)>,
    pub(super) list_capacity: usize,
    anchor: Option<ListAnchor>,
}

// Keep the active row at the same relative height when the graph takes
// space from the list. Always scale from the original view to avoid drift.
struct ListAnchor {
    target: Target,
    filter: super::Filter,
    row: usize,
    original_top: usize,
    original_capacity: usize,
    last_top: usize,
}

impl Timeline {
    pub(crate) fn inline_plot(&self) -> Option<Area> {
        if self.inline.open && matches!(self.mode, Mode::Overview | Mode::Axes) {
            self.inline.plot
        } else {
            None
        }
    }
    pub(crate) fn graph_visible(&self) -> bool {
        self.mode == Mode::Graph || self.inline_plot().is_some()
    }
}

impl Document {
    // Both presentations use the same value range. Remember what it represents
    // before hiding either graph, including when the list runs out of height.
    pub(super) fn suspend_graph_view(&mut self) {
        if self.timeline.graph_visible() {
            self.timeline.graph_return = Some(super::GraphReturn {
                target: self.target.clone(),
                version: self.version,
                time: (self.graph.left, self.graph.span),
                channels: self.graph_channels(),
                speed: self.timeline.speed,
                normalized: self.timeline.normalized,
                focus: self.first_visible_graph_key(),
                axis: self.axis,
            });
        }
        self.timeline.inline.gap = RowGap::default();
        self.timeline.inline.plot = None;
        self.timeline.inline.fitted = None;
        self.timeline.inline.reopen_key = None;
    }
    // Commands can follow a click before the next paint. The time field and
    // list shortcuts must already see the selection shown in the graph.
    pub(crate) fn sync_graph_pick(&mut self) {
        let t = &mut self.timeline;
        if t.mode == Mode::Overview {
            t.group.sync_track(&self.target, &self.sel);
        }
    }
}
