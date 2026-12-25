//! Collision guides and physics key operations. Only authored key flags
//! are changed by batch conversion; the guide never enters render output.

#[path = "freeze_task.rs"]
pub(crate) mod freeze_task;
use super::*;
use crate::{
    edit::Document,
    model::{Body, Model},
    scene::Joint,
    track::Keys,
};
use anyhow::{Context as _, Result, ensure};
use glam::{Quat, Vec3};
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Show(u8),
    Toggle,
    OpenList,
    OpenBatch,
    Joints,
    ResetBodies,
    Jump(i32),
    CancelFreeze,
    SelectAll,
    List,
    Pick(usize),
    Register(bool),
    Batch,
    Scope(u8),
    Operation(u8),
    Apply,
}


fn box_edges(size: Vec3, mut line: impl FnMut(Vec3, Vec3)) {
    let corner = |i: usize| {
        let bit = |k: usize| if i & k == 0 { -1. } else { 1. };
        size * Vec3::new(bit(1), bit(2), bit(4))
    };
    for i in 0..8 {
        for mask in [1usize, 2, 4] {
            if i & mask == 0 {
                line(corner(i), corner(i | mask))
            }
        }
    }
}

fn wire(body: &Body, steps: usize, mut line: impl FnMut(Vec3, Vec3)) {
    let size = body.size.abs();
    if body.shape == 1 {
        return box_edges(size, line);
    }
    let radius = size.x;
    let half = if body.shape == 2 { size.y * 0.5 } else { 0. };
    let d = Vec3::Y * half;
    let mut arc = |center: Vec3, x: Vec3, y: Vec3, count: usize| {
        let mut a = center + x * radius;
        for i in 1..=count {
            let (s, c) = (std::f32::consts::TAU * i as f32 / steps as f32).sin_cos();
            let b = center + (x * c + y * s) * radius;
            line(a, b);
            a = b;
        }
    };
    arc(d, Vec3::X, Vec3::Z, steps);
    if half == 0. {
        arc(Vec3::ZERO, Vec3::X, Vec3::Y, steps);
        arc(Vec3::ZERO, Vec3::Y, Vec3::Z, steps);
    } else {
        arc(-d, Vec3::X, Vec3::Z, steps);
        for axis in [Vec3::X, Vec3::Z] {
            arc(d, axis, Vec3::Y, steps / 2);
            arc(-d, axis, -Vec3::Y, steps / 2);
        }
        for axis in [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z] {
            line(axis * radius + d, axis * radius - d)
        }
    }
}

fn bind_world(m: &Model, body: &Body, positions: &[Vec3], orientations: &[Quat]) -> Joint {
    let q = scene::rotate(body.rotation);
    if let Some(i) = body.bone
        && let (Some(pos), Some(rot), Some(bone)) =
            (positions.get(i), orientations.get(i), m.bones.get(i))
    {
        Joint {
            p: *pos + *rot * (body.position - bone.pos),
            q: (*rot * q).normalize(),
        }
    } else {
        Joint {
            p: body.position,
            q,
        }
    }
}

pub(crate) fn guides<'a>(d:&Document,mode:u8,links:bool,pose:impl Fn(usize)->Option<(&'a [Vec3],&'a [Quat])>,
    mut edge:impl FnMut(usize,Vec3,Vec3)){
        let mut allowance = 4096;
        for (i, a) in d.scene.actors.iter().enumerate() {
            let m = &a.model;
            if allowance == 0 {
                break;
            }
            if m.bodies.is_empty() || mode == 2 && i != d.actor || !super::bone_pick::visible(d, i)
            {
                continue;
            }
            let Some((joints,orientations))=pose(i) else{continue};
            let simulated = d.cache.overlay.as_ref().and_then(|list| list.get(i));
            let limit = m.bodies.len().min(allowance);
            allowance -= limit;
            let mut matrices = Vec::with_capacity(limit);
            for (index, b) in m.bodies.iter().take(limit).enumerate() {
                let pose = simulated
                    .and_then(|j| j.get(index))
                    .copied()
                    .unwrap_or_else(|| bind_world(m, b, joints, orientations));
                matrices.push(pose);
                let layer = b.mode.min(2) as usize;
                wire(b, if limit < 256 { 20 } else { 10 }, |a, b| {
                    edge(layer, pose.p + pose.q * a, pose.p + pose.q * b);
                });
            }
            if links {
                for connector in m.joints.iter().take(8192) {
                    let (Some(from), Some(to)) =
                        (matrices.get(connector.a), matrices.get(connector.b))
                    else {
                        continue;
                    };
                    let input = &m.bodies[connector.a];
                    let pivot = from.p
                        + from.q
                            * scene::rotate(input.rotation).conjugate()
                            * (connector.position - input.position);
                    edge(3, from.p, pivot);
                    edge(3, pivot, to.p);
                }
            }
        }
}

