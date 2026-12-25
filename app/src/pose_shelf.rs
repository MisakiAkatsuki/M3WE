//! Temporary, per-document samples. Only explicit registration copies a stored
//! pose to the preset library. A tween samples the surrounding keys once.
use super::{BoneKey, Document, Target};
use anyhow::{Context as _, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
};

// The shelf stores tenths of one percent, including during a drag.
pub(crate) const FULL_WEIGHT: u16 = 1000;

pub(crate) fn weight_label(weight: u16) -> String {
    format!("{} %", f32::from(weight) / 10.)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Toggle,
    Store,
    Select(usize),
    Step(i32),
    Scope(bool),
    Tween(bool),
    Weight(u16),
    Remove,
    Restore,
    Commit,
}
#[derive(Default)]
pub struct Shelf {
    pub open: bool,
    pub name: String,
    slots: BTreeMap<usize, Slots>,
    preview: Option<Preview>,
    slider: Option<ShelfSlider>,
}

struct ShelfSlider {
    actor: usize,
    frame: u32,
    version: u64,
    slot: Option<usize>,
    left: f32,
    width: f32,
}

impl ShelfSlider {
    fn weight_at(&self, x: f32) -> u16 {
        let fraction = ((x - self.left) / self.width).clamp(0., 1.);
        (fraction * f32::from(FULL_WEIGHT)).round_ties_even() as u16
    }
}
#[derive(Default)]
pub(crate) struct Slots {
    model: PathBuf,
    pub items: Vec<StoredPose>,
    pub selected: usize,
    // Scope follows this model even when the clip editor closes the shelf.
    pub selected_only: bool,
    deleted: VecDeque<(usize, StoredPose)>,
}
pub(crate) struct StoredPose {
    pub name: String,
    pub frame: u32,
    pub bones: BTreeMap<String, StoredJoint>,
}
pub(crate) struct StoredJoint {
    index: usize,
    pos: glam::Vec3,
    rot: glam::Quat,
}
enum Source {
    Stored(usize),
    Tween {
        target: Target,
        rows: BTreeSet<Target>,
        ends: BTreeMap<String, StoredJoint>,
    },
}
struct Preview {
    actor: usize,
    frame: u32,
    version: u64,
    source: Source,
    // Same order as StoredPose::bones. Scope changes filter these samples,
    // and moving the slider always interpolates from the original pose.
    starts: Vec<BoneKey>,
    weight: u16,
}
impl Slots {
    fn contains_name(&self, name: &str) -> bool {
        self.items.iter().any(|pose| {
            pose.name.eq_ignore_ascii_case(name)
                || ((!name.is_ascii() || !pose.name.is_ascii())
                    && pose.name.chars().count() == name.chars().count()
                    && pose.name.chars().flat_map(char::to_uppercase).eq(name.chars().flat_map(char::to_uppercase)))
        })
    }
    fn available_name(&self, stem: String) -> String {
        if !self.contains_name(&stem) { return stem; }
        let mut n = 2;
        loop {
            let name = format!("{stem} ({n})");
            if !self.contains_name(&name) { return name; }
            n += 1;
        }
    }
    pub(crate) fn last_deleted(&self) -> Option<(&StoredPose, usize)> {
        self.deleted.back().map(|(_, pose)| (pose, self.deleted.len()))
    }
}
impl Shelf {
    // Actor indices shift when an actor leaves the scene. Keep the entire
    // slot bank (including deletion history) with its owner, never by path.
    pub(crate) fn remap_slots(self, remap: impl Fn(usize) -> Option<usize>) -> Self {
        Self {
            slots: self
                .slots
                .into_iter()
                .filter_map(|(actor, bank)| Some((remap(actor)?, bank)))
                .collect(),
            ..Self::default()
        }
    }

    pub(crate) fn drop_stale(&mut self,actor:usize,frame:u32,version:u64){
        if !self.open || self.preview.as_ref().is_some_and(|p|p.actor!=actor || p.frame!=frame || p.version!=version){
            self.cancel_preview();
        }
    }
    pub(crate) fn cancel_preview(&mut self) -> bool {
        let dragging = self.slider.take().is_some();
        self.preview.take().is_some() || dragging
    }
}

type Pose = BTreeMap<(usize, String), BoneKey>;

impl Document {
    fn shelf_names(&self) -> impl Iterator<Item = &str> {
        self.timeline.selected_rows.iter().chain(std::iter::once(&self.target))
            .filter_map(|t| match t {
                Target::Bone(i, name) if *i == self.actor => Some(name.as_str()),
                _ => None,
            })
    }
    pub(crate) fn shelf_selection(&self) -> BTreeMap<&str, usize> {
        let Some(actor) = self.scene.actors.get(self.actor).filter(|a| a.accessory.is_empty())
        else {
            return BTreeMap::new();
        };
        let mut names: BTreeMap<_, _> = self.shelf_names().map(|name| (name, usize::MAX)).collect();
        let mut missing = names.len();
        if missing == 0 { return names; }
        for (i, bone) in actor.model.bones.iter().enumerate() {
            if let Some(slot) = names.get_mut(bone.name.as_str()) && *slot == usize::MAX {
                *slot = i;
                missing -= 1;
                if missing == 0 { break; }
            }
        }
        if missing > 0 { names.retain(|_, i| *i != usize::MAX); }
        names
    }
    pub(crate) fn shelf_slots(&self) -> Option<&Slots> {
        let owner = self.scene.actors.get(self.actor)?;
        self.clip_state
            .shelf
            .slots
            .get(&self.actor)
            .filter(|bank| bank.model == owner.model.path && owner.accessory.is_empty())
    }

