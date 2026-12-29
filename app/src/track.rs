//! Graph editing in frame order. A key owns all its channels and the
//! interpolation of the segment ending at that frame.
use crate::motion::{AccessoryKey, BoneKey, CameraKey, FaceKey, LightKey, Scene};
use crate::scene::{self, LINE};
use crate::physics::WindKey;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum Target {
    Camera,
    Light,
    Wind,
    Bone(usize, String),
    Face(usize, String),
    Accessory(usize),
}

#[derive(Clone, Debug)]
pub enum Keys {
    Camera(Vec<CameraKey>),
    Light(Vec<LightKey>),
    Wind(Vec<WindKey>),
    Bone(Vec<BoneKey>),
    Face(Vec<FaceKey>),
    Accessory(Vec<AccessoryKey>),
}

pub(crate) struct KeyValueChange {
    pub(crate) frame: u32,
    pub(crate) before: f32,
    pub(crate) after: f32,
}

// Queries used by the transport and property inspector must not materialize
// owned Keys or a second array of frame numbers on each repaint.
macro_rules! read_lane {
    ($target:expr, $scene:expr, $fn:ident $(, $arg:expr)*) => {
        match $target {
            Target::Camera => $fn(&$scene.camera, $($arg),*),
            Target::Light => $fn(&$scene.lights, $($arg),*),
            Target::Wind => $fn(&$scene.wind, $($arg),*),
            Target::Accessory(i) => $fn($scene.actors.get(*i).map_or(&[][..], |a| a.accessory.as_slice()), $($arg),*),
            Target::Bone(i,n) => $fn($scene.actors.get(*i).and_then(|a| a.motion.bones.get(n)).map_or(&[][..], Vec::as_slice), $($arg),*),
            Target::Face(i,n) => $fn($scene.actors.get(*i).and_then(|a| a.motion.faces.get(n)).map_or(&[][..], Vec::as_slice), $($arg),*),
        }
    }
}
/// A row has one common key height. Only the adjacent times in screen
/// order can be nearest, even when many frames occupy one pixel.
pub(crate) fn frame_neighbors<T>(
    lane: &[T], before: impl Fn(u32) -> bool, time: impl Fn(&T) -> u32,
) -> [Option<u32>; 2] {
    let at = lane.partition_point(|key| before(time(key)));
    [lane[..at].last().map(&time), lane.get(at).map(time)]
}

/// Read a bounded selection directly from a sorted channel. For a few
/// disjoint columns, search those times instead of walking all the gaps.
pub(crate) fn select_frames_in<T>(
    lane: &[T], from: u32, to: u32, times: Option<&Selection>, frame: impl Fn(&T) -> u32,
) -> Selection {
    if from > to {
        return Selection::new();
    }
    let start = lane.partition_point(|k| frame(k) < from);
    let end = lane.partition_point(|k| frame(k) <= to);
    let range = &lane[start..end];
    match times {
        Some(times) if times.len().saturating_mul(4) < range.len() => times.range(from..=to)
            .copied().filter(|f| range.binary_search_by_key(f, &frame).is_ok()).collect(),
        Some(times) => range.iter().map(frame).filter(|f| times.contains(f)).collect(),
        None => range.iter().map(frame).collect(),
    }
}
/// Test the destination against stationary keys only. A continuous block
/// vacates its whole source range, so only the leading edge can collide.
pub(crate) fn shift_conflict_in<T>(
    lane: &[T], selected: &Selection, delta: i32, frame: impl Fn(&T) -> u32,
) -> Option<u32> {
    if delta == 0 || lane.is_empty() || selected.len() == lane.len() { return None; }
    let (&first, &last) = (selected.first()?, selected.last()?);
    if last - first == (selected.len() - 1) as u32 {
        let first = i64::from(first);
        let last = i64::from(last);
        let delta = i64::from(delta);
        let (lo, hi) = if delta > 0 {
            ((first + delta).max(last + 1), last + delta)
        } else {
            (first + delta, (last + delta).min(first - 1))
        };
        let i = lane.partition_point(|key| i64::from(frame(key)) < lo);
        return lane.get(i).map(frame).filter(|&f| i64::from(f) <= hi);
    }
    // Destinations are ordered as well. Skip vacated keys in a single
    // pass even for disjoint selections; never traverse the gaps in a lane.
    let mut vacated = selected.iter().copied().peekable();
    for source in selected {
        let Some(dst) = source.checked_add_signed(delta) else { continue };
        while vacated.peek().is_some_and(|&f| f < dst) { vacated.next(); }
        if vacated.peek() != Some(&dst) && lane.binary_search_by_key(&dst, &frame).is_ok() {
            return Some(dst);
        }
    }
    None
}

// Only materialise the initial view while sampling or inserting the very
// first key. Selection, import collisions and history see the true empty row.
fn initial_camera(scene: &Scene, frame: u32) -> Option<CameraKey> {
    if scene.rig.camera != 0 { return None; }
    let framing = scene.rig.framing?;
    Some(CameraKey {
        target: framing.target, distance: framing.distance, rotation: framing.rotation,
        ..CameraKey::sample(&[], frame as f32)
    })
}

impl Target {
    /// Fit directly from the selected row. Resolve the model and channel once
    /// for the entire pass, even when all the keys are within the viewport.
    pub(crate) fn visit_graph_range(
        &self,
        scene: &Scene,
        left: f32,
        span: f32,
        speed: bool,
        holds: &crate::graph::BoneHolds,
        mut visit: impl FnMut([f32; 8]),
    ) {
        if *self == Target::Camera && scene.camera.is_empty() {
            visit(self.graph_values(scene, left, speed));
            return;
        }
        let end = scene.end as f32;
        let bone = matches!(self, Self::Bone(..));
        fn sample<T: Channel>(
            lane: &[T],
            range: (f32, f32, f32),
            speed: bool,
            bone: bool,
            holds: &crate::graph::BoneHolds,
            visit: &mut impl FnMut([f32; 8]),
        ) {
            let (left, span, end) = range;
            let right = left + span;
            let mut include = |at, local: &[T]| {
                visit(holds.sample(at, speed, end, |t, v| {
                    // A parent switch can redirect the read to another key.
                    graph_components(if t == at { local } else { lane }, t, v, bone, end)
                }));
            };
            let steps = if speed { 500 } else { 84 };
            for j in 0..=steps {
                include((left + span * j as f32 / steps as f32).clamp(0., end), lane);
            }
            visit_knots(lane, left, right, |i, f| {
                let t = f as f32;
                // Both the knot and the velocity probes (±0.15 F plus the
                // derivative radius) are within one frame of this key. Use
                // its immediate neighbours instead of searching the full
                // lane again. Keep the original tie rule for duplicate keys.
                let local = if (i > 0 && lane[i - 1].frame() == f)
                    || lane.get(i + 1).is_some_and(|next| next.frame() == f)
                    || f > 1_000_000
                {
                    lane
                } else {
                    &lane[i.saturating_sub(1)..(i + 2).min(lane.len())]
                };
                include(t, local);
                if speed {
                    // At a knot the derivative averages adjacent segments.
                    // Retain peaks on both sides of short opposing segments.
                    for near in [t - 0.15, t + 0.15] {
                        if (left..=right).contains(&near) {
                            include(near, local);
                        }
                    }
                }
            });
        }
        read_lane!(self, scene, sample, (left, span, end), speed, bone, holds, &mut visit)
    }
    pub(crate) fn values_at(&self, scene: &Scene, frame: u32) -> [f32; 8] {
        self.sample_values(scene, frame as f32)
    }
    pub(crate) fn sample_values(&self, scene: &Scene, frame: f32) -> [f32; 8] {
        self.graph_values(scene, frame, false)
    }
    /// MMD stores the incoming interpolation on the right-hand key.
    /// The first key has no incoming interval, so selecting it alone shows
    /// the first real segment. No key is inserted at an in-between cursor.
    pub(crate) fn curve_segment(
        &self,
        scene: &Scene,
        frame: u32,
        picked: &Selection,
    ) -> Option<(u32, u32)> {
        if self.curve_mask() == 0 {
            return None;
        }
        fn segment<K: Channel>(keys: &[K], frame: u32, picked: &Selection) -> Option<(u32, u32)> {
            if keys.len() < 2 {
                return None;
            }
            let mut focus = if picked.contains(&frame) {
                frame
            } else {
                picked.first().copied().unwrap_or(frame)
            };
            if focus == keys[0].frame() && picked.len() > 1 {
                focus = picked
                    .range((std::ops::Bound::Excluded(focus), std::ops::Bound::Unbounded))
                    .next()
                    .copied()
                    .unwrap_or(focus);
            }
            let right = keys
                .partition_point(|k| k.frame() < focus)
                .clamp(1, keys.len() - 1);
            Some((keys[right - 1].frame(), keys[right].frame()))
        }
        read_lane!(self, scene, segment, frame, picked)
    }
    // A group move preserves order within the selection, but can cross
    // stationary keys. Find the closer of those two potential neighbours
    // without sorting or copying the whole track for a preview.
    pub(crate) fn incoming_start(
        &self, scene: &Scene, picked: &Selection, source: u32, shift: i32,
    ) -> Option<u32> {
        if shift == 0 { return self.adjacent(scene, source, false); }
        let end = source.checked_add_signed(shift)?;
        let moved = picked.range(..source).next_back().and_then(|f| f.checked_add_signed(shift));
        fn previous<K: Channel>(keys: &[K], end: u32, picked: &Selection, moved: Option<u32>) -> Option<u32> {
            let at = keys.partition_point(|k| k.frame() < end);
            for key in keys[..at].iter().rev() {
                let f = key.frame();
                if moved.is_some_and(|lo| f <= lo) { break; }
                if !picked.contains(&f) { return Some(f); }
            }
            moved
        }
        read_lane!(self, scene, previous, end, picked, moved)
    }

    pub(crate) fn first_is_picked(&self, scene: &Scene, picked: &Selection, shift: i32) -> bool {
        let Some(&first) = picked.first() else { return false };
        if shift == 0 { return self.keyed_span(scene).is_some_and(|(f, _)| f == first); }
        self.incoming_start(scene, picked, first, shift).is_none()
    }

    // Return the displayed endpoints and the original owner of the curve.
    // For a lone first key the graph edits the next incoming interval.
    pub(crate) fn preview_segment(
        &self, scene: &Scene, frame: u32, picked: &Selection, shift: i32,
    ) -> Option<((u32, u32), u32)> {
        if shift == 0 || picked.is_empty() {
            let pair = self.curve_segment(scene, frame, picked)?;
            return Some((pair, pair.1));
        }
        if self.curve_mask() == 0 { return None; }
        let mut source = frame.checked_add_signed(-shift).filter(|f| picked.contains(f))
            .unwrap_or(*picked.first()?);
        let mut end = source.checked_add_signed(shift)?;
        if let Some(start) = self.incoming_start(scene, picked, source, shift) {
            return Some(((start, end), source));
        }
        if let Some(&second) = picked.iter().nth(1) {
            source = second;
            end = second.checked_add_signed(shift)?;
            let start = self.incoming_start(scene, picked, source, shift)?;
            return Some(((start, end), source));
        }
        let mut next = self.adjacent(scene, end, true)?;
        if next == source { next = self.adjacent(scene, next, true)?; }
        Some(((end, next), next))
    }

