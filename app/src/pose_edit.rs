use crate::{
    edit::Document,
    motion::{AccessoryKey, BoneKey, FaceKey},
    scene::Pose,
    track::{Channel, Keys, Target},
};
use glam::{Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub struct Draft {
    pub manual: bool,
    pub frame: u32,
    pub faces: BTreeMap<(usize, String), f32>,
    pub changes: BTreeMap<(usize, String), BoneKey>,
    pub accessories: BTreeMap<usize, AccessoryKey>,
}

// Pending changes are a single frame-local edit. Keep them out of the
// scene's undo stack and never store them in a project or another tab.
pub(crate) struct UndonePose {
    version: u64,
    draft: Draft,
    reset: BTreeMap<(usize, String), Option<f32>>,
    // A partial review can leave other edits pending. Undo the reviewed
    // operation first, without discarding those unrelated edits.
    redo: bool,
    registration: Option<u64>,
}
// Capture a single pending channel at pointer-down. Esc should restore that
// channel without losing edits on the same item or on other actors.
pub enum Prior {
    Bone((usize, String), Option<BoneKey>),
    Face {
        id: (usize, String),
        weight: Option<f32>,
        // A reset can cover a previous draft or an interpolated value.
        reset: Option<Option<f32>>,
    },
    Accessory(usize, Option<AccessoryKey>),
}

// Each property tweak is relative to the active bone. Keep the other
// channels' starting values for the whole gesture, not the last mouse event.
pub(crate) struct BoneChannels {
    owner: u64,
    actor: usize,
    frame: u32,
    axis: usize,
    reference: f32,
    changed: bool,
    entries: Vec<BoneStart>,
}

struct BoneStart {
    name: String,
    base: BoneKey,
    prior: Option<BoneKey>,
    direction: Vec3,
    constrain: bool,
}

impl BoneChannels {
    pub(crate) fn capture(
        d: &Document,
        axis: usize,
        mut basis: impl FnMut(usize) -> Option<(Vec3, bool)>,
    ) -> Option<Self> {
        if axis >= 6 || !matches!(d.target, Target::Bone(..)) {
            return None;
        }
        let actor = d.scene.actors.get(d.actor)?;
        let names = d.pose_selection();
        let mut entries = Vec::with_capacity(names.len());
        // Box selection and Select All must not scan the entire model once
        // for every selected bone. Keep single-joint drags allocation light.
        let slots = (names.len() > 2).then(|| {
            actor
                .model
                .bones
                .iter()
                .enumerate()
                .map(|(i, b)| (b.name.as_str(), i))
                .collect::<std::collections::HashMap<_, _>>()
        });
        for name in names {
            let slot = match &slots {
                Some(map) => map.get(name.as_str()).copied(),
                None => actor.model.bones.iter().position(|b| b.name == name),
            };
            let Some(i) = slot else {
                continue;
            };
            let Some((direction, constrain)) = basis(i) else {
                continue;
            };
            let prior = d
                .draft
                .changes
                .get(&(d.actor, name.clone()))
                .filter(|k| k.frame == d.frame)
                .cloned();
            let base = prior.clone().unwrap_or_else(|| {
                let keys = actor
                    .motion
                    .bones
                    .get(&name)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if let Ok(j) = keys.binary_search_by_key(&d.frame, |k| k.frame) {
                    return keys[j].clone();
                }
                let (pos, rot) = crate::parenting::bone_sample(actor, i, keys, d.frame as f32);
                BoneKey {
                    frame: d.frame,
                    pos,
                    rot,
                    curves: [crate::scene::LINE; 4],
                    ..Default::default()
                }
            });
            entries.push(BoneStart {
                name,
                base,
                prior,
                direction,
                constrain,
            });
        }
        Some(Self {
            owner: d.mcp_id,
            actor: d.actor,
            frame: d.frame,
            axis,
            reference: entries.first()?.base.value(axis),
            changed: false,
            entries,
        })
    }

    fn selected(d: &Document, axis: usize) -> Option<Self> {
        if d.timeline.selected_rows.len() < 2 || !d.timeline.selected_rows.contains(&d.target) {
            return None;
        }
        Self::capture(d, axis, |_| Some((Vec3::ZERO, false))).filter(|b| b.entries.len() > 1)
    }

    // Keep tracks immutable during the drag. Only one sampled pose per joint
    // needs to be updated, independent of the number of frames in the motion.
    pub(crate) fn preview(&mut self, d: &mut Document, delta: f32) {
        self.stage_delta(d, delta, false);
    }

    fn stage_delta(&mut self, d: &mut Document, delta: f32, explicit_entry: bool) {
        if self.owner != d.mcp_id || self.frame != d.frame || !delta.is_finite() {
            return;
        }
        if d.draft.frame != self.frame {
            d.discard_pose();
            d.draft.frame = self.frame;
        }
        // Confirming the displayed value keys the current pose, even between
        // keys. Dragging back to the starting point still cancels the gesture.
        self.changed = explicit_entry || delta != 0.;
        for start in &self.entries {
            let mut key = start.base.clone();
            if delta != 0. {
                if start.direction == Vec3::ZERO {
                    key.set(self.axis, key.value(self.axis) + delta);
                } else if self.axis < 3 {
                    key.pos += start.direction * delta;
                } else {
                    let axis = start.direction;
                    let mut q = key.rot;
                    if start.constrain {
                        let v = axis * axis.dot(Vec3::new(q.x, q.y, q.z));
                        q = Quat::from_xyzw(v.x, v.y, v.z, q.w);
                        q = if q.length_squared() > 1e-12 {
                            q.normalize()
                        } else {
                            Quat::IDENTITY
                        };
                    }
                    key.rot = (Quat::from_axis_angle(axis, delta.to_radians()) * q).normalize();
                }
            }
            d.draft
                .changes
                .insert((self.actor, start.name.clone()), key);
        }
        // All changed channels are now covered by visual_drafts_only.
        d.bone_preview_changed(self.actor, true);
    }

    pub(crate) fn finish(self, d: &mut Document, mut before: crate::edit::Edit, cancel: bool) {
        if self.owner != d.mcp_id || d.draft.frame != self.frame {
            return;
        }
        if cancel || !self.changed || self.frame != d.frame {
            let visual = d.visual_drafts_only();
            for start in self.entries {
                restore(&mut d.draft.changes, (self.actor, start.name), start.prior);
            }
            d.bone_preview_changed(self.actor, visual);
            return;
        }
        if d.draft.manual {
            return;
        }
        let mut written = BTreeSet::new();
        for start in self.entries {
            let id = (self.actor, start.name);
            if let Some(key) = d.draft.changes.remove(&id) {
                let target = Target::Bone(self.actor, id.1);
                d.write_bone_pose(&mut before, &target, key);
                written.insert(target);
            }
        }
        if !written.is_empty() {
            d.select_pose_keys(written);
            d.commit_keys(before);
        }
    }
}

impl Document {
    pub(crate) fn selected_bone_count(&self) -> usize {
        if !matches!(self.target, Target::Bone(..))
            || !self.timeline.selected_rows.contains(&self.target)
        {
            return 0;
        }
        self.timeline
            .selected_rows
            .iter()
            .filter(|t| matches!(t, Target::Bone(i, _) if *i == self.actor))
            .count()
    }

    pub(crate) fn pose_selection(&self) -> Vec<String> {
        let Target::Bone(actor, active) = &self.target else {
            return vec![];
        };
        if *actor != self.actor {
            return vec![];
        }
        let rows = &self.timeline.selected_rows;
        let mut names = vec![active.clone()];
        if rows.contains(&self.target) {
            names.extend(rows.iter().filter_map(|row| match row {
                Target::Bone(i, name) if i == actor && name != active => Some(name.clone()),
                _ => None,
            }));
        }
        names
    }
}
fn restore<K: Ord, V>(map: &mut BTreeMap<K, V>, id: K, value: Option<V>) {
    if let Some(v) = value {
        map.insert(id, v);
    } else {
        map.remove(&id);
    }
}
impl Document {
    pub fn prior_draft(&self) -> Option<Prior> {
        if !self.manual_key() {
            return None;
        }
        let active = self.draft.frame == self.frame;
        match &self.target {
            Target::Bone(i, name) => {
                let id = (*i, name.clone());
                let key = self.draft.changes.get(&id).filter(|_| active).cloned();
                Some(Prior::Bone(id, key))
            }
            Target::Face(i, name) => {
                let id = (*i, name.clone());
                let weight = self.draft.faces.get(&id).filter(|_| active).copied();
                let reset = self.face_controls.reset.get(&id).filter(|_| active).copied();
                Some(Prior::Face { id, weight, reset })
            }
            Target::Accessory(i) => Some(Prior::Accessory(
                *i,
                self.draft.accessories.get(i).filter(|_| active).cloned(),
            )),
            _ => None,
        }
    }
    pub fn restore_draft(&mut self, prior: Prior) {
        if self.draft.frame != self.frame {
            return;
        }
        let visual = self.visual_drafts_only();
        match prior {
            Prior::Bone(id, v) => restore(&mut self.draft.changes, id, v),
            Prior::Face { id, weight, reset } => {
                restore(&mut self.face_controls.reset, id.clone(), reset);
                restore(&mut self.draft.faces, id, weight);
            }
            Prior::Accessory(id, v) => restore(&mut self.draft.accessories, id, v),
        }
        self.preview_changed(visual);
    }
    pub fn has_drafts(&self) -> bool {
        self.draft.frame == self.frame && self.draft_count() > 0
    }
    pub fn draft_count(&self) -> usize {
        self.draft.changes.len() + self.draft.faces.len() + self.draft.accessories.len()
    }
    pub(crate) fn pending_playback_hint(&self) -> String {
        let n = self.draft_count();
        if self.english_ui {
            format!("Open “Pending {n}” and record or discard the changes before playback.")
        } else {
            format!("「未登録 {n}」を開き、残す変更をキーに登録し、不要な変更を破棄してから再生してください。")
        }
    }
    fn can_step_draft(&self, redo: bool) -> bool {
        self.undone_pose.as_ref().is_some_and(|p|
            p.redo == redo && p.version == self.version && p.draft.frame == self.frame
            && p.registration.is_none_or(|revision| revision == self.changed))
    }
    pub(crate) fn can_restore_pose(&self) -> bool {
        self.can_step_draft(true)
    }
    pub(crate) fn history_available(&self, redo: bool) -> bool {
        if redo {
            self.can_restore_pose() || (!self.has_drafts() && !self.redo.is_empty())
        } else {
            self.has_drafts() || self.can_step_draft(false) || !self.undo.is_empty()
        }
    }
    pub(crate) fn step_pending_pose(&mut self, redo: bool) -> bool {
        if self.can_step_draft(redo) {
            let mut saved = self.undone_pose.take().unwrap();
            let visual = self.visual_drafts_only();
            if saved.registration.is_some() {
                self.history(redo);
                saved.registration = Some(self.changed);
            }
            let manual = self.draft.manual;
            std::mem::swap(&mut self.draft, &mut saved.draft);
            std::mem::swap(&mut self.face_controls.reset, &mut saved.reset);
            self.draft.manual = manual;
            self.preview_changed(visual && self.visual_drafts_only());
            saved.version = self.version;
            saved.redo = !redo;
            self.undone_pose = Some(saved);
        } else {
            if redo || !self.has_drafts() {
                return false;
            }
            let visual = self.visual_drafts_only();
            let empty = Draft { frame: self.frame, manual: self.draft.manual, ..Default::default() };
            let draft = std::mem::replace(&mut self.draft, empty);
            let reset = std::mem::take(&mut self.face_controls.reset);
            self.preview_changed(visual);
            self.undone_pose = Some(Box::new(UndonePose {
                version: self.version, draft, reset, redo: true, registration: None,
            }));
        }
        true
    }
    pub fn discard_pose(&mut self) {
        self.undone_pose = None;
        self.face_controls.reset.clear();
        if self.draft_count() > 0 {
            let visual = self.visual_drafts_only();
            let only_bones = self.draft.faces.is_empty() && self.draft.accessories.is_empty()
                && self.draft.changes.keys().all(|(i, _)| *i == self.actor);
            self.draft.faces.clear();
            self.draft.changes.clear();
            self.draft.accessories.clear();
            self.preview_changed(visual);
            if only_bones {
                self.note_bone_edit(self.actor);
            }
        }
    }
    pub fn property_keys(&self) -> Keys {
        self.pending_keys_for(&self.target).unwrap_or_else(|| self.keys())
    }
    pub(crate) fn property_values(&self) -> [f32; 8] {
        self.pending_property_values()
            .unwrap_or_else(|| self.target.values_at(&self.scene, self.frame))
    }
    pub(crate) fn pending_property_values(&self) -> Option<[f32; 8]> {
        self.pending_keys_for(&self.target)
            .map(|keys| keys.components(self.frame as f32, false))
    }
    pub(crate) fn pending_keys_for(&self, target: &Target) -> Option<Keys> {
        if let Target::Accessory(i) = target
            && let Some(k) = self.pending_accessory(*i)
        {
            return Some(Keys::Accessory(vec![k.clone()]));
        }
        if self.has_drafts()
            && let Target::Bone(i, n) = target
            && let Some(b) = self.draft.changes.get(&(*i, n.clone()))
        {
            return Some(Keys::Bone(vec![b.clone()]));
        }
        if self.has_drafts()
            && let Target::Face(i, n) = target
            && let Some(v) = self.draft.faces.get(&(*i, n.clone()))
        {
            return Some(Keys::Face(vec![FaceKey {
                frame: self.frame,
                value: *v,
            }]));
        }
        None
    }
    pub fn pending_accessory(&self, actor: usize) -> Option<&AccessoryKey> {
        self.draft
            .accessories
            .get(&actor)
            .filter(|k| k.frame == self.frame)
    }
    pub fn stage_face(&mut self, value: f32) {
        if self.draft.frame != self.frame {
            self.discard_pose();
        }
        if let Target::Face(i, n) = &self.target {
            self.face_controls.reset.remove(&(*i, n.clone()));
            self.draft.frame = self.frame;
            self.draft
                .faces
                .insert((*i, n.clone()), value.clamp(0., 1.));
            self.preview_changed(self.visual_morph(*i, n));
        }
    }
    /// Manual adjustments that return to the sampled value are no longer
    /// pending. Explicit registration can still create a key at that value.
    pub(crate) fn adjust_face(&mut self, value: f32) {
        let Target::Face(actor, name) = &self.target else {
            return;
        };
        let value = value.clamp(0., 1.);
        let initial = self.scene.actors.get(*actor)
            .and_then(|a| a.motion.faces.get(name))
            .map_or(0., |keys| crate::scene::face(keys, self.frame as f32));
        if initial != value {
            self.stage_face(value);
            return;
        }
        if self.draft.frame == self.frame {
            let id = (*actor, name.clone());
            if self.draft.faces.remove(&id).is_some() {
                self.face_controls.reset.remove(&id);
                self.preview_changed(self.visual_morph(id.0, &id.1));
            }
        }
    }
    /// A morph has one linear channel. The gesture owns the undo snapshot,
    /// so updating this key cannot change interpolation on adjacent keys.
    pub(crate) fn drag_face(&mut self, value: f32, manual: bool) {
        let Target::Face(i, name) = &self.target else { return };
        if !value.is_finite() {
            return;
        }
        if manual {
            self.adjust_face(value);
            return;
        }
        let mode = self.insertion();
        if !self.target.same_key_value(&self.scene, self.frame, 0, value)
            && self.target.insert_key(&mut self.scene, self.frame, 0, value, mode).is_some()
        {
            self.preview_changed(self.visual_morph(*i, name));
        }
        if self.sel.len() != 1 || !self.sel.contains(&self.frame) {
            self.sel = BTreeSet::from([self.frame]);
        }
    }
    pub fn modify_value(&mut self, axis: usize, value: f32) {
        self.axis = axis;
        if let Some(mut bones) = BoneChannels::selected(self, axis) {
            let delta = value - bones.reference;
            if delta.is_finite() {
                let before = self.snapshot();
                bones.stage_delta(self, delta, true);
                bones.finish(self, before, false);
            }
        } else if self.manual_key() && matches!(self.target, Target::Face(..)) {
            self.adjust_face(value);
        } else if self.draft.manual && matches!(self.target, Target::Bone(..)) {
            let mut keys = self.property_keys();
            keys.put(self.frame, axis, value);
            self.stage_bone(&keys);
        } else if self.draft.manual && let Target::Accessory(i) = self.target {
            let mut key = self.accessory_sample(i);
            key.set(axis, value);
            self.stage_accessory_key(i, key);
        } else {
            self.key(value)
        }
    }
    pub(crate) fn accessory_sample(&self, actor: usize) -> AccessoryKey {
        self.pending_accessory(actor).cloned().unwrap_or_else(|| {
            crate::track::accessory_at(&self.scene.actors[actor].accessory, self.frame)
        })
    }
    // A drag is visible to the viewport but does not split or replace the
    // authored lane until pointer-up. All updates affect a single sample.
    pub(crate) fn preview_accessory_value(&mut self, axis: usize, value: f32) {
        let Target::Accessory(i) = self.target else { return };
        if !value.is_finite() || axis >= 8 {
            return;
        }
        let mut key = self.accessory_sample(i);
        key.set(axis, value);
        if self.pending_accessory(i) != Some(&key) {
            self.stage_accessory_key(i, key);
        }
    }
    pub(crate) fn finish_accessory_drag(
        &mut self,
        before: crate::edit::Edit,
        prior: Option<Prior>,
        cancel: bool,
    ) {
        let Some((Target::Accessory(i), Keys::Accessory(keys))) = before.channels.first() else {
            return;
        };
        let i = *i;
        let Some(sample) = self.pending_accessory(i) else { return };
        let original = match &prior {
            Some(Prior::Accessory(_, Some(key))) => key.clone(),
            _ => crate::track::accessory_at(keys, self.frame),
        };
        if cancel || self.target != Target::Accessory(i) || sample == &original {
            self.restore_draft(prior.unwrap_or(Prior::Accessory(i, None)));
        } else if prior.is_none() {
            let key = self.draft.accessories.remove(&i).unwrap();
            crate::track::put_accessory_frame(&mut self.scene.actors[i].accessory, key);
            self.select_pose_keys([self.target.clone()].into());
            self.commit(before);
        }
    }
    pub(crate) fn stage_accessory_key(&mut self, actor: usize, key: AccessoryKey) {
        if self.draft.frame != self.frame {
            self.discard_pose();
        }
        self.draft.frame = self.frame;
        self.draft.accessories.insert(actor, key);
        self.version += 1;
    }
    #[cfg(test)]
    pub fn stage_accessory(&mut self, keys: &Keys) {
        if let (Target::Accessory(actor), Keys::Accessory(v)) = (&self.target, keys)
            && let Ok(index) = v.binary_search_by_key(&self.frame, |k| k.frame)
        {
            self.stage_accessory_key(*actor, v[index].clone());
        }
    }
    pub fn stage_bone(&mut self, keys: &Keys) {
        if self.draft.frame != self.frame {
            self.discard_pose();
        }
        if let (Target::Bone(actor, n), Keys::Bone(v)) = (&self.target, keys)
            && let Some(k) = v.iter().find(|k| k.frame == self.frame)
        {
            self.draft.frame = self.frame;
            self.draft.changes.insert((*actor, n.clone()), k.clone());
            self.bone_preview_changed(*actor, true);
        }
    }
    pub fn apply_bone_values(
        &mut self,
        names: &BTreeSet<String>,
        values: [Option<f32>; 6],
    ) -> usize {
        self.write_bone_fields(names,values,false)
    }
    pub(crate) fn bone_field_preview(&mut self, values:[Option<f32>;6])->Draft {
        let original=self.draft.clone();
        self.draft.manual=true;
        if self.frame!=self.draft.frame {self.draft=Draft {frame:self.frame,manual:true,..Default::default()};}
        self.write_bone_fields(&self.pose_selection().into_iter().collect(),values,true);
        std::mem::replace(&mut self.draft,original)
    }
    fn write_bone_fields(&mut self,names:&BTreeSet<String>,values:[Option<f32>;6],preview:bool)->usize {
        let mut before = (!self.draft.manual).then(|| self.snapshot());
        let actor = self.actor;
        let frame = self.frame;
        let mut written = BTreeSet::new();
        for name in names {
            let target = Target::Bone(actor, name.clone());
            let id = (actor, name.clone());
            let pending = if self.has_drafts() {
                self.draft.changes.get(&id)
            } else {
                None
            };
            let Some(model) = self.scene.actors.get(actor) else {
                break;
            };
            let keys = model
                .motion
                .bones
                .get(name)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let (mut pos, rot) = pending
                .map(|k| (k.pos, k.rot))
                .unwrap_or_else(|| crate::scene::bone(keys, frame as f32));
            let mut angles = crate::scene::angles(rot);
            let mut moved = false;
            let mut turned = false;
            for (i, v) in values.iter().enumerate() {
                let Some(v) = v.filter(|v| v.is_finite()) else {
                    continue;
                };
                if i < 3 {
                    if pos[i] != v {
                        pos[i] = v;
                        moved = true;
                    }
                } else if angles[i - 3].to_degrees() != v {
                    angles[i - 3] = v.to_radians();
                    turned = true;
                }
            }
            if !moved && !turned {
                continue;
            }
            let mut k = pending
                .cloned()
                .or_else(|| {
                    keys.binary_search_by_key(&frame, |k| k.frame)
                        .ok()
                        .map(|i| keys[i].clone())
                })
                .unwrap_or(BoneKey {
                    frame,
                    pos,
                    rot,
                    curves: [crate::scene::LINE; 4],
                    ..Default::default()
                });
            k.pos = pos;
            k.rot = if turned {
                crate::scene::rotate(angles)
            } else {
                rot
            };
            if let Some(old) = &mut before {
                self.write_bone_pose(old, &target, k);
            } else {
                if self.draft.frame != frame {
                    self.discard_pose();
                }
                self.draft.frame = frame;
                self.draft.changes.insert(id, k);
            }
            written.insert(target);
        }
        let count = written.len();
        if count > 0 && !preview {
            if let Some(before) = before {
                self.select_pose_keys(written);
                self.commit_keys(before);
            } else {
                self.bone_preview_changed(actor, true);
            }
        }
        count
    }
    pub(crate) fn recording_selected_bones(&self) -> bool {
        let Target::Bone(actor, name) = &self.target else { return false };
        self.selected_bone_count() > 1 || (self.has_drafts()
            && self.draft.changes.contains_key(&(*actor, name.clone())))
    }
    // S / Enter and the inspector diamond key only the current target.
    // Explicit multi-track recording is handled first by timeline_command.
    pub(crate) fn record_active_track(&mut self) -> anyhow::Result<()> {
        if self.recording_selected_bones() {
            self.record_selected_bones()?;
            return Ok(());
        }
        if self.has_drafts() {
            match self.target.clone() {
                Target::Face(i, name) if self.draft.faces.contains_key(&(i, name.clone())) => {
                    anyhow::ensure!(self.scene.actors.get(i).is_some_and(|actor|
                        actor.model.morphs.iter().any(|m| m.name == name)
                    ), "未登録の表情「{name}」が見つかりません");
                    let id = (i, name);
                    anyhow::ensure!(self.draft.faces[&id].is_finite(), "表情の未登録の値を確認してください");
                    let before = self.snapshot();
                    let value = self.draft.faces.remove(&id).unwrap();
                    self.face_controls.reset.remove(&id);
                    let mut keys = self.keys();
                    keys.put(self.frame, 0, value);
                    self.target.write(&mut self.scene, keys);
                    self.select_pose_keys([self.target.clone()].into());
                    self.commit_keys(before);
                    return Ok(());
                }
                Target::Accessory(i) if self.draft.accessories.contains_key(&i) => {
                    self.validate_accessory_draft(i, &self.draft.accessories[&i])?;
                    let before = self.snapshot();
                    let key = self.draft.accessories.remove(&i).unwrap();
                    self.put_accessory_draft(i, key);
                    self.select_pose_keys([self.target.clone()].into());
                    self.commit(before);
                    return Ok(());
                }
                _ => {}
            }
        }
        if !self.record_traced()? {
            if self.target.has_key(&self.scene, self.frame) {
                self.sel = [self.frame].into();
            } else if let Some(&v) = self.target.values_at(&self.scene, self.frame).get(self.axis) {
                self.key(v);
            }
        }
        Ok(())
    }
    pub(crate) fn record_selected_bones(&mut self) -> anyhow::Result<usize> {
        let Some(bones) = BoneChannels::capture(self, 0, |_| Some((Vec3::ZERO, false))) else {
            anyhow::bail!(if self.english_ui {
                "Select bones to key."
            } else {
                "登録するボーンを選択してください"
            });
        };
        let mut traced = self.selected_trace_poses()?;
        let mut before = self.snapshot();
        let preserve_trace = !traced.is_empty();
        before.traced = preserve_trace;
        let mut written = BTreeSet::new();
        for mut start in bones.entries {
            if start.prior.is_some() {
                self.draft.changes.remove(&(self.actor, start.name.clone()));
            } else if let Some((p, q)) = traced.remove(&start.name) {
                start.base.pos = p;
                start.base.rot = q;
            }
            let target = Target::Bone(self.actor, start.name);
            self.write_bone_pose(&mut before, &target, start.base);
            written.insert(target);
        }
        let count = written.len();
        self.select_pose_keys(written);
        let previous_version = self.version;
        self.commit_keys(before);
        if preserve_trace {
            self.retain_trace(previous_version);
        }
        Ok(count)
    }

    pub(crate) fn select_pose_keys(&mut self, written: BTreeSet<Target>) {
        if written.contains(&self.target) {
            self.sel = BTreeSet::from([self.frame]);
        } else if self.timeline.mode == crate::sheet::Mode::Overview {
            self.sel.clear();
        }
        if self.timeline.mode == crate::sheet::Mode::Overview {
            self.timeline.clear_key_pick();
            self.timeline.group = written
                .into_iter()
                .map(|t| (t, BTreeSet::from([self.frame])))
                .collect();
        }
    }

    pub fn record_pose(&mut self) {
        self.record_pending(true);
    }

    pub(crate) fn pending_targets(&self) -> BTreeSet<Target> {
        self.draft.changes.keys().map(|(i,n)| Target::Bone(*i,n.clone()))
            .chain(self.draft.faces.keys().map(|(i,n)| Target::Face(*i,n.clone())))
            .chain(self.draft.accessories.keys().copied().map(Target::Accessory))
            .collect()
    }

    pub(crate) fn review_pending(
        &mut self, frame: u32, version: &str, targets: Vec<Target>, record: bool,
    ) -> anyhow::Result<()> {
        let stale = if self.english_ui { "The edits have changed. Reopen the list." }
            else { "未登録の内容が変わりました。一覧を開き直してください。" };
        anyhow::ensure!(self.has_drafts() && self.frame == frame && self.version.to_string() == version, stale);
        let count = targets.len();
        let selected: BTreeSet<_> = targets.into_iter().collect();
        // Verify every row before moving the first draft. Names alone are
        // ambiguous when multiple instances of a model share the same bones.
        anyhow::ensure!(count > 0 && selected.len() == count && selected.is_subset(&self.pending_targets()), stale);
        if record {
            self.validate_recording_drafts()?;
            if count == self.draft_count() {
                self.record_pose();
                return Ok(());
            }
        }
        self.with_pending_undo(|d| {
            d.apply_review(selected, record);
            Ok(())
        })
    }

    // Global undo normally clears the whole preview. Preserve it across a
    // partial registration or a reset so that unchecked edits survive undo.
    pub(crate) fn with_pending_undo<T>(
        &mut self, apply: impl FnOnce(&mut Self) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let prior_revision = self.changed;
        let previous = self.has_drafts().then(|| Box::new(UndonePose {
            version: self.version, draft: self.draft.clone(), reset: self.face_controls.reset.clone(),
            redo: false, registration: None,
        }));
        let result = apply(self)?;
        if let Some(mut saved) = previous && saved.version != self.version
            && (prior_revision == self.changed || self.has_drafts())
        {
            saved.version = self.version;
            saved.registration = (prior_revision != self.changed).then_some(self.changed);
            self.undone_pose = Some(saved);
        }
        Ok(result)
    }

    fn apply_review(&mut self, selected: BTreeSet<Target>, record: bool) {
        let visual = !record && self.visual_drafts_only();
        let mut chosen = Draft::default();
        for target in selected {
            match target {
                Target::Bone(i, n) => {
                    let id = (i, n);
                    let key = self.draft.changes.remove(&id).unwrap();
                    chosen.changes.insert(id, key);
                }
                Target::Face(i, n) => {
                    let id = (i, n);
                    let weight = self.draft.faces.remove(&id).unwrap();
                    self.face_controls.reset.remove(&id);
                    chosen.faces.insert(id, weight);
                }
                Target::Accessory(i) => {
                    chosen.accessories.insert(i, self.draft.accessories.remove(&i).unwrap());
                }
                _ => unreachable!(),
            }
        }
        if record {
            self.commit_pending(chosen);
        } else {
            self.preview_changed(visual);
        }
    }

    // The bone menu applies to every pending bone of this model. Other
    // channels, including the face being adjusted alongside it, stay pending.
    pub(crate) fn finish_bone_drafts(&mut self, record: bool) -> anyhow::Result<usize> {
        let actor = self.actor;
        let pending = self.draft.changes.keys()
            .filter(|(i, _)| *i == actor)
            .cloned()
            .collect::<Vec<_>>();
        anyhow::ensure!(
            self.has_drafts() && !pending.is_empty(),
            "{}", if self.english_ui { "This model has no pending bone edits." }
            else { "このモデルに未登録のボーンはありません。" }
        );
        let count = pending.len();
        if record {
            self.validate_bone_drafts(Some(actor))?;
        }
        let mut before = record.then(|| self.snapshot());
        let visual = !record && self.visual_drafts_only();
        let mut written = BTreeSet::new();
        for id in pending {
            let key = self.draft.changes.remove(&id).unwrap();
            if let Some(before) = &mut before {
                let target = Target::Bone(actor, id.1);
                self.write_bone_pose(before, &target, key);
                written.insert(target);
            }
        }
        if let Some(before) = before {
            self.select_pose_keys(written);
            self.commit_keys(before);
        } else {
            self.bone_preview_changed(actor, visual);
        }
        Ok(count)
    }

    pub(crate) fn record_pending(&mut self, include_faces: bool) {
        if !self.has_drafts() {
            return;
        }
        let chosen = self.take_pending(include_faces);
        self.commit_pending(chosen);
    }
    fn take_pending(&mut self, include_faces: bool) -> Draft {
        let mut chosen = Draft {
            changes: std::mem::take(&mut self.draft.changes),
            accessories: std::mem::take(&mut self.draft.accessories),
            ..Default::default()
        };
        if include_faces {
            chosen.faces = std::mem::take(&mut self.draft.faces);
            self.face_controls.reset.clear();
        }
        chosen
    }
    fn commit_pending(&mut self, chosen: Draft) {
        let mut old = self.snapshot();
        let written = self.write_pending_channels(&mut old, chosen);
        if written.is_empty() {
            return;
        }
        self.select_pose_keys(written);
        self.commit_keys(old);
    }
    fn write_bone_pose(&mut self, old: &mut crate::edit::Edit, target: &Target, key: BoneKey) {
        let Target::Bone(actor, name) = target else {
            return;
        };
        if *actor >= self.scene.actors.len() {
            return;
        }
        if *target != self.target {
            old.remember(&self.scene, target.clone(), target.read(&self.scene));
        }
        let lane = self.scene.actors[*actor].motion.bones.entry(name.clone()).or_default();
        // Resetting a keyed value must preserve hand-edited incoming curves,
        // even if automatic interpolation is enabled for subsequent inserts.
        if let Ok(i) = lane.binary_search_by_key(&self.frame, |k| k.frame) {
            lane[i].pos = key.pos;
            lane[i].rot = key.rot;
            return;
        }
        let mut k = Keys::Bone(std::mem::take(lane));
        k.put_mode(self.frame, 0, key.pos.x, self.timeline.bone_insertion);
        let Keys::Bone(mut v) = k else { unreachable!() };
        if let Ok(i) = v.binary_search_by_key(&self.frame, |b| b.frame) {
            v[i].rot = key.rot;
            v[i].pos = key.pos;
        }
        *lane = v;
    }
    // The caller owns the undo boundary. When the recording owner is the
    // camera, its interpolation mode must not leak into pending bone keys.
    pub(crate) fn write_pose_channels(&mut self, old: &mut crate::edit::Edit) -> BTreeSet<Target> {
        let chosen = self.take_pending(true);
        self.write_pending_channels(old, chosen)
    }
    fn write_pending_channels(&mut self, old: &mut crate::edit::Edit, chosen: Draft) -> BTreeSet<Target> {
        let mode = self.timeline.bone_insertion;
        let mut written = BTreeSet::new();
        for ((i, n), value) in chosen.faces {
            let target = Target::Face(i, n);
            let mut keys = target.read(&self.scene);
            if target != self.target {
                old.remember(&self.scene, target.clone(), keys.clone());
            }
            keys.put_mode(self.frame, 0, value, mode);
            target.write(&mut self.scene, keys);
            written.insert(target);
        }
        for ((i, n), key) in chosen.changes {
            let target = Target::Bone(i, n);
            self.write_bone_pose(old, &target, key);
            written.insert(target);
        }
        for (i, key) in chosen.accessories {
            let target = Target::Accessory(i);
            if i >= self.scene.actors.len() {
                continue;
            }
            if target != self.target {
                old.remember(&self.scene, target.clone(), target.read(&self.scene));
            }
            self.put_accessory_draft(i, key);
            written.insert(target);
        }
        written
    }
    fn put_accessory_draft(&mut self, i: usize, key: AccessoryKey) {
        crate::track::put_accessory_frame(&mut self.scene.actors[i].accessory, key);
    }
    // Overlay one sample only for viewport evaluation. Restore a previous
    // manual edit on this morph as well as the frame owning the draft.
    pub(crate) fn with_face_input<R>(
        &mut self, actor: usize, name: &str, weight: f32, draw: impl FnOnce(&mut Self) -> R,
    ) -> R {
        struct Sample<'a> {
            doc: &'a mut Document,
            frame: u32,
            id: (usize, String),
            previous: Option<f32>,
        }
        impl Drop for Sample<'_> {
            fn drop(&mut self) {
                self.doc.draft.frame = self.frame;
                restore(&mut self.doc.draft.faces, std::mem::take(&mut self.id), self.previous);
            }
        }
        let id = (actor, name.to_owned());
        let previous = self.draft.faces.insert(id.clone(), weight);
        let frame = std::mem::replace(&mut self.draft.frame, self.frame);
        let sample = Sample { doc: self, frame, id, previous };
        draw(&mut *sample.doc)
    }

    pub fn evaluated(&mut self, frame: f32, playing: bool) -> Vec<Pose> {
        self.evaluated_for_view(frame,playing,&[])
    }
    pub(crate) fn evaluated_for_view(&mut self,frame:f32,playing:bool,gpu:&[bool])->Vec<Pose>{
        let shelf = if playing { None } else { self.shelf_joints() };
        if !playing
            && shelf.is_none()
            && !self.has_drafts()
            && let Some(poses) = self.clip_preview(frame)
        {
            return poses;
        }
        if (!self.has_drafts() && shelf.is_none()) || playing {
            return self.cache.pose_for_meshes(
                &self.scene,
                frame,
                self.version,
                &self.physics,
                playing,
                false,
                gpu,
            );
        }
        let actor = self.actor;
        let version = self.version;
        self.with_draft_channels(|scene, cache, physics| {
            if let Some(joints) = shelf {
                crate::scene::preview_pose(scene, frame, actor, &joints)
            } else {
                cache.pose_for_meshes(scene, frame, version, physics, false, false, gpu)
            }
        })
    }
    pub(crate) fn work_rigs(&mut self) -> Vec<crate::scene::Skeleton> {
        let frame = self.frame as f32;
        let version = self.version;
        self.cache.prepare_viewport(&self.scene, frame, version, &self.physics, false);
        self.with_draft_channels(|scene, cache, physics| {
            cache.rigs(scene, frame, version, physics, false, false)
        })
    }
    fn with_draft_channels<R>(&mut self, evaluate: impl FnOnce(
        &crate::motion::Scene, &mut crate::physics::Cache, &crate::physics::Options,
    ) -> R) -> R {
        // A draft only participates in preview evaluation. Restore the actual
        // channels immediately so export and save always see authored keys.
        let active_draft = self.has_drafts();
        let mut original = Vec::with_capacity(self.draft.changes.len());
        for ((i, n), k) in self
            .draft
            .changes
            .iter()
            .filter(|_| active_draft)
        {
            let lane = &mut self.scene.actors[*i].motion.bones;
            original.push((*i, n, lane.insert(n.clone(), vec![k.clone()])));
        }
        let mut previous_faces = Vec::with_capacity(self.draft.faces.len());
        for ((i, n), &value) in self.draft.faces.iter().filter(|_| active_draft) {
            let lane = &mut self.scene.actors[*i].motion.faces;
            previous_faces.push((
                *i,
                n,
                lane.insert(
                    n.clone(),
                    vec![FaceKey {
                        frame: self.frame,
                        value,
                    }],
                ),
            ));
        }
        let mut previous_accessories = Vec::with_capacity(self.draft.accessories.len());
        for (&i, key) in self.draft.accessories.iter().filter(|_| active_draft) {
            if let Some(actor) = self.scene.actors.get_mut(i) {
                let original = std::mem::replace(&mut actor.accessory, vec![key.clone()]);
                previous_accessories.push((i, original));
            }
        }
        let output = evaluate(&self.scene, &mut self.cache, &self.physics);
        for (i, previous) in previous_accessories {
            self.scene.actors[i].accessory = previous;
        }
        for (i, name, previous) in previous_faces {
            let lane = &mut self.scene.actors[i].motion.faces;
            if let Some(v) = previous {
                lane.restore(name.clone(), v);
            } else {
                lane.remove(name);
            }
        }
        for (i, name, previous) in original.into_iter().rev() {
            let lane = &mut self.scene.actors[i].motion.bones;
            if let Some(v) = previous {
                lane.restore(name.clone(), v);
            } else {
                lane.remove(name);
            }
        }
        output
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_pending_keeps_unchecked_actors_and_rejects_stale_lists() -> anyhow::Result<()> {
        use crate::{motion::Actor, sheet::Mode};
        let mut scene = crate::test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let prop = scene.actors.len();
        scene.actors.push(Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: vec![AccessoryKey { frame: 0, scale: 1., opacity: 1., ..Default::default() }],
        });
        let mut d = Document::new(scene, None);
        d.timeline.mode = Mode::Overview;
        d.draft.manual = true;
        d.seek(15);
        d.set_range(8, 67);
        let history = d.undo.len();
        let active = Target::Bone(0, "右腕".into());
        let other = Target::Bone(1, "右腕".into());
        let mouth = Target::Face(1, "あ".into());
        for t in [&other, &active] {
            d.choose(t.clone());
            d.modify_value(3, 20.);
        }
        d.choose(mouth.clone());
        d.stage_face(0.75);
        d.stage_accessory_key(prop, AccessoryKey {
            frame: 15, pos: Vec3::Y, scale: 1., opacity: 0.4, ..Default::default()
        });
        let chosen = vec![active.clone(), mouth.clone(), Target::Accessory(prop)];
        let v = d.version.to_string();
        assert_eq!(d.pending_targets().len(), 4);
        assert!(d.review_pending(14, &v, chosen.clone(), true).is_err());
        assert!(d.review_pending(15, &v, vec![other.clone(), Target::Light], true).is_err());
        assert!(d.review_pending(15, &v, vec![other.clone(), other.clone()], false).is_err());
        assert_eq!(d.draft_count(), 4);
        d.stage_face(0.65);
        assert!(d.review_pending(15, &v, chosen.clone(), true).is_err());
        assert_eq!(d.undo.len(), history);
        d.review_pending(15, &d.version.to_string(), chosen.clone(), true)?;
        assert_eq!(d.undo.len(), history + 1);
        assert_eq!(d.pending_targets(), [other.clone()].into());
        assert!(!other.has_key(&d.scene, 15));
        assert!(chosen.iter().all(|t| t.has_key(&d.scene, 15)));
        assert_eq!(d.scene.actors[prop].accessory[1].opacity, 0.4);
        assert_eq!(mouth.read(&d.scene).value(15., 0), 0.65);
        assert!(d.step_pending_pose(false));
        assert!(chosen.iter().all(|t| !t.has_key(&d.scene, 15)));
        assert_eq!(d.draft_count(), 4);
        assert!(d.history_available(true) && d.step_pending_pose(true));
        assert_eq!(d.pending_targets(), [other.clone()].into());
        assert!(chosen.iter().all(|t| t.has_key(&d.scene, 15)));
        d.review_pending(15, &d.version.to_string(), vec![other.clone()], false)?;
        assert!(!d.has_drafts() && d.history_available(false));
        assert!(d.step_pending_pose(false));
        assert_eq!(d.pending_targets(), [other.clone()].into());
        assert_eq!(d.undo.len(), history + 1);
        d.review_pending(15, &d.version.to_string(), vec![other.clone()], true)?;
        assert!(other.has_key(&d.scene, 15));
        assert_eq!((d.frame, d.start, d.last, d.draft_count()), (15, 8, 67, 0));
        Ok(())
    }

    #[test]
    fn key_active_track_leaves_unrelated_pose_face_and_accessory_drafts_pending() -> anyhow::Result<()> {
        use crate::{motion::Actor, sheet::Mode};
        let mut scene = crate::test_scene::scene();
        let accessory = scene.actors.len();
        scene.actors.push(Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: vec![AccessoryKey { frame: 0, scale: 1., opacity: 1., ..Default::default() }],
        });
        let mut d = Document::new(scene, None);
        d.timeline.mode = Mode::Overview;
        d.draft.manual = true;
        d.seek(15);
        let arm = Target::Bone(0, "右腕".into());
        let left = Target::Bone(0, "左腕".into());
        let body = Target::Bone(0, "上半身".into());
        let mouth = Target::Face(0, "あ".into());
        let prop = Target::Accessory(accessory);
        d.choose(arm.clone());
        d.timeline.selected_rows = [arm.clone(), left.clone()].into();
        d.draft.frame = 15;
        for name in ["右腕", "左腕", "上半身"] {
            d.draft.changes.insert((0, name.into()), BoneKey {
                frame: 15, pos: Vec3::X * 3., ..Default::default()
            });
        }
        d.draft.faces.insert((0, "あ".into()), 0.75);
        d.draft.accessories.insert(accessory, AccessoryKey {
            frame: 15, pos: Vec3::Y, scale: 1., opacity: 0.4, ..Default::default()
        });
        d.record_active_track()?;
        assert_eq!(d.draft_count(), 3);
        assert_eq!(d.timeline.group.keys().cloned().collect::<BTreeSet<_>>(), [arm.clone(), left.clone()].into());
        assert_eq!(arm.read(&d.scene).value(15., 0), 3.);
        assert_eq!(left.read(&d.scene).value(15., 0), 3.);
        for t in [&body, &mouth, &prop] { assert!(!t.has_key(&d.scene, 15)); }
        assert_eq!(d.undo.len(), 1);
        d.choose(mouth.clone());
        d.record_active_track()?;
        assert_eq!(mouth.read(&d.scene).value(15., 0), 0.75);
        assert_eq!(d.draft_count(), 2);
        assert!(d.draft.faces.is_empty());
        d.choose(prop.clone());
        d.record_active_track()?;
        assert_eq!(d.scene.actors[accessory].accessory[1].opacity, 0.4);
        assert_eq!(d.draft_count(), 1);
        assert!(d.draft.changes.contains_key(&(0, "上半身".into())));
        assert_eq!(d.undo.len(), 3);
        d.record_pose();
        assert_eq!(d.draft_count(), 0);
        assert!(body.has_key(&d.scene, 15));
        Ok(())
    }

    #[test]
    fn bone_menu_finish_limits_registration_and_discard_to_one_model() -> anyhow::Result<()> {
        let mut scene = crate::test_scene::scene();
        let other = scene.actors.len();
        scene.actors.push(scene.actors[0].clone());
        let mut d = Document::new(scene, None);
        d.seek(15);
        let arm = Target::Bone(0, "右腕".into());
        d.choose(arm.clone());
        d.draft.frame = 15;
        for actor in [0, other] {
            d.draft.changes.insert((actor, "右腕".into()), BoneKey {
                frame: 15, pos: Vec3::Y, ..Default::default()
            });
        }
        d.draft.faces.insert((0, "あ".into()), 0.5);
        assert_eq!(d.finish_bone_drafts(true)?, 1);
        assert!(arm.has_key(&d.scene, 15));
        assert_eq!(d.draft_count(), 2);
        assert!(d.finish_bone_drafts(false).is_err());
        d.choose(Target::Bone(other, "右腕".into()));
        assert_eq!(d.finish_bone_drafts(false)?, 1);
        assert!(!d.target.has_key(&d.scene, 15));
        assert_eq!(d.draft_count(), 1);
        assert_eq!(d.draft.faces[&(0, "あ".into())], 0.5);
        assert_eq!(d.undo.len(), 1);
        Ok(())
    }

    #[test]
    fn confirming_unchanged_bone_value_keys_the_group_but_returning_drag_does_not() {
        use crate::{
            model::{Bone, Model},
            motion::Actor,
            scene,
        };
        let mut scene = scene::blank();
        scene.end = 20;
        let names = ["右腕", "右ひじ"];
        scene.actors.push(Actor {
            model: Model {
                bones: names
                    .iter()
                    .map(|&name| Bone {
                        name: name.into(),
                        ..Default::default()
                    })
                    .collect(),
                hierarchy: vec![0, 1],
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![],
        });
        let rot = scene::rotate(Vec3::new(0.2, -0.3, 0.5));
        scene.actors[0].motion.bones.insert(
            names[1].into(),
            vec![BoneKey {
                rot,
                ..Default::default()
            }],
        );
        let mut d = Document::new(scene, None);
        d.seek(10);
        let targets = names.map(|name| Target::Bone(0, name.into()));
        d.choose(targets[0].clone());
        d.timeline.selected_rows = targets.iter().cloned().collect();
        d.draft.manual = true;
        let mut drag = BoneChannels::selected(&d, 5).unwrap();
        let elbow = drag.entries[1].base.rot;
        assert!(elbow.dot(rot).abs() > 0.99999);
        let before = d.snapshot();
        drag.preview(&mut d, 8.);
        drag.preview(&mut d, 0.);
        drag.finish(&mut d, before, false);
        assert!(!d.has_drafts());
        d.modify_value(5, 0.);
        assert_eq!(d.draft_count(), 2);
        assert_eq!(d.draft.changes[&(0, names[1].into())].rot, elbow);
        assert!(d.undo.is_empty());
        d.discard_pose();
        d.draft.manual = false;
        d.modify_value(5, 0.);
        assert_eq!(d.undo.len(), 1);
        assert!(
            targets.iter().all(|t| t.read(&d.scene).frames().contains(&10))
        );
        assert_eq!(d.scene.actors[0].motion.bones[names[1]][1].rot, elbow);
        d.history(false);
        assert!(
            targets.iter().all(|t| !t.read(&d.scene).frames().contains(&10))
        );
    }

    #[test]
    fn accessory_draft_previews_and_restores_attached_transform() {
        use crate::{
            model::{Bone, Model},
            motion::Actor,
            scene,
        };
        use glam::Vec3;
        let mut scene = scene::blank();
        scene.end = 20;
        scene.actors.push(Actor {
            model: Model {
                bones: vec![Bone {
                    name: "親".into(),
                    pos: Vec3::Y * 3.,
                    ..Default::default()
                }],
                hierarchy: vec![0],
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![],
        });
        scene.actors.push(Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: [0, 20]
                .into_iter()
                .map(|frame| AccessoryKey {
                    frame,
                    pos: Vec3::X * frame as f32,
                    parent: Some((0, 0)),
                    opacity: 1.,
                    scale: 1.,
                    shadow: true,
                    ..Default::default()
                })
                .collect(),
        });
        let mut d = Document::new(scene, None);
        d.draft.manual = true;
        d.seek(10);
        d.choose(Target::Accessory(1));
        let initial = d.prior_draft().unwrap();
        d.modify_value(0, 2.);
        d.restore_draft(initial);
        assert!(!d.has_drafts());
        assert_eq!(d.property_keys().value(10., 0), 10.);
        assert_eq!(d.property_values()[0], 10.);
        for (axis, value) in [(0, 2.), (4, 30.), (6, 1.25), (7, 0.5)] {
            d.modify_value(axis, value);
        }
        let prior = d.prior_draft().unwrap();
        d.modify_value(7, 0.);
        d.restore_draft(prior);
        assert_eq!(d.draft_count(), 1);
        assert_eq!(d.property_keys().value(10., 7), 0.5);
        assert_eq!(d.property_values()[7], 0.5);
        let preview = d.evaluated(10., false);
        let (p, q, scale) = preview[1].x_transform.unwrap();
        assert!(p.distance(Vec3::new(2., 3., 0.)) < 1e-5);
        assert!(
            q.angle_between(scene::rotate(Vec3::Y * 30f32.to_radians()))
                .abs()
                < 0.001
        );
        assert_eq!(scale, 12.5);
        assert_eq!(preview[1].opacity, 0.5);
        assert!(preview[1].cast);
        assert_eq!(d.keys().frames(), [0, 20]);
        assert!(d.undo.is_empty());
        d.choose(Target::Bone(0, "親".into()));
        d.modify_value(2, 4.);
        assert_eq!(d.draft_count(), 2);
        d.record_pose();
        assert_eq!(d.undo.len(), 1);
        assert!(!d.has_drafts());
        let k = &d.scene.actors[1].accessory[1];
        assert_eq!(k.parent, Some((0, 0)));
        assert_eq!(
            (k.frame, k.pos.x, k.scale, k.opacity, k.shadow),
            (10, 2., 1.25, 0.5, true)
        );
        d.history(false);
        assert!(d.keys().frames().is_empty());
        d.choose(Target::Accessory(1));
        assert_eq!(d.keys().frames(), [0, 20]);
        d.history(true);
        d.choose(Target::Accessory(1));
        assert_eq!(d.keys().frames(), [0, 10, 20]);
        d.modify_value(0, 99.);
        d.discard_pose();
        assert!(!d.has_drafts());
        assert_eq!(d.property_keys().value(10., 0), 2.);
    }
    #[test]
    #[ignore = "local motion scene"]
    fn reset_bone_axis_preserves_other_channels_and_interpolation() -> anyhow::Result<()> {
        let file = std::path::PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").unwrap());
        let mut d = Document::open(&file)?;
        d.seek(29);
        let a = d.actor;
        let names = BTreeSet::from(["右腕".to_owned(), "左腕".to_owned()]);
        d.choose(Target::Bone(a, "左腕".into()));
        d.draft.manual = false;
        d.timeline.bone_insertion = crate::track::Insertion::Automatic;
        for (i, name) in names.iter().enumerate() {
            let key = BoneKey {
                frame: d.frame,
                pos: Vec3::new(1., 2., 3. + i as f32),
                rot: crate::scene::rotate(Vec3::new(0.2, 0.1, 0.4)),
                curves: [[12, 51, 66, 112]; 4],
                ..Default::default()
            };
            let mut prior = key.clone();
            prior.frame = 0;
            prior.pos = Vec3::ZERO;
            d.scene.actors[a]
                .motion
                .bones
                .insert(name.clone(), vec![prior, key]);
        }
        let clear_y = [None, Some(0.), None, None, None, None];
        assert_eq!(d.apply_bone_values(&names, clear_y), 2);
        for (i, name) in names.iter().enumerate() {
            let keys = &d.scene.actors[a].motion.bones[name];
            assert_eq!(keys[1].pos, Vec3::new(1., 0., 3. + i as f32));
            assert_eq!(keys[1].rot, keys[0].rot);
            assert_eq!(keys[1].curves, [[12, 51, 66, 112]; 4]);
        }
        d.history(false);
        for name in &names {
            assert_eq!(d.scene.actors[a].motion.bones[name][1].pos.y, 2.);
        }
        Ok(())
    }

    #[test]
    #[ignore = "local motion scene"]
    fn grouped_bone_channels_keep_offsets_and_cancel() -> anyhow::Result<()> {
        let path = std::path::PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").unwrap());
        let mut d = Document::open(&path)?;
        d.seek(29);
        let [a, b] = ["右腕", "左腕"].map(|n| Target::Bone(d.actor, n.to_owned()));
        d.choose(a.clone());
        d.timeline.selected_rows = BTreeSet::from([a.clone(), b.clone()]);
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.draft.manual = true;
        let original = [&a, &b].map(|t| t.read(&d.scene));
        let read =
            |d: &Document, name: &str| d.draft.changes[&(d.actor, name.to_string())].value(3);
        let x = original[0].value(29., 3);
        let y = original[1].value(29., 3);
        let delta = if x.max(y) > 78. { -4. } else { 4. };
        d.modify_value(3, x + delta);
        assert!((read(&d, "右腕") - x - delta).abs() < 0.001);
        assert!((read(&d, "左腕") - y - delta).abs() < 0.001);
        let mut drag = BoneChannels::selected(&d, 3).unwrap();
        let before = d.snapshot();
        drag.preview(&mut d, 2.);
        drag.preview(&mut d, 3.);
        assert!((read(&d, "左腕") - y - delta - 3.).abs() < 0.001);
        drag.finish(&mut d, before, true);
        assert!((read(&d, "右腕") - x - delta).abs() < 0.001);
        assert!((read(&d, "左腕") - y - delta).abs() < 0.001);
        d.record_pose();
        assert_eq!(d.timeline.group.len(), 2);
        assert_eq!(d.draft_count(), 0);
        assert!((b.read(&d.scene).value(29., 3) - y - delta).abs() < 0.001);
        d.history(false);
        for (t, old) in [&a, &b].into_iter().zip(&original) {
            assert_eq!(t.read(&d.scene).frames(), old.frames());
            assert_eq!(t.read(&d.scene).value(29., 3), old.value(29., 3));
        }
        d.draft.manual = false;
        d.modify_value(3, x + delta);
        assert_eq!(d.draft_count(), 0);
        assert!((b.read(&d.scene).value(29., 3) - y - delta).abs() < 0.001);
        d.history(false);
        d.record_selected_bones()?;
        assert!(
            [a, b]
                .iter()
                .all(|t| t.read(&d.scene).frames().contains(&29))
        );
        Ok(())
    }
    #[test]
    #[ignore = "local motion scene"]
    fn multiple_pose_axes_on_external_motion() -> anyhow::Result<()> {
        let path = std::path::PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").unwrap());
        let mut d = Document::open(&path)?;
        let a = d.actor;
        let targets = ["センター", "上半身"].map(|n| Target::Bone(a, n.to_owned()));
        let names = BTreeSet::from(["センター".to_owned(), "上半身".to_owned()]);
        d.seek(29);
        d.choose(targets[0].clone());
        let original = targets.each_ref().map(|t| t.read(&d.scene));
        let xyz = [Some(12.25), None, None, None, None, None];
        d.draft.manual = true;
        assert_eq!(d.apply_bone_values(&names, xyz), 2);
        assert_eq!(d.draft_count(), 2);
        for (t, org) in targets.iter().zip(&original) {
            assert_eq!(t.read(&d.scene).value(29., 0), org.value(29., 0));
        }
        d.record_pose();
        for (t, org) in targets.iter().zip(&original) {
            let next = t.read(&d.scene);
            assert_eq!(next.value(29., 0), 12.25);
            for axis in 1..6 {
                assert!((next.value(29., axis) - org.value(29., axis)).abs() < 0.0001);
            }
        }
        d.history(false);
        for (t, org) in targets.iter().zip(&original) {
            assert_eq!(t.read(&d.scene).frames(), org.frames());
        }
        d.draft.manual = false;
        assert_eq!(
            d.apply_bone_values(&names, [None, None, None, Some(4.), Some(-12.), Some(8.)]),
            2
        );
        for t in targets {
            assert!((t.read(&d.scene).value(29., 4) + 12.).abs() < 0.001);
        }
        Ok(())
    }
    #[test]
    #[ignore = "local motion scene"]
    fn pose_draft_preview_and_record() -> anyhow::Result<()> {
        let path = std::path::PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").unwrap());
        let mut d = Document::open(&path)?;
        d.draft.manual = true;
        d.seek(29);
        let first = Target::Bone(d.actor, "センター".into());
        d.choose(first.clone());
        let value = d.keys().value(29., 0);
        d.modify_value(0, value + 1.);
        let mut b = first.read(&d.scene);
        assert_eq!(b.value(29., 0), value);
        let other = Target::Bone(d.actor, "上半身".into());
        d.choose(other);
        d.modify_value(3, 15.);
        d.evaluated(29., false);
        assert_eq!(first.read(&d.scene).value(29., 0), value);
        assert_eq!(d.draft.changes.len(), 2);
        let mouth = Target::Face(d.actor, "あ".into());
        d.choose(mouth.clone());
        let prev = mouth.read(&d.scene).value(29., 0);
        d.modify_value(0, 0.6);
        assert_eq!(d.draft_count(), 3);
        assert_eq!(d.property_keys().value(29., 0), 0.6);
        assert_eq!(d.property_values()[0], 0.6);
        d.evaluated(29., false);
        assert_eq!(mouth.read(&d.scene).value(29., 0), prev);
        d.record_pose();
        assert!(!d.has_drafts());
        assert_eq!(mouth.read(&d.scene).value(29., 0), 0.6);
        b = first.read(&d.scene);
        assert!((b.value(29., 0) - value - 1.).abs() < 0.001);
        d.history(false);
        assert_eq!(mouth.read(&d.scene).value(29., 0), prev);
        assert_eq!(first.read(&d.scene).value(29., 0), value);
        Ok(())
    }
}
