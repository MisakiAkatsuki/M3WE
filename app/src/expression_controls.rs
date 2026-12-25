//! Four independently selectable MMD morph groups. Channel selection, the
//! preview reset and the bone selection to return to belong to the document.
use super::*;
use crate::{edit::Document, model::Morph};
use anyhow::{Context as _, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

const PANELS: [u8; 4] = [2, 3, 1, 4];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Lyrics(bool),
    Browse(u8),
    Filter,
    Step(u8, i32),
    Pick(usize),
    Number(usize),
    Value(usize, u8),
    Auto,
    Record(usize, usize),
    RecordPanel,
    Revert,
    Reset,
    Bones,
}

#[derive(Default)]
pub struct State {
    chosen: BTreeMap<(usize, u8), String>,
    panel: Option<u8>,
    highlight: Option<usize>,
    pub(crate) lyrics: bool,
    pub(crate) query: String,
    used: bool,
    manual: Option<bool>,
    pub(crate) reset: BTreeMap<(usize, String), Option<f32>>,
    bones: Option<(Target, BTreeSet<Target>)>,
}

fn category(m: &Morph) -> u8 {
    if m.panel == 0 { 4 } else { m.panel }
}
fn label(p: u8, en: bool) -> &'static str {
    match (en, p) {
        (true, 2) => "Eyes",
        (true, 3) => "Lips",
        (true, 1) => "Brow",
        (true, _) => "Other",
        (false, 2) => "目",
        (false, 3) => "口",
        (false, 1) => "眉",
        (false, _) => "その他",
    }
}
fn morphs(d: &Document) -> &[Morph] {
    d.scene
        .actors
        .get(d.actor)
        .map_or(&[], |a| a.model.morphs.as_slice())
}

struct Picker {
    matches: Vec<(usize, (f32, bool, bool))>,
    in_use: usize,
    row: usize,
}
impl Picker {
    fn target(&self) -> Option<usize> {
        self.matches.get(self.row).map(|v| v.0)
    }
}