    pub(crate) fn curve_mask(&self) -> u8 {
        match self {
            Self::Camera => 0b11_1111,
            Self::Bone(..) | Self::Accessory(_) => 0b1111,
            _ => 0,
        }
    }
    pub(crate) fn curve_lane(&self, axis: usize) -> Option<usize> {
        let lane = interpolation_lane(matches!(self, Self::Camera), axis)?;
        (self.curve_mask() & (1 << lane) != 0).then_some(lane)
    }
    pub(crate) fn transform_curves(
        &self,
        scene: &mut Scene,
        selection: &Selection,
        mask: u8,
        transform: impl Fn(usize, [u8; 4]) -> [u8; 4],
    ) -> bool {
        match self {
            Self::Camera => update_curves(&mut scene.camera, selection, mask, transform),
            Self::Bone(actor, name) => scene.actors.get_mut(*actor)
                .and_then(|a| a.motion.bones.get_mut(name))
                .is_some_and(|keys| update_curves(keys, selection, mask, transform)),
            Self::Accessory(actor) => scene.actors.get_mut(*actor)
                .is_some_and(|a| update_curves(&mut a.accessory, selection, mask, transform)),
            _ => false,
        }
    }
    pub(crate) fn curve_at(&self, scene: &Scene, frame: u32, axis: usize) -> Option<[u8; 4]> {
        let lane = self.curve_lane(axis)?;
        self.curves_at(scene, frame)?.get(lane).copied()
    }
    pub(crate) fn curves_at<'a>(&self, scene: &'a Scene, frame: u32) -> Option<&'a [[u8; 4]]> {
        match self {
            Self::Camera => Some(&scene.camera[scene.camera.binary_search_by_key(&frame, Channel::frame).ok()?].curves),
            Self::Bone(i, name) => {
                let keys = scene.actors.get(*i)?.motion.bones.get(name)?;
                Some(&keys[keys.binary_search_by_key(&frame, Channel::frame).ok()?].curves)
            }
            Self::Accessory(i) => {
                let keys = &scene.actors.get(*i)?.accessory;
                Some(&keys[keys.binary_search_by_key(&frame, Channel::frame).ok()?].curves)
            }
            _ => None,
        }
    }
    pub(crate) fn has_key(&self, scene: &Scene, frame: u32) -> bool {
        fn has<K: Channel>(lane: &[K], frame: u32) -> bool {
            lane.binary_search_by_key(&frame, Channel::frame).is_ok()
        }
        read_lane!(self, scene, has, frame)
    }
    /// A move vacates its source keys. Only keys outside the selection can
    /// block the destination. Look up the channel once for the whole drag step.
    pub(crate) fn shift_conflict(&self, scene: &Scene, selected: &Selection, delta: i32) -> Option<u32> {
        fn hit<K: Channel>(lane: &[K], selected: &Selection, delta: i32) -> Option<u32> {
            shift_conflict_in(lane, selected, delta, Channel::frame)
        }
        read_lane!(self, scene, hit, selected, delta)
    }
    pub(crate) fn select_frames(
        &self, scene: &Scene, from: u32, to: u32, times: Option<&Selection>,
    ) -> Selection {
        read_lane!(self, scene, select_frames_in, from, to, times, Channel::frame)
    }
    pub(crate) fn count_in(&self, scene: &Scene, lo: u32, hi: u32) -> usize {
        fn count<K: Channel>(keys: &[K], lo: u32, hi: u32) -> usize {
            let first = keys.partition_point(|k| k.frame() < lo);
            keys[first..].partition_point(|k| k.frame() <= hi)
        }
        read_lane!(self, scene, count, lo, hi)
    }
    pub(crate) fn selected_bounds(&self, scene: &Scene, frames: &Selection, axis: usize) -> Option<(f32, f32)> {
        if axis >= self.labels().len() || frames.is_empty() {
            return None;
        }
        read_lane!(self, scene, selected_bounds, frames, axis)
    }
    // Read the result back through the channel just as the graph will after
    // commit. In particular, bone angles can wrap when stored as a quaternion.
    pub(crate) fn preview_key_values(
        &self, scene: &Scene, frames: &Selection, axis: usize, modify: impl Fn(f32) -> f32,
    ) -> Vec<KeyValueChange> {
        fn preview<K: Channel>(
            lane: &[K], frames: &Selection, axis: usize, modify: impl Fn(f32) -> f32,
        ) -> Vec<KeyValueChange> {
            let mut changes = Vec::with_capacity(frames.len());
            for_selected(lane, frames, 0, 0, |key| {
                let before = key.value(axis);
                let mut changed = key.clone();
                changed.set(axis, modify(before));
                changes.push(KeyValueChange { frame: key.frame(), before, after: changed.value(axis) });
            });
            changes
        }
        read_lane!(self, scene, preview, frames, axis, modify)
    }
    pub(crate) fn same_key_value(&self, scene: &Scene, frame: u32, axis: usize, value: f32) -> bool {
        fn same<K: Channel + PartialEq>(lane: &[K], f: u32, axis: usize, value: f32) -> bool {
            let Ok(i) = lane.binary_search_by_key(&f, Channel::frame) else {
                return false;
            };
            if lane[i].value(axis) == value {
                return true;
            }
            // Compare the effective result after channel-specific clamping.
            let mut changed = lane[i].clone();
            changed.set(axis, value);
            changed == lane[i]
        }
        axis < self.labels().len() && read_lane!(self, scene, same, frame, axis, value)
    }
    pub(crate) fn adjacent(&self, scene: &Scene, frame: u32, next: bool) -> Option<u32> {
        fn neighbor<K: Channel>(lane: &[K], frame: u32, next: bool) -> Option<u32> {
            let at = if next {
                lane.partition_point(|k| k.frame() <= frame)
            } else {
                lane.partition_point(|k| k.frame() < frame).checked_sub(1)?
            };
            lane.get(at).map(Channel::frame)
        }
        read_lane!(self, scene, neighbor, frame, next)
    }
    /// In one sheet row all keys share the same Y coordinate. Only the two
    /// neighbors of the pointer in screen order can be the closest key.
    pub(crate) fn bracketing_frames(
        &self, scene: &Scene, before: impl Fn(u32) -> bool,
    ) -> [Option<u32>; 2] {
        fn neighbors<K: Channel>(lane: &[K], before: impl Fn(u32) -> bool) -> [Option<u32>; 2] {
            frame_neighbors(lane, before, Channel::frame)
        }
        read_lane!(self, scene, neighbors, before)
    }
    pub fn caption(&self, scene: &Scene) -> String {
        match self {
            Self::Camera => "カメラ".into(),
            Self::Light => "ライト".into(),
            Self::Wind => "風".into(),
            Self::Accessory(i) => scene
                .actors
                .get(*i)
                .map(|a| a.model.name.clone())
                .unwrap_or_default(),
            Self::Bone(_, n) | Self::Face(_, n) => n.clone(),
        }
    }

    /// Borrow only the visible range when painting a dense sheet. Return the
    /// full count separately for the rail, without cloning animation channels.
    pub(crate) fn keyed_span(&self, s: &Scene) -> Option<(u32, u32)> {
        fn endpoints<K: Channel>(lane: &[K]) -> Option<(u32, u32)> {
            Some((lane.first()?.frame(), lane.last()?.frame()))
        }
        read_lane!(self, s, endpoints)
    }
    pub fn frames_in(&self, s: &Scene, from: u32, through: u32) -> (usize, Vec<u32>) {
        self.frame_page(s, from, through, usize::MAX)
    }
    pub(crate) fn frame_page(
        &self,
        s: &Scene,
        from: u32,
        through: u32,
        limit: usize,
    ) -> (usize, Vec<u32>) {
        fn collect<T: Channel>(lane: &[T], lo: u32, hi: u32, limit: usize) -> (usize, Vec<u32>) {
            if hi < lo {
                return (lane.len(), Vec::new());
            }
            let start = lane.partition_point(|k| k.frame() < lo);
            let end = lane
                .partition_point(|k| k.frame() <= hi)
                .min(start.saturating_add(limit));
            (
                lane.len(),
                lane[start..end].iter().map(Channel::frame).collect(),
            )
        }
        read_lane!(self, s, collect, from, through, limit)
    }

    pub fn frame_count(&self, s: &Scene) -> usize {
        self.frames_in(s, 1, 0).0
    }
    // Convert opacity only for display and input. Keep the stored scalar
    // and suppress a minus sign on values that round to zero.
    pub(crate) fn property_text(&self, axis: usize, value: f32) -> String {
        match (self, axis) {
            (Self::Accessory(_), 6) => format!("{:.4}", if value.abs() < 0.00005 { 0. } else { value }),
            (Self::Accessory(_), 7) | (Self::Wind, 3) => format!("{:.2}%", if value.abs() < 0.00005 { 0. } else { value * 100. }),
            _ => format!("{:.3}", if value.abs() < 0.0005 { 0. } else { value }),
        }
    }
    pub(crate) fn property_input(&self, axis: usize, value: f32) -> f32 {
        match (self, axis) {
            (Self::Accessory(_), 6) => value.clamp(0., 10000.),
            (Self::Accessory(_), 7) | (Self::Wind, 3) => value.clamp(0., 100.) / 100.,
            _ => value,
        }
    }
    pub fn labels(&self) -> &'static [&'static str] {
        match self {
            Self::Camera => &[
                "注視点 X",
                "注視点 Y",
                "注視点 Z",
                "回転 X",
                "回転 Y",
                "回転 Z",
                "距離",
                "画角",
            ],
            Self::Light => &["方向 X", "方向 Y", "方向 Z", "赤", "緑", "青"],
            Self::Wind => &["方向 X", "方向 Y", "方向 Z", "強さ"],
            Self::Bone(..) => &["移動 X", "移動 Y", "移動 Z", "回転 X", "回転 Y", "回転 Z"],
            Self::Face(..) => &["ウェイト"],
            Self::Accessory(..) => &[
                "移動 X",
                "移動 Y",
                "移動 Z",
                "回転 X",
                "回転 Y",
                "回転 Z",
                "拡大率",
                "不透明度",
            ],
        }
    }

    // Walk only selected times. Each match shortens the remaining sorted
    // slice. No need to materialize a million-frame interval for two keys.
    pub fn read_selected(&self, s: &Scene, frames: &Selection) -> Keys {
        fn gather<T: Channel>(lane: &[T], frames: &Selection) -> Vec<T> {
            let mut out = Vec::with_capacity(frames.len().min(lane.len()));
            for_selected(lane, frames, 0, 0, |k| out.push(k.clone()));
            out
        }
        match self {
            Self::Camera => Keys::Camera(gather(&s.camera, frames)),
            Self::Light => Keys::Light(gather(&s.lights, frames)),
            Self::Wind => Keys::Wind(gather(&s.wind, frames)),
            Self::Accessory(i) => Keys::Accessory(
                s.actors
                    .get(*i)
                    .map(|a| gather(&a.accessory, frames))
                    .unwrap_or_default(),
            ),
            Self::Bone(i, n) => Keys::Bone(
                s.actors
                    .get(*i)
                    .and_then(|a| a.motion.bones.get(n))
                    .map(|v| gather(v, frames))
                    .unwrap_or_default(),
            ),
            Self::Face(i, n) => Keys::Face(
                s.actors
                    .get(*i)
                    .and_then(|a| a.motion.faces.get(n))
                    .map(|v| gather(v, frames))
                    .unwrap_or_default(),
            ),
        }
    }

    pub fn count_selected_at(&self, s: &Scene, frames: &Selection, first: u32, at: u32) -> usize {
        let mut count = 0;
        match self {
            Self::Camera => for_selected(&s.camera, frames, first, at, |_| count += 1),
            Self::Light => for_selected(&s.lights, frames, first, at, |_| count += 1),
            Self::Wind => for_selected(&s.wind, frames, first, at, |_| count += 1),
            Self::Accessory(i) => {
                if let Some(a) = s.actors.get(*i) {
                    for_selected(&a.accessory, frames, first, at, |_| count += 1)
                }
            }
            Self::Bone(i, n) => {
                if let Some(v) = s.actors.get(*i).and_then(|a| a.motion.bones.get(n)) {
                    for_selected(v, frames, first, at, |_| count += 1)
                }
            }
            Self::Face(i, n) => {
                if let Some(v) = s.actors.get(*i).and_then(|a| a.motion.faces.get(n)) {
                    for_selected(v, frames, first, at, |_| count += 1)
                }
            }
        }
        count
    }

    pub fn read(&self, s: &Scene) -> Keys {
        match self {
            Self::Camera => Keys::Camera(s.camera.clone()),
            Self::Light => Keys::Light(s.lights.clone()),
            Self::Wind => Keys::Wind(s.wind.clone()),
            Self::Bone(i, name) => Keys::Bone(
                s.actors
                    .get(*i)
                    .and_then(|a| a.motion.bones.get(name))
                    .cloned()
                    .unwrap_or_default(),
            ),
            Self::Face(i, name) => Keys::Face(
                s.actors
                    .get(*i)
                    .and_then(|a| a.motion.faces.get(name))
                    .cloned()
                    .unwrap_or_default(),
            ),
            Self::Accessory(i) => Keys::Accessory(
                s.actors
                    .get(*i)
                    .map(|a| a.accessory.clone())
                    .unwrap_or_default(),
            ),
        }
    }

    // The document already retained the previous track for undo. Edit the
    // live vector without making a second full copy on every inserted key.
    pub(crate) fn insert_key(
        &self,
        s: &mut Scene,
        frame: u32,
        axis: usize,
        value: f32,
        mode: Insertion,
    ) -> Option<()> {
        if frame > LAST_FRAME || axis >= self.labels().len() || !value.is_finite() {
            return None;
        }
        match self {
            Self::Camera => {
                let first = if s.camera.is_empty() { initial_camera(s, frame) } else { None };
                put_sampled_key(&mut s.camera, frame, axis, value, mode, first);
            }
            Self::Light => put_key(&mut s.lights, frame, axis, value, mode),
            Self::Wind => put_key(&mut s.wind, frame, axis, value, mode),
            Self::Accessory(i) => put_key(
                &mut s.actors.get_mut(*i)?.accessory,
                frame,
                axis,
                value,
                mode,
            ),
            Self::Bone(i, n) => {
                let actor = s.actors.get_mut(*i)?;
                // A new single-axis key also records the other five channels.
                // Keep their displayed pose when the parent changes mid-span.
                let pose = actor.motion.bones.get(n).and_then(|keys| {
                    if actor.motion.switches.is_empty() || keys.is_empty()
                        || keys.binary_search_by_key(&frame, Channel::frame).is_ok()
                    {
                        return None;
                    }
                    let slot = actor.model.bones.iter().position(|b| b.name == *n)?;
                    let (pos, rot) = crate::parenting::bone_sample(actor, slot, keys, frame as f32);
                    Some(BoneKey { frame, pos, rot, curves: [LINE; 4], ..Default::default() })
                });
                let keys = actor.motion.bones.entry(n.clone()).or_default();
                put_sampled_key(keys, frame, axis, value, mode, pose);
            }
            Self::Face(i, n) => put_key(
                s.actors
                    .get_mut(*i)?
                    .motion
                    .faces
                    .entry(n.clone())
                    .or_default(),
                frame,
                axis,
                value,
                mode,
            ),
        }
        Some(())
    }

    /// Move the live key buffer into the history slot and install the saved
    /// buffer in its place. A missing row is distinct from an empty VMD row.
    /// The return value describes the row now held by the history slot.
    pub(crate) fn swap_history_keys(
        &self, scene: &mut Scene, saved: &mut Keys, missing: bool,
    ) -> bool {
        fn swap_row<T: Clone>(
            rows: &mut crate::motion::TrackMap<T>, name: &str, keys: &mut Vec<T>, missing: bool,
        ) -> bool {
            if let Some(row) = rows.get_mut(name) {
                // TrackMap detaches the row only when a background snapshot shares it.
                std::mem::swap(row, keys);
                if missing {
                    rows.remove(name);
                }
                false
            } else {
                if !missing {
                    rows.insert(name.to_owned(), std::mem::take(keys));
                }
                true
            }
        }
        match (self, saved) {
            (Self::Camera, Keys::Camera(keys)) => std::mem::swap(&mut scene.camera, keys),
            (Self::Light, Keys::Light(keys)) => std::mem::swap(&mut scene.lights, keys),
            (Self::Wind, Keys::Wind(keys)) => std::mem::swap(&mut scene.wind, keys),
            (Self::Accessory(i), Keys::Accessory(keys)) => {
                if let Some(a) = scene.actors.get_mut(*i) {
                    std::mem::swap(&mut a.accessory, keys);
                }
            }
            (Self::Bone(i, name), Keys::Bone(keys)) => {
                if let Some(a) = scene.actors.get_mut(*i) {
                    return swap_row(&mut a.motion.bones, name, keys, missing);
                }
            }
            (Self::Face(i, name), Keys::Face(keys)) => {
                if let Some(a) = scene.actors.get_mut(*i) {
                    return swap_row(&mut a.motion.faces, name, keys, missing);
                }
            }
            _ => debug_assert!(false, "mismatched history track"),
        }
        false
    }

    pub fn write(&self, s: &mut Scene, keys: Keys) {
        match (self, keys) {
            (Self::Camera, Keys::Camera(v)) => s.camera = v,
            (Self::Light, Keys::Light(v)) => s.lights = v,
            (Self::Wind, Keys::Wind(v)) => s.wind = v,
            (Self::Bone(i, name), Keys::Bone(v)) => {
                if let Some(a) = s.actors.get_mut(*i) {
                    a.motion.bones.insert(name.clone(), v);
                }
            }
            (Self::Face(i, name), Keys::Face(v)) => {
                if let Some(a) = s.actors.get_mut(*i) {
                    a.motion.faces.insert(name.clone(), v);
                }
            }
            (Self::Accessory(i), Keys::Accessory(v)) => {
                if let Some(a) = s.actors.get_mut(*i) {
                    a.accessory = v;
                }
            }
            _ => {}
        }
    }
}