    /// Copy the original stored transforms. The live pose, playback frame,
    /// selection and blend strength only affect applying the pose in the scene.
    pub(crate) fn shelf_preset(&self) -> Result<crate::presets::Item> {
        let pose = self.shelf_slots().and_then(|bank| bank.items.get(bank.selected))
            .context("登録する一時ポーズを選択してください")?;
        let model = &self.scene.actors[self.actor].model;
        let ambiguous = Self::ambiguous_sources((0..model.bones.len()).map(|i| model.bone_source(i)));
        let mut lanes = Vec::with_capacity(pose.bones.len());
        for (display, joint) in &pose.bones {
            ensure!(model.bones.get(joint.index).is_some_and(|bone| &bone.name == display),
                "保存したボーン「{display}」が見つかりません");
            let name = model.bone_source(joint.index);
            ensure!(!ambiguous.contains(name), "空欄または同名のボーン「{display}」を区別できません");
            lanes.push(super::Lane::Bone {
                name: name.to_owned(),
                keys: vec![BoneKey {
                    frame: 0, pos: joint.pos, rot: joint.rot, curves: [crate::scene::LINE; 4],
                    ..Default::default()
                }],
                off: Vec::new(),
            });
        }
        let clip = super::StudioClip {
            layer: None,
            actor: self.actor, id: super::id(), name: pose.name.clone(), link: None,
            start: 0, duration: 0, anchor: 0, gain: 1., envelope: false,
            text: String::new(), lyrics: None, lanes,
        };
        crate::presets::from_clip(clip, model.name.clone(), String::new(), false)
    }

