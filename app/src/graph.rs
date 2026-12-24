//! Interactive graph for value and speed curves. Only the ruler starts a seek.
use crate::{
    edit::{Document, Graph},
    sheet::RULER,
    track::{Keys, Target},
};
use glam::Vec2;
use std::sync::Arc;

const HIT: f32 = 8.;

const HOT_KNOT_RADIUS: f32 = 5.5;

#[derive(Clone, Copy, Default)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

#[derive(PartialEq, Clone)]
struct CurveStamp {
    version: u64,
    end: u32,
    target: Target,
    lane: usize,
    window: [f32; 6],
    speed: bool,
    solo: bool,
    normalized: bool,
}

// External-parent cuts are evaluated in the target bone's local space.
// Keep them separate from authored keys so a step never becomes selectable,
// editable or exportable as a new key.
#[derive(Clone, Copy, Debug)]
struct BoneHold {
    previous: Option<u32>,
    next: Option<u32>,
    cut: u32,
}

#[derive(Default, Clone, Debug)]
pub(crate) struct BoneHolds(Arc<[BoneHold]>);

impl BoneHolds {
    pub(crate) fn capture(d: &Document) -> Self {
        Self::capture_track(d, None)
    }
    // A moved key can cross a parent change. Rebuild the old intervals from
    // the same history entry as the reference, including any moved switches.
    pub(crate) fn capture_track(d: &Document, previous: Option<&Keys>) -> Self {
        let Target::Bone(index, name) = &d.target else { return Self::default() };
        let Some(actor) = d.scene.actors.get(*index) else { return Self::default() };
        let keys = match previous {
            Some(Keys::Bone(keys)) => {
                if let Some(events) = d.switches_before_edit(*index) {
                    return Self::from_switches(actor, name, keys, events);
                }
                keys
            }
            Some(_) => return Self::default(),
            None => {
                let Some(keys) = actor.motion.bones.get(name) else { return Self::default() };
                keys
            }
        };
        Self::from_switches(actor, name, keys, actor.motion.switches.iter())
    }
    fn from_switches<'a>(
        actor: &crate::motion::Actor, name: &str, keys: &[crate::motion::BoneKey],
        switches: impl Iterator<Item = &'a crate::motion::SwitchKey> + Clone,
    ) -> Self {
        if keys.is_empty() || !switches.clone().any(|s| s.parents.is_some()) {
            return Self::default();
        }
        let Some(slot) = actor.model.bones.iter().position(|b| b.name == name) else { return Self::default() };
        let mut previous = None;
        let mut cuts = Vec::new();
        let mut last_interval = None;
        for event in switches {
            let Some(snapshot) = &event.parents else { continue };
            let parent = snapshot.get(&(slot as i32))
                .filter(|link| link.ground || link.parent.is_some())
                .map(|link| (link.ground, link.parent));
            if previous == parent { continue; }
            previous = parent;
            let next = keys.partition_point(|k| k.frame < event.frame);
            // As in parenting::bone_sample the first changed assignment in
            // an interval controls both sides of that interval.
            if last_interval == Some(next) { continue; }
            last_interval = Some(next);
            cuts.push(BoneHold {
                previous: next.checked_sub(1).map(|i| keys[i].frame),
                next: keys.get(next).map(|k| k.frame),
                cut: event.frame,
            });
        }
        Self(cuts.into())
    }
    fn interval(&self, t: f32) -> Option<&BoneHold> {
        self.lookup(t, false)
    }
    fn lookup(&self, t: f32, playing: bool) -> Option<&BoneHold> {
        let i = self.0.partition_point(|h| h.next.is_some_and(|f| f as f32 <= t));
        self.0.get(i).filter(|h| h.previous.is_none_or(|f| {
            (f as f32) < t || (playing && f as f32 == t)
        }))
    }
    pub(crate) fn plot(&self, keys: &Keys, t: f32, speed: bool, end: u32) -> [f32; 8] {
        self.sample(t, speed, end as f32, |time, speed| keys.plot(time, speed, end))
    }
    pub(crate) fn sample(
        &self, t: f32, speed: bool, end: f32, read: impl Fn(f32, bool) -> [f32; 8],
    ) -> [f32; 8] {
        if self.0.is_empty() { return read(t, speed); }
        let value = |at| {
            if let Some(h) = self.interval(at) {
                let held = if at < h.cut as f32 { h.previous } else { h.next };
                held.map_or([0.; 8], |f| read(f as f32, false))
            } else {
                read(at, false)
            }
        };
        if !speed { return value(t); }
        let radius = crate::track::graph_speed_radius(t);
        let mut from = if t <= 0. { t } else { t - radius };
        let mut to = if t >= end { t } else { t + radius };
        if from.floor() < to.floor() {
            let edge = to.floor();
            if self.0.binary_search_by_key(&(edge as u32), |h| h.cut).is_ok() {
                if t < edge { to = t; } else { from = t; }
            }
        }
        if to <= from { return [0.; 8]; }
        if self.interval(t).is_some() && from.floor() == to.floor() {
            return [0.; 8];
        }
        crate::track::graph_speed(value(from), value(to), true, to - from)
    }
}

