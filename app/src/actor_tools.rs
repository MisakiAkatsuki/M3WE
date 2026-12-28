//! Tab-local visibility, keyed display / IK, and scene membership.
//! None of these commands modify a source asset on disk.
use super::*;
use crate::edit::Document;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct BoneTree {
    pub main: Vec<usize>,
    pub fingers: [Vec<usize>; 2],
    pub hands: Vec<usize>,
    pub depth: Vec<u8>,
}

impl BoneTree {
    fn build(bones: &[crate::model::Bone]) -> Self {
        let mut tree = Self {
            depth: vec![0; bones.len()],
            ..Default::default()
        };
        let mut groups: [Vec<usize>; 4] = Default::default();
        for (i, bone) in bones.iter().enumerate() {
            let mut parent = bone.parent;
            let mut hand: Option<usize> = None;
            // The display indent stops at four, but a wrist up to six
            // ancestors away still places this joint under its hand.
            for level in 1..=6 {
                let Some(p) = parent.and_then(|j| bones.get(j)) else {
                    break;
                };
                tree.depth[i] = level.min(4);
                if hand.is_none() {
                    hand = match p.name.as_str() {
                        "左手首" => Some(0),
                        "右手首" => Some(1),
                        _ => None,
                    };
                }
                parent = p.parent;
            }
            if let Some(side) = hand {
                if tree.fingers[side].is_empty() {
                    tree.hands.push(side);
                }
                tree.fingers[side].push(i);
                continue;
            }
            let name = &bone.name;
            let group = if name.contains('足') || name.contains("ひざ") {
                3
            } else if name.starts_with('左') {
                2
            } else if name.starts_with('右') {
                1
            } else {
                0
            };
            groups[group].push(i);
        }
        tree.main = groups.into_iter().flatten().collect();
        tree
    }
}

struct Hands {
    tree: Arc<BoneTree>,
    open: [bool; 2],
}

fn shifted(id: usize, removed: usize) -> Option<usize> {
    if id == removed {
        None
    } else {
        Some(id - usize::from(id > removed))
    }
}
fn detach_actor(scene: &mut crate::motion::Scene, removed: usize) -> crate::motion::Actor {
    let fix =
        |t: Option<(usize, usize)>| t.and_then(|(i, b)| shifted(i, removed).map(|id| (id, b)));
    let actor = scene.actors.remove(removed);
    crate::gaze::detach(&mut scene.rig.gaze, removed);
    scene.rig.targets.retain(|_, c| c.focus.detach(removed));
    crate::camera_rig::detach(scene, removed);
    for k in scene.camera.iter_mut().chain(scene.rig.cameras.iter_mut().flatten()) {
        let before = k.parent;
        k.parent = fix(before);
        if before.is_some() && k.parent.is_none() {
            k.mount = Default::default()
        }
    }
    for actor in &mut scene.actors {
        for key in &mut actor.accessory {
            key.parent = fix(key.parent)
        }
        for k in &mut actor.motion.switches {
            if let Some(links) = &mut k.parents {
                links.retain(|_, link| {
                    if link.parent.is_some_and(|(parent, _)| parent == removed) {
                        return false;
                    }
                    link.parent = fix(link.parent);
                    true
                });
            }
        }
    }
    for order in [&mut scene.draw_order, &mut scene.calculation_order] {
        order.retain_mut(|entry| {
            if let Some(next) = shifted(*entry, removed) {
                *entry = next;
                true
            } else {
                false
            }
        });
    }
    actor
}