const LAST_FRAME: u32 = 1_000_000;
fn interpolation_lane(camera: bool, axis: usize) -> Option<usize> {
    match axis {
        0..=2 => Some(axis),
        3..=5 => Some(3),
        6..=7 if camera => Some(axis - 2),
        _ => None,
    }
}
type Selection = BTreeSet<u32>;

// Share the authored values between the graph box and the numeric key editor.
fn selected_bounds<K: Channel>(lane: &[K], frames: &Selection, axis: usize) -> Option<(f32, f32)> {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    let mut count = 0;
    for_selected(lane, frames, 0, 0, |key| {
        let value = key.value(axis);
        lo = lo.min(value);
        hi = hi.max(value);
        count += 1;
    });
    // A stale selection must never expose handles for missing keys.
    (count == frames.len()).then_some((lo, hi))
}

fn update_curves<K: Channel>(
    keys: &mut [K],
    selection: &Selection,
    mask: u8,
    transform: impl Fn(usize, [u8; 4]) -> [u8; 4],
) -> bool {
    let mut changed = false;
    let mut next = 0usize;
    // Selected frames and keys are ordered. Skip gaps without visiting every
    // key when the user adjusts a single interval in a long animation.
    for &frame in selection {
        if keys.get(next).is_some_and(|k| k.frame() < frame) {
            next += keys[next..].partition_point(|k| k.frame() < frame);
        }
        let Some(key) = keys.get_mut(next) else { break };
        if key.frame() != frame {
            continue;
        }
        next += 1;
        for (lane, curve) in key.curves_mut().iter_mut().enumerate() {
            if mask & (1 << lane) == 0 {
                continue;
            }
            let value = transform(lane, *curve).map(|v| v.min(127));
            if value != *curve {
                *curve = value;
                changed = true;
            }
        }
    }
    changed
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Insertion {
    #[default]
    Split,
    Linear,
    Automatic,
}

// PMM/VMD control points are stored on the destination key, in 127ths.
// Split the parametric cubic at x = the requested time, then convert both
// pieces back to their local unit squares before quantizing the result.
pub(crate) fn split_bezier(curve: [u8; 4], time: f32) -> ([u8; 4], [u8; 4]) {
    use glam::Vec2;
    let [ax, ay, bx, by] = curve.map(|v| v.min(127) as f32 / 127.);
    if ax == ay && bx == by {
        return (curve, curve);
    }
    let a = Vec2::new(ax, ay);
    let b = Vec2::new(bx, by);
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..22 {
        let t = (lo + hi) * 0.5;
        let x = 3. * t * (1. - t) * ((1. - t) * ax + t * bx) + t * t * t;
        if x < time { lo = t } else { hi = t }
    }
    let t = (lo + hi) * 0.5;
    let (left, middle, right) = (a * t, a.lerp(b, t), b.lerp(Vec2::ONE, t));
    let (l, r) = (left.lerp(middle, t), middle.lerp(right, t));
    let origin = l.lerp(r, t);
    let pack = |u: Vec2, v: Vec2, span: Vec2| {
        if span.min_element() <= 1e-7 {
            return LINE;
        }
        let (u, v) = (u / span, v / span);
        [u.x, u.y, v.x, v.y].map(|x| (x.clamp(0., 1.) * 127.).round() as u8)
    };
    (
        pack(left, l, origin),
        pack(r - origin, right - origin, Vec2::ONE - origin),
    )
}

fn for_selected<T: Channel>(
    mut lane: &[T],
    frames: &Selection,
    first: u32,
    at: u32,
    mut visit: impl FnMut(&T),
) {
    for f in frames {
        let target = at + (*f - first);
        if lane.first().is_some_and(|k| k.frame() < target) {
            lane = &lane[lane.partition_point(|k| k.frame() < target)..];
        }
        let Some((key, tail)) = lane.split_first() else {
            break;
        };
        if key.frame() == target {
            visit(key);
            lane = tail;
        }
    }
}

pub(crate) trait Channel: Clone {
    const CAMERA: bool = false;
    fn frame(&self) -> u32;
    fn set_frame(&mut self, frame: u32);
    fn sample(keys: &[Self], f: f32) -> Self;
    fn value(&self, axis: usize) -> f32;
    fn components(&self) -> [f32; 8] {
        std::array::from_fn(|axis| self.value(axis))
    }
    fn set(&mut self, axis: usize, value: f32);
    fn curves_mut(&mut self) -> &mut [[u8; 4]] {
        &mut []
    }
}

macro_rules! frame_access {
    () => {
        fn frame(&self) -> u32 {
            self.frame
        }
        fn set_frame(&mut self, frame: u32) {
            self.frame = frame;
        }
    };
}

impl Channel for CameraKey {
    const CAMERA: bool = true;
    frame_access!();
    fn curves_mut(&mut self) -> &mut [[u8; 4]] {
        &mut self.curves
    }
    fn sample(keys: &[Self], f: f32) -> Self {
        let c = scene::Camera::default();
        let mut key = Self {
            frame: f as u32,
            parent: None,
            target: c.target,
            rotation: c.rotation,
            distance: c.distance,
            fov: c.fov,
            perspective: c.perspective,
            mmd_ortho: c.mmd_ortho,
            curves: [LINE; 6],
            ..Default::default()
        };
        if let Some((a, b, t)) = scene::between(keys, f, |k| k.frame) {
            let t = if b.frame == a.frame.saturating_add(1) {
                0.
            } else {
                t
            };
            let [x, y, z, r, d, l] = b.curves.map(|p| scene::ease(p, t));
            key.target = a.target + (b.target - a.target) * glam::Vec3::new(x, y, z);
            key.rotation = a.rotation.lerp(b.rotation, r);
            key.distance = a.distance + (b.distance - a.distance) * d;
            key.fov = a.fov + (b.fov - a.fov) * l;
            key.perspective = a.perspective;
            key.mmd_ortho = a.mmd_ortho;
            key.parent = a.parent;
            key.mount = a.mount;
        }
        key
    }
    fn value(&self, axis: usize) -> f32 {
        match axis {
            0..=2 => self.target[axis],
            3..=5 => self.rotation[axis - 3].to_degrees(),
            6 => self.distance,
            7 => self.fov,
            _ => 0.,
        }
    }
    fn set(&mut self, axis: usize, value: f32) {
        match axis {
            0..=2 => self.target[axis] = value,
            3..=5 => self.rotation[axis - 3] = value.to_radians(),
            6 => self.distance = value,
            7 => self.fov = value.clamp(1., 179.),
            _ => {}
        }
    }
}

impl Channel for BoneKey {
    frame_access!();
    fn components(&self) -> [f32; 8] {
        let angles = scene::angles(self.rot);
        [self.pos.x, self.pos.y, self.pos.z, angles.x.to_degrees(),
            angles.y.to_degrees(), angles.z.to_degrees(), 0., 0.]
    }
    fn curves_mut(&mut self) -> &mut [[u8; 4]] {
        &mut self.curves
    }
    fn sample(keys: &[Self], f: f32) -> Self {
        let (pos, rot) = scene::bone(keys, f);
        Self {
            frame: f as u32,
            pos,
            rot,
            curves: [LINE; 4],
            ..Default::default()
        }
    }
    fn value(&self, axis: usize) -> f32 {
        match axis {
            0..=2 => self.pos[axis],
            3..=5 => scene::angles(self.rot)[axis - 3].to_degrees(),
            _ => 0.,
        }
    }
    fn set(&mut self, axis: usize, value: f32) {
        match axis {
            0..=2 => self.pos[axis] = value,
            3..=5 => {
                let mut angles = scene::angles(self.rot);
                if angles[axis - 3].to_degrees() != value {
                    angles[axis - 3] = value.to_radians();
                    self.rot = scene::rotate(angles);
                }
            }
            _ => {}
        }
    }
}

impl Channel for FaceKey {
    frame_access!();
    fn sample(keys: &[Self], f: f32) -> Self {
        Self {
            frame: f as u32,
            value: scene::face(keys, f),
        }
    }
    fn value(&self, _: usize) -> f32 {
        self.value
    }
    fn set(&mut self, _: usize, value: f32) {
        self.value = value.clamp(0., 1.);
    }
}

impl Channel for WindKey {
    frame_access!();
    fn sample(keys: &[Self], f: f32) -> Self {
        WindKey::at(keys, f, Self::default())
    }
    fn value(&self, axis: usize) -> f32 {
        match axis {
            0..=2 => self.direction[axis],
            // Percent channels use fractions in the graph, percentages in the solver.
            3 => self.strength / 100.,
            _ => 0.,
        }
    }
    fn set(&mut self, axis: usize, value: f32) {
        match axis {
            0..=2 => self.direction[axis] = value.clamp(-1000., 1000.),
            3 => self.strength = value.clamp(0., 1.) * 100.,
            _ => {}
        }
    }
}
impl Channel for LightKey {
    frame_access!();
    fn sample(keys: &[Self], f: f32) -> Self {
        let (direction, color) = match scene::between(keys, f, |k| k.frame) {
            Some((a, b, t)) => (a.direction.lerp(b.direction, t), a.color.lerp(b.color, t)),
            None => {
                let c = scene::Camera::default();
                (c.light, c.color)
            }
        };
        Self {
            frame: f as u32,
            direction,
            color,
        }
    }
    fn value(&self, axis: usize) -> f32 {
        match axis {
            0..=2 => self.direction[axis],
            3..=5 => self.color[axis - 3],
            _ => 0.,
        }
    }
    fn set(&mut self, axis: usize, value: f32) {
        match axis {
            0..=2 => self.direction[axis] = value,
            3..=5 => self.color[axis - 3] = value.clamp(0., 1.),
            _ => {}
        }
    }
}

impl Channel for AccessoryKey {
    frame_access!();
    fn curves_mut(&mut self) -> &mut [[u8; 4]] {
        &mut self.curves
    }
    fn sample(keys: &[Self], f: f32) -> Self {
        let frame = f as u32;
        if let Some((a, b, t)) = scene::between(keys, f, |k| k.frame) {
            let (pos, rotation, r) = scene::accessory_motion(a, b, t);
            Self {
                frame,
                pos,
                rotation: scene::accessory_angles(a.rotation, rotation, r),
                incoming: (frame == a.frame).then_some(a.incoming).flatten(),
                curves: [LINE; 4],
                scale: a.scale + (b.scale - a.scale) * t,
                opacity: a.opacity + (b.opacity - a.opacity) * t,
                hidden: a.hidden,
                parent: a.parent,
                shadow: a.shadow,
            }
        } else {
            Self {
                frame,
                scale: 1.,
                opacity: 1.,
                ..Self::default()
            }
        }
    }
    fn value(&self, axis: usize) -> f32 {
        match axis {
            0..=2 => self.pos[axis],
            3..=5 => self.rotation[axis - 3].to_degrees(),
            6 => self.scale,
            7 => self.opacity,
            _ => 0.,
        }
    }
    fn set(&mut self, axis: usize, value: f32) {
        match axis {
            0..=2 => self.pos[axis] = value,
            3..=5 => self.rotation[axis - 3] = value.to_radians(),
            6 => self.scale = value.clamp(0., 10000.),
            7 => self.opacity = value.clamp(0., 1.),
            _ => {}
        }
    }
}

fn put_key<K: Channel>(keys: &mut Vec<K>, f: u32, axis: usize, value: f32, mode: Insertion) {
    put_sampled_key(keys, f, axis, value, mode, None);
}

fn insert_sample<K: Channel>(keys: &mut Vec<K>, i: usize, mut key: K, mode: Insertion) {
    if mode == Insertion::Split && i > 0 && i < keys.len() {
        let from = keys[i - 1].frame();
        let fraction = (key.frame() - from) as f32 / (keys[i].frame() - from) as f32;
        for (left, right) in key.curves_mut().iter_mut().zip(keys[i].curves_mut()) {
            (*left, *right) = split_bezier(*right, fraction);
        }
    }
    keys.insert(i, key);
}

pub(crate) fn put_camera_mount(keys: &mut Vec<CameraKey>, key: CameraKey, mode: Insertion) {
    match keys.binary_search_by_key(&key.frame, Channel::frame) {
        Ok(i) => {
            keys[i].parent = key.parent;
            keys[i].mount = key.mount;
        }
        Err(i) => insert_sample(keys, i, key, mode),
    }
}

// PMM and VMD have a single local pose per key. Supply the incoming
// endpoint at the preceding integer frame in the exported copy only.
pub(crate) fn accessory_export_keys(keys: &[AccessoryKey]) -> std::borrow::Cow<'_, [AccessoryKey]> {
    if !keys.windows(2).any(accessory_needs_boundary) {
        return std::borrow::Cow::Borrowed(keys);
    }
    let mut out = Vec::with_capacity(keys.len());
    for pair in keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        out.push(a.clone());
        if accessory_needs_boundary(pair) {
            let mut previous = accessory_at(pair, b.frame - 1);
            let t = (previous.frame - a.frame) as f32 / (b.frame - a.frame) as f32;
            previous.curves = b.curves.map(|curve| split_bezier(curve, t).0);
            out.push(previous);
        }
    }
    out.push(keys.last().unwrap().clone());
    std::borrow::Cow::Owned(out)
}