// Project each source separately. Sampling a single spliced array would
// interpolate across the two edges and invent motion outside the clip.
impl Document {
    fn motion_sources(&self) -> Option<(Keys, Vec<(u32,u32,Keys)>)> {
        let playback = self.overlay_tracks(&self.target)?;
        Some(match &self.target {
            Target::Bone(_,n) => {
                let t = &playback.bones[n];
                (Keys::Bone(t.base.clone()),t.spans.iter().map(|s| (s.lo,s.hi,Keys::Bone(s.keys.clone()))).collect())
            }
            Target::Face(_,n) => {
                let t = &playback.faces[n];
                (Keys::Face(t.base.clone()),t.spans.iter().map(|s| (s.lo,s.hi,Keys::Face(s.keys.clone()))).collect())
            }
            _ => return None,
        })
    }
}

pub(crate) struct CurveCache {
    stamp: CurveStamp,
    pub(crate) holds: BoneHolds,
    pub(crate) keys: std::sync::Arc<Keys>,
    pub(crate) frames: Arc<Vec<u32>>,
    // Unprojected values only for the visible, authored keys. Screen-space
    // samples between keys, camera cuts and parent switches are never reused.
    first_knot: usize,
    knot_values: Vec<[f32; 8]>,
    compare: Option<Vec<Vec2>>,
    lines: Vec<(usize, Vec<Vec2>, Vec<(u32, Vec2)>)>,
    hud_edges: std::sync::OnceLock<Vec<Area>>,

}