pub(crate) fn simulated(d: &Document) -> Vec<(usize, Target)> {
    let Some(a) = d.scene.actors.get(d.actor) else {
        return vec![];
    };
    let m = &a.model;
    let driven: HashSet<_> = m
        .bodies
        .iter()
        .filter(|b| matches!(b.mode, 1 | 2) && b.mass > 0.)
        .filter_map(|b| b.bone)
        .collect();
    m.bones
        .iter()
        .enumerate()
        .filter(|(i, _)| driven.contains(i))
        .map(|(i, b)| (i, Target::Bone(d.actor, b.name.clone())))
        .collect()
}

/// Select authored physics-on keys across the current model. Interpolated
/// frames, static rigid bodies and keys from other models are out of scope.
pub(crate) fn select_enabled(d: &mut Document) -> Result<usize> {
    let mut group = crate::sheet::Group::new();
    for (_, target) in simulated(d) {
        let off = d.bone_flags(&target);
        let frames: BTreeSet<_> = track(d, &target).iter().map(|k| k.frame)
            .filter(|f| *f <= d.scene.end && off.binary_search(f).is_err()).collect();
        if !frames.is_empty() {
            group.insert(target, frames);
        }
    }
    if !group.contains_key(&d.target) {
        let first = group.keys().next().context(if d.english_ui {
            "This model has no keys with physics enabled."
        } else {
            "このモデルには物理演算がオンのキーがありません"
        })?;
        d.choose_scene_row(first.clone());
    }
    let count = group.values().map(BTreeSet::len).sum();
    d.timeline.selected_rows = group.keys().cloned().collect();
    d.set_group(group);
    d.finish_event_selection(None, Default::default());
    Ok(count)
}

pub(crate) fn marked(d: &Document, t: &Target) -> bool {
    d.target == *t
        || (matches!(d.target, Target::Bone(..))
            && d.timeline.selected_rows.contains(&d.target)
            && d.timeline.selected_rows.contains(t))
}

fn track<'a>(d: &'a Document, t: &Target) -> &'a [crate::motion::BoneKey] {
    let Target::Bone(actor, name) = t else {
        return &[];
    };
    d.scene
        .actors
        .get(*actor)
        .and_then(|a| a.motion.bones.get(name))
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn state_at(d: &Document, t: &Target) -> (bool, bool) {
    let keys = track(d, t);
    let i = keys.partition_point(|key| key.frame <= d.frame);
    if i == 0 {
        return (false, false);
    }
    let f = keys[i - 1].frame;
    (f == d.frame, d.bone_flags(t).contains(&f))
}

fn next_change(d: &Document, t: &Target, direction: i32) -> Option<u32> {
    let flags: BTreeSet<_> = d.bone_flags(t).iter().copied().collect();
    let mut prev = false;
    let mut before = None;
    for k in track(d, t) {
        let off = flags.contains(&k.frame);
        if off != prev {
            if direction > 0 && k.frame > d.frame {
                return Some(k.frame);
            }
            if direction < 0 && k.frame < d.frame {
                before = Some(k.frame)
            }
            prev = off;
        }
    }
    before
}

#[derive(Default)]
pub(crate) struct Conversion {
    keys: usize,
    bones: usize,
    off: usize,
    after: usize,
    changed: usize,
    edits: Vec<(Target, Vec<u32>)>,
}