pub(crate) fn accessory_needs_boundary(pair: &[AccessoryKey]) -> bool {
    pair[1].incoming.is_some() && pair[0].parent != pair[1].parent
        && pair[1].frame.saturating_sub(pair[0].frame) > 1
}

pub(crate) fn accessory_vmd_note(english: bool) -> &'static str {
    if english {
        "VMD saves local position and rotation only. Parent links, size and opacity stay in the project. A key may be added just before a parent switch to preserve the preceding motion."
    } else {
        "VMDには親から見た位置と回転のみを保存します。外部親、拡大率、不透明度は作品に残ります。追従を切り替える直前の動きを保つため、前のフレームにキーを追加することがあります。"
    }
}

pub(crate) fn accessory_at(keys: &[AccessoryKey], frame: u32) -> AccessoryKey {
    match keys.binary_search_by_key(&frame, Channel::frame) {
        Ok(i) => keys[i].clone(),
        Err(_) => AccessoryKey::sample(keys, frame as f32),
    }
}

// A staged pose is a single sample. Split the live destination curves at
// commit time so the outgoing half survives as well as the incoming half.
pub(crate) fn put_accessory_frame(keys: &mut Vec<AccessoryKey>, mut key: AccessoryKey) {
    if key.frame > 0 && keys.first().is_some_and(|start| start.frame >= key.frame) {
        let anchor = accessory_at(keys, 0);
        keys.insert(0, anchor);
    }
    match keys.binary_search_by_key(&key.frame, Channel::frame) {
        Ok(i) => {
            key.curves = keys[i].curves;
            keys[i] = key;
        }
        Err(i) => {
            key.curves = [LINE; 4];
            insert_sample(keys, i, key, Insertion::Split);
        }
    }
}