impl Document {
    // Hovering, dragging and inserting should use the same cut index as the
    // painted curve, even if the user has changed zoom or the active axis.
    pub(crate) fn graph_bone_holds(&self) -> BoneHolds {
        if let Some(cache) = &self.timeline.cache
            && cache.stamp.version == self.version && cache.stamp.target == self.target
        {
            return cache.holds.clone();
        }
        BoneHolds::capture(self)
    }
    pub(crate) fn can_normalize_graph(&self) -> bool {
        self.timeline.graph_visible()
            && !self.timeline.speed
            && self.target.labels().len() > 1
    }
    pub(crate) fn normalizing_graph(&self) -> bool {
        self.timeline.normalized && self.can_normalize_graph()
    }
    fn show_axes(&self) -> Vec<usize> {
        let mut axes = Vec::new();
        if !self.timeline.solo {
            axes.extend(self.axes().filter(|i| *i != self.axis));
        }
        axes.push(self.axis);
        axes
    }
    fn graph_values_at(&self, t: f32) -> [f32; 8] {
        if let Some(cache) = self.timeline.cache.as_ref()
            && cache.stamp.version == self.version && cache.stamp.target == self.target
        {
            cache.holds.plot(&cache.keys, t, self.timeline.speed, self.scene.end)
        } else {
            BoneHolds::capture(self).sample(t, self.timeline.speed, self.scene.end as f32,
                |at, speed| self.target.graph_values(&self.scene, at, speed))
        }
    }
    pub(crate) fn reveal_selected_axis(&mut self, frame: u32) {
        if !self.timeline.graph_visible() {
            return;
        }
        let level = self.level(self.axis, self.graph_values_at(frame as f32)[self.axis]);
        self.reveal_axis_levels(level, level);
    }
    pub(crate) fn refresh_normalized_levels(&mut self) {
        if self.normalizing_graph() {
            // Refresh the per-channel transforms, retaining the user's crop.
            let g = self.graph;
            self.fit_graph_axes();
            (self.graph.min, self.graph.max) = (g.min, g.max);
        }
    }
    // A hidden sibling curve must not change the zoom, nor should selected
    // keys outside the time window. Numeric edits already know the limits.
    pub(crate) fn reveal_edited_values(&mut self, known_limits: Option<(f32, f32)>) {
        if !self.timeline.graph_visible() || self.timeline.speed { return; }
        self.refresh_normalized_levels();
        let g = self.graph;
        let Some((&first, &last)) = self.sel.first().zip(self.sel.last()) else { return; };
        let right = g.left + g.span;
        if (last as f32) < g.left || first as f32 > right { return; }
        let visible = if first as f32 >= g.left && last as f32 <= right {
            known_limits.or_else(|| self.target.selected_bounds(&self.scene, &self.sel, self.axis))
        } else {
            let start = g.left.ceil() as u32;
            if start as f32 > right { return; }
            let frames = self.sel.range(start..=right as u32).copied().collect();
            self.target.selected_bounds(&self.scene, &frames, self.axis)
        };
        if let Some((lo, hi)) = visible {
            self.reveal_axis_levels(self.level(self.axis, lo), self.level(self.axis, hi));
        }
    }
    // Pan only as far as needed. Expand the range only when the edited
    // points and their hit areas cannot fit at the current scale.
    fn reveal_axis_levels(&mut self, lo: f32, hi: f32) {
        let span = self.graph.max - self.graph.min;
        if !lo.is_finite() || !hi.is_finite() || !span.is_finite() || span <= 0. {
            return;
        }
        let margin = if let Some(area) = self.timeline.inline_plot() {
            // In a short plot 4% can clip the point. Leave an already visible
            // knot alone, otherwise bring its entire hit area into the plot.
            let height = (area.h - RULER).max(4. * HIT);
            if self.graph.y(hi, height) >= HOT_KNOT_RADIUS && self.graph.y(lo, height) <= height - HOT_KNOT_RADIUS {
                return;
            }
            HIT / height
        } else {
            0.04
        };
        // At high zoom a large numeric jump can round both limits to the
        // same f32. Keep at least one representable step on either side.
        let precision = f32::EPSILON * lo.abs().max(hi.abs());
        let required = ((hi - lo) / (1. - 2. * margin)).max(precision / margin);
        if required > span {
            self.graph.min = lo - required * margin;
            self.graph.max = hi + required * margin;
        } else {
            let inset = span * margin;
            let offset = (lo - (self.graph.min + inset)).min(0.) + (hi - (self.graph.max - inset)).max(0.);
            self.graph.min += offset;
            self.graph.max += offset;
        }
    }
    // Property fields and their drag labels change channels, not the time
    // window. Reframe vertically only when the set of visible axes changes.
    pub(crate) fn focus_property_axis(&mut self, axis: usize) {
        let refit = self.axis != axis && (self.timeline.solo || !self.axes().contains(&axis));
        self.axis = axis;
        if refit && self.timeline.graph_visible() {
            self.fit_visible_graph_values();
        }
    }
    pub(crate) fn reveal_transport_value(&mut self) {
        if !self.timeline.graph_visible() {
            return;
        }
        // Only fit if a displayed channel is outside the user's current
        // vertical zoom. This also covers frames interpolated between keys.
        let values = self.graph_values_at(self.frame as f32);
        if self.show_axes().into_iter().any(|i| {
            !(self.graph.min..=self.graph.max).contains(&self.level(i, values[i]))
        }) {
            self.fit_graph_axes();
        }
    }
    // Keep a user's zoom when the pasted keys fit. A track with no keys
    // starts with a small vertical range, often too small for a copied pose.
    pub(crate) fn reveal_pasted_keys(&mut self) {
        self.reveal_graph_selection(0);
    }
    pub(crate) fn reveal_graph_selection(&mut self, offset: i32) {
        if !self.timeline.graph_visible() || self.sel.is_empty() {
            return;
        }
        if self.timeline.speed || self.normalizing_graph() {
            self.fit_graph_axes();
            return;
        }
        let selected = self.target.read_selected(&self.scene, &self.sel);
        let axes = self.show_axes();
        let (mut lo, mut hi) = (self.graph.min, self.graph.max);
        // The time field previews a horizontal translation. Its source keys
        // still provide the ordinates until the user confirms the edit.
        let left = self.graph.left - offset as f32;
        selected.visible_frames(left, left + self.graph.span, |f| {
            let values = selected.components(f as f32, false);
            for &i in &axes {
                lo = lo.min(values[i]);
                hi = hi.max(values[i]);
            }
        });
        let margin = (hi - lo) * 0.10;
        if lo < self.graph.min {
            self.graph.min = lo - margin;
        }
        if hi > self.graph.max {
            self.graph.max = hi + margin;
        }
    }
    pub fn fit_graph_axes(&mut self) {
        self.frame_graph_values(false);
    }
    pub(crate) fn fit_visible_graph_values(&mut self) {
        self.frame_graph_values(true);
    }
    fn frame_graph_values(&mut self, visible_only: bool) {
        if self.axis >= self.target.labels().len() {
            self.axis = 0;
        }
        let axes = self.show_axes();
        let speed = self.timeline.speed;
        let mut min = [f32::INFINITY; 8];
        let mut max = [f32::NEG_INFINITY; 8];
        let g = self.graph;
        let step = if speed { 500 } else { 84 };
        if let Target::Face(actor, name) = &self.target {
            let face = self
                .scene
                .actors
                .get(*actor)
                .and_then(|a| a.motion.faces.get(name))
                .map(Vec::as_slice)
                .unwrap_or_default();
            (min[0], max[0]) = face_plot_bounds(face, g, self.scene.end, speed);
        } else {
            let holds = self.graph_bone_holds();
            self.target.visit_graph_range(&self.scene, g.left, g.span, speed, &holds, |values| {
                for &i in &axes {
                    min[i] = min[i].min(values[i]);
                    max[i] = max[i].max(values[i]);
                }
            });
        }
        // Fit both paths even when the tallest key is hidden by a clip.
        if let Some((base,clips)) = self.motion_sources() {
            let mut include = |keys: &Keys, a: f32, b: f32| {
                if b < a { return; }
                let mut sample = |at| {
                    let values = keys.plot(at,speed,self.scene.end);
                    for &i in &axes {
                        min[i] = min[i].min(values[i]);
                        max[i] = max[i].max(values[i]);
                    }
                };
                keys.visible_frames(a,b,|f| sample(f as f32));
                for j in 0..=step { sample(a+(b-a)*j as f32/step as f32); }
            };
            include(&base,g.left.max(0.),g.left+g.span);
            for (a,b,keys) in clips {
                include(&keys,g.left.max(a as f32),(g.left+g.span).min(b as f32));
            }
        }
        if let Some(saved) = self.timeline.current_reference(self) {
            if let Keys::Face(face) = &saved.keys {
                let (low, high) = face_plot_bounds(face, g, self.scene.end, speed);
                min[self.axis] = min[self.axis].min(low);
                max[self.axis] = max[self.axis].max(high);
            } else {
                let mut reference = |at: f32| {
                    let value = saved.sample(at, speed, self.scene.end);
                    min[self.axis] = min[self.axis].min(value);
                    max[self.axis] = max[self.axis].max(value);
                };
                // The visible interval can lie entirely between two saved keys.
                // Keep the shared scale meaningful in normalized view as well.
                for j in 0..=step {
                    reference((g.left + g.span * j as f32 / step as f32).max(0.));
                }
                saved.keys.visible_frames(g.left, g.left + g.span, |f| {
                    let t = f as f32;
                    reference(t);
                    if speed {
                        for near in [t - 0.15, t + 0.15] {
                            if (g.left..=g.left + g.span).contains(&near) {
                                reference(near);
                            }
                        }
                    }
                });
            }
        }
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for &i in &axes {
            if !visible_only && (speed || matches!(self.target, Target::Face(..))) {
                min[i] = min[i].min(0.);
                max[i] = max[i].max(if speed { 0. } else { 1. });
            }
            if !min[i].is_finite() || !max[i].is_finite() {
                min[i] = -1.;
                max[i] = 1.;
            }
            let span = max[i] - min[i];
            self.timeline.levels[i] = if span > 2e-6 {
                (min[i], span)
            } else {
                // A flat channel belongs in the middle of the plot, with
                // usable room on both sides for the first vertical drag.
                let radius = if self.graph_axis_is_angle(i) { 1. } else { 0.1 };
                (min[i] + span * 0.5 - radius, 2. * radius)
            };
            lo = lo.min(min[i]);
            hi = hi.max(max[i]);
        }
        let (lo, hi) = if self.normalizing_graph() {
            (0., 1.)
        } else {
            (lo, hi)
        };
        let margin = if self.normalizing_graph() {
            0.16
        } else if visible_only {
            let pad = if speed { 0.1 } else if self.graph_axis_is_angle(self.axis) { 0.5 } else { 0.02 };
            ((hi - lo) * 0.18).max(pad)
        } else if hi - lo < 0.01 {
            if self.axis >= 3 { 15. } else { 1. }
        } else {
            (hi - lo) * 0.19
        };
        self.graph.min = lo - margin;
        self.graph.max = hi + margin;
        // Refit can change per-axis scales and the comparison even when the
        // viewport is identical. Keep the source keys until their edit or
        // target changes, but never paint the previous projection again.
        self.timeline.projection_dirty = true;
        if self.timeline.cache.as_ref().is_some_and(|c|
            c.stamp.version != self.version || c.stamp.target != self.target
        ) {
            self.timeline.cache = None;
        }
    }
    fn axis_transform(&self, axis: usize) -> (f32, f32) {
        if self.normalizing_graph() {
            let (minimum, span) = self.timeline.levels[axis];
            (minimum, if span.is_finite() && span > 0. { span } else { 1. })
        } else {
            (0., 1.)
        }
    }
    fn level(&self, axis: usize, value: f32) -> f32 {
        let (origin, scale) = self.axis_transform(axis);
        (value - origin) / scale
    }
}