impl Document {
    /// The work-view filter follows selection. It never edits the eye icons.
    pub(crate) fn isolated_actor(&self) -> Option<usize> {
        (self.isolate_selected && self.actor < self.scene.actors.len()).then_some(self.actor)
    }
    pub(crate) fn hidden_in_work_view(&self, index: usize) -> bool {
        self.hidden.contains(&index) || self.isolated_actor().is_some_and(|i| i != index)
    }
    /// Count the union of the eye filter and solo visibility. A model hidden
    /// by both must only be counted once. Animation visibility is independent.
    pub(crate) fn hidden_in_work_view_count(&self) -> usize {
        match self.isolated_actor() {
            Some(i) => self.scene.actors.len() - usize::from(!self.hidden.contains(&i)),
            None => self.hidden.len(),
        }
    }
    pub(crate) fn in_work_view(&self, playing: bool) -> bool {
        !self.using_output(playing) || self.editing_with_camera(playing)
    }
    pub(crate) fn toggle_selected_only(&mut self) -> Result<()> {
        if !self.isolate_selected {
            let visible = self.scene.actors.get(self.actor).is_some_and(|actor| {
                if actor.motion.hidden_all || self.hidden.contains(&self.actor) {
                    return false;
                }
                if !actor.accessory.is_empty() {
                    return scene::between(&actor.accessory, self.frame as f32, |k| k.frame)
                        .is_some_and(|(key, _, _)| {
                            !self.pending_accessory(self.actor).unwrap_or(key).hidden
                        });
                }
                let n = actor
                    .motion
                    .switches
                    .partition_point(|k| k.frame <= self.frame);
                actor.motion.switches[..n]
                    .iter()
                    .rev()
                    .find(|k| !k.parent_only)
                    .is_none_or(|k| k.visible)
            });
            ensure!(visible, "表示中のモデルを選択してください");
        }
        self.isolate_selected ^= true;
        Ok(())
    }
    /// Apply only to the temporary pose used by the work camera. The output
    /// camera and matte previews keep authored visibility and alpha untouched.
    pub(crate) fn filter_work_poses(&self, poses: &mut [scene::Pose], work: bool) {
        if !work {
            return;
        }
        if let Some(p) = self.faded_actor().and_then(|i| poses.get_mut(i)) {
            p.opacity *= self.preview_opacity;
        }
        if self.isolate_selected || !self.hidden.is_empty() {
            for (index, pose) in poses.iter_mut().enumerate() {
                if self.hidden_in_work_view(index) {
                    pose.opacity = 0.;
                }
            }
        }
    }
    /// Shift-clicking an eye changes individual eye states in one operation.
    pub(crate) fn isolate_actor(&mut self, index: usize) {
        if index >= self.scene.actors.len() {
            return;
        }
        self.isolate_selected = false;
        let solo =
            self.hidden.len() + 1 == self.scene.actors.len() && !self.hidden.contains(&index);
        self.hidden.clear();
        if !solo {
            self.hidden
                .extend((0..self.scene.actors.len()).filter(|&i| i != index))
        }
    }
    pub(crate) fn matching_actor_target(&self, index: usize) -> Option<Target> {
        let a = self.scene.actors.get(index)?;
        if !a.accessory.is_empty() {
            return Some(Target::Accessory(index));
        }
        let m = &a.model;
        match &self.target {
            Target::Bone(_, name) if m.bones.iter().any(|b| b.name == *name) => {
                Some(Target::Bone(index, name.clone()))
            }
            Target::Face(_, name) if m.morphs.iter().any(|f| f.name == *name) => {
                Some(Target::Face(index, name.clone()))
            }
            _ => m.root_bone()
                .map(|b| Target::Bone(index, b.name.clone()))
                .or_else(|| {
                    m.morphs
                        .first()
                        .map(|f| Target::Face(index, f.name.clone()))
                }),
        }
    }
    pub(crate) fn choose_work_actor(&mut self, i: usize, previous: Option<scene::Camera>) -> Result<()> {
        let target = self
            .matching_actor_target(i)
            .context("このモデルには操作対象のボーンと表情がありません")?;
        // Only explicit actor selection leaves the output view. Camera axes
        // and parent picking can still choose a target without changing it.
        if self.orbit.is_none() {
            self.restore_work_camera(previous);
        }
        self.folded.remove(&i);
        self.leave_display_group();
        self.query.clear();
        self.timeline.selected_rows.clear();
        self.timeline.group.clear();
        self.actor_tools.remove = None;
        self.choose(target);
        Ok(())
    }
}
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Copy, PartialEq, Eq)]
pub enum Action {
    Detach,
    ConfirmDetach,
    CancelDetach,
    Assignment(usize),
    Transparency(bool),
    AllFrames,
    Visible,
    Shadow,
    Register,
    Remove,
    Jump(i32),
    IkList,
    Ik(usize, bool),
    SelectIk(usize),
}
#[derive(Default)]
pub struct State {
    hands: std::cell::RefCell<BTreeMap<usize, Hands>>,
    remove: Option<(usize, u64)>,
    pub(crate) preview_for: Option<usize>,
    pub(crate) isolated_for: Option<usize>,
    unbound: std::cell::RefCell<(u64, BTreeMap<usize, usize>)>,
    ik: bool,
    changes: BTreeMap<u64, (usize, bool)>,
}
impl State {
    pub(crate) fn invalidate_fingers(&mut self, actor: usize) {
        self.hands.get_mut().remove(&actor);
    }
}