fn put_sampled_key<K: Channel>(
    keys: &mut Vec<K>, f: u32, axis: usize, value: f32, mode: Insertion, pose: Option<K>,
) {
    let index = match keys.binary_search_by_key(&f, Channel::frame) {
        Ok(i) => {
            keys[i].set(axis, value);
            i
        }
        Err(i) => {
            let mut key = pose.unwrap_or_else(|| K::sample(keys, f as f32));
            key.set(axis, value);
            insert_sample(keys, i, key, mode);
            i
        }
    };
    if mode == Insertion::Automatic && keys[index].curves_mut().len() == 4 {
        for end in index.saturating_sub(1).max(1)..=(index + 2).min(keys.len() - 1) {
            let shoulder = end + 1 == index || end == index + 2;
            for lane in 0..3 {
                let delta = |n: usize| keys[n].value(lane) - keys[n - 1].value(lane);
                let value = delta(end);
                let enter = end > 1 && delta(end - 1) * value > 0.;
                let leave = end + 1 < keys.len() && delta(end + 1) * value > 0.;
                const IN: [u8; 4] = [53, 0, 127, 127];
                const OUT: [u8; 4] = [0, 0, 74, 127];
                const EASE: [u8; 4] = [53, 0, 74, 127];
                let curve = &mut keys[end].curves_mut()[lane];
                if shoulder && ![LINE, IN, OUT, EASE].contains(curve) {
                    continue;
                }
                *curve = if value == 0. {
                    LINE
                } else {
                    match (enter, leave) {
                        (true, true) => LINE,
                        (true, false) => OUT,
                        (false, true) => IN,
                        (false, false) => EASE,
                    }
                };
            }
            if end == index {
                keys[end].curves_mut()[3] = LINE
            }
        }
    }
}

fn paste_keys<K: Channel>(
    dst: &mut Vec<K>,
    source: &[K],
    selection: &Selection,
    at: u32,
) -> Selection {
    let mut additions = Vec::new();
    let mut placed = Selection::new();
    let mut first = None;
    for k in source.iter().filter(|k| selection.contains(&k.frame())) {
        let start = *first.get_or_insert(k.frame());
        let Some(f) = k
            .frame()
            .checked_sub(start)
            .and_then(|df| at.checked_add(df))
        else {
            return Selection::new();
        };
        if f > LAST_FRAME
            || dst.binary_search_by_key(&f, Channel::frame).is_ok()
            || !placed.insert(f)
        {
            return Selection::new();
        }
        let mut key = k.clone();
        key.set_frame(f);
        additions.push(key);
    }
    if !additions.is_empty() {
        dst.extend(additions);
        dst.sort_unstable_by_key(Channel::frame);
    }
    placed
}

macro_rules! with_keys {
    ($keys:expr, $v:ident => $body:expr) => {
        match $keys {
            Keys::Camera($v) => $body,
            Keys::Light($v) => $body,
            Keys::Wind($v) => $body,
            Keys::Bone($v) => $body,
            Keys::Face($v) => $body,
            Keys::Accessory($v) => $body,
        }
    };
}

fn visit_knots<T: Channel>(keys: &[T], left: f32, right: f32, mut visit: impl FnMut(usize, u32)) {
    let begin = keys.partition_point(|k| (k.frame() as f32) < left);
    for (offset, k) in keys[begin..].iter().enumerate() {
        if k.frame() as f32 > right {
            break;
        }
        visit(begin + offset, k.frame());
    }
}

impl Keys {
    fn axes(&self) -> usize {
        match self {
            Self::Camera(_) | Self::Accessory(_) => 8,
            Self::Bone(_) | Self::Light(_) => 6,
            Self::Wind(_) => 4,
            Self::Face(_) => 1,
        }
    }

    pub fn frames(&self) -> Vec<u32> {
        with_keys!(self, v => v.iter().map(Channel::frame).collect())
    }

    /// Visit only the visible knots; a reference track can span the full animation.
    pub(crate) fn visible_frames(&self, left: f32, right: f32, mut visit: impl FnMut(u32)) {
        with_keys!(self, v => visit_knots(v, left, right, |_, f| visit(f)))
    }

    pub fn value(&self, f: f32, axis: usize) -> f32 {
        fn sampled<K: Channel>(v: &[K], f: f32, axis: usize) -> f32 {
            K::sample(v, f).value(axis)
        }
        if axis >= self.axes() || !f.is_finite() {
            return 0.;
        }
        with_keys!(self, v => sampled(v, f, axis))
    }

    /// The transform box encloses the authored knots, including those outside
    /// the viewport. Never resample an interpolated pose for each selected key.
    pub(crate) fn selected_limits(&self, frames: &Selection, axis: usize) -> Option<(f32, f32)> {
        if axis >= self.axes() || frames.is_empty() {
            return None;
        }
        with_keys!(self, v => selected_bounds(v, frames, axis))
    }

    pub(crate) fn seed_camera(&mut self, scene: &Scene, frame: u32) {
        if let Self::Camera(keys) = self && keys.is_empty() && let Some(key) = initial_camera(scene, frame) {
            keys.push(key);
        }
    }
    pub fn put(&mut self, f: u32, axis: usize, value: f32) {
        self.put_mode(f, axis, value, Insertion::Split)
    }
    pub fn put_mode(&mut self, f: u32, axis: usize, value: f32, mode: Insertion) {
        if f > LAST_FRAME || axis >= self.axes() || !value.is_finite() {
            return;
        }
        with_keys!(self, v => put_key(v, f, axis, value,mode))
    }

    /// A translation is one-to-one. Only stationary keys at the destination
    /// can be replaced. Scaling and pasting still use strict validation.
    pub(crate) fn overwritten(&self, selected: &Selection, delta: i32) -> Selection {
        if delta == 0 { return Selection::new(); }
        with_keys!(self, v => selected.iter()
            .filter_map(|f| f.checked_add_signed(delta))
            .filter(|f| !selected.contains(f) && v.binary_search_by_key(f, Channel::frame).is_ok())
            .collect())
    }

    pub fn remove(&mut self, selection: &Selection) {
        with_keys!(self, v => v.retain(|k| !selection.contains(&k.frame)))
    }

    /// A column edit shifts the whole suffix by the same amount. Its order
    /// cannot change, and deleting the interval first leaves no collisions.
    pub(crate) fn shift_columns(&mut self, at: u32, count: u32, insert: bool) -> Option<Selection> {
        fn shift<K: Channel>(lane: &mut Vec<K>, at: u32, n: u32, insert: bool) -> Option<Selection> {
            let first = lane.partition_point(|k| k.frame() < at);
            if insert {
                if let Some(last) = lane.last().filter(|k| k.frame() >= at)
                    && last.frame().checked_add(n)? > LAST_FRAME
                {
                    return None;
                }
            } else {
                let end = at.checked_add(n)?;
                let remove = lane[first..].partition_point(|k| k.frame() < end);
                lane.drain(first..first + remove);
            }
            Some(lane[first..].iter_mut().map(|key| {
                let frame = if insert { key.frame() + n } else { key.frame() - n };
                key.set_frame(frame);
                frame
            }).collect())
        }
        with_keys!(self, v => shift(v, at, count, insert))
    }

    /// Recompute a drag from its immutable undo snapshot. Only the selected
    /// keys are copied. The live lane may already contain an earlier preview.
    pub(crate) fn preview_drag(
        &self,
        scene: &mut Scene,
        target: &Target,
        selected: &Selection,
        current: &Selection,
        axis: usize,
        remap: impl Fn(u32) -> Option<u32>,
        value: Option<impl Fn(f32) -> f32>,
    ) -> Result<Selection, Option<u32>> {
        if selected.is_empty() || selected.len() != current.len() || axis >= self.axes() {
            return Err(None);
        }
        struct Move {
            source: usize,
            old: usize,
            new: usize,
            value: Option<f32>,
        }
        // When selected keys cross unselected keys, close the resulting holes
        // from left to right, then symmetrically from right to left. Adjacent
        // moves may overlap: never shift a crossed key more than once.
        fn slide<T>(keys: &mut [T], moves: &[Move], reverse: bool) {
            let len = keys.len();
            let index = |i| if reverse { len - 1 - i } else { i };
            let step = |i| &moves[if reverse { moves.len() - 1 - i } else { i }];
            let (mut read, mut write, mut skip) = (0, 0, 0);
            for i in 0..moves.len() {
                let m = step(i);
                let (old, new) = (index(m.old), index(m.new));
                if old >= new {
                    continue;
                }
                write = write.max(old);
                read = read.max(old);
                skip = skip.max(i);
                while write < new {
                    while skip < moves.len() && index(step(skip).old) == read {
                        read += 1;
                        skip += 1;
                    }
                    keys.swap(index(write), index(read));
                    write += 1;
                    read += 1;
                }
                write = new + 1;
            }
        }
        fn apply<T: Channel>(
            original: &[T],
            live: &mut [T],
            selected: &Selection,
            current: &Selection,
            axis: usize,
            remap: impl Fn(u32) -> Option<u32>,
            value: Option<impl Fn(f32) -> f32>,
        ) -> Result<Selection, Option<u32>> {
            if original.len() != live.len() {
                return Err(None);
            }
            let mut plan = Vec::with_capacity(selected.len());
            let mut next = Selection::new();
            let mut previous = current.iter().copied().peekable();
            let mut skipped = 0;
            for (&source, &old) in selected.iter().zip(current) {
                let to = remap(source).filter(|&f| f <= LAST_FRAME).ok_or(None)?;
                if next.last().is_some_and(|&last| last >= to) {
                    return Err(Some(to));
                }
                let source = original
                    .binary_search_by_key(&source, Channel::frame)
                    .map_err(|_| None)?;
                let old = live
                    .binary_search_by_key(&old, Channel::frame)
                    .map_err(|_| None)?;
                let pos = match live.binary_search_by_key(&to, Channel::frame) {
                    Ok(_) if !current.contains(&to) => return Err(Some(to)),
                    Ok(i) | Err(i) => i,
                };
                // Rank in the lane with the previous preview removed, plus
                // the number of new destinations strictly before this one.
                while previous.next_if(|&f| f < to).is_some() {
                    skipped += 1;
                }
                let new = pos.checked_sub(skipped).ok_or(None)? + plan.len();
                if new >= live.len() {
                    return Err(None);
                }
                let value = value
                    .as_ref()
                    .map(|edit| edit(original[source].value(axis)));
                if value.is_some_and(|v| !v.is_finite()) {
                    return Err(None);
                }
                next.insert(to);
                plan.push(Move {
                    source,
                    old,
                    new,
                    value,
                });
            }
            // No lane mutation until the entire move, including value edits,
            // has passed validation. Horizontal drags preserve quaternion bits.
            slide(live, &plan, false);
            slide(live, &plan, true);
            for (m, &frame) in plan.into_iter().zip(&next) {
                let mut key = original[m.source].clone();
                key.set_frame(frame);
                if let Some(value) = m.value {
                    key.set(axis, value);
                }
                live[m.new] = key;
            }
            Ok(next)
        }
        match (self, target) {
            (Self::Camera(v), Target::Camera) => {
                apply(v, &mut scene.camera, selected, current, axis, remap, value)
            }
            (Self::Light(v), Target::Light) => {
                apply(v, &mut scene.lights, selected, current, axis, remap, value)
            }
            (Self::Wind(v), Target::Wind) => {
                apply(v, &mut scene.wind, selected, current, axis, remap, value)
            }
            (Self::Accessory(v), Target::Accessory(actor)) => apply(
                v,
                &mut scene.actors.get_mut(*actor).ok_or(None)?.accessory,
                selected,
                current,
                axis,
                remap,
                value,
            ),
            (Self::Face(v), Target::Face(actor, name)) => apply(
                v,
                scene
                    .actors
                    .get_mut(*actor)
                    .and_then(|a| a.motion.faces.get_mut(name))
                    .ok_or(None)?,
                selected,
                current,
                axis,
                remap,
                value,
            ),
            (Self::Bone(v), Target::Bone(actor, name)) => apply(
                v,
                scene
                    .actors
                    .get_mut(*actor)
                    .and_then(|a| a.motion.bones.get_mut(name))
                    .ok_or(None)?,
                selected,
                current,
                axis,
                remap,
                value,
            ),
            _ => Err(None),
        }
    }