pub(crate) fn plan(d: &Document, targets: &[(usize, Target)], scope: u8, op: u8) -> Conversion {
    let mut p = Conversion::default();
    let selected = d.current_keys();
    let has_marked = targets.iter().any(|(_, t)| marked(d, t));
    for (_, t) in targets {
        let chosen = selected.get(t);
        if scope == 0 && chosen.is_none()
            || scope != 0 && !(marked(d, t) || (!has_marked && chosen.is_some()))
        {
            continue;
        }
        let mut flags: BTreeSet<_> = d.bone_flags(t).iter().copied().collect();
        let original = p.keys;
        let initial = p.changed;
        for k in track(d, t) {
            let f = k.frame;
            if scope == 0 && !chosen.is_some_and(|frames| frames.contains(&f))
                || scope == 1 && !(d.start..=d.last).contains(&f)
            {
                continue;
            }
            let prev = flags.contains(&f);
            let next = match op {
                0 => false,
                1 => true,
                _ => !prev,
            };
            p.keys += 1;
            p.off += usize::from(prev);
            p.after += usize::from(next);
            if prev != next {
                p.changed += 1;
                if next {
                    flags.insert(f);
                } else {
                    flags.remove(&f);
                }
            }
        }
        p.bones += usize::from(p.keys > original);
        if p.changed > initial {
            p.edits.push((t.clone(), flags.into_iter().collect()))
        }
    }
    p
}

impl Conversion {
    pub(crate) fn apply(self, d: &mut Document) -> Result<usize> {
        ensure!(self.changed > 0, "変更する物理キーがありません");
        ensure!(
            !self.edits.iter().any(|(t, _)| drafted(d, t)),
            "未登録のポーズを登録または破棄してください"
        );
        d.commit(d.snapshot());
        for (t, flags) in self.edits {
            d.record_flags(&t, flags)
        }
        Ok(self.changed)
    }
}

pub(crate) fn register(d: &mut Document, enable: bool) -> Result<(usize, usize, bool)> {
    let tracks = simulated(d)
        .into_iter()
        .filter(|(_, t)| marked(d, t))
        .collect::<Vec<_>>();
    register_tracks(d, enable, tracks)
}

impl Document {
    fn physics_target_index(&self) -> Option<usize> {
        let Target::Bone(actor, name) = &self.target else {
            return None;
        };
        if *actor != self.actor {
            return None;
        }
        let m = &self.scene.actors.get(*actor)?.model;
        m.bodies
            .iter()
            .filter(|b| matches!(b.mode, 1 | 2) && b.mass > 0.)
            .filter_map(|b| b.bone)
            .find(|&i| m.bones.get(i).is_some_and(|b| b.name == *name))
    }
    pub(crate) fn tracing_visible_actor(&self) -> bool {
        self.physics.mode == crate::physics::Mode::Trace && super::bone_pick::visible(self, self.actor)
    }
    pub(crate) fn physics_change(&self, direction: i32) -> Option<u32> {
        self.physics_target_index()?;
        next_change(self, &self.target, direction)
    }
    pub(crate) fn selected_trace_poses(
        &mut self,
    ) -> Result<std::collections::BTreeMap<String, (Vec3, Quat)>> {
        let mut poses = std::collections::BTreeMap::new();
        if self.physics.mode != crate::physics::Mode::Trace
            || !super::bone_pick::visible(self, self.actor)
        {
            return Ok(poses);
        }
        let slot = self.actor;
        let f = self.frame;
        let tracks: Vec<_> = simulated(self)
            .into_iter()
            .filter(|(i, t)| {
                (*t == self.target || self.timeline.selected_rows.contains(t))
                    && !drafted(self, t)
                    && !state_at(self, t).1
                    && !self.cache.pinned_at(slot, *i, f)
            })
            .collect();
        if tracks.is_empty() {
            return Ok(poses);
        }
        self.cache.prepare_viewport(&self.scene, f as f32, self.version, &self.physics, false);
        let Some(rig) = self
            .cache
            .rigs(
                &self.scene,
                f as f32,
                self.version,
                &self.physics,
                false,
                false,
            )
            .into_iter()
            .nth(slot)
        else {
            return Ok(poses);
        };
        let actor = &self.scene.actors[slot];
        let morphs = if actor.model.has_bone_morphs {
            scene::morph_weights(actor, f as f32)
        } else {
            Vec::new()
        };
        for (i, t) in tracks {
            if let Target::Bone(_, name) = t
                && let Some(pose) = rig.local_pose(i, actor, f as f32, &morphs)
            {
                ensure!(
                    pose.p.is_finite() && pose.q.is_finite(),
                    "物理姿勢が不正です"
                );
                poses.insert(name, (pose.p, pose.q));
            }
        }
        Ok(poses)
    }
    pub(crate) fn record_traced(&mut self) -> Result<bool> {
        if self.physics.mode != crate::physics::Mode::Trace
            || !matches!(self.target, Target::Bone(..))
            || !super::bone_pick::visible(self, self.actor)
            || state_at(self, &self.target).1
        {
            return Ok(false);
        }
        let Some((i, t)) = simulated(self).into_iter().find(|(_, t)| *t == self.target) else {
            return Ok(false);
        };
        if self.cache.pinned_at(self.actor, i, self.frame) {
            return Ok(false);
        }
        register_tracks(self, true, vec![(i, t)])?;
        Ok(true)
    }
}

