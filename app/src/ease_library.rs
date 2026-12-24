use super::*;
use crate::edit::Document;

type CurveShape = [u8; 4];

// Compare the easing that is applied, keeping the original control
// points for numeric edits and round trips through the curve library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Easing {
    Uniform(CurveShape),
    Mixed,
}

impl Easing {
    pub(crate) fn of(shape: CurveShape) -> Self {
        Self::Uniform(if scene::is_linear(shape) { scene::LINE } else { shape })
    }
    pub(crate) fn matches(self, shape: CurveShape) -> bool { self == Self::of(shape) }
}

#[derive(Clone, Copy)]
pub(crate) struct CurveReadout {
    pub(crate) shape: CurveShape,
    pub(crate) fields: [[u8; 2]; 4],
    pub(crate) end: u32,
    pub(crate) easing: Easing,
}

impl CurveReadout {
    pub(crate) fn new(shape: CurveShape, end: u32) -> Self {
        Self { shape, fields: shape.map(|v| [v, v]), end, easing: Easing::of(shape) }
    }
}

pub(crate) fn graph_axis(lane: usize, active: usize) -> usize {
    match lane {
        0..=2 => lane,
        3 if (3..=5).contains(&active) => active,
        3 => 5,
        _ => lane + 2,
    }
}

// None means "all channels" to sheet presets. A click on a different graph
// axis must never turn a restricted edit into an unrestricted one. Retain
// the chosen group on its members, otherwise follow just the active axis.
pub(crate) fn explicit_lanes(d: &Document) -> Option<u8> {
    preset_lanes(d, false)
}

pub(crate) fn preset_lanes(d: &Document, changing_row: bool) -> Option<u8> {
    let (target, mask) = d.timeline.curve_lanes.as_ref()?;
    if *target != d.target { return None; }
    let active = d.target.curve_lane(d.axis).map_or(0, |lane| 1 << lane);
    // Scale and opacity temporarily disable the preset. Return to the
    // chosen channels when focusing another row in the same selection.
    if changing_row && active == 0 { return Some(*mask); }
    // A sheet selection can span different track types. A bone cannot
    // represent a camera's distance, but the camera keys still own it.
    Some(if *mask & active != 0 || *mask & target.curve_mask() == 0 { *mask } else { active })
}

pub(crate) fn lane_mask(d: &Document) -> u8 {
    // Graph and inspector commands operate on channels of this track only.
    explicit_lanes(d).map(|mask| mask & d.target.curve_mask()).filter(|&mask| mask != 0)
        .unwrap_or_else(|| d.target.curve_lane(d.axis).map_or(0, |i| 1 << i))
}

impl Document {
    // Read the same incoming curves as curve_edit, including other selected
    // tracks of the same kind. Never snapshot a document to paint the panel.
    pub(crate) fn curve_readout(&self, owner: u32, end: u32, shift: i32) -> Option<CurveReadout> {
        let shape = self.target.curve_at(&self.scene, owner, self.axis)?;
        let mask = lane_mask(self);
        let mut out = CurveReadout::new(shape, end);
        let grouped = self.timeline.mode == crate::sheet::Mode::Overview && !self.timeline.group.is_empty();
        if mask.count_ones() == 1 && self.sel.len() <= 1 && (!grouped || self.timeline.group.len() == 1) {
            return Some(out);
        }
        let mut include = |target: &Target, frame: u32| {
            let Some(curves) = target.curves_at(&self.scene, frame) else { return };
            for (lane, curve) in curves.iter().enumerate() {
                if mask & (1 << lane) == 0 { continue; }
                if !out.easing.matches(*curve) { out.easing = Easing::Mixed; }
                for ([lo, hi], &value) in out.fields.iter_mut().zip(curve) {
                    *lo = (*lo).min(value);
                    *hi = (*hi).max(value);
                }
            }
        };
        if mask.count_ones() > 1 { include(&self.target, owner); }
        let mut track = |target: &Target, frames: &crate::edit::Selection| {
            if std::mem::discriminant(target) != std::mem::discriminant(&self.target) { return; }
            let skip = target.first_is_picked(&self.scene, frames, shift);
            for &f in frames.iter().skip(usize::from(skip)) {
                if f != owner || *target != self.target { include(target, f); }
            }
        };
        if grouped {
            for (target, frames) in self.timeline.group.iter() { track(target, frames); }
        } else if self.sel.len() > 1 {
            track(&self.target, &self.sel);
        }
        Some(out)
    }
    pub(crate) fn ease_coordinate(&self, index: usize) -> f32 {
        self.target
            .curve_segment(&self.scene, self.frame, &self.sel)
            .and_then(|(_, end)| self.target.curve_at(&self.scene, end, self.axis))
            .and_then(|shape| shape.get(index).copied())
            .unwrap_or_default() as f32
    }
}

pub(crate) struct CurveTool {
    pub(crate) name: &'static str,
    pub(crate) english: &'static str,
    pub(crate) menu: &'static str,
    pub(crate) shape: CurveShape,
}

pub(crate) const CURVE_TOOLS: [CurveTool; 4] = [
    CurveTool { name: "リニア", english: "Linear", menu: "リニア", shape: scene::LINE },
    CurveTool { name: "イーズイン", english: "Ease in", menu: "イーズイン（徐々に加速）", shape: [53, 0, 127, 127] },
    CurveTool { name: "イーズアウト", english: "Ease out", menu: "イーズアウト（徐々に減速）", shape: [0, 0, 74, 127] },
    CurveTool { name: "イーズイン・アウト", english: "Ease in/out", menu: "イーズイン・アウト（両端をゆっくり）", shape: [53, 0, 74, 127] },
];