// A weight curve is linear between keys. Inspect its clipped endpoints and
// visible knots once, including one-frame blinks and saved comparisons.
fn face_plot_bounds(
    keys: &[crate::motion::FaceKey], g: Graph, end: u32, speed: bool,
) -> (f32, f32) {
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    let mut include = |value: f32| {
        lo = lo.min(value);
        hi = hi.max(value);
    };
    if speed {
        face_speed_samples(keys, g, end, |_, value, _| include(value));
    } else {
        let left = g.left.clamp(0., end as f32);
        let right = (g.left + g.span).clamp(left, end as f32);
        include(crate::scene::face(keys, left));
        include(crate::scene::face(keys, right));
        let first = keys.partition_point(|k| (k.frame as f32) < left);
        for key in &keys[first..] {
            if key.frame as f32 > right { break; }
            include(key.value);
        }
    }
    (lo, hi)
}

// The centered derivative is constant between knots and changes over the
// derivative interval at each knot. Emit both edges even when a complete blink
// is narrower than one pixel. Use local offsets for precision late in a shot.
fn face_speed_samples(
    keys: &[crate::motion::FaceKey],
    g: Graph,
    end: u32,
    mut emit: impl FnMut(f32, f32, Option<u32>),
) {
    let slope = |i: usize| {
        if i == 0 || i >= keys.len() {
            return 0.;
        }
        let (a, b) = (&keys[i - 1], &keys[i]);
        30. * (b.value - a.value) / b.frame.saturating_sub(a.frame).max(1) as f32
    };
    let start = keys.partition_point(|k| {
        (k.frame as f32 - g.left) < -crate::track::graph_speed_radius(k.frame as f32)
    });
    let mut incoming = slope(start);
    let mut left = true;
    for (i, key) in keys.iter().enumerate().skip(start) {
        let center = key.frame as f32 - g.left;
        let radius = crate::track::graph_speed_radius(key.frame as f32);
        if center - radius > g.span {
            break;
        }
        let outgoing = slope(i + 1);
        let knot = if key.frame == 0 { outgoing }
            else if key.frame == end { incoming }
            else { (incoming + outgoing) * 0.5 };
        let at = |x: f32| {
            let side = if x < center { incoming } else { outgoing };
            knot + (side - knot) * ((x - center).abs() / radius).min(1.)
        };
        if left {
            emit(0., at(0.), None);
            left = false;
        }
        if center > radius {
            emit(center - radius, incoming, None);
        }
        if center >= 0. && center <= g.span {
            emit(center, knot, Some(key.frame));
        }
        if center + radius >= g.span {
            emit(g.span, at(g.span), None);
            return;
        }
        if center + radius > 0. {
            emit(center + radius, outgoing, None);
        }
        incoming = outgoing;
    }
    if left {
        emit(0., incoming, None);
    }
    emit(g.span, incoming, None);
}