fn register_tracks(
    d: &mut Document,
    enable: bool,
    tracks: Vec<(usize, Target)>,
) -> Result<(usize, usize, bool)> {
    ensure!(!tracks.is_empty(), "物理演算で動くボーンを選択してください");
    ensure!(
        !tracks.iter().any(|(_, t)| drafted(d, t)),
        "未登録のポーズを登録または破棄してください"
    );
    let f = d.frame;
    let slot = d.actor;
    let trace = d.tracing_visible_actor();
    if trace {
        d.cache.prepare_viewport(&d.scene, f as f32, d.version, &d.physics, false);
    }
    let rig = trace
        .then(|| {
            d.cache
                .rigs(&d.scene, f as f32, d.version, &d.physics, false, false)
                .into_iter()
                .nth(slot)
        })
        .flatten();
    let actor = &d.scene.actors[slot];
    let morphs = if rig.is_some() && actor.model.has_bone_morphs {
        scene::morph_weights(actor, f as f32)
    } else {
        Vec::new()
    };
    let mut before = d.snapshot();
    let mut updates = vec![];
    let mut traced = 0;
    let mut pinned = false;
    for (i, t) in &tracks {
        let (keyed, off) = state_at(d, t);
        let fixed = d.cache.pinned_at(slot, *i, f);
        pinned |= fixed;
        let pose = rig
            .as_ref()
            .filter(|_| !off && !fixed)
            .and_then(|r| r.local_pose(*i, actor, f as f32, &morphs));
        if keyed && off != enable && pose.is_none() {
            continue;
        }
        let mut keys = t.read(&d.scene);
        if *t != d.target {
            before.remember(&d.scene, t.clone(), keys.clone())
        }
        if !keyed {
            keys.put_mode(f, 0, keys.value(f as f32, 0), d.insertion())
        }
        let Keys::Bone(v) = &mut keys else {
            unreachable!()
        };
        let k = v
            .iter_mut()
            .find(|k| k.frame == f)
            .context("物理キーを挿入できません")?;
        if let Some(pose) = pose {
            ensure!(
                pose.p.is_finite() && pose.q.is_finite(),
                "物理姿勢が不正です"
            );
            k.pos = pose.p;
            k.rot = pose.q;
            traced += 1
        }
        let mut next = d.bone_flags(t).to_vec();
        next.retain(|v| *v != f);
        if !enable {
            next.push(f)
        }
        updates.push((t.clone(), keys, next));
    }
    ensure!(!updates.is_empty(), "指定された物理設定は登録済みです");
    let count = updates.len();
    if tracks.iter().any(|(_, t)| t == &d.target) {
        d.sel = BTreeSet::from([f])
    }
    if d.timeline.mode == crate::sheet::Mode::Overview {
        d.timeline.group = tracks
            .into_iter()
            .map(|(_, t)| (t, BTreeSet::from([f])))
            .collect();
    }
    before.traced = trace;
    let previous_version = d.version;
    d.commit(before);
    for (t, keys, flags) in updates {
        t.write(&mut d.scene, keys);
        d.record_flags(&t, flags)
    }
    if trace {
        d.retain_trace(previous_version);
    }
    Ok((count, traced, pinned))
}

fn drafted(d: &Document, t: &Target) -> bool {
    matches!(t,Target::Bone(i,n) if d.has_drafts() && d.draft.changes.contains_key(&(*i,n.clone())))
}