impl Document {
    // A 0 F key on every channel is common in MMD scenes. Only a non-zero
    // weight or an edit waiting to be keyed is "in use" in the picker.
    fn morph_in_use((weight, pending, _): (f32, bool, bool)) -> bool {
        pending || weight != 0.
    }
    fn morph_picker(&self, panel: u8) -> Picker {
        let state = &self.face_controls;
        let current = state.highlight.or_else(|| self.choice(panel));
        let mut picker = Picker {
            matches: Vec::new(),
            in_use: 0,
            row: 0,
        };
        let name = state.query.trim();
        for (i, morph) in morphs(self).iter().enumerate() {
            if category(morph) != panel {
                continue;
            }
            let weight = self.weight(morph);
            let used = Self::morph_in_use(weight);
            picker.in_use += usize::from(used);
            if (state.used && !used) || (!name.is_empty() && !morph.matches(name)) {
                continue;
            }
            if current == Some(i) {
                picker.row = picker.matches.len();
            }
            picker.matches.push((i, weight));
        }
        picker
    }
    fn step_morph_picker(&mut self, panel: u8, delta: isize) -> usize {
        let mut picker = self.morph_picker(panel);
        picker.row = picker
            .row
            .saturating_add_signed(delta)
            .min(picker.matches.len().saturating_sub(1));
        self.face_controls.highlight = picker.target();
        picker.row
    }
    pub(crate) fn track_face_choice(&mut self, t: &Target) {
        match t {
            Target::Face(actor, name) => {
                if let Target::Bone(i, _) = &self.target
                    && i == actor
                {
                    let mut rows = self
                        .timeline
                        .selected_rows
                        .iter()
                        .filter(|r| matches!(r,Target::Bone(j,_) if j==i))
                        .cloned()
                        .collect::<BTreeSet<_>>();
                    rows.insert(self.target.clone());
                    self.face_controls.bones = Some((self.target.clone(), rows));
                }
                if let Some(m) = self
                    .scene
                    .actors
                    .get(*actor)
                    .and_then(|a| a.model.morphs.iter().find(|m| m.name == *name))
                {
                    self.face_controls
                        .chosen
                        .insert((*actor, category(m)), name.clone());
                }
            }
            Target::Bone(..) => self.face_controls.bones = None,
            _ => {}
        }
    }
    pub(crate) fn manual_key(&self) -> bool {
        if matches!(self.target, Target::Face(..)) {
            self.face_controls.manual.unwrap_or(self.draft.manual) || self.reviewing_face_reset()
        } else {
            self.draft.manual
        }
    }
    pub(crate) fn reviewing_face_reset(&self) -> bool {
        self.draft.frame == self.frame
            && self
                .face_controls
                .reset
                .keys()
                .any(|(a, _)| *a == self.actor)
    }
    pub(crate) fn pick_morph(&mut self, index: usize) -> Result<()> {
        let name = morphs(self)
            .get(index)
            .context("モーフを選び直してください")?
            .name
            .clone();
        let t = Target::Face(self.actor, name);
        if self.target != t {
            self.choose(t);
        }
        Ok(())
    }
    pub(crate) fn active_morph(&self, index: usize) -> bool {
        matches!(&self.target, Target::Face(actor, name) if *actor == self.actor
            && morphs(self).get(index).is_some_and(|m| m.name == *name))
    }
    pub(crate) fn choice(&self, panel: u8) -> Option<usize> {
        let selected = self.face_controls.chosen.get(&(self.actor, panel));
        let list = morphs(self);
        let find = |n: &str| {
            list.iter()
                .position(|m| category(m) == panel && m.name == n)
        };
        if let Target::Face(i, n) = &self.target
            && *i == self.actor
            && let Some(j) = find(n)
        {
            return Some(j);
        }
        selected
            .and_then(|n| find(n))
            .or_else(|| list.iter().position(|m| m.panel == panel))
            .or_else(|| list.iter().position(|m| category(m) == panel))
    }
    fn weight(&self, m: &Morph) -> (f32, bool, bool) {
        let (value, draft, keys) = self.morph_strength(self.actor, m);
        let key = keys.binary_search_by_key(&self.frame, |v| v.frame).is_ok();
        (value, draft, key)
    }
    // Search results in the scene panel may belong to a different model.
    pub(super) fn morph_strength(&self, actor: usize, m: &Morph) -> (f32, bool, &[crate::motion::FaceKey]) {
        let keys = self.scene.actors[actor].motion.faces.get(&m.name).map_or(&[][..], Vec::as_slice);
        if self.draft.frame == self.frame
            && !self.draft.faces.is_empty()
            && let Some(v) = self.draft.faces.get(&(actor, m.name.clone()))
        {
            return (*v, true, keys);
        }
        (scene::face(keys, self.frame as f32), false, keys)
    }
    fn pending_faces(&self) -> usize {
        if self.draft.frame != self.frame {
            0
        } else {
            self.draft
                .faces
                .keys()
                .filter(|(a, _)| *a == self.actor)
                .count()
        }
    }
    pub(crate) fn face_key_mode_hint(&self) -> Option<&'static str> {
        if self.reviewing_face_reset() {
            Some(if self.english_ui {
                "Key or revert the reset before switching auto key."
            } else {
                "表情のリセットを登録するか、元に戻してから切り替えてください"
            })
        } else if self.pending_faces() > 0 {
            Some(if self.english_ui {
                "Key or discard the pending expressions before switching auto key."
            } else {
                "未登録の表情を登録するか、破棄してから切り替えてください"
            })
        } else {
            None
        }
    }
    fn toggle_face_auto_key(&mut self) -> Result<bool> {
        if let Some(hint) = self.face_key_mode_hint() {
            anyhow::bail!("{hint}");
        }
        let enable = self.face_controls.manual.unwrap_or(self.draft.manual);
        self.face_controls.manual = Some(!enable);
        Ok(enable)
    }
    pub(crate) fn toggle_transform_auto_key(&mut self) {
        if self.draft.manual {
            // The bone toggle must not commit expressions along with a pose.
            if !self.draft.faces.is_empty() {
                self.face_controls.manual.get_or_insert(true);
            }
            self.record_pending(false);
        }
        self.draft.manual = !self.draft.manual;
    }
    pub(crate) fn record_faces(&mut self, one: Option<usize>, all: bool) -> Result<usize> {
        self.record_face_values(one, all, None)
    }
    fn record_morph(&mut self, actor: usize, index: usize, typed: Option<f32>) -> Result<bool> {
        let model = self.scene.actors.get(actor).context("モデルを選び直してください")?;
        let morph = model.model.morphs.get(index).context("モーフを選び直してください")?;
        let target = Target::Face(actor, morph.name.clone());
        let (value, pending, _) = self.morph_strength(actor, morph);
        // Only use the input on the track that owns it. Search results can
        // include identically named morphs from several models.
        let typed = typed.filter(|_| self.target == target);
        if self.target != target {
            self.choose_scene_row(target);
        }
        if !pending && self.target.same_key_value(&self.scene, self.frame, 0, typed.unwrap_or(value)) {
            self.sel = [self.frame].into();
            return Ok(false);
        }
        self.record_face_values(Some(index), false, typed)?;
        Ok(true)
    }
    fn record_face_values(&mut self, one: Option<usize>, all: bool, typed: Option<f32>) -> Result<usize> {
        ensure!(
            self.draft_count() == 0 || self.has_drafts(),
            "未登録キーのあるフレームに戻ってください"
        );
        let list = morphs(self);
        let indices: Vec<_> = if let Some(i) = one {
            vec![i]
        } else if all {
            (0..list.len())
                .filter(|&i| PANELS.contains(&list[i].panel))
                .collect()
        } else if self.pending_faces() != 0 {
            (0..list.len())
                .filter(|&i| {
                    (typed.is_some() && self.active_morph(i))
                        || self.draft.faces.contains_key(&(self.actor, list[i].name.clone()))
                })
                .collect()
        } else {
            PANELS.into_iter().filter_map(|p| self.choice(p)).collect()
        };
        ensure!(
            !indices.is_empty(),
            "このモデルには登録する表情がありません"
        );
        let mut before = self.snapshot();
        let mut active = false;
        for &i in &indices {
            let m = &morphs(self)[i];
            let value = typed.filter(|_| self.active_morph(i)).unwrap_or_else(|| self.weight(m).0);
            let name = m.name.clone();
            let t = Target::Face(self.actor, name.clone());
            let mut keys = t.read(&self.scene);
            if self.target != t {
                before.remember(&self.scene, t.clone(), keys.clone());
            } else {
                active = true;
            }
            keys.put(self.frame, 0, value);
            t.write(&mut self.scene, keys);
            let channel = (self.actor, name);
            self.draft.faces.remove(&channel);
            self.face_controls.reset.remove(&channel);
        }
        if active {
            self.sel = BTreeSet::from([self.frame]);
        }
        self.commit_keys(before);
        Ok(indices.len())
    }
    pub(crate) fn preview_neutral(&mut self) -> Result<usize> {
        ensure!(
            self.draft_count() == 0 || self.has_drafts(),
            "未登録キーのあるフレームに戻ってください"
        );
        let changed = morphs(self)
            .iter()
            .enumerate()
            .filter(|(_, m)| PANELS.contains(&m.panel) && self.weight(m).0 != 0.)
            .map(|(i, m)| (i, m.name.clone()))
            .collect::<Vec<_>>();
        let Some((i, _)) = changed.first() else {
            return Ok(0);
        };
        if !matches!(&self.target,Target::Face(a,n) if *a==self.actor && changed.iter().any(|(_,m)|m==n))
        {
            self.pick_morph(*i)?;
        }
        self.draft.frame = self.frame;
        for (_, name) in &changed {
            let channel = (self.actor, name.clone());
            let previous = self.draft.faces.insert(channel.clone(), 0.);
            self.face_controls.reset.entry(channel).or_insert(previous);
        }
        self.preview_changed(changed.iter().all(|(_, name)| self.visual_morph(self.actor, name)));
        Ok(changed.len())
    }
    pub(crate) fn revert_faces(&mut self) {
        let visual = self.visual_drafts_only();
        if self.reviewing_face_reset() {
            self.face_controls.reset.retain(|key, before| {
                if key.0 != self.actor {
                    return true;
                }
                if let Some(v) = before {
                    self.draft.faces.insert(key.clone(), *v);
                } else {
                    self.draft.faces.remove(key);
                }
                false
            });
        } else {
            self.draft.faces.retain(|(a, _), _| *a != self.actor);
        }
        self.preview_changed(visual);
    }
    fn previous_bones(&self) -> Option<&BTreeSet<Target>> {
        let (Target::Bone(actor, _), rows) = self.face_controls.bones.as_ref()? else {
            return None;
        };
        (matches!(&self.target, Target::Face(i, _) if i == actor && *i == self.actor)
            && !rows.is_empty())
            .then_some(rows)
    }
    pub(super) fn can_return_to_bones(&self) -> bool {
        self.previous_bones().is_some() && self.pending_faces() == 0
    }
    fn back_to_bones(&mut self) -> Result<usize> {
        ensure!(
            self.pending_faces() == 0,
            "表情を登録するか破棄してからボーンに戻ってください"
        );
        let (first, mut rows) = self
            .face_controls
            .bones
            .clone()
            .context("以前のボーン選択がありません")?;
        let actor = self
            .scene
            .actors
            .get(self.actor)
            .context("モデルを選択してください")?;
        rows.retain(|t| matches!(t,Target::Bone(i,n) if *i==self.actor && actor.model.bones.iter().any(|b|b.name==*n)));
        ensure!(rows.contains(&first), "モデルのボーンが変更されています");
        self.choose(first);
        self.timeline.group.clear();
        let n = rows.len();
        self.timeline.selected_rows = rows;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::{Document, Target, morphs, PANELS};

    #[test]
    fn all_expressions_only_touch_the_current_model_and_frame() -> anyhow::Result<()> {
        let mut scene = crate::test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let mut d = Document::new(scene, None);
        d.seek(40);
        d.set_range(10, 90);
        let history = d.undo.len();
        d.draft.manual = true;
        d.choose(Target::Face(1, "あ".into()));
        d.stage_face(0.85);
        d.choose(Target::Bone(0, "右腕".into()));
        d.modify_value(3, 20.);
        d.choose(Target::Face(0, "あ".into()));
        d.stage_face(0.45);
        let count = morphs(&d).iter().filter(|m| PANELS.contains(&m.panel)).count();
        let original = d.scene.actors[0].motion.faces["あ"].clone();
        assert!(d.with_pending_undo(|d| d.preview_neutral())? > 0);
        assert_eq!(d.property_values()[0], 0.);
        assert_eq!(d.undo.len(), history);
        assert!(d.step_pending_pose(false));
        assert_eq!(d.property_values()[0], 0.45);
        assert!(d.step_pending_pose(true));
        d.revert_faces();
        assert_eq!(d.property_values()[0], 0.45);
        assert_eq!(d.with_pending_undo(|d| d.record_faces(None, true))?, count);
        assert_eq!(d.undo.len(), history + 1);
        assert_eq!(d.draft_count(), 2);
        assert_eq!(d.draft.faces[&(1, "あ".into())], 0.85);
        assert!(d.draft.changes.contains_key(&(0, "右腕".into())));
        assert_eq!(d.property_values()[0], 0.45);
        for m in morphs(&d).iter().filter(|m| PANELS.contains(&m.panel)) {
            assert!(Target::Face(0, m.name.clone()).has_key(&d.scene, 40));
            assert!(!Target::Face(1, m.name.clone()).has_key(&d.scene, 40));
        }
        assert_eq!((d.frame, d.start, d.last), (40, 10, 90));
        assert!(d.step_pending_pose(false));
        assert_eq!(d.scene.actors[0].motion.faces["あ"], original);
        assert_eq!(d.draft_count(), 3);
        assert!(d.step_pending_pose(true));
        assert_eq!(d.draft_count(), 2);
        assert_eq!(d.property_values()[0], 0.45);
        Ok(())
    }

    #[test]
    fn pending_pose_history_is_frame_local_and_keeps_reset_and_model_scope() -> anyhow::Result<()> {
        let mut scene = crate::test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let mut d = Document::new(scene, None);
        d.draft.manual = true;
        d.choose(Target::Bone(0, "右腕".into()));
        d.modify_value(3, 20.);
        for actor in [1, 0] {
            d.choose(Target::Face(actor, "あ".into()));
            d.stage_face(0.697);
        }
        assert_eq!(d.draft_count(), 3);
        assert!(!d.history_available(true));
        assert!(!d.step_pending_pose(true));
        assert!(d.preview_neutral()? > 0);
        assert!(d.step_pending_pose(false));
        assert!(!d.dirty() && d.history_available(true));
        assert!(d.step_pending_pose(true));
        assert!(d.dirty() && d.reviewing_face_reset());
        d.revert_faces();
        assert_eq!(d.property_values()[0], 0.697);
        d.revert_faces();
        assert_eq!(d.draft_count(), 2);
        assert_eq!(d.draft.faces[&(1, "あ".into())], 0.697);
        assert!(d.draft.changes.contains_key(&(0, "右腕".into())));
        assert!(d.step_pending_pose(false));
        d.seek(1);
        d.seek(0);
        assert!(!d.can_restore_pose());
        d.stage_face(0.8);
        assert!(d.step_pending_pose(false));
        d.stage_face(0.4);
        assert!(!d.step_pending_pose(true));
        assert_eq!(d.property_values()[0], 0.4);
        d.discard_pose();
        assert!(!d.history_available(true));
        assert!(!d.dirty() && d.undo.is_empty() && d.redo.is_empty());
        Ok(())
    }

    #[test]
    fn switching_to_auto_bones_leaves_manual_morphs_unregistered() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.seek(15);
        d.draft.manual = true;
        d.choose(Target::Face(0, "あ".into()));
        d.stage_face(0.6);
        d.choose(Target::Bone(0, "右腕".into()));
        d.modify_value(3, 20.);
        d.toggle_transform_auto_key();
        assert!(!d.manual_key());
        assert!(d.target.has_key(&d.scene, 15));
        d.choose(Target::Face(0, "あ".into()));
        assert!(d.manual_key());
        assert_eq!(d.draft.faces[&(0, "あ".into())], 0.6);
        assert!(!d.target.has_key(&d.scene, 15));
    }

    #[test]
    fn face_auto_key_requires_record_or_discard_before_switching() -> anyhow::Result<()> {
        let mut scene = crate::scene::blank();
        let mut model = crate::model::Model::default();
        model.morphs.push(crate::model::Morph {
            name: "笑い".into(),
            panel: 2,
            ..Default::default()
        });
        scene.actors.push(crate::motion::Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.pick_morph(0)?;
        d.face_controls.manual = Some(true);
        d.stage_face(0.6);
        assert!(d.toggle_face_auto_key().is_err());
        assert!(d.manual_key());
        assert_eq!(d.draft.faces[&(0, "笑い".into())], 0.6);
        assert!(d.scene.actors[0].motion.faces.is_empty() && d.undo.is_empty());
        d.revert_faces();
        assert!(d.toggle_face_auto_key()?);
        assert!(!d.toggle_face_auto_key()?);
        d.stage_face(0.7);
        d.record_faces(Some(0), false)?;
        assert!(d.toggle_face_auto_key()?);
        assert_eq!(d.scene.actors[0].motion.faces["笑い"][0].value, 0.7);
        assert_eq!(d.undo.len(), 1);
        Ok(())
    }

    #[test]
    fn morph_picker_preserves_selection_and_filters_zero_keys() {
        use crate::model::{Model, Morph};
        use crate::motion::{Actor, FaceKey, Motion};
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        let mut motion = Motion::default();
        for (panel, name, alias, value) in [
            (2, "まばたき", "blink", 0.),
            (2, "ウィンク", "wink", 0.7),
            (2, "ウィンク右", "wink right", 0.),
            (3, "あ", "a", 0.8),
        ] {
            model.morphs.push(Morph {
                panel,
                name: name.into(),
                english_name: alias.into(),
                ..Default::default()
            });
            motion
                .faces
                .insert(name.into(), vec![FaceKey { frame: 0, value }]);
        }
        scene.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.choose(Target::Face(0, "まばたき".into()));
        d.draft.frame = d.frame;
        d.draft.faces.insert((0, "ウィンク右".into()), 0.);
        d.face_controls.used = true;
        let picker = d.morph_picker(2);
        assert_eq!(
            (picker.in_use, picker.matches.len(), picker.target()),
            (2, 2, Some(1))
        );
        assert_eq!(d.step_morph_picker(2, 1), 1);
        assert_eq!(d.step_morph_picker(2, 1), 1);
        assert_eq!(d.morph_picker(2).target(), Some(2));
        d.face_controls.query = "WINK".into();
        assert_eq!(d.step_morph_picker(2, -1), 0);
        assert_eq!(d.morph_picker(2).target(), Some(1));
        d.face_controls.query = "右".into();
        assert_eq!(d.morph_picker(2).target(), Some(2));
        d.face_controls.query = "口".into();
        assert_eq!(d.morph_picker(2).target(), None);
        assert_eq!(d.target, Target::Face(0, "まばたき".into()));
        assert_eq!(d.scene.actors[0].motion.faces["あ"][0].value, 0.8);
    }

    #[test]
    fn reset_drag_cancel_restores_unregistered_expression_and_auto_mode() -> anyhow::Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.seek(10);
        d.choose(Target::Face(0, "あ".into()));
        d.face_controls.manual = Some(false);
        d.stage_face(0.62);
        assert_eq!(d.preview_neutral()?, 1);
        let prior = d.prior_draft().unwrap();
        d.drag_face(0.34, true);
        d.drag_face(0.55, true);
        assert_eq!(d.property_values()[0], 0.55);
        assert_eq!(d.scene.actors[0].motion.faces["あ"].len(), 4);
        d.restore_draft(prior);
        assert!(d.reviewing_face_reset());
        assert_eq!(d.property_values()[0], 0.);
        d.revert_faces();
        assert_eq!(d.property_values()[0], 0.62);
        assert!(!d.manual_key());
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn automatic_face_drag_reuses_track_and_undoes_once() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.seek(10);
        d.choose(Target::Face(0, "あ".into()));
        let before = d.snapshot();
        let original = d.scene.actors[0].motion.faces["あ"].clone();
        d.drag_face(0.2, false);
        let base = d.scene.actors[0].motion.faces["あ"].as_ptr();
        d.drag_face(0.7, false);
        d.drag_face(0.9, false);
        let lane = &d.scene.actors[0].motion.faces["あ"];
        assert_eq!(lane.as_ptr(), base);
        assert_eq!(lane.len(), original.len() + 1);
        assert_eq!((lane[1].frame, lane[1].value), (10, 0.9));
        assert!(d.undo.is_empty());
        d.commit(before);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces["あ"], original);
        d.history(true);
        assert_eq!(d.property_values()[0], 0.9);
    }

    #[test]
    fn manual_face_return_to_sample_clears_only_that_draft() -> anyhow::Result<()> {
        use crate::motion::FaceKey;
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.scene.actors[0].motion.faces.insert("あ".into(), vec![
            FaceKey { frame: 0, value: 0.25 },
            FaceKey { frame: 20, value: 0.75 },
        ]);
        d.draft.manual = true;
        d.seek(10);
        d.choose(Target::Face(0, "まばたき".into()));
        d.modify_value(0, 0.87);
        d.choose(Target::Face(0, "あ".into()));
        d.modify_value(0, 0.11);
        assert_eq!(d.pending_faces(), 2);
        d.modify_value(0, 0.5);
        assert_eq!(d.pending_faces(), 1);
        assert_eq!(d.draft.faces[&(0, "まばたき".into())], 0.87);
        assert!(d.undo.is_empty());
        assert_eq!(d.record_faces(None, false)?, 1);
        assert_eq!(d.scene.actors[0].motion.faces["あ"].len(), 2);
        let mouth = morphs(&d).iter().position(|m| m.name == "あ").unwrap();
        d.record_faces(Some(mouth), false)?;
        assert_eq!(d.scene.actors[0].motion.faces["あ"][1].frame, 10);
        Ok(())
    }

    #[test]
    fn scene_record_targets_the_clicked_model_without_reusing_another_models_input() -> anyhow::Result<()> {
        let mut scene = crate::test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let mut d = Document::new(scene, None);
        d.draft.manual = true;
        d.seek(20);
        let index = morphs(&d).iter().position(|m| m.name == "あ").unwrap();
        let target = |a| Target::Face(a, "あ".into());
        d.choose(target(1));
        d.stage_face(0.35);
        d.choose(target(0));
        d.stage_face(0.9);
        assert!(d.record_morph(1, index, Some(0.9))?);
        assert_eq!(target(1).values_at(&d.scene, 20)[0], 0.35);
        assert!(!target(0).has_key(&d.scene, 20));
        assert_eq!(d.draft.faces[&(0, "あ".into())], 0.9);
        assert!(!d.record_morph(1, index, None)?);
        assert_eq!(d.undo.len(), 1);
        Ok(())
    }

    #[test]
    fn scene_face_return_restores_the_entire_pose() -> anyhow::Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let center = Target::Bone(0, "センター".into());
        let chest = Target::Bone(0, "上半身".into());
        d.choose_scene_row(chest.clone());
        d.timeline.selected_rows.extend([center.clone(), chest.clone()]);
        let rows = d.timeline.selected_rows.clone();
        for name in ["あ", "まばたき"] {
            d.choose_scene_row(Target::Face(0, name.into()));
            assert_eq!(d.timeline.selected_rows, rows);
            assert_eq!(d.previous_bones(), Some(&rows));
        }
        d.draft.manual = true;
        d.modify_value(0, 0.42);
        assert!(!d.can_return_to_bones());
        assert!(d.back_to_bones().is_err());
        assert_eq!(d.previous_bones(), Some(&rows));
        assert_eq!(d.record_faces(None, false)?, 1);
        assert!(d.can_return_to_bones());
        d.history(false);
        d.history(true);
        assert!(d.can_return_to_bones());
        assert_eq!(d.back_to_bones()?, 2);
        assert!(!d.can_return_to_bones());
        assert_eq!(d.target, chest);
        assert_eq!(d.timeline.selected_rows, rows);
        d.choose_scene_row(center);
        assert!(d.timeline.selected_rows.is_empty());
        Ok(())
    }
}