// The grab point follows the marker. The rest of the selection can span
// several tracks, so constrain the grab point using the entire group's span.
pub(crate) fn key_shift(
    d: &Document, (first, last): (u32, u32), frame: u32, dx: f32, width: f32,
) -> (i32, Option<u32>) {
    if dx.abs() < 2. || (d.mmd_keys && first == 0) {
        return (0, None);
    }
    let room = d.scene.end.saturating_sub(last);
    let (delta, marker) = if d.timeline.modifiers.1 && d.timeline.marker_rail_visible {
        snap_delta(
            d,
            frame,
            dx,
            width,
            frame.saturating_sub(first),
            frame.saturating_add(room),
        )
    } else {
        // A free translation rounds the distance, independent of which
        // key was grabbed. Only a resize or a marker drag rounds the target.
        (d.graph.drag_frames(dx, width), None)
    };
    let bounded = i64::from(delta).clamp(-i64::from(first), i64::from(room));
    (bounded as i32, marker)
}

fn snap_delta(
    d: &Document,
    edge: u32,
    dx: f32,
    width: f32,
    min: u32,
    max: u32,
) -> (i32, Option<u32>) {
    let shift = f64::from(dx) * f64::from(d.graph.span) / f64::from(width);
    // WPF SnapTime rounds the absolute grip position to the nearest
    // even frame at a half-frame tie. The keys inside a resized range
    // use a separate, half-up interpolation rule.
    let aim = f64::from(edge) + shift;
    let raw = (aim.round_ties_even() - f64::from(edge)) as i32;
    if !d.timeline.modifiers.1 || !d.timeline.marker_rail_visible || dx.abs() <= 2. {
        return (raw, None);
    }
    // Compare against the unrounded position. At high zoom, even a
    // fraction of a frame can put a marker outside the ten-pixel radius.
    let pivot = aim.ceil() as u32;
    let first = f64::from(d.graph.left);
    let last = first + f64::from(d.graph.span);
    let mut gap = 10.;
    let mut target = None;
    for (&frame, _) in d
        .markers
        .range(..pivot)
        .next_back()
        .into_iter()
        .chain(d.markers.range(pivot..).next())
    {
        let f = f64::from(frame);
        if !(min..=max).contains(&frame) || !(first..=last).contains(&f) {
            continue;
        }
        let distance = (f - aim).abs() * f64::from(width) / f64::from(d.graph.span);
        if distance <= gap {
            gap = distance;
            target = Some(frame);
        }
    }
    (target.map_or(raw, |f| f as i32 - edge as i32), target)
}

