//! Per-model corrections in local space. Graph keys and the original motion
//! remain independently editable. The solver sees the result before IK.
use crate::{
    edit::Document,
    motion::{Actor, BoneKey, FaceKey, Motion},
    scene,
};
use anyhow::{Context as _, Result, ensure};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Layer {
    pub start: u32,
    pub end: u32,
    pub gain: u8,
    pub enabled: bool,
    pub bones: Arc<BTreeMap<String, (Vec3, Quat)>>,
    pub faces: Arc<BTreeMap<String, f32>>,
}

impl Layer {
    pub fn valid(&self) -> bool {
        self.start <= self.end
            && self.end <= 1_000_000
            && self.gain <= 100
            && (!self.bones.is_empty() || !self.faces.is_empty())
            && self
                .bones
                .values()
                .all(|(p, q)| p.is_finite() && (0.999..=1.001).contains(&q.length_squared()))
            && self.faces.values().all(|v| v.is_finite())
    }
    fn weight(&self, frame: f32) -> f32 {
        if !self.enabled || self.gain == 0 {
            return 0.;
        }
        // A single-frame fix is an impulse; at fractional playback rates,
        // match the linear key immediately outside each inclusive endpoint.
        (frame - self.start as f32 + 1.)
            .min(self.end as f32 + 1. - frame)
            .clamp(0., 1.)
            * (self.gain as f32 / 100.)
    }
    pub fn label(&self) -> String {
        let mut names = self.bones.keys().chain(self.faces.keys());
        let first = names.next().map_or("", |n| n.as_str());
        let n = names.count();
        let suffix = if n == 0 {
            String::new()
        } else {
            format!(" +{n}")
        };
        format!("{}–{} F   {first}{suffix}", self.start, self.end)
    }
}

impl Motion {
    pub fn corrected_bone(&self, name: &str, frame: f32, mut p: Vec3, mut q: Quat) -> (Vec3, Quat) {
        if let Some(t) = self.overlays.bones.get(name) {
            (p,q) = scene::bone(t.at(frame), frame);
        }
        // A pending edit replaces the base channel in the preview. Compose
        // the newest delta first to retain that exact preview on capture.
        for layer in self.corrections.iter().rev() {
            let w = layer.weight(frame);
            if w > 0.
                && let Some(&(offset, rotation)) = layer.bones.get(name)
            {
                p += offset * w;
                q = (q * Quat::IDENTITY.slerp(rotation, w)).normalize();
            }
        }
        (p, q)
    }
    pub fn corrected_face(&self, name: &str, frame: f32, mut value: f32) -> f32 {
        if let Some(weight) = self.phrase_value(name, frame) { return weight; }
        if let Some(t) = self.overlays.faces.get(name) { value = scene::face(t.at(frame), frame); }
        let mut adjusted = false;
        for layer in self.corrections.iter().rev() {
            let w = layer.weight(frame);
            if w > 0.
                && let Some(offset) = layer.faces.get(name)
            {
                value += offset * w;
                adjusted = true;
            }
        }
        if adjusted { value.clamp(0., 1.) } else { value }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Capture(bool),
    Toggle(usize),
    Gain(usize, i16),
    Remove(usize),
}

impl Document {
    pub fn pending_correction(&self) -> bool {
        self.has_drafts()
            && (self.draft.changes.keys().any(|(i, _)| *i == self.actor)
                || self.draft.faces.keys().any(|(i, _)| *i == self.actor))
    }

    fn capture_correction(&self, range: bool) -> Result<Layer> {
        let actor = &self.scene.actors[self.actor];
        let (start, end) = if range {
            (self.start, self.last)
        } else {
            (self.frame, self.frame)
        };
        ensure!(
            (start..=end).contains(&self.frame),
            "再生範囲の中で調整してください"
        );
        ensure!(
            self.pending_correction(),
            "手動キーでボーンや表情を調整してください"
        );
        let f = self.frame as f32;
        let mut bones = BTreeMap::new();
        let mut faces = BTreeMap::new();
        for ((i, name), key) in &self.draft.changes {
            if *i != self.actor {
                continue;
            }
            let index = actor
                .model
                .bones
                .iter()
                .position(|b| &b.name == name)
                .context("修正対象のボーンが見つかりません")?;
            let (p, q) = actor
                .motion
                .bones
                .get(name)
                .map_or((Vec3::ZERO, Quat::IDENTITY), |keys| {
                    crate::parenting::bone_sample(actor, index, keys, f)
                });
            let offset = key.pos - p;
            let delta = (q.conjugate() * key.rot).normalize();
            if offset != Vec3::ZERO || delta.xyz().length_squared() > 1e-14 {
                bones.insert(name.clone(), (offset, delta));
            }
        }
        for ((i, name), value) in &self.draft.faces {
            if *i != self.actor {
                continue;
            }
            let base = actor
                .motion
                .faces
                .get(name)
                .map_or(0., |keys| scene::face(keys, f));
            if base != *value {
                faces.insert(name.clone(), *value - base);
            }
        }
        let layer = Layer {
            start,
            end,
            gain: 100,
            enabled: true,
            bones: Arc::new(bones),
            faces: Arc::new(faces),
        };
        ensure!(
            layer.valid(),
            "元のキーと異なるボーンまたは表情を指定してください"
        );
        Ok(layer)
    }

