//! Shared time axis for lyrics, expressions and pose clips. Editing gestures
//! render a temporary range and commit it once, on mouse up.
use super::*;

const TRACK: f32 = 39.;

pub(super) const RANGE_ROW: f32 = 23.;

fn dimensions(h: f32) -> (f32, usize) {
    let available = (h - RULER).max(1.);
    let speech = (available - TRACK).clamp(RANGE_ROW + 40., 96.).min(available);
    (
        speech,
        ((available - speech) / TRACK).floor().max(1.) as usize,
    )
}

// Row order differs from clip order. Resolve the displayed lane once per
// selection or edit, including when the user scrolls it out of view.
pub(super) struct ClipReveal {
    actor: usize,
    version: u64,
    item: crate::clips::timeline::Item,
    row: Option<usize>,
}

impl Document {
    pub(super) fn performance_max(&self, h: f32) -> usize {
        crate::clips::timeline::rows(self)
            .len()
            .saturating_sub(dimensions(h).1)
    }
    fn placed_clip_span(&self) -> Option<(u32, u32)> {
        let clip = self.clips.get(self.clip_state.current?)?;
        (clip.actor == self.actor).then(|| (clip.start, clip.end()))
    }
    // Called on explicit list/track picks and when entering Clips, never
    // during a canvas drag or a repaint after manual scrolling.
    pub(crate) fn locate_placed_clip(&mut self) {
        self.timeline.clip_revealed = None;
        let Some((start, end)) = self.placed_clip_span() else { return };
        let (lo, hi) = (start as f32, end as f32);
        let g = &mut self.graph;
        if g.left <= lo && hi <= g.left + g.span { return; }
        if hi - lo > g.span || g.span <= 0. {
            frame_window(g, start, end);
        } else {
            let margin = (g.span * 0.038).min((g.span - (hi - lo)) * 0.5);
            g.left = if lo < g.left { lo - margin } else { hi + margin - g.span };
        }
    }
    pub(super) fn enter_clip_view(&mut self) {
        // Preserve the shared viewport unless the selected clip is entirely off screen.
        if let Some((lo, hi)) = self.placed_clip_span() {
            if (hi as f32) < self.graph.left || lo as f32 > self.graph.left + self.graph.span {
                self.locate_placed_clip();
            }
            return;
        }
        if self.clip_state.current.is_some() || self.has_clip_draft() {
            return;
        }
        let previous = self.explicit_clip_range();
        // A trip to the expression editor belongs to this clip. When
        // returning from the graph, follow its selection or the new cursor.
        let range = if self.timeline.mode == Mode::Expressions {
            previous
        } else {
            self.sheet_limits().filter(|(a, b)| a < b)
                .or_else(|| previous.filter(|&(a, b)| (a..b).contains(&self.frame)))
        };
        if let Some((lo, hi)) = range {
            self.timeline.clip_range = Some((self.actor, lo, hi));
        } else if previous.is_some() || self.current_lyrics().is_none() {
            let lo = self.frame.min(999_999);
            let hi = (lo + 60).min(1_000_000);
            self.timeline.clip_range = Some((self.actor, lo, hi));
        }
    }
    pub(super) fn selected_performance_span(&self) -> Option<(u32, u32)> {
        self.explicit_clip_range()
            .or_else(|| self.placed_clip_span())
            .or_else(|| self.current_lyrics().map(|(_, r)| (r.start, r.end)))
    }
}

#[cfg(test)]
mod tests {
    use super::Document;
    use anyhow::Result;


    #[test]
    fn entering_clips_follows_graph_cursor_but_preserves_a_lyric_draft_range() -> Result<()> {
        use crate::sheet::Mode;

        let mut scene = crate::scene::blank();
        scene.end = 300;
        let mut d = Document::new(scene, None);
        d.set_clip_range(80, 100)?;
        (d.graph.left, d.graph.span) = (12., 120.);
        d.timeline.mode = Mode::Expressions;
        d.seek(54);
        d.sel = [5, 20].into_iter().collect();
        d.enter_clip_view();
        assert_eq!(d.explicit_clip_range(), Some((80, 100)));
        assert_eq!((d.graph.left, d.graph.span), (12., 120.));
        d.timeline.mode = Mode::Graph;
        d.sel.clear();
        d.seek(91);
        d.enter_clip_view();
        assert_eq!(d.explicit_clip_range(), Some((80, 100)));
        d.seek(100);
        d.enter_clip_view();
        assert_eq!(d.explicit_clip_range(), Some((100, 160)));
        d.seek(230);
        d.enter_clip_view();
        assert_eq!(d.explicit_clip_range(), Some((230, 290)));
        assert_eq!((d.graph.left, d.graph.span), (12., 120.));
        assert_eq!((d.start, d.last), (0, 300));
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn clip_range_after_scene_end_waits_for_placement() -> Result<()> {
        use crate::sheet::Mode;
        let mut scene = crate::scene::blank();
        scene.end = 300;
        let mut d = Document::new(scene, None);
        d.seek(300);
        d.enter_clip_view();
        d.timeline.mode = Mode::Clips;
        assert_eq!(d.explicit_clip_range(), Some((300, 360)));
        assert!(d.selected_playback_span(0, "").is_err());
        assert_eq!((d.scene.end, d.last), (300, 300));
        assert!(d.undo.is_empty());
        d.set_clip_range(999_979, 1_000_017)?;
        assert_eq!(d.explicit_clip_range(), Some((999_979, 1_000_000)));
        Ok(())
    }
}