#[cfg(test)]
mod tests {
    use super::{Document, Target};
    use crate::{edit::Selection, motion::CameraKey, scene, sheet::Reference};

    fn camera(frame: u32, value: f32) -> CameraKey {
        CameraKey {
            frame,
            distance: value,
            fov: 40.,
            curves: [scene::LINE; 6],
            ..Default::default()
        }
    }

    #[test]
    fn graph_handle_changes_one_curve_in_place_and_supports_undo() {
        let mut scene = scene::blank();
        scene.camera = vec![camera(0, -5.), camera(10, -20.), camera(20, -15.)];
        let mut doc = Document::new(scene, None);
        doc.choose(Target::Camera);
        doc.axis = 6;
        let before = doc.snapshot();
        let (target, keys) = &before.channels[0];
        let original = doc.scene.camera.clone();
        let address = doc.scene.camera.as_ptr();
        let curve = [25, 10, 80, 100];
        assert!(keys.preview_curve(&mut doc.scene, target, 10, before.axis, curve));
        assert!(!keys.preview_curve(&mut doc.scene, target, 10, before.axis, curve));
        assert!(!keys.preview_curve(&mut doc.scene, target, 12, before.axis, curve));
        assert_eq!(address, doc.scene.camera.as_ptr());
        let mut expected = original.clone();
        expected[1].curves[4] = curve;
        assert_eq!(doc.scene.camera, expected);
        doc.commit(before);
        doc.history(false);
        assert_eq!(doc.scene.camera, original);
    }