    pub(crate) fn shelf_target_count(&self) -> usize {
        if let Some(Preview { source: Source::Tween { ends, .. }, .. }) = self.shelf_preview() {
            return ends.len();
        }
        let Some(bank) = self.shelf_slots() else { return 0 };
        let Some(pose) = bank.items.get(bank.selected) else { return 0 };
        if !bank.selected_only {
            return pose.bones.len();
        }
        let rows = &self.timeline.selected_rows;
        rows.iter()
            .chain((!rows.contains(&self.target)).then_some(&self.target))
            .filter(|row| {
                matches!(row, Target::Bone(actor, name)
                    if *actor == self.actor && pose.bones.contains_key(name))
            })
            .count()
    }
    pub(crate) fn shelf_no_match(&self) -> &'static str {
        if self.english_ui {
            "Select a bone used in this pose."
        } else {
            "このポーズに含まれるボーンを選択してください。"
        }
    }
    // Keep the requested strength while a scope or slot has no common bones.
    // The viewport, HUD and commit must only see the effective weight.
    fn shelf_preview(&self) -> Option<&Preview> {
        let s = &self.clip_state.shelf;
        s.preview.as_ref().filter(|p| {
            s.open && p.actor == self.actor && p.frame == self.frame && p.version == self.version
                && match &p.source {
                    Source::Stored(slot) => self.shelf_slots().is_some_and(|bank| bank.selected == *slot),
                    Source::Tween { target, rows, .. } =>
                        *target == self.target && *rows == self.timeline.selected_rows,
                }
        })
    }
    pub(crate) fn tweening(&self) -> bool {
        matches!(self.shelf_preview(), Some(Preview { source: Source::Tween { .. }, .. }))
    }
    pub(crate) fn shelf_preview_active(&self) -> bool {
        // In a tween, 0% is the previous key, not a cancelled preview.
        self.tweening() || self.shelf_weight() != 0
    }
    fn shelf_slider_slot(&self) -> Option<usize> {
        if self.tweening() { None } else { self.shelf_slots().map(|bank| bank.selected) }
    }
    fn requested_shelf_weight(&self) -> u16 {
        self.shelf_preview().map_or(0, |p| p.weight)
    }
    pub(crate) fn shelf_weight(&self) -> u16 {
        let weight = self.requested_shelf_weight();
        if weight != 0 && self.shelf_target_count() == 0 {
            return 0;
        }
        weight
    }
    fn shelf_sample(&self, name: &str, slot: usize) -> Result<BoneKey> {
        let actor = &self.scene.actors[self.actor];
        ensure!(actor.model.bones.get(slot).is_some_and(|bone| bone.name == name),
            "保存時のボーン「{name}」がありません");
        if self.has_drafts()
            && let Some(key) = self.draft.changes.get(&(self.actor, name.to_owned()))
        {
            return Ok(key.clone());
        }
        let row = actor
            .motion
            .bones
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let (pos, rot) = crate::parenting::bone_sample(actor, slot, row, self.frame as f32);
        Ok(BoneKey {
            frame: self.frame,
            pos,
            rot,
            curves: [crate::scene::LINE; 4],
            ..Default::default()
        })
    }
    fn start_shelf_preview(&self, weight: u16) -> Result<Preview> {
        let bank = self
            .shelf_slots()
            .context("このモデルのポーズを一時保存してください")?;
        let pose = bank
            .items
            .get(bank.selected)
            .context("一時ポーズを選択してください")?;
        let starts = pose.bones.iter()
            .map(|(name, joint)| self.shelf_sample(name, joint.index))
            .collect::<Result<_>>()?;
        Ok(Preview {
            actor: self.actor, frame: self.frame, version: self.version,
            source: Source::Stored(bank.selected), starts, weight,
        })
    }
    fn start_tween(&self) -> Result<Preview> {
        let selection = self.shelf_selection();
        ensure!(!selection.is_empty(), "中割りするボーンを選択してください");
        let actor = &self.scene.actors[self.actor];
        let mut starts = Vec::with_capacity(selection.len());
        let mut ends = BTreeMap::new();
        for (name, index) in selection {
            let Some(keys) = actor.motion.bones.get(name) else { continue };
            // A key at the playhead is the destination, never an endpoint.
            let right = keys.partition_point(|k| k.frame < self.frame);
            let Some(prev) = right.checked_sub(1).and_then(|i| keys.get(i)) else { continue };
            let Some(next) = keys.get(right..).and_then(|tail| tail.iter().find(|k| k.frame > self.frame))
                else { continue };
            starts.push(BoneKey { frame: self.frame, ..prev.clone() });
            ends.insert(name.to_owned(), StoredJoint { index, pos: next.pos, rot: next.rot });
        }
        ensure!(!ends.is_empty(), "選択したボーンの前後にキーがあるフレームへ移動してください");
        Ok(Preview {
            actor: self.actor, frame: self.frame, version: self.version,
            source: Source::Tween {
                target: self.target.clone(), rows: self.timeline.selected_rows.clone(), ends,
            },
            starts,
            weight: FULL_WEIGHT / 2,
        })
    }
    fn blend_shelf(&self, weight: u16, mut emit: impl FnMut(usize, &str, BoneKey)) -> Result<()> {
        let preview = self.shelf_preview().context("ポーズのプレビューが終了しました")?;
        let (bones, filter) = match &preview.source {
            Source::Stored(slot) => {
                let bank = self.shelf_slots().context("一時ポーズを選択してください")?;
                let pose = bank.items.get(*slot)
                    .context("一時ポーズを選択してください")?;
                (&pose.bones, bank.selected_only)
            }
            Source::Tween { ends, .. } => (ends, false),
        };
        let subset = filter.then(|| self.shelf_names().collect::<BTreeSet<_>>());
        let mut applied = false;
        let t = f32::from(weight) / f32::from(FULL_WEIGHT);
        for ((name, end), start) in bones.iter().zip(&preview.starts) {
            if subset.as_ref().is_some_and(|set| !set.contains(name.as_str())) {
                continue;
            }
            let mut from = start.clone();
            if weight == FULL_WEIGHT {
                from.pos = end.pos;
                from.rot = end.rot;
            } else if weight != 0 {
                from.pos = from.pos.lerp(end.pos, t);
                from.rot = from.rot.slerp(end.rot, t).normalize();
            }
            emit(end.index, name, from);
            applied = true;
        }
        ensure!(applied, "{}", self.shelf_no_match());
        Ok(())
    }
    fn mixed_pose(&self, weight: u16) -> Result<Pose> {
        let mut result = Pose::new();
        self.blend_shelf(weight, |_, name, key| {
            result.insert((self.actor, name.to_owned()), key);
        })?;
        Ok(result)
    }
    // The viewport takes local joint overrides directly. A slider move
    // never needs a map of cloned names or temporary one-key motion tracks.
    pub(crate) fn shelf_joints(&self) -> Option<Vec<Option<crate::scene::Joint>>> {
        let weight = self.requested_shelf_weight();
        if weight == 0 && !self.tweening() { return None; }
        let mut joints = vec![None; self.scene.actors.get(self.actor)?.model.bones.len()];
        self.blend_shelf(weight, |index, _, key| {
            joints[index] = Some(crate::scene::Joint { p: key.pos, q: key.rot });
        }).ok()?;
        Some(joints)
    }
    pub(crate) fn shelf_overlay(&self) -> Option<Pose> {
        let weight = self.shelf_weight();
        if weight == 0 && !self.tweening() {
            return None;
        }
        self.mixed_pose(weight).ok()
    }
    fn shelf_store(&mut self) -> Result<String> {
        let names = self.shelf_selection();
        ensure!(!names.is_empty(), "一時保存するボーンを選択してください");
        let mut preview = self.shelf_overlay().unwrap_or_default();
        let bones = names
            .into_iter()
            .map(|(name, index)| {
                let name = name.to_owned();
                let key = match preview.remove(&(self.actor, name.clone())) {
                    Some(key) => key,
                    None => self.shelf_sample(&name, index)?,
                };
                Ok((name, StoredJoint { index, pos: key.pos, rot: key.rot }))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let model = &self.scene.actors[self.actor].model.path;
        let shelf = &mut self.clip_state.shelf;
        let bank = shelf.slots.entry(self.actor).or_default();
        if &bank.model != model {
            *bank = Slots {
                model: model.clone(),
                ..Default::default()
            };
        }
        let mut name = shelf.name.trim().to_owned();
        if name.is_empty() {
            let active = match &self.target {
                Target::Bone(i, name) if *i == self.actor && bones.contains_key(name) => name,
                _ => bones.first_key_value().unwrap().0,
            };
            let stem = format!("{}　{} F", active.chars().take(24).collect::<String>(), self.frame);
            name = bank.available_name(stem);
        } else {
            ensure!(!bank.contains_name(&name), "同じ名前のポーズがあります");
        }
        let message = format!("「{name}」をこのモデルに一時保存しました。");
        bank.selected = bank.items.len();
        bank.items.push(StoredPose {
            name,
            frame: self.frame,
            bones,
        });
        shelf.name.clear();
        shelf.cancel_preview();
        Ok(message)
    }
    fn shelf_commit(&mut self) -> Result<String> {
        let weight = self.shelf_weight();
        ensure!(weight > 0 || self.tweening(), "適用する強さを指定してください");
        ensure!(
            self.draft_count() == 0 || self.has_drafts(),
            "別のフレームに未登録の変更があります"
        );
        let mut transforms = Vec::with_capacity(self.shelf_target_count());
        self.blend_shelf(weight, |slot, name, key| {
            transforms.push(crate::pose_clipboard::Transform {
                slot, name: name.to_owned(), pos: key.pos, rot: key.rot,
            });
        })?;
        let count = transforms.len();
        ensure!(self.draft.manual || transforms.iter().all(|t|
            !self.draft.changes.contains_key(&(self.actor, t.name.clone()))
        ), "対象ボーンの未登録の変更を先に登録してください");
        self.clip_state.shelf.cancel_preview();
        crate::pose_clipboard::apply(self, transforms);
        if !self.draft.manual {
            Ok(format!(
                "{} F に {count} 本のボーンのキーを登録しました。",
                self.frame
            ))
        } else {
            Ok(format!("{count} 本のボーンにポーズを適用しました。変更を残すにはキーを登録してください。"))
        }
    }
    pub(super) fn shelf_command(&mut self, cmd: Command) -> Result<String> {
        use Command::*;
        // A button action ends any previous drag. Pointer moves take the
        // slider before calling Weight and put it back only while held.
        self.clip_state.shelf.slider = None;
        if matches!(cmd, Weight(_) | Commit) {
            ensure!(self.shelf_target_count() > 0, "{}", self.shelf_no_match());
        }
        let mut weight = self.requested_shelf_weight();
        match cmd {
            Tween(on) => {
                if on {
                    ensure!(self.clip_state.shelf.open, "ポーズパネルを開いてください");
                    self.clip_state.shelf.preview = Some(self.start_tween()?);
                } else {
                    self.clip_state.shelf.cancel_preview();
                }
                return Ok(String::new());
            }
            Toggle => {
                self.clip_state.preview = None;
                let shelf = &mut self.clip_state.shelf;
                shelf.open = !shelf.open;
                shelf.cancel_preview();
                return Ok(String::new());
            }
            Store => return self.shelf_store(),
            Commit => return self.shelf_commit(),
            Scope(selected_only) => {
                if let Some(bank) = self.clip_state.shelf.slots.get_mut(&self.actor) {
                    bank.selected_only = selected_only;
                }
            }
            Weight(v) => weight = v.min(FULL_WEIGHT),
            Remove | Restore => {
                self.shelf_slots().context("一時保存したポーズがありません")?;
                let shelf = &mut self.clip_state.shelf;
                let bank = shelf.slots.get_mut(&self.actor).unwrap();
                // Storage only appends. Restoring in reverse order keeps the
                // original positions even if other poses have since been added.
                let message = if cmd == Restore {
                    let (index, mut pose) = bank.deleted.pop_back()
                        .context("取り消せる一時ポーズの削除はありません")?;
                    pose.name = bank.available_name(pose.name);
                    let message = if self.english_ui {
                        format!("Restored the temporary pose “{}”.", pose.name)
                    } else {
                        format!("一時ポーズ「{}」を復元しました。", pose.name)
                    };
                    bank.selected = index.min(bank.items.len());
                    bank.items.insert(bank.selected, pose);
                    message
                } else {
                    ensure!(bank.selected < bank.items.len(), "削除する一時ポーズがありません");
                    let pose = bank.items.remove(bank.selected);
                    let message = if self.english_ui {
                        format!("Deleted the temporary pose “{}”.", pose.name)
                    } else {
                        format!("一時ポーズ「{}」を削除しました。", pose.name)
                    };
                    bank.deleted.push_back((bank.selected, pose));
                    if bank.deleted.len() > crate::edit::HISTORY_LIMIT {
                        bank.deleted.pop_front();
                    }
                    bank.selected = bank.selected.min(bank.items.len().saturating_sub(1));
                    message
                };
                shelf.cancel_preview();
                return Ok(message);
            }
            Select(_) | Step(_) => {
                self.shelf_slots()
                    .context("一時保存したポーズがありません")?;
                let shelf = &mut self.clip_state.shelf;
                let bank = shelf.slots.get_mut(&self.actor).unwrap();
                if let Select(index) = cmd {
                    ensure!(index < bank.items.len(), "一時ポーズを選択してください");
                    bank.selected = index;
                } else if let Step(delta) = cmd {
                    ensure!(!bank.items.is_empty(), "一時保存したポーズがありません");
                    bank.selected = (bank.selected as i64 + i64::from(delta))
                        .rem_euclid(bank.items.len() as i64)
                        as usize;
                }
            }
        }
        if weight == 0 && !self.tweening() {
            self.clip_state.shelf.preview = None;
        } else if self.shelf_preview().is_some() {
            self.clip_state.shelf.preview.as_mut().unwrap().weight = weight;
        } else {
            self.clip_state.shelf.preview = Some(self.start_shelf_preview(weight)?);
        }
        Ok(String::new())
    }
}

#[cfg(test)]
#[test]
fn tween_selected_bones_uses_each_pair_and_commits_once() -> Result<()> {
    use Command::*;
    use glam::{Quat, Vec3};
    let mut d = Document::new(crate::test_scene::scene(), None);
    let arm = Target::Bone(0, "左腕".into());
    let torso = Target::Bone(0, "上半身".into());
    d.draft.manual = false;
    d.choose(arm.clone());
    d.timeline.selected_rows = BTreeSet::from([arm.clone(), torso]);
    d.seek(15);
    let key = |frame, x| BoneKey {
        frame, pos: Vec3::X * x, rot: Quat::from_rotation_y(x / 10.),
        curves: [[23, 46, 67, 90]; 4], ..Default::default()
    };
    let motion = &mut d.scene.actors[0].motion;
    motion.bones.insert("左腕".into(), vec![key(0, 0.), key(15, 9.), key(20, 8.)]);
    motion.bones.insert("上半身".into(), vec![key(8, 10.), key(30, 14.)]);
    let before = motion.bones.clone();
    let faces = motion.faces.clone();
    d.shelf_command(Toggle)?;
    d.shelf_command(Tween(true))?;
    assert!(d.shelf_slots().is_none());
    assert_eq!(d.shelf_target_count(), 2);
    let arm_key = (0, "左腕".to_owned());
    for (weight, expected) in [(500, 4.), (0, 0.), (1000, 8.), (250, 2.)] {
        d.shelf_command(Weight(weight))?;
        assert!(d.shelf_preview_active() && d.shelf_joints().is_some());
        let pose = d.shelf_overlay().unwrap();
        assert_eq!(pose[&arm_key].pos.x, expected);
        assert!(pose[&arm_key].rot.dot(Quat::from_rotation_y(expected / 10.)).abs() > 0.99999);
    }
    assert_eq!(d.scene.actors[0].motion.bones, before);
    assert!(d.undo.is_empty());
    d.shelf_command(Commit)?;
    let after = &d.scene.actors[0].motion;
    assert_eq!(after.bones["左腕"][1].pos.x, 2.);
    assert_eq!(after.bones["左腕"][1].curves, before["左腕"][1].curves);
    assert_eq!(after.bones["上半身"][1].frame, 15);
    assert_eq!(after.bones["上半身"][1].pos.x, 11.);
    assert_eq!(after.faces, faces);
    assert_eq!(d.undo.len(), 1);
    assert!(!d.shelf_preview_active());
    d.history(false);
    assert_eq!(d.scene.actors[0].motion.bones, before);
    Ok(())
}

#[cfg(test)]
#[test]
fn tween_skips_missing_pairs_and_allows_zero_percent_draft() -> Result<()> {
    use Command::*;
    let mut d = Document::new(crate::test_scene::scene(), None);
    d.draft.manual = true;
    d.choose(Target::Bone(0, "左腕".into()));
    d.timeline.selected_rows.insert(Target::Bone(0, "上半身".into()));
    let motion = &mut d.scene.actors[0].motion;
    motion.bones.remove("上半身");
    motion.bones.insert("左腕".into(), vec![
        BoneKey { frame: 2, pos: glam::Vec3::X, ..Default::default() },
        BoneKey { frame: 20, ..Default::default() },
    ]);
    let before = motion.bones.clone();
    d.shelf_command(Toggle)?;
    d.seek(2);
    assert!(d.shelf_command(Tween(true)).is_err());
    d.seek(9);
    d.shelf_command(Tween(true))?;
    assert_eq!(d.shelf_target_count(), 1);
    d.shelf_command(Tween(false))?;
    assert!(!d.shelf_preview_active());
    d.shelf_command(Tween(true))?;
    d.shelf_command(Weight(0))?;
    d.shelf_command(Commit)?;
    assert_eq!(d.draft.changes.len(), 1);
    assert_eq!(d.draft.changes[&(0, "左腕".into())].pos, glam::Vec3::X);
    assert_eq!(d.scene.actors[0].motion.bones, before);
    assert!(d.undo.is_empty());
    Ok(())
}

#[cfg(test)]
#[test]
fn shelf_preset_copies_stored_transforms_independently_of_the_live_preview() -> Result<()> {
    use Command::*;
    let mut d = Document::new(crate::test_scene::scene(), None);
    d.choose(Target::Bone(0, "右腕".into()));
    d.timeline.selected_rows.insert(Target::Bone(0, "左腕".into()));
    d.seek(30);
    d.shelf_command(Toggle)?;
    d.clip_state.shelf.name = "手を振る".into();
    d.shelf_command(Store)?;
    d.seek(15);
    d.timeline.selected_rows.clear();
    d.shelf_command(Scope(true))?;
    d.shelf_command(Weight(500))?;
    let saved = d.shelf_preset()?;
    let source = saved.source_clip().unwrap();
    assert_eq!(source.name, "手を振る");
    assert_eq!((source.start, source.duration, source.anchor, source.gain), (0, 0, 0, 1.));
    assert!(source.link.is_none());
    assert_eq!(source.lanes.len(), 2);
    let pose = &d.shelf_slots().unwrap().items[0];
    for lane in &source.lanes {
        let super::Lane::Bone { name, keys, off } = lane else { panic!("unexpected morph") };
        let joint = &pose.bones[name];
        assert_eq!((keys.len(), keys[0].frame), (1, 0));
        assert_eq!((keys[0].pos, keys[0].rot), (joint.pos, joint.rot));
        assert!(off.is_empty());
    }
    assert_eq!((d.shelf_weight(), d.shelf_target_count(), d.frame, d.undo.len()), (500, 1, 15, 0));
    d.shelf_command(Remove)?;
    assert!(d.shelf_preset().is_err());
    let other = Document::new(crate::test_scene::scene(), None);
    assert_eq!(saved.clip_for(&other, 1., 1., false)?.lanes, source.lanes);
    Ok(())
}

#[cfg(test)]
#[test]
fn shelf_scope_follows_each_actor_even_with_the_same_model() -> Result<()> {
    use Command::*;
    let mut scene = crate::test_scene::scene();
    let other = scene.actors[0].clone();
    scene.actors.push(other);
    let mut d = Document::new(scene, None);
    d.shelf_command(Toggle)?;
    for actor in [0, 1] {
        d.choose(Target::Bone(actor, "右腕".into()));
        d.timeline.selected_rows = [Target::Bone(actor, "左腕".into())].into();
        d.shelf_command(Store)?;
        d.timeline.selected_rows.clear();
        assert_eq!(d.shelf_target_count(), 2);
        if actor == 0 {
            d.shelf_command(Scope(true))?;
            assert_eq!(d.shelf_target_count(), 1);
        }
    }
    d.choose(Target::Bone(0, "右腕".into()));
    assert_eq!(d.shelf_target_count(), 1);
    d.shelf_command(Weight(500))?;
    let preview = d.shelf_overlay().unwrap();
    assert_eq!(preview.len(), 1);
    assert!(preview.contains_key(&(0, "右腕".to_string())));
    assert!(d.undo.is_empty());
    Ok(())
}

#[cfg(test)]
#[test]
fn shelf_empty_scope_suspends_preview_and_restores_strength() -> Result<()> {
    use Command::*;
    let mut d = Document::new(crate::test_scene::scene(), None);
    d.choose(Target::Bone(0, "左腕".into()));
    d.seek(30);
    d.shelf_command(Toggle)?;
    d.shelf_command(Store)?;
    d.seek(0);
    d.choose(Target::Bone(0, "上半身".into()));
    d.timeline.selected_rows.clear();
    d.shelf_command(Weight(500))?;
    let arm = (0, "左腕".to_string());
    let preview = d.shelf_overlay().unwrap()[&arm].rot;

    d.shelf_command(Scope(true))?;
    assert_eq!(d.shelf_target_count(), 0);
    assert_eq!(d.shelf_weight(), 0);
    assert!(d.shelf_overlay().is_none());
    for command in [Weight(0), Weight(FULL_WEIGHT), Commit] {
        assert_eq!(d.shelf_command(command).unwrap_err().to_string(), d.shelf_no_match());
    }
    assert!(d.undo.is_empty());
    assert_eq!(d.draft_count(), 0);

    d.shelf_command(Scope(false))?;
    assert_eq!(d.shelf_target_count(), 1);
    assert_eq!(d.shelf_weight(), 500);
    assert_eq!(d.shelf_overlay().unwrap()[&arm].rot, preview);
    d.shelf_command(Weight(0))?;
    assert!(d.shelf_command(Commit).is_err());
    Ok(())
}

#[cfg(test)]
#[test]
fn shelf_preview_reuses_samples_and_blends_before_bone_morphs() -> Result<()> {
    use crate::{model::{Bone, Model, Morph}, motion::{Actor, FaceKey, Motion}, track::Keys};
    use glam::{Quat, Vec3};
    use Command::*;
    let mut scene = crate::scene::blank();
    scene.end = 20;
    let mut model = Model {
        hierarchy: vec![0, 1],
        has_bone_morphs: true,
        ..Default::default()
    };
    model.bones = ["腕", "センター"].map(|name| Bone { name: name.into(), ..Default::default() }).to_vec();
    model.morphs.push(Morph {
        name: "表情".into(),
        bone_offsets: vec![(0, Vec3::Y * 2., Quat::IDENTITY)],
        ..Default::default()
    });
    let mut motion = Motion::default();
    motion.faces.insert("表情".into(), vec![FaceKey { frame: 0, value: 0.5 }]);
    for (name, offset) in [("腕", 8.), ("センター", 2.)] {
        motion.bones.insert(name.into(), vec![
            BoneKey { frame: 0, pos: Vec3::X * offset, ..Default::default() },
            BoneKey { frame: 10, curves: [[23, 46, 67, 90]; 4], ..Default::default() },
        ]);
    }
    let actor = Actor { model, motion, accessory: vec![] };
    scene.actors = vec![actor.clone(), actor];
    let mut d = Document::new(scene, None);
    d.choose(Target::Bone(0, "腕".into()));
    d.timeline.selected_rows.insert(Target::Bone(0, "センター".into()));
    d.shelf_command(Toggle)?;
    d.shelf_command(Store)?;
    assert_eq!(d.shelf_slots().unwrap().items[0].name, "腕　0 F");
    d.shelf_command(Store)?;
    assert_eq!(d.shelf_slots().unwrap().items[1].name, "腕　0 F (2)");
    d.seek(10);
    d.shelf_command(Weight(800))?;
    let samples = d.shelf_preview().unwrap().starts.as_ptr();
    d.shelf_command(Weight(500))?;
    assert_eq!(samples, d.shelf_preview().unwrap().starts.as_ptr());
    let pose = d.evaluated(10., false);
    assert_eq!(pose[0].joints, [Vec3::new(4., 1., 0.), Vec3::X]);
    assert_eq!(pose[1].joints, [Vec3::Y, Vec3::ZERO]);
    d.timeline.selected_rows.clear();
    d.shelf_command(Scope(true))?;
    assert_eq!(d.evaluated(10., false)[0].joints[1], Vec3::ZERO);
    d.stage_bone(&Keys::Bone(vec![BoneKey { frame: 10, pos: Vec3::X * 2., ..Default::default() }]));
    assert!(d.shelf_joints().is_none());
    d.shelf_command(Weight(500))?;
    assert_eq!(d.evaluated(10., false)[0].joints[0], Vec3::new(5., 1., 0.));
    d.shelf_command(Store)?;
    assert_eq!(d.shelf_slots().unwrap().items[2].bones["腕"].pos, Vec3::X * 5.);
    assert_eq!(d.draft.changes[&(0, "腕".into())].pos, Vec3::X * 2.);
    let key = &d.scene.actors[0].motion.bones["腕"][1];
    assert_eq!((key.pos, key.curves), (Vec3::ZERO, [[23, 46, 67, 90]; 4]));
    assert!(d.undo.is_empty());
    Ok(())
}

#[cfg(test)]
#[test]
fn shelf_auto_key_while_editing_a_face_only_registers_the_stored_bone() -> Result<()> {
    use Command::*;
    let mut d = Document::new(crate::test_scene::scene(), None);
    let arm = Target::Bone(0, "左腕".into());
    let mouth = Target::Face(0, "あ".into());
    d.draft.manual = false;
    d.choose(arm.clone());
    d.seek(30);
    d.shelf_command(Toggle)?;
    d.shelf_command(Store)?;
    d.seek(15);
    d.choose(mouth.clone());
    d.stage_face(0.625);
    d.choose(arm.clone());
    d.shelf_command(Weight(500))?;
    let preview = d.shelf_overlay().unwrap()[&(0, "左腕".into())].rot;
    d.shelf_command(Commit)?;
    let row = &d.scene.actors[0].motion.bones["左腕"];
    assert!(row.iter().any(|key| key.frame == 15 && key.rot == preview));
    assert_eq!(d.draft.faces[&(0, "あ".into())], 0.625);
    assert!(!mouth.has_key(&d.scene, 15));
    assert_eq!(d.undo.len(), 1);
    d.record_active_track()?;
    assert_eq!(d.draft_count(), 1);
    assert_eq!(d.undo.len(), 1);
    d.choose(mouth.clone());
    d.record_active_track()?;
    assert!(mouth.has_key(&d.scene, 15));
    assert_eq!(d.draft_count(), 0);
    Ok(())
}

#[cfg(test)]
#[test]
fn shelf_respects_parent_cuts_and_selects_only_applied_bones() -> Result<()> {
    use Command::*;
    let mut scene = crate::scene::blank();
    let mut model = crate::model::Model::default();
    for name in ["腕", "センター", "手首"] {
        model.bones.push(crate::model::Bone {
            name: name.into(),
            ..Default::default()
        });
    }
    model.hierarchy = vec![0, 1, 2];
    let mut motion = crate::motion::Motion::default();
    for name in ["腕", "センター"] {
        motion.bones.insert(
            name.into(),
            [0, 10]
                .map(|frame| BoneKey {
                    frame,
                    pos: glam::Vec3::X * frame as f32,
                    curves: [crate::scene::LINE; 4],
                    ..Default::default()
                })
                .to_vec(),
        );
    }
    motion.switches.push(crate::motion::SwitchKey {
        frame: 6,
        parent_only: true,
        visible: true,
        parents: Some(BTreeMap::from([(
            0,
            crate::motion::ParentLink {
                ground: true,
                ..Default::default()
            },
        )])),
        ..Default::default()
    });
    scene.actors.push(crate::motion::Actor {
        model,
        motion,
        accessory: vec![],
    });
    let mut d = Document::new(scene, None);
    d.timeline.mode = crate::sheet::Mode::Overview;
    d.draft.manual = false;
    let arm = Target::Bone(0, "腕".into());
    let wrist = Target::Bone(0, "手首".into());
    let rows = BTreeSet::from([arm.clone(), Target::Bone(0, "センター".into())]);
    d.seek(4);
    d.choose(arm.clone());
    d.timeline.selected_rows = rows.clone();
    d.shelf_command(Toggle)?;
    d.shelf_command(Scope(true))?;
    d.shelf_command(Store)?;
    assert_eq!(d.shelf_slots().unwrap().items[0].bones["腕"].pos.x, 0.);
    d.seek(7);
    d.choose(wrist.clone());
    d.timeline.selected_rows = BTreeSet::from([wrist.clone()]);
    d.shelf_command(Weight(500))?;
    assert_eq!(d.shelf_overlay().unwrap()[&(0, "腕".into())].pos.x, 5.);
    assert_eq!(d.target, wrist);
    d.shelf_command(Commit)?;
    assert_eq!(d.timeline.selected_rows, rows);
    assert!(rows.contains(&d.target));
    assert_eq!(d.timeline.group.len(), 2);
    for row in &rows {
        assert_eq!(d.timeline.group[row], BTreeSet::from([7]));
    }
    assert!(!d.scene.actors[0].motion.bones.contains_key("手首"));
    assert_eq!(d.undo.len(), 1);
    d.history(false);
    assert_eq!(d.scene.actors[0].motion.bones["腕"].len(), 2);

    d.draft.manual = true;
    d.choose(wrist.clone());
    d.timeline.selected_rows = BTreeSet::from([wrist, arm.clone()]);
    d.shelf_command(Scope(true))?;
    d.shelf_command(Weight(FULL_WEIGHT))?;
    d.shelf_command(Commit)?;
    assert_eq!(d.target, arm);
    assert_eq!(d.timeline.selected_rows, BTreeSet::from([arm]));
    assert!(d.timeline.group.is_empty());
    assert!(d.sel.is_empty());
    assert_eq!(d.draft.changes.len(), 1);
    assert_eq!(d.draft.changes[&(0, "腕".into())].pos.x, 0.);
    Ok(())
}

#[cfg(test)]
#[test]
fn shelf_restores_consecutive_deletions_in_place_without_overwriting_new_poses() -> Result<()> {
    use Command::*;
    let mut d = Document::new(crate::test_scene::scene(), None);
    d.choose(Target::Bone(0, "右腕".into()));
    d.shelf_command(Toggle)?;
    for (name, frame) in [("A", 0), ("B", 15), ("C", 30)] {
        d.seek(frame);
        d.clip_state.shelf.name = name.into();
        d.shelf_command(Store)?;
    }
    d.shelf_command(Select(1))?;
    d.shelf_command(Weight(500))?;
    d.shelf_command(Remove)?;
    assert!(!d.shelf_preview_active());
    d.shelf_command(Select(0))?;
    d.shelf_command(Remove)?;
    assert_eq!(d.shelf_slots().unwrap().last_deleted().unwrap().1, 2);
    d.seek(45);
    d.clip_state.shelf.name = "B".into();
    d.shelf_command(Store)?;
    d.shelf_command(Restore)?;
    assert_eq!(d.shelf_slots().unwrap().selected, 0);
    d.shelf_command(Restore)?;
    let bank = d.shelf_slots().unwrap();
    assert_eq!(bank.selected, 1);
    assert_eq!(bank.items.iter().map(|pose| (pose.name.as_str(), pose.frame)).collect::<Vec<_>>(),
        [("A", 0), ("B (2)", 15), ("C", 30), ("B", 45)]);
    assert!(bank.last_deleted().is_none());
    assert!(d.shelf_command(Restore).is_err());
    assert_eq!(d.shelf_slots().unwrap().items.len(), 4);
    assert_eq!(d.frame, 45);
    assert!(d.undo.is_empty());
    Ok(())
}

#[cfg(test)]
#[test]
fn shelf_selects_named_pose_without_losing_preview_or_deleted_slot() -> Result<()> {
    use Command::*;
    let mut scene = crate::scene::blank();
    let mut model = crate::model::Model::default();
    model.bones.push(crate::model::Bone {
        name: "腕".into(),
        ..Default::default()
    });
    let mut motion = crate::motion::Motion::default();
    motion.bones.insert(
        "腕".into(),
        [0, 10, 20, 30, 40]
            .map(|frame| BoneKey {
                frame,
                pos: glam::Vec3::X * frame as f32,
                ..Default::default()
            })
            .to_vec(),
    );
    scene.actors.push(crate::motion::Actor {
        model,
        motion,
        accessory: vec![],
    });
    let mut d = Document::new(scene, None);
    d.choose(Target::Bone(0, "腕".into()));
    d.shelf_command(Toggle)?;
    for frame in [0, 10, 20, 30, 40] {
        d.seek(frame);
        d.clip_state.shelf.name = format!("姿勢 {frame}");
        d.shelf_command(Store)?;
    }
    d.shelf_command(Remove)?;
    d.shelf_command(Weight(500))?;
    d.shelf_command(Select(1))?;
    assert_eq!(d.shelf_weight(), 500);
    assert_eq!(d.shelf_overlay().unwrap()[&(0, "腕".into())].pos.x, 25.);
    assert!(d.shelf_command(Select(4)).is_err());
    assert_eq!(d.shelf_slots().unwrap().selected, 1);
    d.shelf_command(Restore)?;
    let slots = d.shelf_slots().unwrap();
    assert_eq!(slots.items[slots.selected].name, "姿勢 40");
    assert_eq!(d.frame, 40);
    assert_eq!(d.scene.actors[0].motion.bones["腕"][4].pos.x, 40.);
    assert!(d.undo.is_empty());
    Ok(())
}

#[cfg(test)]
#[test]
fn shelf_slider_tracks_tenths_of_a_percent_and_clamps() {
    let slider = ShelfSlider {
        actor: 0,
        frame: 0,
        version: 0,
        slot: Some(0),
        left: 10.,
        width: 200.,
    };
    assert_eq!(slider.weight_at(8.), 0);
    assert_eq!(slider.weight_at(84.), 370);
    assert_eq!(slider.weight_at(84.2), 371);
    assert_eq!(slider.weight_at(211.), 1000);
    assert_eq!(weight_label(371), "37.1 %");
    assert_eq!(weight_label(500), "50 %");
    assert_eq!(weight_label(1000), "100 %");
    let mut shelf = Shelf {
        slider: Some(slider),
        ..Shelf::default()
    };
    assert!(shelf.cancel_preview());
    assert!(shelf.slider.is_none());
}