    pub fn paste(&mut self, source: &Keys, selection: &Selection, at: u32) -> Selection {
        match (self, source) {
            (Self::Camera(dst), Self::Camera(src)) => paste_keys(dst, src, selection, at),
            (Self::Light(dst), Self::Light(src)) => paste_keys(dst, src, selection, at),
            (Self::Wind(dst), Self::Wind(src)) => paste_keys(dst, src, selection, at),
            (Self::Bone(dst), Self::Bone(src)) => paste_keys(dst, src, selection, at),
            (Self::Face(dst), Self::Face(src)) => paste_keys(dst, src, selection, at),
            (Self::Accessory(dst), Self::Accessory(src)) => paste_keys(dst, src, selection, at),
            _ => Selection::new(),
        }
    }

    // Rotation X/Y/Z share a single timing curve in MMD.
    fn lane(&self, axis: usize) -> Option<usize> {
        match self {
            Self::Camera(_) => interpolation_lane(true, axis),
            Self::Bone(_) | Self::Accessory(_) => interpolation_lane(false, axis),
            _ => None,
        }
    }

    pub fn ease(&mut self, selection: &Selection, axis: usize, curve: [u8; 4]) {
        let Some(lane) = self.lane(axis) else {
            return;
        };
        self.transform_curves(selection, 1 << lane, |_, _| curve);
    }

    pub(crate) fn transform_curves(
        &mut self,
        selection: &Selection,
        mask: u8,
        transform: impl Fn(usize, [u8; 4]) -> [u8; 4],
    ) -> bool {
        match self {
            Self::Camera(keys) => update_curves(keys, selection, mask, transform),
            Self::Bone(keys) => update_curves(keys, selection, mask, transform),
            Self::Accessory(keys) => update_curves(keys, selection, mask, transform),
            _ => false,
        }
    }

    pub fn curve(&self, f: u32, axis: usize) -> Option<[u8; 4]> {
        let lane = self.lane(axis)?;
        match self {
            Self::Camera(v) => {
                Some(v[v.binary_search_by_key(&f, Channel::frame).ok()?].curves[lane])
            }
            Self::Bone(v) => Some(v[v.binary_search_by_key(&f, Channel::frame).ok()?].curves[lane]),
            Self::Accessory(v) => {
                Some(v[v.binary_search_by_key(&f, Channel::frame).ok()?].curves[lane])
            }
            _ => None,
        }
    }

    /// The original channel remains intact in the drag's undo snapshot.
    /// A moving handle edits only the incoming curve of one destination key.
    pub(crate) fn preview_curve(
        &self,
        scene: &mut Scene,
        target: &Target,
        frame: u32,
        axis: usize,
        curve: [u8; 4],
    ) -> bool {
        fn update<K: Channel>(keys: &mut [K], frame: u32, lane: usize, curve: [u8; 4]) -> bool {
            let Ok(index) = keys.binary_search_by_key(&frame, Channel::frame) else {
                return false;
            };
            let Some(dest) = keys[index].curves_mut().get_mut(lane) else {
                return false;
            };
            let curve = curve.map(|v| v.min(127));
            if *dest == curve {
                return false;
            }
            *dest = curve;
            true
        }
        let Some(lane) = self.lane(axis) else {
            return false;
        };
        match (self, target) {
            (Self::Camera(_), Target::Camera) => update(&mut scene.camera, frame, lane, curve),
            (Self::Accessory(_), Target::Accessory(actor)) => scene
                .actors
                .get_mut(*actor)
                .is_some_and(|a| update(&mut a.accessory, frame, lane, curve)),
            (Self::Bone(_), Target::Bone(actor, name)) => scene
                .actors
                .get_mut(*actor)
                .and_then(|a| a.motion.bones.get_mut(name))
                .is_some_and(|keys| update(keys, frame, lane, curve)),
            _ => false,
        }
    }