impl Document {
    pub(crate) fn bone_tree(&self, actor: usize) -> Arc<BoneTree> {
        let Some(owner) = self.scene.actors.get(actor) else {
            return Arc::default();
        };
        let mut cache = self.actor_tools.hands.borrow_mut();
        let build = || Hands {
            tree: Arc::new(BoneTree::build(&owner.model.bones)),
            open: [false; 2],
        };
        let state = cache.entry(actor).or_insert_with(&build);
        if state.tree.depth.len() != owner.model.bones.len() {
            *state = build();
        }
        Arc::clone(&state.tree)
    }
    pub(crate) fn finger_open(&self, actor: usize, side: usize) -> bool {
        self.actor_tools
            .hands
            .borrow()
            .get(&actor)
            .and_then(|h| h.open.get(side))
            .copied()
            .unwrap_or(false)
    }
    pub(crate) fn toggle_fingers(&mut self, actor: usize, side: usize) {
        let tree = self.bone_tree(actor);
        if tree.fingers.get(side).is_some_and(|rows| !rows.is_empty())
            && let Some(state) = self.actor_tools.hands.get_mut().get_mut(&actor)
        {
            state.open[side] ^= true;
        }
    }
    pub(crate) fn reveal_finger(&mut self, target: &crate::track::Target) {
        let Target::Bone(actor, name) = target else {
            return;
        };
        let Some(owner) = self.scene.actors.get(*actor) else {
            return;
        };
        let tree = self.bone_tree(*actor);
        if let Some(side) = tree.fingers.iter().position(|rows| {
            rows.iter().any(|&i| owner.model.bones[i].name == *name)
        }) && let Some(state) = self.actor_tools.hands.get_mut().get_mut(actor)
        {
            state.open[side] = true;
        }
    }
    pub(super) fn unassigned_tracks(&self, index: usize) -> usize {
        let Some(a) = self.scene.actors.get(index) else {
            return 0;
        };
        if !a.accessory.is_empty() {
            return 0;
        }
        // Searching sparse IK and motion names can be expensive on long
        // scenes. Refresh only accessed rows after an actual document edit.
        let mut table = self.actor_tools.unbound.borrow_mut();
        if table.0 != self.version {
            table.0 = self.version;
            table.1.clear();
        }
        *table
            .1
            .entry(index)
            .or_insert_with(|| super::assign::pending_count(a))
    }
    pub(crate) fn faded_actor(&self) -> Option<usize> {
        (self.preview_opacity < 1. && !matches!(self.target, Target::Camera | Target::Light | Target::Wind))
            .then_some(self.actor)
    }
    fn preview_needs_work_camera(&self, playing: bool) -> bool {
        self.actor < self.scene.actors.len()
            && (!self.in_work_view(playing) || matches!(self.target, Target::Camera | Target::Light | Target::Wind))
    }
    // The list's eye icon changes the viewport, not the active track.
    // Keep the camera selection until an explicit model/edit command.
    pub(crate) fn set_work_visibility(&mut self, previous: Option<scene::Camera>, index: Option<usize>, only: bool) {
        if index.is_some_and(|i| i >= self.scene.actors.len()) {
            return;
        }
        self.restore_work_camera(previous);
        self.isolate_selected = false;
        match index {
            None => self.hidden.clear(),
            Some(i) if only => self.isolate_actor(i),
            Some(i) => {
                if !self.hidden.remove(&i) {
                    self.hidden.insert(i);
                }
            }
        }
    }
    pub(crate) fn toggle_preview_transparency(&mut self, full: bool) -> f32 {
        let target = if full { 0. } else { 0.45 };
        self.preview_opacity = if self.preview_opacity == target {
            1.
        } else {
            target
        };
        self.preview_opacity
    }
    pub(crate) fn toggle_visibility(&mut self) -> Result<()> {
        let index = self.actor;
        let a = self
            .scene
            .actors
            .get(index)
            .context("モデルを選択してください")?;
        let next = !a.motion.hidden_all;
        let before = self.snapshot();
        self.scene.actors[index].motion.hidden_all = next;
        self.commit(before);
        let changes = &mut self.actor_tools.changes;
        changes.insert(self.changed, (index, next));
        while changes.len() > crate::edit::HISTORY_LIMIT {
            changes.pop_first();
        }
        Ok(())
    }
    pub(crate) fn visibility_history(&mut self, id: u64, redo: bool) {
        if let Some(&(i, after)) = self.actor_tools.changes.get(&id)
            && let Some(a) = self.scene.actors.get_mut(i)
        {
            a.motion.hidden_all = if redo { after } else { !after };
        }
    }
    // The accessory inspector's Scale and Opacity fields in FrameWeave
    // explicitly record a key on Enter, including this prop's pending pose.
    // The six transform fields still use the model's manual/automatic mode.
    pub(crate) fn enter_property(&mut self, axis: usize, input: f32) -> Result<()> {
        ensure!(input.is_finite() && axis < self.target.labels().len(), "数値を確認してください");
        let value = self.target.property_input(axis, input);
        if let Target::Accessory(i) = self.target && matches!(axis, 6 | 7) {
            let mut key = self.accessory_sample(i);
            if axis == 6 {
                key.scale = value;
            } else {
                key.opacity = value;
            }
            self.record_accessory(i, key)?;
        } else {
            self.modify_value(axis, value);
        }
        Ok(())
    }
    fn record_accessory(&mut self, i: usize, key: crate::motion::AccessoryKey) -> Result<()> {
        self.validate_accessory_draft(i, &key)?;
        let before = self.snapshot();
        crate::track::put_accessory_frame(&mut self.scene.actors[i].accessory, key);
        self.draft.accessories.remove(&i);
        self.select_pose_keys([self.target.clone()].into());
        self.commit(before);
        Ok(())
    }
    // Display and shadow are explicit "from here" commands. Finish the
    // manual preview in the same undo step as the switch, even with Auto off.
    pub(crate) fn accessory_command(&mut self, action: Action) -> Result<()> {
        if self.draft.manual && matches!(action, Action::Visible | Action::Shadow) {
            let prior = self.prior_draft();
            self.accessory_key(action)?;
            if let Err(error) = self.accessory_key(Action::Register) {
                if let Some(prior) = prior {
                    self.restore_draft(prior);
                }
                return Err(error);
            }
            return Ok(());
        }
        self.accessory_key(action)
    }
    fn accessory_key(&mut self, action: Action) -> Result<()> {
        let Target::Accessory(i) = self.target else {
            anyhow::bail!("アクセサリを選択してください")
        };
        let f = self.frame;
        if action == Action::Remove {
            ensure!(
                self.pending_accessory(i).is_none(),
                "アクセサリの変更を登録または破棄してからキーを削除してください"
            );
            ensure!(
                !self.mmd_keys || f != 0,
                "MMD 操作では 0 F のキーは上書きのみです"
            );
            let lane = &self.scene.actors[i].accessory;
            let index = lane.binary_search_by_key(&f, |k| k.frame)
                .map_err(|_| anyhow::anyhow!("現在位置にアクセサリのキーがありません"))?;
            ensure!(lane.len() > 1, "アクセサリにはキーが 1 つ必要です");
            let before = self.snapshot();
            self.scene.actors[i].accessory.remove(index);
            self.sel.clear();
            self.timeline.group.remove(&self.target);
            self.commit(before);
        } else {
            let mut key = self.accessory_sample(i);
            match action {
                Action::Visible => key.hidden ^= true,
                Action::Shadow => key.shadow ^= true,
                _ => {}
            }
            if self.draft.manual && matches!(action, Action::Visible | Action::Shadow) {
                self.stage_accessory_key(i, key);
                return Ok(());
            }
            self.record_accessory(i, key)?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::{Action, Document, Target, scene};
    use crate::{
        model::{Bone, Model},
        motion::{AccessoryKey, Actor, Motion},
    };
    use anyhow::Result;
    #[test]
    fn bone_tree_keeps_hand_order_depth_and_cached_actor_identity() -> Result<()> {
        use std::sync::Arc;
        let mut scene = scene::blank();
        let mut model = Model::default();
        for (name, parent) in [
            ("センター", None),
            ("右手首", Some(0)),
            ("左足", Some(0)),
            ("右親指", Some(1)),
            ("左手首", Some(0)),
            ("補助", Some(4)),
            ("右腕", Some(0)),
            ("上半身", Some(0)),
            ("2", Some(3)),
            ("3", Some(8)),
            ("4", Some(9)),
            ("5", Some(10)),
            ("6", Some(11)),
            ("7", Some(12)),
            ("右ひざ", Some(0)),
        ] {
            model.bones.push(Bone {
                name: name.into(),
                parent,
                ..Default::default()
            });
        }
        model.hierarchy = (0..model.bones.len()).collect();
        scene.actors = vec![Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        }; 2];
        let other = Document::new(scene.clone(), None);
        let mut d = Document::new(scene, None);
        let tree = d.bone_tree(1);
        assert_eq!(tree.main, [0, 7, 13, 1, 6, 4, 2, 14]);
        assert_eq!(tree.hands, [1, 0]);
        assert_eq!(tree.fingers[0], [5]);
        assert_eq!(tree.fingers[1], [3, 8, 9, 10, 11, 12]);
        assert_eq!(tree.depth, [0, 1, 1, 2, 1, 2, 1, 1, 3, 4, 4, 4, 4, 4, 1]);
        d.toggle_fingers(0, 1);
        d.reveal_finger(&Target::Bone(1, "補助".into()));
        assert!(d.finger_open(1, 0) && !d.finger_open(1, 1));
        assert!(!other.finger_open(1, 0));
        d.choose(Target::Bone(0, "センター".into()));
        d.detach_current()?;
        assert!(Arc::ptr_eq(&tree, &d.bone_tree(0)));
        assert!(d.finger_open(0, 0) && !d.finger_open(0, 1));
        d.actor_tools.invalidate_fingers(0);
        assert!(!Arc::ptr_eq(&tree, &d.bone_tree(0)));
        assert!(!d.finger_open(0, 0));
        Ok(())
    }

    #[test]
    fn work_visibility_keeps_the_camera_row_and_selected_keys() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.choose(Target::Camera);
        d.orbit = None;
        d.follow.explicit_output = true;
        d.sel = [0, 30].into_iter().collect();
        let before = (d.frame, d.sel.clone(), d.version, d.undo.len());
        let output = scene::pose(&d.scene, 0.);
        let mut work = scene::pose(&d.scene, 0.);
        d.set_work_visibility(None, Some(0), false);
        assert!(d.hidden_in_work_view(0) && d.in_work_view(false));
        assert!(d.preview_needs_work_camera(false));
        d.filter_work_poses(&mut work, true);
        assert_eq!(work[0].opacity, 0.);
        let mut capture = scene::pose(&d.scene, 0.);
        d.filter_work_poses(&mut capture, false);
        assert_eq!(capture[0].opacity, output[0].opacity);
        d.set_work_visibility(None, None, false);
        assert!(!d.hidden_in_work_view(0));
        assert!(d.target == Target::Camera);
        assert_eq!((d.frame, d.sel.clone(), d.version, d.undo.len()), before);
    }