    #[test]
    fn graph_region_limits_only_include_selected_knots() {
        let mut s = scene::blank();
        s.camera = vec![
            camera(0, -20.),
            camera(1, -95.),
            camera(5, -10.),
            camera(99_000, -60.),
        ];
        let mut d = Document::new(s, None);
        d.choose(Target::Camera);
        let keys = d.keys();
        let mut chosen = Selection::from([0, 5, 99_000]);
        assert_eq!(keys.selected_limits(&chosen, 6), Some((-60., -10.)));
        assert_eq!(keys.selected_limits(&chosen, usize::MAX), None);
        chosen.insert(2);
        assert_eq!(keys.selected_limits(&chosen, 6), None);
    }

    #[test]
    fn graph_framing_crops_weight_bounds_and_includes_visible_reference_peak() {
        use crate::motion::{Actor, FaceKey};
        let keys: Vec<_> = [(0, 0.), (10, 0.4), (11, 0.46), (12, 0.4), (22, 1.)]
            .into_iter().map(|(frame, value)| FaceKey { frame, value }).collect();
        let mut s = scene::blank();
        let mut actor = Actor { model: Default::default(), motion: Default::default(), accessory: vec![] };
        actor.motion.faces.insert("あ".into(), keys);
        s.actors.push(actor);
        let mut d = Document::new(s, None);
        d.choose(Target::Face(0, "あ".into()));
        d.graph.left = 10.25;
        d.graph.span = 1.5;
        d.timeline.reference = Some(Reference {
            source: d.target.clone(), axis: 0, keys: d.keys(), holds: Default::default(),
        });
        d.scene.actors[0].motion.faces.get_mut("あ").unwrap()[2].value = 0.41;
        d.fit_visible_graph_values();
        assert!((d.graph.min - 0.3825).abs() < 1e-5);
        assert!((d.graph.max - 0.48).abs() < 1e-5);
        d.timeline.hide_reference = true;
        d.fit_visible_graph_values();
        assert!((d.graph.max - 0.43).abs() < 1e-5);
        d.fit_graph_axes();
        assert!(d.graph.min < 0. && d.graph.max > 1.);
    }

    #[test]
    fn reference_between_two_keys_stays_visible() {
        let mut scene = scene::blank();
        scene.camera = vec![camera(0, -150.), camera(80, -150.)];
        let mut d = Document::new(scene, None);
        d.timeline.mode = crate::sheet::Mode::Graph;
        d.choose(Target::Camera);
        d.axis = 6;
        d.timeline.solo = true;
        d.timeline.reference = Some(Reference {
            holds: Default::default(),
            source: Target::Camera,
            axis: d.axis,
            keys: d.keys(),
        });
        d.scene.camera = vec![camera(0, -20.), camera(80, -20.)];
        d.graph.left = 30.;
        d.graph.span = 20.;
        d.fit_graph_axes();
        let reference = d
            .timeline
            .reference
            .as_ref()
            .unwrap()
            .keys
            .components(40., false)[6];
        assert!(d.graph.min < reference && d.graph.max > reference);
        d.timeline.normalized = true;
        d.fit_graph_axes();
        assert!((0.0..=1.).contains(&d.level(6, reference)));
    }
}