    /// Move one handle in place, or restore each original handle on None.
    pub(crate) fn preview_curve_handle(
        &self,
        scene: &mut Scene,
        target: &Target,
        frames: &Selection,
        mask: u8,
        handle: usize,
        xy: Option<[u8; 2]>,
    ) -> bool {
        fn update<K: Channel>(
            keys: &mut [K],
            snapshot: &[K],
            curves: impl Fn(&K) -> &[[u8; 4]],
            frames: &Selection,
            mask: u8,
            offset: usize,
            xy: Option<[u8; 2]>,
        ) -> bool {
            let mut changed = false;
            let mut next = 0usize;
            for &frame in frames {
                // Advance directly across contiguous selections and skip gaps
                // by binary search, without scanning the entire track.
                if keys.get(next).is_some_and(|k| k.frame() < frame) {
                    next += keys[next..].partition_point(|k| k.frame() < frame);
                }
                let Some(key) = keys.get_mut(next) else {
                    break;
                };
                if key.frame() != frame {
                    continue;
                }
                // A handle drag never inserts or reorders keys. Avoid
                // applying a stale snapshot to a different frame.
                let Some(source) = snapshot.get(next).filter(|k| k.frame() == frame) else {
                    continue;
                };
                next += 1;
                for (lane, curve) in key.curves_mut().iter_mut().enumerate() {
                    if mask & (1 << lane) == 0 {
                        continue;
                    }
                    let point = xy.unwrap_or_else(|| {
                        let original = curves(source)[lane];
                        [original[offset], original[offset + 1]]
                    });
                    if curve[offset..offset + 2] != point {
                        curve[offset..offset + 2].copy_from_slice(&point);
                        changed = true;
                    }
                }
            }
            changed
        }
        if handle > 1 || mask == 0 || frames.is_empty() {
            return false;
        }
        let xy = xy.map(|point| point.map(|v| v.min(127)));
        let offset = handle * 2;
        match (self, target) {
            (Self::Camera(source), Target::Camera) => update(
                &mut scene.camera,
                source,
                |k| &k.curves,
                frames,
                mask,
                offset,
                xy,
            ),
            (Self::Accessory(source), Target::Accessory(actor)) => scene
                .actors
                .get_mut(*actor)
                .is_some_and(|a| {
                    update(&mut a.accessory, source, |k| &k.curves, frames, mask, offset, xy)
                }),
            (Self::Bone(source), Target::Bone(actor, name)) => scene
                .actors
                .get_mut(*actor)
                .and_then(|a| a.motion.bones.get_mut(name))
                .is_some_and(|keys| update(keys, source, |k| &k.curves, frames, mask, offset, xy)),
            _ => false,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetimeError {
    Overlap(u32),
    OutOfRange,
    MissingKey(u32),
}

impl Keys {
    #[cfg(test)]
    pub fn retime(
        &mut self,
        selected: &Selection,
        remap: &impl Fn(u32) -> Option<u32>,
    ) -> Option<Selection> {
        self.retime_checked(selected, remap).ok()
    }

    /// Run before an explicit time reversal. Each key owns its incoming
    /// segment. Transfer that curve to the segment's new destination, while
    /// keeping the curve entering the whole range on the new first key.
    pub(crate) fn reverse_selected_curves(&mut self, selected: &Selection, from: u32, to: u32) {
        fn reverse<T: Channel>(keys: &mut [T], selected: &Selection, from: u32, to: u32) {
            let lo = keys.partition_point(|k| k.frame() < from);
            let hi = keys.partition_point(|k| k.frame() <= to);
            // A skipped key breaks the segment correspondence. In that case
            // keep all curves with their keys, like an ordinary move.
            if hi <= lo + 1 || hi - lo != selected.len()
                || !keys[lo..hi].iter().map(Channel::frame).eq(selected.iter().copied())
            {
                return;
            }
            let first = keys[lo].curves_mut().to_vec();
            for i in lo + 1..hi {
                let (prev, next) = keys.split_at_mut(i);
                for (out, curve) in prev[i - 1].curves_mut().iter_mut().zip(next[0].curves_mut()) {
                    let [a, b, c, d] = *curve;
                    *out = [c, d, a, b].map(|v| 127u8.saturating_sub(v));
                }
            }
            keys[hi - 1].curves_mut().copy_from_slice(&first);
        }
        match self {
            Self::Camera(keys) => reverse(keys, selected, from, to),
            Self::Bone(keys) => reverse(keys, selected, from, to),
            Self::Accessory(keys) => reverse(keys, selected, from, to),
            _ => (),
        }
    }

    /// Merge the ordered selection with its channel once. Most moves preserve
    /// key order, so only crossings need a collision search and a sort.
    pub(crate) fn retime_checked(
        &mut self,
        selected: &Selection,
        remap: &impl Fn(u32) -> Option<u32>,
    ) -> Result<Selection, RetimeError> {
        fn transform<T: Channel>(
            v: &mut [T],
            set: &Selection,
            remap: &impl Fn(u32) -> Option<u32>,
        ) -> Result<Selection, RetimeError> {
            use RetimeError::*;
            let mut selected = set.iter().copied().peekable();
            let mut plan = Vec::with_capacity(set.len());
            let mut previous = None;
            let mut crossed = false;
            for (index, key) in v.iter().enumerate() {
                let from = key.frame();
                let to = if selected.next_if_eq(&from).is_some() {
                    let to = remap(from).filter(|&f| f <= LAST_FRAME).ok_or(OutOfRange)?;
                    plan.push((index, to));
                    to
                } else {
                    from
                };
                if previous == Some(to) {
                    return Err(Overlap(to));
                }
                crossed |= previous.is_some_and(|p| p > to);
                previous = Some(to);
            }
            if let Some(frame) = selected.next() {
                return Err(MissingKey(frame));
            }
            let dst = if crossed {
                let mut times = Selection::new();
                for &(_, to) in &plan {
                    if !times.insert(to)
                        || (!set.contains(&to) && v.binary_search_by_key(&to, Channel::frame).is_ok())
                    {
                        return Err(Overlap(to));
                    }
                }
                times
            } else {
                plan.iter().map(|&(_, to)| to).collect()
            };
            // Commit only after the entire plan is valid, including crossings
            // with unselected keys. Never evaluate a user mapping twice.
            for (index, to) in plan {
                v[index].set_frame(to);
            }
            if crossed {
                v.sort_unstable_by_key(Channel::frame);
            }
            Ok(dst)
        }
        with_keys!(self,v=>transform(v,selected,remap))
    }

    pub fn mirror(&mut self) {
        match self {
            Self::Bone(v) => {
                for k in v {
                    k.pos.x = -k.pos.x;
                    k.rot.y = -k.rot.y;
                    k.rot.z = -k.rot.z;
                }
            }
            Self::Camera(v) => {
                for k in v {
                    k.target.x = -k.target.x;
                    k.rotation.y = -k.rotation.y;
                    k.rotation.z = -k.rotation.z;
                }
            }
            Self::Accessory(v) => {
                for k in v {
                    k.pos.x = -k.pos.x;
                    k.rotation.y = -k.rotation.y;
                    k.rotation.z = -k.rotation.z;
                }
            }
            Self::Light(v) => {
                for k in v {
                    k.direction.x = -k.direction.x;
                }
            }
            Self::Wind(v) => {
                for k in v { k.direction.x = -k.direction.x; }
            }
            Self::Face(_) => {}
        }
    }

    /// A derivative or a curve draw needs several components at the same time.
    /// Evaluate the expensive Bezier + quaternion interpolation only once.
    pub fn components(&self, at: f32, speed: bool) -> [f32; 8] {
        self.plot(at, speed, u32::MAX)
    }
    pub(crate) fn plot(&self, at: f32, speed: bool, end: u32) -> [f32; 8] {
        with_keys!(self, v => graph_components(v, at, speed, matches!(self, Self::Bone(..)), end as f32))
    }
}
pub(crate) fn graph_components<T: Channel>(lane: &[T], at: f32, speed: bool, bone: bool, end: f32) -> [f32; 8] {
    let read = |t| T::sample(lane, t).components();
    if !speed {
        return read(at);
    }
    // At 1,000,000 F the adjacent representable times are 1/16 F apart.
    // Divide by the actual interval even when the two offsets round differently.
    let radius = graph_speed_radius(at);
    let mut left = if at <= 0. { at } else { at - radius };
    let mut right = if at >= end { at } else { at + radius };
    // Two consecutive camera keys switch shots. A sample straddling that
    // switch would make the jump dominate all actual velocities in the view.
    if T::CAMERA && left.floor() < right.floor() {
        let edge = right.floor();
        let i = lane.partition_point(|key| (key.frame() as f32) < edge);
        if i > 0 && i < lane.len() && lane[i].frame() as f32 == edge
            && lane[i - 1].frame() + 1 == lane[i].frame()
        {
            if at < edge { right = at; } else { left = at; }
        }
    }
    if right <= left {
        return [0.; 8];
    }
    graph_speed(read(left), read(right), bone, right - left)
}
pub(crate) fn graph_speed_radius(at: f32) -> f32 {
    let magnitude = at.abs();
    0.025_f32.max(magnitude.next_up() - magnitude)
}
pub(crate) fn graph_speed(a: [f32; 8], b: [f32; 8], bone: bool, frames: f32) -> [f32; 8] {
    std::array::from_fn(|i| {
        let mut delta = b[i] - a[i];
        if bone && (3..=5).contains(&i) {
            delta = (delta + 180.).rem_euclid(360.) - 180.;
        }
        delta * (30. / frames)
    })
}
impl Target {
    pub(crate) fn graph_values(&self, scene: &Scene, at: f32, speed: bool) -> [f32; 8] {
        if !speed && *self == Target::Camera && scene.camera.is_empty()
            && let Some(key) = initial_camera(scene, 0)
        {
            return key.components();
        }
        read_lane!(self, scene, graph_components, at, speed, matches!(self, Self::Bone(..)), scene.end as f32)
    }
}
impl Keys {
    pub fn transform_values(
        &mut self,
        selected: &Selection,
        axis: usize,
        modify: impl Fn(f32) -> f32,
    ) -> Option<()> {
        fn apply<T: Channel>(
            v: &mut [T],
            set: &Selection,
            axis: usize,
            edit: &impl Fn(f32) -> f32,
        ) -> Option<()> {
            for key in v.iter_mut().filter(|key| set.contains(&key.frame())) {
                let n = edit(key.value(axis));
                if !n.is_finite() {
                    return None;
                }
                key.set(axis, n);
            }
            Some(())
        }
        with_keys!(self,v=>apply(v,selected,axis,&modify))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_conflict_matches_stationary_keys_for_blocks_and_gaps() {
        let lane = [0u32, 1, 5, 6, 7, 8, 9, 11, 17, u32::MAX - 1, u32::MAX];
        for selected in [
            Selection::new(), lane.into_iter().collect(), [0, 1].into(),
            (5..=9).collect(), [5, 6, 8, 9, 17].into(), [u32::MAX - 1, u32::MAX].into(),
        ] {
            for delta in (-20..=20).chain([i32::MIN, i32::MAX]) {
                let expected = selected.iter().filter_map(|s| s.checked_add_signed(delta))
                    .find(|f| lane.contains(f) && !selected.contains(f));
                assert_eq!(shift_conflict_in(&lane, &selected, delta, |&f| f), expected);
            }
        }
    }

    #[test]
    fn bone_cleanup_preserves_distinct_vmd_interpolation_data() {
        use crate::motion::VmdLayout;
        let mut keys = [0, 5, 10].map(|frame| BoneKey {
            frame,
            curves: [crate::scene::LINE; 4],
            ..Default::default()
        });
        assert_eq!(Keys::redundant_bones(&keys, &[], false), Selection::from([5]));
        keys[1].vmd_layout = Some(VmdLayout::PhysicsFlag);
        assert!(Keys::redundant_bones(&keys, &[], false).is_empty());
        let mut data = [[0u8; 16]; 4];
        data[3][15] = 91;
        keys[1].vmd_layout = Some(VmdLayout::Original(std::sync::Arc::new(data)));
        assert!(Keys::redundant_bones(&keys, &[], true).is_empty());
    }

    #[test]
    fn retime_sorted_keys_once_and_validate_crossings_before_commit() {
        let frames = (0..=10000).map(|n| n * 2).collect::<Selection>();
        let mut track = Keys::Face(frames.iter().map(|&frame| FaceKey {
            frame, value: frame as f32 / 20000.,
        }).collect());
        let count = std::cell::Cell::new(0);
        let moved = track.retime_checked(&frames, &|f| {
            count.set(count.get() + 1);
            Some(f + 1)
        }).unwrap();
        assert_eq!((count.get(), moved.len()), (10001, 10001));
        assert_eq!(moved.first(), Some(&1));
        assert_eq!(moved.last(), Some(&20001));
        let before = track.frames();
        for (from, to, error) in [
            (1, 11, RetimeError::Overlap(11)),
            (1, 3, RetimeError::Overlap(3)),
            (5, LAST_FRAME + 1, RetimeError::OutOfRange),
            (6, 2, RetimeError::MissingKey(6)),
        ] {
            assert_eq!(track.retime_checked(&Selection::from([from]), &|_| Some(to)), Err(error));
            assert_eq!(track.frames(), before);
        }
        track.retime_checked(&Selection::from([1, 20001]), &|f| Some(20002 - f)).unwrap();
        let Keys::Face(keys) = track else { unreachable!() };
        assert_eq!(keys.first().unwrap(), &FaceKey { frame: 1, value: 1. });
        assert_eq!(keys.last().unwrap(), &FaceKey { frame: 20001, value: 0. });
    }

    #[test]
    fn preview_curve_handle_only_writes_selected_pairs() {
        let mut scene = crate::test_scene::scene();
        scene.camera = [0, 5, 10, 15]
            .map(|frame| CameraKey {
                frame,
                curves: std::array::from_fn(|i| [frame as u8, 32, 90 + frame as u8, 110 + i as u8]),
                ..Default::default()
            })
            .to_vec();
        let before = Target::Camera.read(&scene);
        let frames = Selection::from([5, 6, 15]);
        let drag = |scene: &mut Scene, xy| {
            before.preview_curve_handle(scene, &Target::Camera, &frames, 0b10_1000, 1, xy)
        };
        assert!(drag(&mut scene, Some([55, 240])));
        assert!(!drag(&mut scene, Some([55, 240])));
        for key in &scene.camera {
            for (lane, curve) in key.curves.iter().enumerate() {
                let tail = if matches!(lane, 3 | 5) && frames.contains(&key.frame) {
                    [55, 127]
                } else {
                    [90 + key.frame as u8, 110 + lane as u8]
                };
                assert_eq!(*curve, [key.frame as u8, 32, tail[0], tail[1]]);
            }
        }
        assert_eq!(before.curve(5, 7), Some([5, 32, 95, 115]));
        assert!(drag(&mut scene, None));
        assert!(!drag(&mut scene, None));
        let Keys::Camera(original) = before else {
            unreachable!()
        };
        assert_eq!(scene.camera, original);
    }

    #[test]
    fn speed_never_crosses_camera_cuts_and_uses_one_sided_endpoints() {
        let mut scene = crate::scene::blank();
        scene.end = 21;
        scene.camera = [(0, 0.), (10, 10.), (11, 1500.), (21, 1520.)]
            .map(|(frame, x)| CameraKey {
                frame, target: glam::Vec3::X * x, curves: [LINE; 6], ..Default::default()
            }).into();
        let keys = Target::Camera.read(&scene);
        for (at, expected) in [(0., 30.), (10.99, 0.), (11., 60.), (21., 60.)] {
            let speed = keys.plot(at, true, scene.end);
            assert!((speed[0] - expected).abs() < 0.25, "{at}: {}", speed[0]);
            assert_eq!(speed, Target::Camera.graph_values(&scene, at, true));
        }
        let mut peak = 0.0_f32;
        Target::Camera.visit_graph_range(&scene, 0., 21., true, &Default::default(), |v| peak = peak.max(v[0].abs()));
        assert!((peak - 60.).abs() < 0.3);
        assert_eq!(keys.plot(11., true, 11)[0], 0.);
    }
    #[test]
    fn graph_fit_samples_match_whole_tracks_at_every_knot_and_speed_probe() {
        let mut scene = crate::test_scene::scene();
        scene.end = 1_000_000;
        let frames = [0, 1, 2, 17, 30, 30, 31, 32, 70, 999_998, 999_999, 1_000_000];
        let bones = scene.actors[0].motion.bones.get_mut("頭").unwrap();
        *bones = frames.iter().enumerate().map(|(i, &frame)| BoneKey {
            frame,
            rot: scene::rotate(glam::Vec3::new(0.1, -0.25, i as f32 * 0.6)),
            pos: glam::Vec3::splat(i as f32 * 2.),
            curves: [[20, 100, 90, 110]; 4],
            ..Default::default()
        }).collect();
        for k in &*bones {
            assert_eq!(k.components(), std::array::from_fn(|axis| k.value(axis)));
        }
        scene.camera = frames.iter().enumerate().map(|(i, &frame)| CameraKey {
            frame, distance: -(i as f32), curves: [LINE; 6], ..Default::default()
        }).collect();
        for target in [Target::Bone(0, "頭".into()), Target::Camera] {
            for (left, span) in [(0., 1_000_000.), (1.1, 30.), (999_997., 3.)] {
                for speed in [false, true] {
                    let mut times = Vec::new();
                    for f in frames {
                        let t = f as f32;
                        let range = left..=left + span;
                        if !range.contains(&t) { continue; }
                        times.push(t);
                        if speed {
                            times.extend([t - 0.15, t + 0.15].into_iter().filter(|p| range.contains(p)));
                        }
                    }
                    let mut actual = Vec::new();
                    target.visit_graph_range(&scene, left, span, speed,
                        &Default::default(), |value| actual.push(value));
                    let offset = if speed { 501 } else { 85 };
                    assert_eq!(actual.len(), offset + times.len());
                    for (value, t) in actual[offset..].iter().zip(times) {
                        assert_eq!(*value, target.graph_values(&scene, t, speed), "{target:?} {t} {speed}");
                    }
                }
            }
        }
    }

    #[test]
    fn graph_speed_preserves_seconds_near_the_last_supported_frame() {
        for start in [0, 32760, 524_280, 999_984] {
            let keys = Keys::Face(vec![
                FaceKey { frame: start, value: 0. },
                FaceKey { frame: start + 16, value: 1. },
            ]);
            let velocity = keys.components((start + 8) as f32, true)[0];
            assert!((velocity - 30. / 16.).abs() < 1e-4, "{start}: {velocity}");
            let at_end = keys.components((start + 16) as f32, true)[0];
            assert!((at_end - 15. / 16.).abs() < 1e-4, "{start}: {at_end}");
        }
    }
    #[test]
    fn borrowed_inspector_matches_keys_and_jumps_without_a_frame_array() {
        let mut scene = crate::test_scene::scene();
        scene.camera = vec![
            CameraKey {
                frame: 2,
                curves: [LINE; 6],
                distance: -25.,
                ..Default::default()
            },
            CameraKey {
                frame: 30,
                curves: [[20, 45, 75, 86]; 6],
                distance: -50.,
                ..Default::default()
            },
        ];
        for target in [
            Target::Camera,
            Target::Light,
            Target::Bone(0, "右腕".into()),
            Target::Face(0, "まばたき".into()),
        ] {
            let owned = target.read(&scene);
            let frames = owned.frames();
            for at in [0, 2, 21, 23, 30, 100, 120] {
                let values = target.values_at(&scene, at);
                for i in 0..target.labels().len() {
                    assert_eq!(values[i], owned.value(at as f32, i));
                    assert_eq!(target.curve_at(&scene, at, i), owned.curve(at, i));
                }
                assert_eq!(target.has_key(&scene, at), frames.contains(&at));
                assert_eq!(
                    target.adjacent(&scene, at, true),
                    frames.iter().copied().find(|&f| f > at)
                );
                assert_eq!(
                    target.adjacent(&scene, at, false),
                    frames.iter().copied().rev().find(|&f| f < at)
                );
            }
        }
    }
    #[test]
    fn accessory_vmd_curves_match_render_pose_and_survive_split() {
        use glam::Vec3;
        let mut s = scene::blank();
        let curves = [[53, 0, 127, 127], LINE, [0, 0, 74, 127], [80, 0, 107, 20]];
        s.actors.push(crate::motion::Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: vec![
                AccessoryKey {
                    scale: 1.,
                    opacity: 1.,
                    ..Default::default()
                },
                AccessoryKey {
                    frame: 20,
                    pos: Vec3::ONE,
                    rotation: Vec3::Y,
                    curves,
                    scale: 3.,
                    opacity: 0.5,
                    ..Default::default()
                },
            ],
        });
        let [x, y, z, r] = curves.map(|curve| scene::ease(curve, 0.5));
        let pose = scene::pose(&s, 10.);
        let (p, q, scale) = pose[0].x_transform.unwrap();
        assert!(p.distance(Vec3::new(x, y, z)) < 1e-5);
        assert!((scene::angles(q).y - r).abs() < 1e-5);
        assert_eq!((scale, pose[0].opacity), (20., 0.75));

        let mut keys = Target::Accessory(0).read(&s);
        assert!((keys.value(10., 4).to_radians() - r).abs() < 1e-5);
        keys.put_mode(10, 6, 2., Insertion::Split);
        assert_eq!(keys.frames(), [0, 10, 20]);
        for f in [5., 10., 15.] {
            let [x, y, z, r] = curves.map(|curve| scene::ease(curve, f / 20.));
            let values = keys.components(f, false);
            let pos = Vec3::new(values[0], values[1], values[2]);
            assert!(pos.distance(Vec3::new(x, y, z)) < 0.01);
            assert!((values[4].to_radians() - r).abs() < 0.01);
            assert_eq!((values[6], values[7]), (1. + f / 10., 1. - f / 40.));
        }
    }

    #[test]
    fn recording_inside_a_curve_preserves_the_path() {
        let start = CameraKey {
            frame: 0,
            curves: [LINE; 6],
            fov: 30.,
            ..Default::default()
        };
        let end = CameraKey {
            frame: 30,
            curves: [[53, 0, 74, 127]; 6],
            distance: -30.,
            ..start.clone()
        };
        let mut keys = Keys::Camera(vec![start, end]);
        let original = keys.clone();
        keys.put_mode(12, 6, original.value(12., 6), Insertion::Split);
        assert_eq!(keys.frames(), [0, 12, 30]);
        for f in 0..=30 {
            let error = keys.value(f as f32, 6) - original.value(f as f32, 6);
            assert!(error.abs() < 0.15, "curve deviation at {f} F = {error}");
        }
    }
    #[test]
    fn automatic_translation_handles_acceleration_and_turning() {
        let mut track = Keys::Bone(vec![]);
        for (f, value) in [(0, 0.), (10, 1.), (20, 2.), (30, 0.)] {
            track.put_mode(f, 0, value, Insertion::Automatic);
        }
        assert_eq!(track.curve(10, 0), Some([53, 0, 127, 127]));
        assert_eq!(track.curve(20, 0), Some([0, 0, 74, 127]));
        assert_eq!(track.curve(30, 0), Some([53, 0, 74, 127]));
        assert_eq!(track.curve(30, 1), Some(LINE));
    }
}
impl Keys {
    /// The whole-model pass borrows each bone lane. A dense VMD does not need
    /// a second set of its keys just to count potential deletions.
    pub(crate) fn redundant_bones(keys: &[BoneKey], off: &[u32], full: bool) -> Selection {
        let mut out = Selection::new();
        let mut start = 0;
        for end in 1..=keys.len() {
            let first = &keys[start];
            if end < keys.len() {
                let current = &keys[end];
                if first.pos == current.pos
                    && first.rot == current.rot
                    && first.curves == current.curves
                    // Equal control points can carry different VMD bytes.
                    // Keep those keys for a lossless motion export.
                    && first.vmd_layout == current.vmd_layout
                    && off.binary_search(&first.frame).is_ok()
                        == off.binary_search(&current.frame).is_ok()
                {
                    continue;
                }
            }
            let constant = full && start == 0 && end == keys.len() && first.frame == 0;
            let stop = if constant { end } else { end - 1 };
            if start + 1 < stop && first.curves.iter().all(|[x, y, z, w]| x == y && z == w) {
                out.extend(keys[start + 1..stop].iter().map(|k| k.frame));
            }
            start = end;
        }
        out
    }
    /// Preserve the ends of every hold and any projection, IK or interpolation
    /// transition. An entirely constant model track may keep only its 0 F key.
    pub fn redundant(&self, off: &[u32], full: bool) -> Selection {
        fn runs<T: Channel>(v: &[T], full: bool, equal: impl Fn(&T, &T) -> bool) -> Selection {
            let mut out = Selection::new();
            let mut start = 0;
            for end in 1..=v.len() {
                if end < v.len() && equal(&v[start], &v[end]) {
                    continue;
                }
                let constant = full && start == 0 && end == v.len() && v[0].frame() == 0;
                let stop = if constant { end } else { end - 1 };
                out.extend(v[start..stop].iter().skip(1).map(Channel::frame));
                start = end;
            }
            out
        }
        let linear = |curves: &[[u8; 4]]| curves.iter().all(|[x, y, z, w]| x == y && z == w);
        match self {
            Self::Bone(v) => Self::redundant_bones(v, off, full),
            Self::Face(v) if !full => runs(v, false, |a, b| a.value == b.value),
            Self::Light(v) if !full => runs(v, false, |a, b| {
                a.color == b.color && a.direction == b.direction
            }),
            Self::Camera(v) if !full => runs(v, false, |a, b| {
                a.target == b.target
                    && a.parent == b.parent
                    && a.mount == b.mount
                    && a.rotation == b.rotation
                    && a.distance == b.distance
                    && a.fov == b.fov
                    && a.perspective == b.perspective
                    && a.mmd_ortho == b.mmd_ortho
                    && a.curves == b.curves
                    && linear(&a.curves)
            }),
            _ => Selection::new(),
        }
    }
    /// Transform all three Euler components together. Serializing to a
    /// quaternion between each component would change the remaining angles.
    // Shared by the first-key preview and the edit. The camera's eighth
    // channel is FOV. Center-only offsets retain their own numeric range.
    pub(crate) fn corrected_value(axis: usize, old: f32, pair: (f32, f32), center: bool) -> Option<f32> {
        if pair == (1., 0.) {
            return Some(old);
        }
        let next = old * pair.0 + pair.1;
        if !next.is_finite() || next.abs() > 1_000_000. {
            return None;
        }
        Some(if center { next } else if axis == 7 {
            next.clamp(1., 179.)
        } else {
            next.clamp(-100_000., 100_000.)
        })
    }

    pub(crate) fn correct(&mut self, frames: &Selection, pairs: &[(f32, f32)], center: bool) -> Option<usize> {
        // Walk only the requested frames. The temporary track is not installed
        // until the complete selection has passed validation.
        fn edit<K: Channel>(
            mut keys: &mut [K], frames: &Selection, mut change: impl FnMut(&mut K) -> Option<bool>,
        ) -> Option<usize> {
            let mut changed = 0;
            for &frame in frames {
                let i = if keys.first()?.frame() == frame { 0 } else {
                    keys.partition_point(|k| k.frame() < frame)
                };
                let (key, tail) = keys[i..].split_first_mut()?;
                if key.frame() != frame { return None; }
                changed += usize::from(change(key)?);
                keys = tail;
            }
            Some(changed)
        }
        if !matches!(self, Self::Bone(_) | Self::Camera(_)) || self.axes() != pairs.len() {
            return None;
        }
        let rotation = pairs[3..].iter().any(|&pair| pair != (1., 0.));
        match self {
            Self::Bone(keys) => edit(keys, frames, |k| {
                let (pos, rot) = (k.pos, k.rot);
                for i in 0..3 {
                    k.pos[i] = Self::corrected_value(i, pos[i], pairs[i], center)?;
                }
                if rotation {
                    let original = scene::angles(rot);
                    let mut angles = original;
                    for i in 0..3 {
                        let old = original[i].to_degrees();
                        let next = Self::corrected_value(i + 3, old, pairs[i + 3], false)?;
                        if next != old { angles[i] = next.to_radians(); }
                    }
                    if angles != original { k.rot = scene::rotate(angles); }
                }
                Some(k.pos != pos || k.rot != rot)
            }),
            Self::Camera(keys) => edit(keys, frames, |k| {
                let mut changed = false;
                for (axis, &pair) in pairs.iter().enumerate() {
                    if pair == (1., 0.) { continue; }
                    let old = k.value(axis);
                    let next = Self::corrected_value(axis, old, pair, false)?;
                    if old != next {
                        k.set(axis, next);
                        changed |= k.value(axis) != old;
                    }
                }
                Some(changed)
            }),
            _ => None,
        }
    }
}