    #[test]
    fn transparency_restores_work_view_without_changing_output() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let previous = scene::Camera {
            target: glam::Vec3::new(4., 9., -3.),
            ..Default::default()
        };
        d.choose_work_actor(0, Some(previous))?;
        let focus = d.target.clone();
        let camera = d.scene.camera.clone();
        let opacity = |d: &Document, work| {
            let mut poses = scene::pose(&d.scene, 0.);
            d.filter_work_poses(&mut poses, work);
            poses[0].opacity
        };
        let authored = opacity(&d, false);
        assert!(authored > 0.);
        for (full, expected) in [(false, 0.45), (true, 0.), (true, 1.)] {
            d.orbit = None;
            d.follow.explicit_output = true;
            d.choose(Target::Camera);
            assert!(d.preview_needs_work_camera(false));
            assert_eq!(opacity(&d, d.in_work_view(false)), authored);
            // Editor::work_camera restores the prior orbit and model selection.
            d.restore_work_camera(Some(previous));
            d.choose(focus.clone());
            assert!(!d.preview_needs_work_camera(false));
            assert!(!d.follow.explicit_output);
            assert_eq!(d.orbit.unwrap().target, previous.target);
            assert_eq!(d.toggle_preview_transparency(full), expected);
            assert_eq!(opacity(&d, d.in_work_view(false)), authored * expected);
            assert_eq!(opacity(&d, false), authored);
        }
        assert_eq!(d.scene.camera, camera);
        assert_eq!(scene::pose(&d.scene, 0.)[0].opacity, authored);
        assert!(d.undo.is_empty() && !d.dirty());
        Ok(())
    }
    #[test]
    fn actor_picker_restores_work_view_without_changing_camera_or_follow() -> Result<()> {
        let mut scene = crate::test_scene::scene();
        let prop = scene.actors.len();
        scene.actors.push(Actor {
            model: Model::default(),
            motion: Motion::default(),
            accessory: vec![AccessoryKey::default()],
        });
        let mut d = Document::new(scene, None);
        let keys = d.scene.camera.clone();
        let previous = scene::Camera {
            target: glam::Vec3::new(4., 9., -3.),
            perspective: false,
            ..Default::default()
        };
        d.choose(Target::Camera);
        d.orbit = None;
        d.follow.explicit_output = true;
        assert!(d.choose_work_actor(prop + 1, Some(previous)).is_err());
        assert!(d.camera_editable());
        d.choose_work_actor(0, Some(previous))?;
        assert!(matches!(d.target, Target::Bone(0, _)));
        assert!(!d.using_output(false) && !d.follow.explicit_output);
        assert_eq!(d.orbit.unwrap().target, previous.target);
        assert!(!d.orbit.unwrap().perspective);

        d.orbit = None;
        d.follow.explicit_output = true;
        d.choose(Target::Accessory(prop));
        assert!(d.camera_editable());
        d.choose_work_actor(prop, None)?;
        assert_eq!(d.target, Target::Accessory(prop));
        assert!(!d.using_output(false));
        d.follow.edit = true;
        d.choose_work_actor(0, Some(previous))?;
        assert!(d.editing_with_camera(false));
        assert_eq!(d.scene.camera, keys);
        assert!(d.undo.is_empty());
        Ok(())
    }
    #[test]
    fn detach_remaps_live_references_and_preserves_sibling_tab() -> Result<()> {
        use crate::model::Body;
        use crate::motion::{CameraKey, ParentLink, SwitchKey};
        use glam::Vec3;
        let mut scene = scene::blank();
        scene.end = 2;
        for name in ["A", "B"] {
            let pos = Vec3::Y * 10.;
            scene.actors.push(Actor {
                model: Model {
                    name: name.into(),
                    bones: vec![Bone {
                        name: "センター".into(),
                        pos,
                        ..Default::default()
                    }],
                    hierarchy: vec![0],
                    bodies: vec![Body {
                        bone: Some(0),
                        mode: 1,
                        mass: 1.,
                        position: pos,
                        size: Vec3::splat(0.1),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                motion: Motion::default(),
                accessory: vec![],
            })
        }
        scene.actors[1].motion.switches.push(SwitchKey {
            frame: 1,
            visible: true,
            parents: Some(
                [(
                    -1,
                    ParentLink {
                        parent: Some((0, 0)),
                        ..Default::default()
                    },
                )]
                .into(),
            ),
            ..Default::default()
        });
        scene.actors.push(Actor {
            model: Model::default(),
            motion: Motion::default(),
            accessory: [(0, 0.4), (1, 0.7)]
                .map(|(i, opacity)| AccessoryKey {
                    frame: i as u32,
                    parent: Some((i, 0)),
                    scale: 1.,
                    opacity,
                    ..Default::default()
                })
                .into(),
        });
        scene.camera = [0, 1]
            .map(|i| CameraKey {
                frame: i as u32,
                parent: Some((i, 0)),
                ..Default::default()
            })
            .into();
        scene.draw_order = vec![2, 0, 1];
        scene.calculation_order = vec![1, 0];
        let other = Document::new(scene.clone(), None);
        let mut d = Document::new(scene, None);
        d.choose(Target::Bone(0, "センター".into()));
        d.credits.insert(1, "user".into());
        d.hidden.insert(2);
        d.output
            .mattes
            .push((1, crate::export::MatteMode::Isolated));
        d.cache.freeze(&d.scene, 0, 1, 0, &d.physics)?;
        d.detach_current()?;
        d.cache.validate(&d.scene)?;
        assert!(d.cache.pinned_at(0, 0, 0));
        assert_eq!(d.scene.actors[0].model.name, "B");
        assert!(
            d.scene.actors[0].motion.switches[0]
                .parents
                .as_ref()
                .unwrap()
                .is_empty()
        );
        assert_eq!(d.scene.actors[1].accessory[0].parent, None);
        assert_eq!(d.scene.actors[1].accessory[0].opacity, 0.4);
        assert_eq!(d.scene.actors[1].accessory[1].parent, Some((0, 0)));
        assert_eq!(d.scene.camera[0].parent, None);
        assert_eq!(d.scene.camera[1].parent, Some((0, 0)));
        assert_eq!(d.scene.draw_order, vec![1, 0]);
        assert_eq!(d.scene.calculation_order, vec![0]);
        assert_eq!(d.credits[&0], "user");
        assert!(d.hidden.contains(&1));
        assert_eq!(d.output.mattes[0].0, 0);
        assert_eq!(other.scene.actors.len(), 3);
        assert_eq!(other.scene.camera[1].parent, Some((1, 0)));
        assert_eq!(other.scene.actors[2].accessory[0].parent, Some((0, 0)));
        Ok(())
    }
    #[test]
    fn range_scope_survives_detach_without_leaking_to_reused_slots() -> Result<()> {
        use crate::sheet::curves::Scope;
        let mut scene = crate::test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let mut d = Document::new(scene, None);
        d.timeline.range_scopes.insert(None, Scope::Scene);
        d.timeline.range_scopes.insert(Some(0), Scope::Bones);
        d.timeline.range_scopes.insert(Some(1), Scope::Faces);
        d.choose(Target::Bone(0, "右腕".into()));
        d.detach_current()?;
        d.scene.actors.push(d.scene.actors[0].clone());
        assert!(d.timeline.range_scopes.get(&None) == Some(&Scope::Scene));
        assert!(d.timeline.range_scopes.get(&Some(0)) == Some(&Scope::Faces));
        assert!(!d.timeline.range_scopes.contains_key(&Some(1)));
        Ok(())
    }

    #[test]
    fn detach_preserves_only_comparisons_with_a_live_source() -> Result<()> {
        let mut scene = crate::test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let mut doc = Document::new(scene, None);
        // An identical model occupying the old slot must not inherit a
        // comparison that belonged to the removed instance.
        let select = |i| Target::Bone(i, "右腕".into());
        doc.choose(select(1));
        doc.timeline.reference = Some(crate::sheet::Reference {
            holds: Default::default(),
            source: doc.target.clone(),
            axis: 5,
            keys: doc.keys(),
        });
        doc.timeline.hide_reference = true;
        doc.choose(select(0));
        doc.detach_current()?;
        let saved = doc.timeline.reference.as_ref().unwrap();
        assert_eq!(saved.source, select(0));
        assert_eq!(saved.axis, 5);
        assert!(doc.timeline.hide_reference);
        doc.scene.actors.push(doc.scene.actors[0].clone());
        doc.choose(select(0));
        doc.detach_current()?;
        assert!(doc.timeline.reference.is_none());
        assert!(!doc.timeline.hide_reference);
        doc.choose(Target::Light);
        doc.timeline.reference = Some(crate::sheet::Reference {
            holds: Default::default(),
            source: Target::Light,
            axis: 0,
            keys: doc.keys(),
        });
        doc.choose(select(0));
        doc.detach_current()?;
        assert_eq!(doc.timeline.reference.unwrap().source, Target::Light);
        Ok(())
    }
    #[test]
    fn detach_keeps_each_identical_models_pose_shelf_and_restore_slot() -> Result<()> {
        use crate::clips::{Action::Shelf, pose_shelf::Command::*};
        let mut scene = scene::blank();
        let actor = Actor {
            model: Model {
                path: "same.pmx".into(),
                bones: vec![Bone {
                    name: "腕".into(),
                    ..Default::default()
                }],
                hierarchy: vec![0],
                ..Default::default()
            },
            motion: Motion::default(),
            accessory: vec![],
        };
        scene.actors = vec![actor.clone(); 3];
        let mut d = Document::new(scene, None);
        d.clip_action_inner(Shelf(Toggle))?;
        for (i, name) in ["A", "B", "C"].into_iter().enumerate() {
            d.choose(Target::Bone(i, "腕".into()));
            d.clip_state.shelf.name = name.into();
            d.clip_action_inner(Shelf(Store))?;
        }
        d.clip_state.shelf.name = "C2".into();
        d.clip_action_inner(Shelf(Store))?;
        d.clip_action_inner(Shelf(Remove))?;
        d.scene.draw_order = vec![2, 0, 1];
        d.scene.calculation_order = vec![1, 2, 0];
        d.choose(Target::Bone(1, "腕".into()));
        d.clip_action_inner(Shelf(Weight(500)))?;
        d.detach_current()?;
        assert_eq!(d.shelf_weight(), 0);
        assert!(!d.clip_state.shelf.open);
        d.choose(Target::Bone(1, "腕".into()));
        d.clip_action_inner(Shelf(Toggle))?;
        assert_eq!(d.shelf_slots().unwrap().items[0].name, "C");
        d.clip_action_inner(Shelf(Restore))?;
        let slots = d.shelf_slots().unwrap();
        assert_eq!(slots.items[slots.selected].name, "C2");
        d.choose(Target::Bone(0, "腕".into()));
        assert_eq!(d.shelf_slots().unwrap().items[0].name, "A");
        d.scene.actors.push(actor);
        d.choose(Target::Bone(2, "腕".into()));
        assert!(d.shelf_slots().is_none());
        Ok(())
    }
    #[test]
    fn isolate_selection_preserves_manual_hiding_and_output() -> Result<()> {
        let mut scene = scene::blank();
        for _ in 0..3 {
            let mut model = Model::default();
            model.bones.push(Bone {
                name: "センター".into(),
                ..Default::default()
            });
            model.hierarchy = vec![0];
            scene.actors.push(Actor {
                model,
                motion: Motion::default(),
                accessory: vec![],
            });
        }
        let mut d = Document::new(scene, None);
        d.orbit = Some(Default::default());
        d.choose(Target::Bone(0, "センター".into()));
        d.hidden.insert(2);
        assert_eq!(d.hidden_in_work_view_count(), 1);
        d.toggle_selected_only()?;
        assert_eq!(d.hidden_in_work_view_count(), 2);
        let preview = |d: &Document| {
            let mut poses = scene::pose(&d.scene, 0.);
            d.filter_work_poses(&mut poses, d.in_work_view(false));
            poses.iter().map(|p| p.opacity).collect::<Vec<_>>()
        };
        assert_eq!(preview(&d), [1., 0., 0.]);
        d.choose(Target::Bone(1, "センター".into()));
        assert_eq!(preview(&d), [0., 1., 0.]);
        d.orbit = None;
        assert_eq!(preview(&d), [1., 1., 1.]);
        d.orbit = Some(Default::default());
        assert_eq!(preview(&d), [0., 1., 0.]);
        d.toggle_selected_only()?;
        assert_eq!(preview(&d), [1., 1., 0.]);
        assert_eq!(d.hidden.len(), 1);
        d.set_work_visibility(None, None, false);
        assert_eq!(d.hidden_in_work_view_count(), 0);
        assert_eq!(preview(&d), [1., 1., 1.]);
        assert!(d.undo.is_empty());
        Ok(())
    }
    #[test]
    fn accessory_number_commits_only_the_current_prop_and_splits_the_curve() -> Result<()> {
        let mut scene = crate::test_scene::scene();
        let first = scene.actors.len();
        let keys = [0, 20].map(|frame| AccessoryKey {
            frame,
            pos: glam::Vec3::X * frame as f32,
            scale: 1.,
            opacity: 0.6,
            parent: Some((0, 0)),
            shadow: true,
            curves: [[48, 4, 90, 98]; 4],
            ..Default::default()
        });
        for _ in 0..2 {
            scene.actors.push(Actor {
                model: Model::default(), motion: Motion::default(), accessory: keys.to_vec(),
            });
        }
        let mut d = Document::new(scene, None);
        d.draft.manual = true;
        d.seek(10);
        d.choose(Target::Accessory(first + 1));
        d.enter_property(2, 32.)?;
        d.choose(Target::Accessory(first));
        d.enter_property(1, -3.)?;
        d.enter_property(4, 450.)?;
        assert!(d.undo.is_empty());
        assert!(d.enter_property(7, f32::NAN).is_err());
        assert_eq!(d.draft_count(), 2);
        d.enter_property(7, 37.5)?;
        let lane = &d.scene.actors[first].accessory;
        assert_eq!(lane.len(), 3);
        assert_eq!(lane[1].frame, 10);
        assert_eq!((lane[1].opacity, lane[1].pos.y), (0.375, -3.));
        assert!((lane[1].rotation.y.to_degrees() - 450.).abs() < 0.001);
        assert_eq!(lane[1].parent, Some((0, 0)));
        assert!(lane[1].shadow);
        let (left, right) = crate::track::split_bezier(keys[1].curves[0], 0.5);
        assert_eq!((lane[1].curves[0], lane[2].curves[0]), (left, right));
        assert_eq!(d.sel, [10].into());
        assert_eq!(d.undo.len(), 1);
        assert!(d.pending_accessory(first).is_none());
        assert_eq!(d.pending_accessory(first + 1).unwrap().pos.z, 32.);
        assert_eq!(d.scene.actors[first + 1].accessory, keys);
        d.enter_property(6, 0.1234)?;
        assert_eq!(d.scene.actors[first].accessory[1].scale, 0.1234);
        d.history(false);
        assert_eq!(d.scene.actors[first].accessory[1].opacity, 0.375);
        assert_eq!(d.scene.actors[first].accessory[1].scale, 1.);
        d.history(false);
        assert_eq!(d.scene.actors[first].accessory, keys);
        d.choose(Target::Accessory(first));
        d.modify_value(0, 3.);
        d.accessory_command(Action::Visible)?;
        assert!(d.pending_accessory(first).is_none());
        assert_eq!(d.undo.len(), 1);
        assert!(d.scene.actors[first].accessory[1].hidden);
        assert_eq!(d.scene.actors[first].accessory[1].pos.x, 3.);
        d.accessory_command(Action::Shadow)?;
        assert!(!d.scene.actors[first].accessory[1].shadow);
        d.history(false);
        assert!(d.scene.actors[first].accessory[1].hidden);
        assert!(d.scene.actors[first].accessory[1].shadow);
        d.history(false);
        assert_eq!(d.scene.actors[first].accessory, keys);
        Ok(())
    }

    #[test]
    fn actor_visibility_selection_and_accessory_shadow_keep_opacity() -> Result<()> {
        let mut scene = scene::blank();
        for _ in 0..2 {
            let mut m = Model::default();
            m.bones.extend(["センター", "右手首"].map(|name| Bone {
                name: name.into(),
                ..Default::default()
            }));
            m.hierarchy = vec![0, 1];
            scene.actors.push(Actor {
                model: m,
                motion: Motion::default(),
                accessory: vec![],
            });
        }
        let accessory = [(0, 0.), (10, 1.)].map(|(frame, opacity)| AccessoryKey {
            frame,
            scale: 1.,
            opacity,
            ..Default::default()
        });
        scene.actors.push(Actor {
            model: Model::default(),
            motion: Motion::default(),
            accessory: accessory.into(),
        });
        let mut d = Document::new(scene, None);
        d.choose(Target::Bone(0, "右手首".into()));
        assert_eq!(
            d.matching_actor_target(1),
            Some(Target::Bone(1, "右手首".into()))
        );
        d.isolate_actor(1);
        assert!(d.hidden.contains(&0) && !d.hidden.contains(&1) && d.hidden.contains(&2));
        assert_eq!(scene::pose(&d.scene, 5.)[0].opacity, 1.);
        d.isolate_actor(1);
        assert!(d.hidden.is_empty());
        d.toggle_visibility()?;
        assert_eq!(scene::pose(&d.scene, 5.)[0].opacity, 0.);
        d.history(false);
        assert_eq!(scene::pose(&d.scene, 5.)[0].opacity, 1.);
        d.choose(Target::Accessory(2));
        d.frame = 5;
        assert_eq!(scene::pose(&d.scene, 5.)[2].opacity, 0.5);
        d.accessory_key(Action::Visible)?;
        assert_eq!(scene::pose(&d.scene, 7.)[2].opacity, 0.);
        assert_eq!(scene::pose(&d.scene, 10.)[2].opacity, 1.);
        assert_eq!(d.scene.actors[2].accessory[1].opacity, 0.5);
        d.accessory_key(Action::Shadow)?;
        d.accessory_key(Action::Visible)?;
        let poses = scene::pose(&d.scene, 5.);
        assert_eq!(poses[2].opacity, 0.5);
        assert!(poses[2].cast);
        d.history(false);
        assert!(d.scene.actors[2].accessory[1].hidden);
        d.draft.manual = true;
        d.modify_value(6, 1.5);
        d.accessory_key(Action::Visible)?;
        d.accessory_key(Action::Shadow)?;
        assert!(!d.pending_accessory(2).unwrap().hidden);
        assert!(d.scene.actors[2].accessory[1].hidden);
        assert!(d.accessory_key(Action::Remove).is_err());
        d.accessory_key(Action::Register)?;
        assert!(!d.has_drafts());
        let k = &d.scene.actors[2].accessory[1];
        assert_eq!(
            (k.scale, k.opacity, k.hidden, k.shadow),
            (1.5, 0.5, false, false)
        );
        d.history(false);
        assert!(d.scene.actors[2].accessory[1].hidden);
        assert!(d.scene.actors[2].accessory[1].shadow);
        Ok(())
    }
}
impl Document {
    pub(crate) fn detach_current(&mut self) -> Result<()> {
        self.remove_actor_at(self.actor, true).map(drop)
    }

    pub(crate) fn remove_actor_at(&mut self, removed: usize, discard_history: bool) -> Result<crate::motion::Actor> {
        ensure!(
            removed < self.scene.actors.len(),
            "取り外すモデルを選択してください"
        );
        // All validations precede mutation. No original model, PMM, VMD
        // or sibling document is opened or changed by this operation.
        let slot = |i: usize| shifted(i, removed);
        let mapped = |id: &mut usize| {
            if let Some(next) = slot(*id) {
                *id = next;
                true
            } else {
                false
            }
        };
        let actor = detach_actor(&mut self.scene, removed);
        self.refresh_toon();
        self.follow.detach_actor(removed);
        if self.scene.actors.is_empty() {
            self.scene.rig.framing = None;
            self.follow.edit = false;
        }
        self.cache.detach_actor(removed);
        std::sync::Arc::make_mut(&mut self.output.compositing).remove_actor(removed);
        self.output.mattes.retain_mut(|(id, _)| mapped(id));
        self.output.shadow_mattes.stages.retain_mut(mapped);
        if let Some(id)=self.output.shadow_mattes.caster {
            self.output.shadow_mattes.caster=slot(id);
            if id==removed {self.output.shadow_mattes.ground=false;}
        }
        self.output.surfaces.retain_mut(|(id, _)| mapped(id));
        self.hidden = std::mem::take(&mut self.hidden)
            .into_iter()
            .filter_map(slot)
            .collect();
        self.folded = std::mem::take(&mut self.folded)
            .into_iter()
            .filter_map(slot)
            .collect();
        self.credits = std::mem::take(&mut self.credits)
            .into_iter()
            .filter_map(|(i, text)| Some((slot(i)?, text)))
            .collect();
        self.sets.detach_actor(removed);
        self.lyrics.detach_actor(removed);
        self.lyrics.regions.retain_mut(|r| mapped(&mut r.actor));
        self.lyrics.active = None;
        self.lyrics.selected = 0;
        self.clips.retain_mut(|clip| {
            if !mapped(&mut clip.actor) {
                return false;
            }
            if let Some(r) = &mut clip.lyrics {
                r.actor = clip.actor
            }
            true
        });
        let shelf = std::mem::take(&mut self.clip_state.shelf);
        self.clip_state = Default::default();
        self.clip_state.shelf = shelf.remap_slots(slot);
        self.transfer.invalidate_review();
        self.transfer.targets = std::mem::take(&mut self.transfer.targets)
            .into_iter()
            .filter_map(slot)
            .collect();
        for item in &mut self.transfer.queue {
            item.from = item.from.and_then(slot)
        }
        self.assignment.detach_actor(removed);
        self.parenting = Default::default();
        let hands = std::mem::take(self.actor_tools.hands.get_mut());
        self.actor_tools = Default::default();
        *self.actor_tools.hands.get_mut() = hands
            .into_iter()
            .filter_map(|(i, state)| Some((slot(i)?, state)))
            .collect();
        if self.scene.actors.is_empty() {
            self.isolate_selected = false;
        }
        self.preview_opacity = 1.;
        // The previous timeline may contain armed rows or a clipboard
        // addressing the old indices. Preserve preferences and remap
        // range choices and comparisons only for surviving actors.
        let previous = std::mem::take(&mut self.timeline);
        self.timeline.range_scopes = previous.range_scopes
            .into_iter()
            .filter_map(|(owner, scope)| {
                let next = match owner {
                    Some(i) => Some(slot(i)?),
                    None => None,
                };
                Some((next, scope))
            })
            .collect();
        self.timeline.mode = previous.mode;
        self.timeline.speed = previous.speed;
        self.timeline.solo = previous.solo;
        self.timeline.region = previous.region;
        self.timeline.hide_hud = previous.hide_hud;
        self.timeline.normalized = previous.normalized;
        // Comparison keys are a snapshot, but the jump back to their source
        // still addresses a live track. Move that index with the model.
        self.timeline.reference = previous.reference.and_then(|mut saved| {
            match &mut saved.source {
                Target::Bone(id, _) | Target::Face(id, _) | Target::Accessory(id) => {
                    *id = slot(*id)?;
                }
                Target::Camera | Target::Light | Target::Wind => {}
            }
            Some(saved)
        });
        self.timeline.hide_reference = self.timeline.reference.is_some() && previous.hide_reference;
        self.timeline.expanded = previous.expanded;
        self.timeline.bone_insertion = previous.bone_insertion;
        self.timeline.camera_insertion = previous.camera_insertion;
        if discard_history {
            self.undo.clear();
            self.redo.clear();
            self.surface_edits.clear();
            self.matte_edits.clear();
            self.credit_edits.clear();
        }
        self.actor = removed.min(self.scene.actors.len().saturating_sub(1));
        self.group = 0;
        self.query.clear();
        self.choose(Self::actor_target(&self.scene, self.actor));
        if discard_history { self.mark(); }
        Ok(actor)
    }
}