    pub(crate) fn edit_correction(&mut self, action: Action) -> Result<String> {
        let actor = self.actor;
        let a = self
            .scene
            .actors
            .get(actor)
            .context("モデルを選択してください")?;
        ensure!(a.accessory.is_empty(), "モデルを選択してください");
        let mut next = a.motion.corrections.clone();
        let missing = "修正レイヤーが見つかりません";
        match action {
            Action::Capture(range) => {
                next.push(self.capture_correction(range)?);
                self.draft.changes.retain(|(i, _), _| *i != actor);
                self.draft.faces.retain(|(i, _), _| *i != actor);
                self.face_controls.reset.clear();
            }
            Action::Toggle(i) => {
                let layer = next.get_mut(i).context(missing)?;
                layer.enabled ^= true;
            }
            Action::Gain(i, delta) => {
                let layer = next.get_mut(i).context(missing)?;
                let gain = (i16::from(layer.gain) + delta).clamp(0, 100) as u8;
                if layer.gain == gain {
                    return Ok(format!("{}%", gain));
                }
                layer.gain = gain;
            }
            Action::Remove(i) => {
                ensure!(i < next.len(), "{missing}");
                next.remove(i);
            }
        }
        let previous = std::mem::replace(&mut self.scene.actors[actor].motion.corrections, next);
        self.commit_corrections(actor, previous);
        Ok(if self.english_ui {
            "Correction layers updated. Base keys unchanged."
        } else {
            "修正レイヤーを更新しました。元のキーは保持されています"
        }
        .into())
    }
}

// VMD has no additive layers. Resample affected channels only, including
// boundary segments so inserting guard keys cannot change a Bezier arc.
pub(crate) fn bake(actor: &Actor, out: &mut Motion, end: u32) -> Result<()> {
    out.corrections.clear();
    out.overlays = Default::default();
    // Bake corrections on the base curve, before substituting any dialogue.
    let mut base;
    let source = if actor.motion.phrases.is_empty() || (actor.motion.corrections.is_empty() && actor.motion.overlays.is_empty()) {
        &actor.motion
    } else {
        base = actor.motion.clone();
        base.phrases = Default::default();
        &base
    };
    let active = || {
        source
            .corrections
            .iter()
            .filter(|l| l.enabled && l.gain > 0 && l.start <= end)
    };
    let bones = active()
        .flat_map(|l| l.bones.keys())
        .chain(source.overlays.bones.keys())
        .collect::<BTreeSet<_>>();
    let faces = active()
        .flat_map(|l| l.faces.keys())
        .chain(source.overlays.faces.keys())
        .collect::<BTreeSet<_>>();
    let mut budget = 2_000_000usize;
    for name in bones {
        let slot = actor
            .model
            .bones
            .iter()
            .position(|b| &b.name == name)
            .with_context(|| format!("修正先のボーン「{name}」がありません"))?;
        let keys = source
            .bones
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let ranges = bake_segments(
            keys,
            |k| k.frame,
            active().filter(|l| l.bones.contains_key(name)).map(|l| (l.start,l.end))
                .chain(source.overlays.bones.get(name).into_iter().flat_map(|t| &t.spans)
                    .filter(|s| s.lo <= end).map(|s| (s.lo,s.hi))),
            end,
            &mut budget,
        )?;
        let mut off = Vec::new();
        let row = rebuild(
            keys,
            |k| k.frame,
            &ranges,
            |frame| {
                let (p, q) = crate::parenting::bone_sample(actor, slot, keys, frame as f32);
                let (pos, rot) = source.corrected_bone(name, frame as f32, p, q);
                // The first key retains the incoming curve from the untouched
                // segment to its left. Its original VMD layout belongs with it.
                if ranges.binary_search_by_key(&frame, |r| r.0).is_ok()
                    && let Ok(i) = keys.binary_search_by_key(&frame, |k| k.frame)
                {
                    return BoneKey {
                        pos,
                        rot,
                        ..keys[i].clone()
                    };
                }
                BoneKey {
                    frame,
                    pos,
                    rot,
                    curves: [scene::LINE; 4],
                    ..Default::default()
                }
            },
        );
        if source.physics_off.contains_key(name) || source.overlays.bones.contains_key(name) {
            for k in &row {
                let Some((source_keys, flags)) = source.physics_track(name, k.frame as f32) else { continue };
                let n = source_keys.partition_point(|old| old.frame <= k.frame);
                if n > 0 && flags.binary_search(&source_keys[n - 1].frame).is_ok() {
                    off.push(k.frame);
                }
            }
            out.physics_off.insert(name.clone(), off);
        }
        out.bones.insert(name.clone(), row);
    }
    for name in faces {
        ensure!(
            actor.model.morphs.iter().any(|m| &m.name == name),
            "修正先の表情「{name}」がありません"
        );
        let keys = source
            .faces
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let ranges = bake_segments(
            keys,
            |k| k.frame,
            active().filter(|l| l.faces.contains_key(name)).map(|l| (l.start,l.end))
                .chain(source.overlays.faces.get(name).into_iter().flat_map(|t| &t.spans)
                    .filter(|s| s.lo <= end).map(|s| (s.lo,s.hi))),
            end,
            &mut budget,
        )?;
        let row = rebuild(
            keys,
            |k| k.frame,
            &ranges,
            |frame| FaceKey {
                frame,
                value: source.corrected_face(name, frame as f32, scene::face(keys, frame as f32)),
            },
        );
        out.faces.insert(name.clone(), row);
    }
    out.bake_phrases(end);
    Ok(())
}

fn bake_segments<T>(
    keys: &[T],
    at: impl Fn(&T) -> u32,
    layers: impl Iterator<Item = (u32,u32)>,
    end: u32,
    budget: &mut usize,
) -> Result<Vec<(u32, u32)>> {
    let mut ranges = Vec::new();
    for (lo,hi) in layers {
        let mut first = lo.saturating_sub(1);
        let mut last = hi.saturating_add(1).min(end);
        let before = keys.partition_point(|k| at(k) <= first);
        if before > 0 && before < keys.len() {
            first = at(&keys[before - 1]);
        }
        let after = keys.partition_point(|k| at(k) < last);
        if after > 0 && after < keys.len() {
            last = at(&keys[after]);
        }
        ranges.push((first, last));
    }
    ranges.sort_unstable();
    let mut spans: Vec<(u32, u32)> = Vec::new();
    for (lo, hi) in ranges {
        if let Some(prev) = spans.last_mut().filter(|p| p.1 >= lo) {
            prev.1 = prev.1.max(hi);
        } else {
            spans.push((lo, hi));
        }
    }
    for (lo, hi) in &spans {
        *budget = budget
            .checked_sub((hi - lo) as usize + 1)
            .context("VMD に変換する修正キーが多すぎます。修正区間を短くしてください")?;
    }
    Ok(spans)
}

fn rebuild<T: Clone>(
    keys: &[T],
    at: impl Fn(&T) -> u32,
    ranges: &[(u32, u32)],
    mut key: impl FnMut(u32) -> T,
) -> Vec<T> {
    let mut out = Vec::new();
    let mut rest = keys;
    for &(lo, hi) in ranges {
        let before = rest.partition_point(|k| at(k) < lo);
        out.extend_from_slice(&rest[..before]);
        rest = &rest[rest.partition_point(|k| at(k) <= hi)..];
        out.extend((lo..=hi).map(&mut key));
    }
    out.extend_from_slice(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn correction_range_mix_mute_undo_and_vmd_keep_the_source() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.frame = 40;
        d.start = 35;
        d.last = 44;
        let original = d.scene.actors[0].motion.clone();
        let (p, q) = scene::bone(&original.bones["頭"], 40.);
        d.draft.frame = 40;
        d.draft.changes.insert(
            (0, "頭".into()),
            BoneKey {
                frame: 40,
                pos: p + Vec3::X,
                rot: q * Quat::from_rotation_x(0.3),
                ..Default::default()
            },
        );
        d.draft.faces.insert((0, "まばたき".into()), 0.5);
        d.edit_correction(Action::Capture(true))?;
        assert!(!d.has_drafts());
        d.edit_correction(Action::Gain(0, -30))?;
        d.edit_correction(Action::Toggle(0))?;
        assert_eq!(
            d.scene.actors[0].motion.corrected_face("まばたき", 40., 0.),
            0.
        );
        d.history(false);
        let m = &d.scene.actors[0].motion;
        assert_eq!(m.corrections[0].gain, 70);
        let copy: Motion = serde_json::from_slice(&serde_json::to_vec(m)?)?;
        assert_eq!(copy.corrected_face("まばたき", 40., 0.), 0.35);
        let baked = crate::project::motion_snapshot(&d.scene, Some(0))?;
        assert!(baked.corrections.is_empty());
        assert_eq!(baked.bones["左腕"], original.bones["左腕"]);
        for frame in 0..=120 {
            let f = frame as f32;
            let (p, q) = scene::bone(&original.bones["頭"], f);
            let (pos, rot) = scene::bone(&baked.bones["頭"], f);
            let weight = if (35..=44).contains(&frame) { 0.7 } else { 0. };
            assert!((pos - p - weight * Vec3::X).length() < 1e-5);
            assert!(rot.dot(q * Quat::from_rotation_x(weight * 0.3)).abs() > 0.99999);
            assert_eq!(
                scene::face(&baked.faces["まばたき"], f),
                scene::face(&original.faces["まばたき"], f) + weight * 0.5
            );
        }
        assert_eq!(m.bones, original.bones);
        assert_eq!(m.faces, original.faces);
        d.edit_correction(Action::Remove(0))?;
        assert!(d.scene.actors[0].motion.corrections.is_empty());
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.corrections.len(), 1);
        d.history(true);
        assert!(d.scene.actors[0].motion.corrections.is_empty());
        Ok(())
    }
}