#[cfg(test)]
mod tests {
    use super::{Body, Document, Model, Target, next_change, plan, register, select_enabled, simulated, track};
    use std::collections::BTreeSet;
    use crate::model::Bone;
    use crate::motion::{Actor, BoneKey, Motion};
    #[test]
    fn joints_reveal_bodies_and_keep_the_selected_model_filter() {
        let mut state = super::State::default();
        state.toggle_joints();
        assert_eq!((state.show, state.joints), (1, true));
        state.show = 2;
        state.toggle_joints();
        assert_eq!((state.show, state.joints), (2, false));
        state.show = 0;
        state.toggle_joints();
        assert_eq!((state.show, state.joints), (1, true));
    }
    #[test]
    fn convert_range_and_key_switch_restore_without_changing_curves() {
        let mut s = crate::scene::blank();
        let mut m = Model::default();
        m.bones.push(Bone {
            name: "髪".into(),
            ..Default::default()
        });
        m.bodies.push(Body {
            bone: Some(0),
            mode: 1,
            mass: 1.,
            ..Default::default()
        });
        let mut motion = Motion::default();
        motion.bones.insert(
            "髪".into(),
            [0, 5, 8, 15]
                .map(|frame| BoneKey {
                    frame,
                    curves: [[15, 30, 85, 90]; 4],
                    ..Default::default()
                })
                .into(),
        );
        motion.physics_off.insert("髪".into(), vec![8]);
        s.actors.push(Actor {
            model: m,
            motion,
            accessory: vec![],
        });
        let mut d = Document::new(s, None);
        let t = Target::Bone(0, "髪".into());
        d.choose(t.clone());
        assert_eq!(super::menu_targets(&d), (true, true));
        (d.start, d.last) = (5, 12);
        let version = d.version;
        assert_eq!(select_enabled(&mut d).unwrap(), 3);
        assert_eq!(d.current_keys()[&t], BTreeSet::from([0, 5, 15]));
        assert_eq!((d.frame, d.start, d.last, d.version), (0, 5, 12, version));
        let selected = plan(&d, &simulated(&d), 0, 1);
        assert_eq!((selected.keys, selected.off, selected.changed), (3, 0, 3));
        let p = plan(&d, &simulated(&d), 1, 2);
        assert_eq!((p.keys, p.off, p.after, p.changed), (2, 1, 1, 2));
        p.apply(&mut d).unwrap();
        assert_eq!(d.bone_flags(&t), &[5]);
        assert_eq!(next_change(&d, &t, 1), Some(5));
        d.frame = 6;
        assert_eq!(next_change(&d, &t, 1), Some(8));
        assert_eq!(next_change(&d, &t, -1), Some(5));
        d.history(false);
        // Undo restores the playhead at the range conversion, just as in
        // FrameWeave. The following single-frame edit is a new operation.
        assert_eq!(d.frame, 0);
        assert_eq!(d.bone_flags(&t), &[8]);
        assert!(
            track(&d, &t)
                .iter()
                .all(|k| k.curves == [[15, 30, 85, 90]; 4])
        );
        d.scrub(6);
        register(&mut d, false).unwrap();
        assert_eq!(d.bone_flags(&t), &[6, 8]);
        assert_eq!(track(&d, &t).len(), 5);
        d.history(false);
        assert_eq!(d.bone_flags(&t), &[8]);
        assert_eq!(track(&d, &t).len(), 4);
    }
}

/// The menu needs availability only. Avoid building the full bone list when
/// opening command search or repainting the menu.
pub(super) fn menu_targets(d: &Document) -> (bool, bool) {
    let Some(actor) = d.scene.actors.get(d.actor) else { return (false, false) };
    let model = &actor.model;
    let mut driven = model.bodies.iter()
        .filter(|body| matches!(body.mode, 1 | 2) && body.mass > 0.)
        .filter_map(|body| model.bones.get(body.bone?))
        .peekable();
    if driven.peek().is_none() {
        return (false, false);
    }
    let Target::Bone(index, name) = &d.target else { return (true, false) };
    if !d.timeline.selected_rows.contains(&d.target) {
        return (true, *index == d.actor && driven.any(|bone| bone.name == *name));
    }
    let names: HashSet<&str> = d.timeline.selected_rows.iter()
        .filter_map(|row| match row {
            Target::Bone(i, n) if *i == d.actor => Some(n.as_str()),
            _ => None,
        })
        .collect();
    (true, driven.any(|bone| names.contains(bone.name.as_str())))
}
impl Document {
    pub(crate) fn can_physics_key(&self) -> bool {
        self.physics_target_index().is_some()
    }
    pub(crate) fn key_physics(&mut self, enabled: bool) -> Result<()> {
        let i = self
            .physics_target_index()
            .context("物理ボーンを選択してください")?;
        register_tracks(self, enabled, vec![(i, self.target.clone())])?;
        Ok(())
    }
}
#[cfg(test)]
#[derive(Default)]
struct State {show:u8,joints:bool}
#[cfg(test)]
impl State {
    fn toggle_joints(&mut self) {
        if self.show == 0 {
            self.show = 1;
            self.joints = true;
        } else {
            self.joints = !self.joints;
        }
    }
}
