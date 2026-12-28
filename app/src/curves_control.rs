//! Discrete control tracks share the playhead and history with the curves.
//! IK and visibility are a single linked record in PMM and VMD.
use super::{Area,Cmd,Document,KeyGrip,Marquee,ROW,Selection,Target};
#[cfg(test)]
use super::RULER;
use crate::motion::{ShadowKey, SwitchKey};
use crate::physics::GravityKey;
use anyhow::{Context as _, Result, ensure};
use glam::Vec2;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
#[derive(serde::Serialize,serde::Deserialize)]
pub enum Lane {
    #[default]
    Shadow,
    Gravity,
    Switch(usize),
}
#[derive(Clone, PartialEq)]
pub(super) enum Record {
    Shadow(ShadowKey),
    Gravity(GravityKey),
    Switch(SwitchKey),
}
pub(super) type Events = BTreeMap<Lane, BTreeMap<u32, Record>>;
pub type Pick = BTreeMap<Lane, Selection>;

impl Lane {
    fn collision(self, frame: u32, english: bool) -> String {
        let name = self.label(english);
        if english {
            format!("Another key occupies {frame} F on {name}.")
        } else {
            format!("「{name}」の {frame} F に別のキーがあります")
        }
    }
    // Nearest key in a strictly earlier/later frame, or the exact hit for a
    // typed time. Do not allocate a complete list of times on every step.
    pub(super) fn key_at(self, d: &Document, at: u32, next: Option<bool>) -> Option<u32> {
        fn find<T>(keys: &[T], at: u32, next: Option<bool>, time: impl Fn(&T) -> u32) -> Option<u32> {
            let index = match next {
                None => keys.binary_search_by_key(&at, &time).ok()?,
                Some(true) => keys.partition_point(|k| time(k) <= at),
                Some(false) => keys.partition_point(|k| time(k) < at).checked_sub(1)?,
            };
            keys.get(index).map(time)
        }
        match self {
            Self::Shadow => find(&d.scene.shadows, at, next, |k| k.frame),
            Self::Gravity => find(&d.physics.gravity, at, next, |k| k.frame),
            Self::Switch(i) => find(&d.scene.actors.get(i)?.motion.switches, at, next, |k| k.frame),
        }
    }

    pub(super) fn select_frames(
        self, d: &Document, lo: u32, hi: u32, times: Option<&Selection>,
    ) -> Selection {
        use crate::track::select_frames_in;
        match self {
            Self::Shadow => select_frames_in(&d.scene.shadows, lo, hi, times, |k| k.frame),
            Self::Gravity => select_frames_in(&d.physics.gravity, lo, hi, times, |k| k.frame),
            Self::Switch(i) => d.scene.actors.get(i).map_or_else(Selection::new, |a| {
                select_frames_in(&a.motion.switches, lo, hi, times, |k| k.frame)
            }),
        }
    }
    fn has_keys(self, d: &Document) -> bool {
        match self {
            Self::Shadow => !d.scene.shadows.is_empty(),
            Self::Gravity => !d.physics.gravity.is_empty(),
            Self::Switch(i) => d.scene.actors.get(i).is_some_and(|a| !a.motion.switches.is_empty()),
        }
    }
    pub(super) fn times(self, d: &Document) -> Vec<u32> {
        self.times_in(d, 0, u32::MAX).1
    }
    pub(super) fn count_in(self, d: &Document, lo: u32, hi: u32) -> usize {
        fn count<T>(keys: &[T], frame: impl Fn(&T) -> u32, lo: u32, hi: u32) -> usize {
            let first = keys.partition_point(|k| frame(k) < lo);
            keys[first..].partition_point(|k| frame(k) <= hi)
        }
        match self {
            Self::Shadow => count(&d.scene.shadows, |k| k.frame, lo, hi),
            Self::Gravity => count(&d.physics.gravity, |k| k.frame, lo, hi),
            Self::Switch(i) => d.scene.actors.get(i)
                .map_or(0, |a| count(&a.motion.switches, |k| k.frame, lo, hi)),
        }
    }
    pub(super) fn bracketing_frames(self, d: &Document, before: impl Fn(u32) -> bool) -> [Option<u32>; 2] {
        use crate::track::frame_neighbors;
        match self {
            Self::Shadow => frame_neighbors(&d.scene.shadows, before, |k| k.frame),
            Self::Gravity => frame_neighbors(&d.physics.gravity, before, |k| k.frame),
            Self::Switch(i) => d.scene.actors.get(i).map_or([None; 2], |a| {
                frame_neighbors(&a.motion.switches, before, |k| k.frame)
            }),
        }
    }
    pub(super) fn in_plot(self, d: &Document, width: f32, left: f32, right: f32) -> Vec<u32> {
        let lo = d.graph.time(left, width.max(1.)).floor() as u32;
        let hi = d.graph.time(right, width.max(1.)).ceil() as u32;
        self.times_in(d, lo, hi).1
    }
    pub(super) fn keyed_span(self, d: &Document) -> Option<(u32, u32)> {
        macro_rules! bounds {
            ($keys:expr) => {{
                let keys = &$keys;
                Some((keys.first()?.frame, keys.last()?.frame))
            }};
        }
        match self {
            Self::Shadow => bounds!(d.scene.shadows),
            Self::Gravity => bounds!(d.physics.gravity),
            Self::Switch(i) => bounds!(d.scene.actors.get(i)?.motion.switches),
        }
    }
    // Keep the full count for the label. Only copy keys in the visible or hit-tested band.
    pub(super) fn times_in(self, d: &Document, lo: u32, hi: u32) -> (usize, Vec<u32>) {
        fn band<T>(keys: &[T], frame: impl Fn(&T) -> u32, lo: u32, hi: u32) -> (usize, Vec<u32>) {
            let first = keys.partition_point(|key| frame(key) < lo);
            let rest = &keys[first..];
            let count = rest.partition_point(|key| frame(key) <= hi);
            (keys.len(), rest[..count].iter().map(frame).collect())
        }
        match self {
            Self::Shadow => band(&d.scene.shadows, |k| k.frame, lo, hi),
            Self::Gravity => band(&d.physics.gravity, |k| k.frame, lo, hi),
            Self::Switch(i) => d
                .scene
                .actors
                .get(i)
                .map(|a| band(&a.motion.switches, |k| k.frame, lo, hi))
                .unwrap_or_default(),
        }
    }
    fn read(self, d: &Document) -> BTreeMap<u32, Record> {
        match self {
            Self::Shadow => d
                .scene
                .shadows
                .iter()
                .map(|k| (k.frame, Record::Shadow(k.clone())))
                .collect(),
            Self::Gravity => d
                .physics
                .gravity
                .iter()
                .map(|k| (k.frame, Record::Gravity(*k)))
                .collect(),
            Self::Switch(i) => d
                .scene
                .actors
                .get(i)
                .map(|a| {
                    a.motion
                        .switches
                        .iter()
                        .map(|k| (k.frame, Record::Switch(k.clone())))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
    fn write(self, d: &mut Document, map: &BTreeMap<u32, Record>) {
        match self {
            Self::Shadow => {
                d.scene.shadows = map
                    .iter()
                    .filter_map(|(&frame, k)| match k {
                        Record::Shadow(k) => Some(ShadowKey { frame, ..k.clone() }),
                        _ => None,
                    })
                    .collect()
            }
            Self::Gravity => {
                d.physics.gravity = map
                    .iter()
                    .filter_map(|(&frame, k)| match k {
                        Record::Gravity(k) => Some(GravityKey { frame, ..*k }),
                        _ => None,
                    })
                    .collect()
            }
            Self::Switch(i) => {
                if let Some(a) = d.scene.actors.get_mut(i) {
                    a.motion.switches = map
                        .iter()
                        .filter_map(|(&frame, k)| match k {
                            Record::Switch(k) => Some(SwitchKey { frame, ..k.clone() }),
                            _ => None,
                        })
                        .collect()
                }
            }
        }
    }
}
#[derive(Default)]
pub(super) struct Controls {
    pub(super) active: Lane,
    pub(super) focus: Option<Lane>,
    pub(super) pick: Pick,
    pub(super) copied: Events,
}
pub(super) struct ControlCopy {
    events: Events,
    controllers: BTreeMap<usize, BTreeSet<String>>,
}
impl ControlCopy {
    pub(super) fn capture(d: &Document) -> Self {
        let events = d.timeline.controls.copied.clone();
        let mut controllers = BTreeMap::new();
        for &lane in events.keys() {
            if let Lane::Switch(i) = lane
                && let Some(actor) = d.scene.actors.get(i)
            {
                let names = actor.model.iks.iter()
                    .filter_map(|ik| actor.model.bones.get(ik.target))
                    .map(|bone| bone.name.clone())
                    .collect();
                controllers.insert(i, names);
            }
        }
        Self { events, controllers }
    }
    pub(super) fn references(&self, out: &mut std::collections::BTreeSet<usize>) {
        for (&lane, row) in &self.events {
            if let Lane::Switch(i) = lane {
                out.insert(i);
            }
            for event in row.values() {
                if let Record::Switch(k) = event
                    && let Some(links) = &k.parents
                {
                    out.extend(links.values().filter_map(|p| p.parent.map(|(i, _)| i)));
                }
            }
        }
    }

    // A foreign switch must not drive a real controller just because its
    // unassigned name matches one.
    fn protect_ik(&self, d: &Document, source: usize, row: &mut BTreeMap<u32, Record>) {
        let model = &d.scene.actors[d.actor].model;
        let bound = self.controllers.get(&source);
        let mut reserved = BTreeSet::new();
        for event in row.values() {
            if let Record::Switch(k) = event {
                reserved.extend(k.ik.keys().cloned());
            }
        }
        if reserved.is_empty() {
            return;
        }
        let mut aliases = BTreeMap::new();
        for ik in &model.iks {
            let Some(bone) = model.bones.get(ik.target) else { continue };
            let name = &bone.name;
            if !reserved.insert(name.clone()) && (
                !bound.is_some_and(|names| names.contains(name))
                || model.pmm_bone_names.contains_key(&ik.target)
                || model.pmm_bone_names.values().any(|other| other == name)
            ) {
                aliases.insert(name.as_str(), format!("{name}〔未割当 IK〕"));
            }
        }
        if aliases.is_empty() {
            return;
        }
        for label in aliases.values_mut() {
            while !reserved.insert(label.clone()) {
                label.push('′');
            }
        }
        for event in row.values_mut() {
            if let Record::Switch(k) = event {
                for (name, value) in std::mem::take(&mut k.ik) {
                    let target = aliases.get(name.as_str()).cloned().unwrap_or(name);
                    k.ik.insert(target, value);
                }
            }
        }
    }

    pub(super) fn resolve(&self, d: &Document, clip: &super::Clipboard) -> Result<Events> {
        let mut events = Events::new();
        for (&lane, row) in &self.events {
            let mut row = row.clone();
            let target = if let Lane::Switch(i) = lane {
                ensure!(
                    d.scene
                        .actors
                        .get(d.actor)
                        .is_some_and(|a| a.accessory.is_empty()),
                    "貼り付け先モデルを選択してください"
                );
                if !clip.same_actor(d, i, d.actor) {
                    self.protect_ik(d, i, &mut row);
                }
                for event in row.values_mut() {
                    if let Record::Switch(k) = event
                        && let Some(links) = k.parents.take()
                    {
                        let mut next = BTreeMap::new();
                        for (key, mut link) in links {
                            let child = if key < 0 {
                                key
                            } else {
                                clip.bone(d, i, key as usize, d.actor)? as i32
                            };
                            clip.parent(d, &mut link.parent, k.frame)?;
                            ensure!(
                                !matches!(link.parent,Some((actor,_)) if actor == d.actor),
                                "自分自身を外部親にするキーは貼り付けられません"
                            );
                            ensure!(
                                next.insert(child, link).is_none(),
                                "親の設定が重複しています"
                            );
                        }
                        k.parents = Some(next);
                    }
                }
                Lane::Switch(d.actor)
            } else {
                lane
            };
            ensure!(
                events.insert(target, row).is_none(),
                "貼り付け先の制御キーが重複しています"
            );
        }
        Ok(events)
    }
}
#[derive(Clone, Default)]
pub(crate) struct Changes {
    events: BTreeMap<u64, (Events, Events)>,
    flags: BTreeMap<u64, Vec<(usize, String, Vec<u32>, Vec<u32>)>>,
}
#[derive(Clone)]
pub(crate) enum ControlAction {
    SetOff(bool),
    Record,
    ToggleVisible,
    ToggleIk(usize),
    Range,
}
pub struct ControlDrag {
    grip: KeyGrip,
    previous_lane: Lane,
    limits: Option<(u32, u32)>,
    conflict: Option<(Lane, u32)>,
    anchor: Vec2,
    tip: Vec2,
    shift: Option<i32>,
    selection: Marquee<Pick>,
}

impl ControlDrag {
    pub(super) fn key_move(&self) -> Option<(&KeyGrip, i32, bool)> {
        Some((&self.grip, self.shift?, self.conflict.is_some()))
    }

    pub(super) fn marquee_hint(&self, en: bool) -> Option<&'static str> {
        self.shift.is_none().then(|| self.selection.hint(en))
    }
    pub(super) fn snap_frame(&self) -> Option<u32> {
        self.grip.snapped.filter(|_| self.conflict.is_none())
    }
}

impl Document {
    pub(crate) fn transfer_event_times(&self, camera: bool) -> Option<&Selection> {
        if !matches!(
            self.timeline.mode,
            super::Mode::Controls | super::Mode::Overview
        ) {
            return None;
        }
        let lane = if camera {
            Lane::Shadow
        } else {
            Lane::Switch(self.actor)
        };
        self.timeline.controls.pick.get(&lane).filter(|v| !v.is_empty())
    }
    pub(crate) fn selected_transfer_events(&self, camera: bool) -> Selection {
        self.transfer_event_times(camera).cloned().unwrap_or_default()
    }
    pub(crate) fn has_selected_event(&self, camera: bool) -> bool {
        self.transfer_event_times(camera).is_some()
    }
    pub(crate) fn has_selected_vmd_switch(&self) -> bool {
        let Some(times) = self.transfer_event_times(false) else { return false };
        let Some(a) = self.scene.actors.get(self.actor) else { return false };
        let keys = &a.motion.switches;
        times.iter().any(|f| keys.binary_search_by_key(f, |k| k.frame)
            .is_ok_and(|i| !keys[i].parent_only))
    }
    /// Apply control channels to the same undo entry as the continuous tracks.
    pub(crate) fn transfer_events(
        &mut self,
        switches: Vec<(usize, Vec<SwitchKey>)>,
        shadows: Option<Vec<ShadowKey>>,
    ) {
        let mut after = Events::new();
        for (i, row) in switches {
            after.insert(
                Lane::Switch(i),
                row.into_iter()
                    .map(|k| (k.frame, Record::Switch(k)))
                    .collect(),
            );
        }
        if let Some(row) = shadows {
            after.insert(
                Lane::Shadow,
                row.into_iter()
                    .map(|k| (k.frame, Record::Shadow(k)))
                    .collect(),
            );
        }
        if after.is_empty() {
            return;
        }
        let prior = after.keys().map(|&lane| (lane, lane.read(self))).collect();
        for (&lane, map) in &after {
            lane.write(self, map);
        }
        self.timeline.controls.pick.clear();
        let edits = &mut self.timeline.changes.events;
        edits.insert(self.changed, (prior, after));
        while edits.len() > crate::edit::HISTORY_LIMIT {
            edits.pop_first();
        }
    }
    pub(crate) fn switches_before_edit(&self, actor: usize) -> Option<impl Iterator<Item = &SwitchKey> + Clone> {
        let (prior, _) = self.timeline.changes.events.get(&self.undo.last()?.change_id)?;
        Some(prior.get(&Lane::Switch(actor))?.values().filter_map(|event| match event {
            Record::Switch(key) => Some(key),
            _ => None,
        }))
    }
    pub(crate) fn timeline_history(&mut self, id: u64, redo: bool) {
        if let Some((before, after)) = self.timeline.changes.events.get(&id) {
            let map = if redo { after.clone() } else { before.clone() };
            for (lane, keys) in map {
                lane.write(self, &keys)
            }
            self.timeline.controls.pick.clear();
        }
        if let Some(changes) = self.timeline.changes.flags.get(&id) {
            for (actor, name, before, after) in changes {
                if let Some(a) = self.scene.actors.get_mut(*actor) {
                    let set = if redo { after } else { before };
                    if set.is_empty() {
                        a.motion.physics_off.remove(name);
                    } else {
                        a.motion.physics_off.insert(name.clone(), set.clone());
                    }
                }
            }
        }
    }
    fn commit_controls(&mut self, events: Events, pick: Pick) {
        if events.is_empty() {
            return;
        }
        let prior: Events = events.keys().map(|&lane| (lane, lane.read(self))).collect();
        if prior == events {
            self.timeline.controls.pick = pick;
            return;
        }
        // A direct control drag, delete or paste bypasses remap_group. Save
        // the selection at the commit point so Undo and Redo restore all lanes.
        let prior_id = self.changed;
        let selection = (self.timeline.mode == super::Mode::Controls).then(|| self.sheet_pick());
        let before = self.snapshot();
        for (&lane, keys) in &events {
            lane.write(self, keys);
            if let Some((&frame, _)) = keys.last_key_value() {
                self.extend(frame)
            }
        }
        self.timeline.controls.pick = pick;
        self.commit(before);
        self.describe_edit(prior_id, crate::edit::HistoryAction::Controls);
        self.remember_retimed_pick(prior_id, selection);
        let edits = &mut self.timeline.changes.events;
        edits.insert(self.changed, (prior, events));
        while edits.len() > crate::edit::HISTORY_LIMIT {
            edits.pop_first();
        }
    }
    pub(crate) fn move_switch_track(&mut self, actor: usize, source: &str, dest: &str, first: u32) {
        let lane = Lane::Switch(actor);
        let mut events = lane.read(self);
        for key in events.values_mut() {
            if let Record::Switch(key) = key
                && let Some(value) = key.ik.remove(source)
            {
                key.ik.insert(dest.to_owned(), value);
            }
        }
        self.timeline.controls.active = lane;
        self.commit_controls(
            Events::from([(lane, events)]),
            Pick::from([(lane, Selection::from([first]))]),
        );
    }
    fn put_event(&mut self, lane: Lane, k: Record) {
        let frame = self.frame;
        let mut keys = lane.read(self);
        keys.insert(frame, k);
        self.timeline.controls.active = lane;
        self.commit_controls(
            Events::from([(lane, keys)]),
            Pick::from([(lane, Selection::from([frame]))]),
        )
    }
    pub(crate) fn clear_gravity_selection(&mut self) {
        self.timeline.controls.pick.remove(&Lane::Gravity);
    }
    pub(crate) fn panel_gravity(&self) -> GravityKey {
        self.physics.sample(self.frame as f32)
    }
    pub(crate) fn adjacent_gravity_frame(&self, next: bool) -> Option<u32> {
        let keys = &self.physics.gravity;
        let index = if next {
            keys.partition_point(|k| k.frame <= self.frame)
        } else {
            keys.partition_point(|k| k.frame < self.frame).checked_sub(1)?
        };
        keys.get(index).map(|key| key.frame)
    }
    pub(crate) fn edit_panel_gravity(&mut self, apply: impl FnOnce(&mut GravityKey)) {
        let mut value = self.panel_gravity();
        apply(&mut value);
        if self.physics.gravity.is_empty() {
            self.edit_physics(|opt| {
                opt.acceleration = value.acceleration;
                opt.direction = value.direction;
                opt.noise = value.noise;
                opt.noise_strength = value.noise_strength;
            });
        } else {
            self.set_gravity(value);
        }
    }
    pub(crate) fn reset_gravity(&mut self) {
        self.edit_panel_gravity(|g| *g = crate::physics::Options::default().sample(0.));
    }
    pub(crate) fn record_panel_gravity(&mut self) {
        if self.frame == 0 || !self.physics.gravity.is_empty() {
            self.set_gravity(self.panel_gravity());
            return;
        }
        // Only the physics panel preserves the initial gravity at frame zero.
        let initial = self.physics.sample(0.);
        let key = GravityKey {
            frame: self.frame,
            ..initial
        };
        self.timeline.controls.active = Lane::Gravity;
        let pick = Pick::from([(Lane::Gravity, Selection::from([key.frame]))]);
        if key.frame > self.scene.end {
            let keys = BTreeMap::from([
                (0, Record::Gravity(initial)),
                (key.frame, Record::Gravity(key)),
            ]);
            self.commit_controls(Events::from([(Lane::Gravity, keys)]), pick);
        } else {
            self.edit_physics(|opt| opt.gravity.extend([initial, key]));
            self.timeline.controls.pick = pick;
        }
    }
    pub fn gravity_key(&mut self, add: bool) {
        if !add && self.mmd_keys && self.frame == 0 {
            return;
        }
        if add {
            self.set_gravity(self.panel_gravity())
        } else if let Ok(index) = self
            .physics
            .gravity
            .binary_search_by_key(&self.frame, |k| k.frame)
        {
            self.edit_physics(|opt| {
                opt.gravity.remove(index);
            });
            self.timeline.controls.pick.clear();
        }
    }
    pub(super) fn set_gravity(&mut self, mut key: GravityKey) {
        key.frame = self.frame;
        if key.frame > self.scene.end {
            // Extending the scene also needs the time range in the undo entry.
            self.put_event(Lane::Gravity, Record::Gravity(key));
            return;
        }
        self.edit_physics(|opt| {
            match opt.gravity.binary_search_by_key(&key.frame, |k| k.frame) {
                Ok(index) => opt.gravity[index] = key,
                Err(index) => opt.gravity.insert(index, key),
            }
        });
        self.timeline.controls.active = Lane::Gravity;
        self.timeline.controls.pick = Pick::from([(Lane::Gravity, Selection::from([key.frame]))]);
    }
    pub(crate) fn shadow_for_edit(&self, frame: u32) -> ShadowKey {
        if self.scene.shadows.is_empty() {
            // Only the first registration gets the default. An empty track
            // continues to render without a keyed self shadow.
            return ShadowKey { frame, mode: 1, distance: 0.01125 };
        }
        let c = crate::scene::view(&self.scene, frame as f32);
        // Match the renderer. The MMD path holds both values between keys.
        let distance = if self.output.style.shadows == crate::render::Shadows::Soft {
            c.shadow_distance
        } else {
            c.shadow_step_distance
        };
        ShadowKey { frame, mode: c.shadow_mode, distance }
    }
    fn shadow_edit_state(&self) -> (u8, f32) {
        let key = self.shadow_for_edit(self.frame);
        let range = (10000. - key.distance * 100000.).clamp(0., 10000.).round_ties_even();
        (key.mode, range)
    }
    pub(crate) fn panel_shadow_range(&self) -> f32 {
        self.shadow_edit_state().1
    }
    pub(crate) fn register_shadow(&mut self, mode: Option<u8>, range: Option<f32>) {
        let mut key = self.shadow_for_edit(self.frame);
        if let Some(mode) = mode {
            key.mode = mode;
        }
        if let Some(range) = range {
            key.distance = (10000. - range.clamp(0., 10000.).round_ties_even()) / 100000.;
        }
        self.set_shadow(key);
    }
    pub(crate) fn shadow_neighbor(&self, forward: bool) -> Option<u32> {
        Lane::Shadow.key_at(self, self.frame, Some(forward))
    }
    pub(crate) fn move_current_shadow(&mut self, target: f32) -> Result<()> {
        let target = target.round_ties_even();
        ensure!((0.0..=1_000_000.).contains(&target), "移動先は 0 ～ 1,000,000 F を指定してください");
        let to = target as u32;
        let from = self.frame;
        if from == to {
            return Ok(());
        }
        ensure!(!self.mmd_keys || from != 0, "MMD 配列では 0 F のセルフ影キーは移動できません");
        let track = &self.scene.shadows;
        let index = track.binary_search_by_key(&from, |k| k.frame).ok()
            .context("移動するセルフ影キーがありません")?;
        let mut key = track[index].clone();
        key.frame = to;
        let mut row = Lane::Shadow.read(self);
        row.remove(&from);
        row.insert(to, Record::Shadow(key));
        self.timeline.controls.active = Lane::Shadow;
        self.commit_controls(
            Events::from([(Lane::Shadow, row)]),
            Pick::from([(Lane::Shadow, Selection::from([to]))]),
        );
        self.seek(to);
        Ok(())
    }
    pub(crate) fn delete_current_shadow(&mut self) {
        if self.mmd_keys && self.frame == 0 {
            return;
        }
        let mut keys = Lane::Shadow.read(self);
        if keys.remove(&self.frame).is_some() {
            self.timeline.controls.active = Lane::Shadow;
            self.commit_controls(Events::from([(Lane::Shadow, keys)]), Pick::default());
        }
    }
    pub(super) fn set_shadow(&mut self, key: ShadowKey) {
        self.put_event(Lane::Shadow, Record::Shadow(key))
    }
    pub(super) fn lanes(&self) -> Vec<Lane> {
        let mut lanes = vec![Lane::Shadow, Lane::Gravity];
        if let Some(a) = self.scene.actors.get(self.actor)
            && a.accessory.is_empty()
        {
            lanes.push(Lane::Switch(self.actor))
        }
        lanes
    }
    pub(crate) fn switches_at(&self) -> SwitchKey {
        self.switches_at_frame(self.frame)
    }
    fn switches_at_frame(&self, frame: u32) -> SwitchKey {
        let mut key = SwitchKey {
            frame,
            visible: true,
            ..Default::default()
        };
        if let Some(actor) = self.scene.actors.get(self.actor) {
            let row = &actor.motion.switches;
            let end = row.partition_point(|k| k.frame <= frame);
            if let Some(last) = row[..end].last().filter(|k| k.frame == frame) {
                key.parents = last.parents.clone();
                key.ik = last.ik.clone();
            }
            key.visible = row[..end]
                .iter()
                .rev()
                .find(|k| !k.parent_only)
                .is_none_or(|k| k.visible);
            // Sparse IK records carry only changes. Unassigned channels are
            // retained at their own time and must not mask known controllers.
            for ik in &actor.model.iks {
                let Some(bone) = actor.model.bones.get(ik.target) else {
                    continue;
                };
                if !key.ik.contains_key(&bone.name)
                    && let Some(&value) = row[..end].iter().rev().find_map(|v| v.ik.get(&bone.name))
                {
                    key.ik.insert(bone.name.clone(), value);
                }
            }
        }
        key
    }
    pub(crate) fn register_switch(
        &mut self,
        visible: Option<bool>,
        ik: Option<(usize, bool)>,
    ) -> Result<()> {
        let model = &self
            .scene
            .actors
            .get(self.actor)
            .filter(|a| a.accessory.is_empty())
            .context("モデルを選択してください")?
            .model;
        let mut k = self.switches_at();
        if let Some(visible) = visible {
            k.visible = visible;
        }
        if visible.is_none() && ik.is_none() {
            // Register an explicit snapshot, including controllers that have
            // never been turned off. Earlier edits must not change this pose.
            for controller in &model.iks {
                if let Some(bone) = model.bones.get(controller.target) {
                    k.ik.entry(bone.name.clone()).or_insert(true);
                }
            }
        }
        if let Some((i, value)) = ik {
            if i == usize::MAX {
                for b in model.bones.iter().filter(|b| b.ik.is_some()) {
                    k.ik.insert(b.name.clone(), value);
                }
            } else {
                let b = model
                    .bones
                    .get(i)
                    .filter(|b| b.ik.is_some())
                    .context("IK ボーンを選択してください")?;
                k.ik.insert(b.name.clone(), value);
            }
        }
        self.put_event(Lane::Switch(self.actor), Record::Switch(k));
        Ok(())
    }
    pub(crate) fn remove_switch(&mut self) -> Result<()> {
        ensure!(
            !self.mmd_keys || self.frame != 0,
            "MMD 操作では 0 F の表示・IK キーは上書きのみです"
        );
        let lane = Lane::Switch(self.actor);
        let mut row = lane.read(self);
        let Some(Record::Switch(current)) = row.remove(&self.frame) else {
            anyhow::bail!("表示・IK キーがありません")
        };
        ensure!(
            !current.parent_only,
            "この時刻にあるのは外部親の設定だけです"
        );
        if current.parents.is_some() {
            row.insert(
                self.frame,
                Record::Switch(SwitchKey {
                    frame: self.frame,
                    parent_only: true,
                    parents: current.parents,
                    ..Default::default()
                }),
            );
        }
        let mut events = Events::from([(lane, row)]);
        self.validate_switch_edits(&mut events)?;
        self.commit_controls(events, Pick::new());
        Ok(())
    }
    fn validate_switch_edits(&mut self, events: &mut Events) -> Result<()> {
        let mut prior = Vec::new();
        for (&lane, row) in events {
            let Lane::Switch(i) = lane else { continue };
            let mut visible = true;
            let mut candidate = Vec::new();
            for (&frame, event) in row {
                let Record::Switch(key) = event else { continue };
                key.frame = frame;
                if key.parent_only {
                    key.visible = visible;
                    key.ik.clear();
                } else {
                    visible = key.visible;
                }
                candidate.push(key.clone());
            }
            if let Some(a) = self.scene.actors.get_mut(i) {
                prior.push((i, std::mem::replace(&mut a.motion.switches, candidate)));
            }
        }
        if prior.is_empty() {
            return Ok(());
        }
        let result = crate::parenting::validate(&self.scene)
            .and_then(|_| crate::parenting::validate_cycles(&self.scene));
        // Restore even after a validation error. The undo snapshot is created
        // only after all rows and all later parent changes have been checked.
        for (i, row) in prior {
            self.scene.actors[i].motion.switches = row;
        }
        result
    }
    fn pasted_switch(
        &self,
        source: usize,
        target: usize,
        mut key: SwitchKey,
        existing: Option<&Record>,
    ) -> Result<SwitchKey> {
        let from = &self
            .scene
            .actors
            .get(source)
            .context("コピー元のモデルがありません")?
            .model;
        let to = &self
            .scene
            .actors
            .get(target)
            .filter(|a| a.accessory.is_empty())
            .context("貼り付け先のモデルを選択してください")?
            .model;
        if source != target
            && let Some(parents) = key.parents.take()
        {
            let mut mapped = BTreeMap::new();
            for (child, value) in parents {
                let slot = if child < 0 {
                    child
                } else {
                    let name = &from
                        .bones
                        .get(child as usize)
                        .context("コピー元の子ボーンがありません")?
                        .name;
                    to.bones
                        .iter()
                        .position(|b| b.name == *name)
                        .with_context(|| format!("貼り付け先に「{name}」がありません"))?
                        as i32
                };
                ensure!(
                    mapped.insert(slot, value).is_none(),
                    "外部親の設定が重複しています"
                );
            }
            key.parents = Some(mapped);
        }
        if let Some(Record::Switch(old)) = existing {
            if key.parent_only {
                key.visible = old.visible;
                key.parent_only = old.parent_only;
                key.ik = old.ik.clone();
            } else {
                for (name, &active) in &old.ik {
                    key.ik.entry(name.clone()).or_insert(active);
                }
            }
            if key.parents.is_none() {
                key.parents = old.parents.clone();
            }
        }
        Ok(key)
    }
    pub(super) fn control_environment(&self) -> bool {
        !matches!(self.timeline.controls.active, Lane::Switch(_))
    }
    pub(crate) fn column_environment(&self) -> bool {
        match self.timeline.mode {
            super::Mode::Controls => self.control_environment(),
            super::Mode::Overview if self.timeline.controls.focus.is_some() => {
                matches!(
                    self.timeline.controls.focus,
                    Some(Lane::Gravity | Lane::Shadow)
                )
            }
            _ => matches!(
                self.target,
                Target::Camera | Target::Light | Target::Wind | Target::Accessory(..)
            ),
        }
    }
    pub(super) fn column_target_labels(&self) -> [(bool, &'static str); 2] {
        let (first, second) = match (self.column_environment(), self.english_ui) {
            (true, true) => ("camera", "light"),
            (false, true) => ("bones", "morphs"),
            (true, false) => ("カメラ", "ライト"),
            (false, false) => ("ボーン", "表情"),
        };
        [(true, first), (false, second)]
    }
    pub(super) fn control_columns(&mut self, at: u32, n: u32, insert: bool) -> Result<()> {
        ensure!(
            !self.mmd_keys || at > 0,
            "MMD 操作では 0 F の列を編集できません"
        );
        let mut events = Events::new();
        for lane in self.lanes() {
            let current = lane.read(self);
            if current.range(at..).next().is_none() {
                continue;
            }
            let mut row = BTreeMap::new();
            for (f, v) in current {
                let frame = if f < at {
                    f
                } else if insert {
                    f.checked_add(n)
                        .filter(|f| *f <= super::LIMIT)
                        .context("フレームの上限を超えます")?
                } else if f >= at + n {
                    f - n
                } else {
                    continue;
                };
                row.insert(frame, v);
            }
            events.insert(lane, row);
        }
        self.validate_switch_edits(&mut events)?;
        self.commit_controls(events, Pick::new());
        Ok(())
    }
    fn control_shift(&mut self, delta: i32, remove: bool) -> Result<()> {
        self.remap_controls(|f| f.checked_add_signed(delta), remove, !remove)
    }
    pub(super) fn remap_controls(
        &mut self,
        remap: impl Fn(u32) -> Option<u32>,
        remove: bool,
        replace: bool,
    ) -> Result<()> {
        let mut next = Events::new();
        let mut pick = Pick::new();
        for (&lane, selected) in &self.timeline.controls.pick {
            let mut keys = lane.read(self);
            let mut batch = Vec::new();
            for f in selected {
                if self.mmd_keys && *f == 0 {
                    ensure!(
                        remove || remap(0) == Some(0),
                        "MMD 操作では 0 F のキーを移動できません"
                    );
                    pick.entry(lane).or_default().insert(0);
                    continue;
                }
                let k = keys.remove(f).context("選択した制御キーが見つかりません")?;
                if !remove {
                    let to = remap(*f)
                        .filter(|&x| x <= super::LIMIT)
                        .context("制御キーの移動先が範囲外です")?;
                    batch.push((to, k));
                }
            }
            for (to, k) in batch {
                ensure!(
                    keys.insert(to, k).is_none() || replace,
                    "{}", lane.collision(to, self.english_ui)
                );
                pick.entry(lane).or_default().insert(to);
            }
            next.insert(lane, keys);
        }
        ensure!(!next.is_empty(), "制御キーを選択してください");
        ensure!(
            !remove
                || !self.mmd_keys
                || self
                    .timeline
                    .controls
                    .pick
                    .values()
                    .any(|v| v.iter().any(|f| *f != 0)),
            "MMD 操作では 0 F のキーを削除できません"
        );
        self.validate_switch_edits(&mut next)?;
        let previous = self.changed;
        let span = self.sheet_limits();
        self.commit_controls(next, pick);
        if !remove { self.describe_retime(previous, span); }
        Ok(())
    }
    pub(super) fn select_controls(&mut self, lo: u32, hi: u32) {
        let mut set = Pick::new();
        for id in self.lanes() {
            let frames = id.select_frames(self, lo, hi, None);
            if !frames.is_empty() {
                set.insert(id, frames);
            }
        }
        self.timeline.controls.pick = set;
    }
    pub(super) fn control_cmd(&mut self, c: &Cmd) -> Result<bool> {
        match c {
            Cmd::Record => self.control_action(ControlAction::Record)?,
            Cmd::Delete => self.control_shift(0, true)?,
            Cmd::All => self.select_controls(0, self.scene.end),
            Cmd::Copy => {
                let mut copy = Events::new();
                for (&lane, set) in &self.timeline.controls.pick {
                    let keys = lane
                        .read(self)
                        .into_iter()
                        .filter(|(f, _)| set.contains(f))
                        .collect();
                    copy.insert(lane, keys);
                }
                ensure!(!copy.is_empty(), "制御キーを選択してください");
                self.timeline.controls.copied = copy;
            }
            Cmd::Paste => {
                let first = self
                    .first_copied_event()
                    .context("制御キーをコピーしてください")?;
                // Standard paste replaces exact hits on all control rows. Use
                // the same parent validation and switch merge as the sheet.
                let plan = self.plan_paste_events(self.frame, first, true)?;
                self.commit_controls(plan.events, plan.pick);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    pub(super) fn control_action(&mut self, a: ControlAction) -> Result<()> {
        let event = self.timeline.controls.active;
        match a {
            ControlAction::SetOff(value) => self.toggle_off(value)?,
            ControlAction::Record => match event {
                Lane::Gravity => self.gravity_key(true),
                Lane::Shadow => self.register_shadow(None, None),
                Lane::Switch(_) => {
                    self.put_event(Lane::Switch(self.actor), Record::Switch(self.switches_at()))
                }
            },
            ControlAction::ToggleVisible | ControlAction::ToggleIk(_) => {
                let model = &self
                    .scene
                    .actors
                    .get(self.actor)
                    .context("モデルを選択してください")?
                    .model;
                let mut k = self.switches_at();
                if let ControlAction::ToggleIk(i) = a {
                    let name = model
                        .bones
                        .get(i)
                        .filter(|b| b.ik.is_some())
                        .context("IK ボーンを選択してください")?
                        .name
                        .clone();
                    let state = k.ik.entry(name).or_insert(true);
                    *state = !*state;
                } else {
                    k.visible = !k.visible;
                }
                self.put_event(Lane::Switch(self.actor), Record::Switch(k));
            }
            ControlAction::Range => self.select_controls(self.start, self.last),
        }
        Ok(())
    }
    pub(super) fn clear_actor_control_selection(&mut self) {
        self.timeline
            .controls
            .pick
            .retain(|k, _| !matches!(k, Lane::Switch(_)));
        if matches!(self.timeline.controls.focus, Some(Lane::Switch(_))) {
            self.timeline.controls.focus = None;
        }
        if matches!(self.timeline.controls.active, Lane::Switch(_)) {
            self.timeline.controls.active = Lane::Shadow;
        }
    }
}
impl Document {
    pub(super) fn control_move(&mut self, drag: &mut ControlDrag, p: Vec2, area: Area) {
        if let Some(previous) = drag.shift {
            let delta = drag.grip.update(self, drag.limits, p.x - drag.anchor.x, area.w);
            if previous != delta {
                drag.shift = Some(delta);
                drag.conflict = self.control_shift_conflict(delta);
            }
            return;
        }
        let rows = self.lanes();
        let end = Vec2::new(area.w, rows.len() as f32 * ROW);
        let next = p.clamp(Vec2::ZERO, end);
        if next == drag.tip { return; }
        drag.tip = next;
        let a = drag.anchor.min(drag.tip);
        let b = drag.anchor.max(drag.tip);
        let mut inside = Pick::new();
        if drag.tip.distance_squared(drag.anchor) > 9. {
            for (i, lane) in rows.into_iter().enumerate() {
                let y = (i as f32 + 0.5) * ROW;
                if y < a.y || y > b.y { continue; }
                for f in lane.in_plot(self, area.w, a.x, b.x) {
                    let x = self.graph.x(f as f32, area.w);
                    if x >= a.x && x <= b.x {
                        inside.entry(lane).or_default().insert(f);
                    }
                }
            }
        }
        drag.selection.update_rows(&mut self.timeline.controls.pick, inside, None);
    }
    pub(super) fn control_shift_conflict(&self, delta: i32) -> Option<(Lane, u32)> {
        use crate::track::shift_conflict_in;
        if delta == 0 { return None; }
        for (&lane, selected) in &self.timeline.controls.pick {
            let hit = match lane {
                Lane::Shadow => shift_conflict_in(&self.scene.shadows, selected, delta, |k| k.frame),
                Lane::Gravity => shift_conflict_in(&self.physics.gravity, selected, delta, |k| k.frame),
                Lane::Switch(i) => self.scene.actors.get(i).and_then(|a|
                    shift_conflict_in(&a.motion.switches, selected, delta, |k| k.frame)),
            };
            if let Some(frame) = hit { return Some((lane, frame)); }
        }
        None
    }
    pub(super) fn control_end(&mut self, drag: ControlDrag, cancel: bool) -> Result<()> {
        if cancel {
            drag.selection.cancel_rows(&mut self.timeline.controls.pick, None);
            self.timeline.controls.active = drag.previous_lane;
        } else if drag.grip.deselect {
            let controls = &mut self.timeline.controls;
            if let Some(row) = controls.pick.get_mut(&controls.active) { row.remove(&drag.grip.frame); }
            controls.pick.retain(|_, row| !row.is_empty());
        } else if let Some(shift) = drag.shift
            && shift != 0
        {
            self.control_shift(shift, false)?
        }
        Ok(())
    }
}
impl Document {
    pub(crate) fn bone_flags(&self, t: &Target) -> &[u32] {
        if let Target::Bone(i, name) = t
            && let Some(a) = self.scene.actors.get(*i)
            && let Some(set) = a.motion.physics_off.get(name)
        {
            set
        } else {
            &[]
        }
    }
    // Integrate a track's physics flags into the same undo entry as its
    // key edits. Write after successful validation of all affected groups.
    pub(crate) fn record_flags(&mut self, target: &Target, mut next: Vec<u32>) {
        let Target::Bone(i, name) = target else {
            return;
        };
        next.sort_unstable();
        next.dedup();
        if next == self.bone_flags(target) {
            return;
        }
        if let Some(a) = self.scene.actors.get_mut(*i) {
            let prev = a.motion.physics_off.remove(name).unwrap_or_default();
            if !next.is_empty() {
                a.motion.physics_off.insert(name.clone(), next.clone());
            }
            let edits = &mut self.timeline.changes.flags;
            edits
                .entry(self.changed)
                .or_default()
                .push((*i, name.clone(), prev, next));
            while edits.len() > crate::edit::HISTORY_LIMIT {
                edits.pop_first();
            }
            self.sync_motion_flags(target);
        }
    }
    pub(crate) fn toggle_off(&mut self, off: bool) -> Result<()> {
        let mut chosen = self.current_keys();
        if chosen.is_empty()
            && self
                .target
                .frames_in(&self.scene, self.frame, self.frame)
                .1
                .contains(&self.frame)
        {
            chosen.insert(self.target.clone(), Selection::from([self.frame]));
        }
        ensure!(
            !chosen.is_empty() && chosen.keys().all(|k| matches!(k, Target::Bone(..))),
            "ボーンキーを選択してください"
        );
        let mut updates = Vec::new();
        for (target, frames) in chosen {
            let prev = self.bone_flags(&target);
            let mut next: Selection = prev.iter().copied().collect();
            if off {
                next.extend(frames)
            } else {
                next.retain(|t| !frames.contains(t))
            }
            let next = Vec::from_iter(next);
            if prev != next {
                updates.push((target, next))
            }
        }
        if !updates.is_empty() {
            self.commit(self.snapshot());
            for (target, next) in updates {
                self.record_flags(&target, next);
            }
        }
        Ok(())
    }
    pub(crate) fn commit_graph_drag(&mut self, before: crate::edit::Edit) {
        use crate::edit::HistoryAction;
        let prior_id = self.changed;
        // A vertical drag changes just the active axis. Moving the key in
        // time (even diagonally) also changes the time of every sibling axis.
        let action = if self.sel == before.selection { HistoryAction::KeyValue } else { HistoryAction::GraphMove };
        self.commit_graph_key(before);
        self.describe_edit(prior_id, action);
    }
    pub(crate) fn commit_graph_key(&mut self, mut before: crate::edit::Edit) {
        let prior_id = self.changed;
        // A live preview may have already painted the destination frames.
        // Only the edited track moved. Keep every other selected row intact.
        let pick = (self.timeline.mode == super::Mode::Overview).then(|| {
            let mut prior = self.sheet_pick();
            prior.keys.sync_track(&self.target, &before.selection);
            self.sync_graph_pick();
            prior
        });
        before.graph_selection = Some(self.sel.clone());
        if !self.clips.is_empty() && self.sel != before.selection {
            let map = before
                .selection
                .iter()
                .copied()
                .zip(self.sel.iter().copied())
                .collect::<BTreeMap<_, _>>();
            let target = self.target.clone();
            let destinations = self.sel.clone();
            self.map_clip_times(|t, f| {
                if *t == target {
                    map.get(&f).copied().or_else(|| (!destinations.contains(&f)).then_some(f))
                } else {
                    Some(f)
                }
            });
        }
        let flags = self.bone_flags(&self.target);
        let updated = (!flags.is_empty() && self.sel != before.selection).then(|| {
            let remap = before.selection.iter().zip(&self.sel).collect::<BTreeMap<_, _>>();
            flags.iter().filter_map(|f| remap.get(f).map(|v| **v)
                .or_else(|| (!self.sel.contains(f)).then_some(*f))).collect()
        });
        self.commit_keys(before);
        if let Some(updated) = updated {
            self.record_flags(&self.target.clone(), updated);
        }
        self.remember_retimed_pick(prior_id, pick);
    }
}
#[cfg(test)]
mod tests {
    use super::{ControlAction, Document, GravityKey, Lane, Selection, ShadowKey, Target};
    use crate::motion::{Actor, BoneKey, Motion};
    #[test]
    fn shadow_move_preserves_the_range_and_undo() -> anyhow::Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.scene.end = 30;
        d.last = 30;
        d.choose(Target::Light);
        d.register_shadow(Some(1), Some(8875.));
        d.mmd_keys = true;
        assert!(d.move_current_shadow(6.).is_err());
        d.seek(8);
        d.register_shadow(Some(2), Some(4900.));
        let count = d.undo.len();
        let original = d.scene.shadows.clone();
        for target in [-5., 1_000_001., f32::NAN] {
            assert!(d.move_current_shadow(target).is_err());
            assert_eq!(d.scene.shadows, original);
            assert_eq!((d.frame, d.undo.len()), (8, count));
        }
        d.move_current_shadow(52.)?;
        assert_eq!((d.frame, d.scene.end, d.last), (52, 52, 52));
        assert_eq!((d.scene.shadows[1].mode, d.panel_shadow_range()), (2, 4900.));
        assert_eq!(d.undo.len(), count + 1);
        d.history(false);
        assert_eq!((d.frame, d.scene.end, d.last), (8, 30, 30));
        assert_eq!(d.scene.shadows, original);
        d.history(true);
        assert_eq!(d.scene.shadows[1].frame, 52);
        Ok(())
    }

    #[test]
    fn shadow_panel_and_sheet_share_first_key_sampling_and_undo() {
        use crate::render::Shadows;
        let mut d = Document::new(crate::scene::blank(), None);
        d.scene.end = 30;
        d.choose(Target::Light);
        d.output.style.shadows = Shadows::Scene;
        assert_eq!(d.panel_shadow_range(), 8875.);
        assert!(d.scene.shadows.is_empty());
        d.sheet_event_record(Lane::Shadow, 0);
        assert_eq!(d.scene.shadows[0].mode, 1);
        d.mmd_keys = true;
        d.delete_current_shadow();
        assert_eq!(d.scene.shadows.len(), 1);
        d.seek(20);
        d.register_shadow(Some(2), Some(6125.));
        assert_eq!(d.panel_shadow_range(), 6125.);
        d.seek(10);
        assert_eq!((d.shadow_neighbor(false), d.shadow_neighbor(true)), (Some(0), Some(20)));
        assert_eq!(d.panel_shadow_range(), 8875.);
        d.output.style.shadows = Shadows::Soft;
        assert_eq!(d.panel_shadow_range(), 7500.);
        d.register_shadow(None, None);
        assert_eq!(d.scene.shadows[1].mode, 1);
        d.register_shadow(Some(0), None);
        assert_eq!(d.scene.shadows.len(), 3);
        assert_eq!(d.scene.shadows[1].mode, 0);
        d.delete_current_shadow();
        assert_eq!(d.scene.shadows.len(), 2);
        d.history(false);
        assert_eq!(d.scene.shadows[1].mode, 0);
        assert_eq!(d.scene.shadows[1].frame, 10);
    }
    #[test]
    fn transport_retains_event_focus_across_blank_frames() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.choose(Target::Camera);
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.scene.end = 100;
        d.physics.gravity = [7, 43].map(|frame| GravityKey {
            frame,
            acceleration: d.physics.acceleration,
            direction: d.physics.direction,
            noise: false,
            noise_strength: 0.,
        }).to_vec();
        d.sheet_focus(Lane::Gravity);
        d.scrub(7);
        assert_eq!(d.timeline.controls.pick[&Lane::Gravity], [7].into());
        d.scrub(8);
        assert!(d.timeline.controls.pick.is_empty());
        assert_eq!(d.timeline.controls.focus, Some(Lane::Gravity));
        d.jump(true);
        assert_eq!(d.frame, 43);
        assert_eq!(d.timeline.controls.pick[&Lane::Gravity], [43].into());
        assert!(d.sel.is_empty() && d.timeline.group.is_empty());
        d.timeline.mode = crate::sheet::Mode::Controls;
        d.jump(false);
        assert_eq!(d.frame, 7);
        d.jump(false);
        assert_eq!(d.frame, 0);
        assert!(d.timeline.controls.pick.is_empty());
    }
    #[test]
    fn disabled_physics_follows_the_key_and_undo() {
        let mut scene = crate::scene::blank();
        let name = "腕".to_string();
        let mut motion = Motion::default();
        motion.bones.insert(
            name.clone(),
            vec![BoneKey {
                frame: 12,
                ..Default::default()
            }],
        );
        let mut model = crate::model::Model::default();
        model.bones.push(crate::model::Bone {
            name: name.clone(),
            ..Default::default()
        });
        scene.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.timeline.mode = crate::sheet::Mode::Graph;
        let target = Target::Bone(0, name);
        d.choose(target.clone());
        d.sel = Selection::from([12]);
        d.control_action(ControlAction::SetOff(true)).unwrap();
        d.remap_group(|f| f.checked_add(8)).unwrap();
        assert_eq!(d.bone_flags(&target), [20]);
        assert_eq!(d.keys().frames(), [20]);
        d.history(false);
        assert_eq!(d.bone_flags(&target), [12]);
        assert_eq!(d.keys().frames(), [12]);
        d.history(false);
        assert!(d.bone_flags(&target).is_empty());
        d.history(true);
        d.history(true);
        assert_eq!(d.bone_flags(&target), [20]);
    }
    #[test]
    fn selection_review_excludes_parent_only_and_preserves_selected_ik() -> anyhow::Result<()> {
        use std::collections::BTreeMap;
        use crate::transfer::{selection_category, selection_motion, selection_export::{Review, Choice}};
        use crate::motion::{ShadowKey, SwitchKey};
        let mut scene = crate::scene::blank();
        scene.actors.push(Actor {
            model: Default::default(),
            motion: Motion {
                switches: vec![
                    SwitchKey { frame: 3, parent_only: true, parents: Some(BTreeMap::new()), ..Default::default() },
                    SwitchKey { frame: 21, visible: true, parents: Some(BTreeMap::new()),
                        ik: [("補助IK".into(), false), ("123456789012345678901".into(), true)].into(),
                        ..Default::default() },
                    SwitchKey { frame: 42, ik: [("別のIK".into(), true)].into(), ..Default::default() },
                ],
                ..Default::default()
            },
            accessory: vec![],
        });
        scene.shadows = vec![ShadowKey { frame: 9, ..Default::default() }];
        let mut d = Document::new(scene, None);
        d.timeline.mode = crate::sheet::Mode::Controls;
        d.timeline.controls.pick.insert(Lane::Gravity, [1].into());
        d.timeline.controls.pick.insert(Lane::Switch(0), [3].into());
        assert!(Review::open(&d).is_err());
        d.timeline.controls.pick.insert(Lane::Shadow, [9].into());
        assert_eq!(selection_category(&d), Some(true));
        let mut scene_only = Review::open(&d)?;
        scene_only.choose(Choice::Camera(false));
        assert!(scene_only.camera && scene_only.skipped == 2);
        assert_eq!(scene_only.span().label(false), "9 F");
        d.timeline.controls.pick.insert(Lane::Switch(0), [3, 21].into());
        let mut review = Review::open(&d)?;
        assert!(review.omitted_ik && review.has_parents && review.include_ik);
        assert!(!Review::from_panel(&d)?.needs_ik_notice(&d));
        d.transfer.unassigned = true;
        let panel = Review::from_panel(&d)?;
        assert!(panel.needs_ik_notice(&d) && !panel.rebase);
        d.transfer.camera = true;
        assert!(!Review::from_panel(&d)?.needs_ik_notice(&d));
        d.transfer.camera = false;
        assert_eq!(review.extra_ik, ["補助IK".to_string()].into());
        assert_eq!(review.span().label(false), "21 F");
        d.transfer.unassigned = review.include_ik;
        d.transfer.rebase = review.rebase;
        let result = selection_motion(&d)?;
        assert_eq!(result.switches.len(), 1);
        let key = &result.switches[0];
        assert_eq!(key.frame, 0);
        assert!(key.parents.is_none());
        assert_eq!(key.ik, [("補助IK".into(), false)].into());
        review.choose(Choice::IncludeIk);
        d.transfer.unassigned = review.include_ik;
        assert!(selection_motion(&d)?.switches[0].ik.is_empty());
        assert_eq!(d.scene.actors[0].motion.switches[1].ik.len(), 2);
        Ok(())
    }
    #[test]
    fn cross_model_paste_keeps_unassigned_ik_off_matching_controllers() -> anyhow::Result<()> {
        use super::{Cmd, ControlCopy};
        use crate::{model::{Bone, Ik, Model}, motion::SwitchKey};
        let actor = |names: &[&str]| {
            let mut model = Model::default();
            for (target, name) in names.iter().enumerate() {
                model.bones.push(Bone {
                    name: (*name).into(),
                    ik: Some(target),
                    ..Default::default()
                });
                model.iks.push(Ik { target, ..Default::default() });
            }
            model.distinguish_channels();
            Actor { model, motion: Motion::default(), accessory: vec![] }
        };
        let mut scene = crate::scene::blank();
        scene.actors = vec![
            actor(&["足IK", "腕IK"]),
            actor(&["足IK", "補助IK", "腕IK", "腕IK"]),
        ];
        scene.actors[0].motion.switches.push(SwitchKey {
            frame: 8,
            visible: false,
            ik: [
                ("足IK".into(), false),
                ("腕IK".into(), false),
                ("補助IK".into(), false),
                ("補助IK〔未割当 IK〕".into(), true),
            ].into(),
            ..Default::default()
        });
        scene.actors[1].motion.switches.push(SwitchKey {
            frame: 24,
            visible: true,
            ik: [("補助IK".into(), true)].into(),
            ..Default::default()
        });
        let mut d = Document::new(scene, None);
        d.timeline.controls.pick.insert(Lane::Switch(0), Selection::from([8]));
        d.control_cmd(&Cmd::Copy)?;
        let shared = super::super::Clipboard::new(&d, true);
        let mut reopened_scene = crate::scene::blank();
        reopened_scene.actors.push(d.scene.actors[1].clone());
        reopened_scene.actors.push(d.scene.actors[0].clone());
        let reopened = Document::new(reopened_scene, None);
        assert!(shared.same_actor(&reopened, 0, 1));
        assert!(!shared.same_actor(&reopened, 0, 0));
        let clip = ControlCopy::capture(&d);
        d.actor = 1;
        d.frame = 24;
        let mut row = clip.events[&Lane::Switch(0)].clone();
        clip.protect_ik(&d, 0, &mut row);
        d.timeline.controls.copied = [(Lane::Switch(1), row)].into();
        d.control_cmd(&Cmd::Paste)?;
        let key = &d.scene.actors[1].motion.switches[0];
        assert!(!key.visible && !key.ik["足IK"] && key.ik["補助IK"]);
        assert!(key.ik["補助IK〔未割当 IK〕"] && !key.ik["補助IK〔未割当 IK〕′"]);
        assert!(!key.ik.contains_key("腕IK") && !key.ik["腕IK〔未割当 IK〕"]);
        assert!(!d.scene.actors[0].motion.switches[0].ik["補助IK"]);
        Ok(())
    }

    #[test]
    fn repeated_control_paste_keeps_selection_and_redo() -> anyhow::Result<()> {
        use super::Cmd;
        use crate::motion::SwitchKey;
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.timeline.mode = crate::sheet::Mode::Controls;
        d.actor = 0;
        d.scene.end = 100;
        // Only the shadow already matches. The other two rows must still paste.
        d.scene.shadows = [10, 40].map(|frame| ShadowKey {
            frame,
            mode: 2,
            distance: 0.018,
        }).to_vec();
        d.physics.gravity = vec![GravityKey {
            frame: 11,
            acceleration: 5.,
            ..d.physics.sample(0.)
        }];
        d.scene.actors[0].motion.switches = vec![SwitchKey {
            frame: 12,
            visible: false,
            ik: [("補助IK".into(), false)].into(),
            ..Default::default()
        }];
        d.select_controls(10, 12);
        d.control_cmd(&Cmd::Copy)?;
        d.frame = 40;
        d.control_cmd(&Cmd::Paste)?;
        assert_eq!(d.undo.len(), 1);
        assert_eq!(d.physics.gravity[1].frame, 41);
        assert_eq!(d.scene.actors[0].motion.switches[1].frame, 42);
        let revision = d.changed;
        d.set_range(3, 60);
        d.history(false);
        d.timeline.controls.pick.clear();
        d.frame = 40;
        d.control_cmd(&Cmd::Paste)?;
        assert_eq!(d.changed, revision);
        assert_eq!((d.undo.len(), d.redo.len()), (1, 1));
        for (lane, frame) in [(Lane::Shadow, 40), (Lane::Gravity, 41), (Lane::Switch(0), 42)] {
            assert_eq!(d.timeline.controls.pick[&lane], Selection::from([frame]));
        }
        d.history(true);
        assert_eq!((d.start, d.last), (3, 60));
        d.history(false);
        d.history(false);
        assert_eq!(d.scene.shadows.len(), 2);
        assert_eq!(d.physics.gravity.len(), 1);
        assert_eq!(d.scene.actors[0].motion.switches.len(), 1);
        for (lane, frame) in [(Lane::Shadow, 10), (Lane::Gravity, 11), (Lane::Switch(0), 12)] {
            assert_eq!(d.timeline.controls.pick[&lane], Selection::from([frame]));
        }
        Ok(())
    }
    #[test]
    fn control_paste_replaces_exact_hits_and_preserves_switch_fields() -> anyhow::Result<()> {
        use super::Cmd;
        use crate::motion::SwitchKey;
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.timeline.mode = crate::sheet::Mode::Controls;
        d.actor = 0;
        d.scene.shadows = [10, 40].map(|frame| ShadowKey {
            frame,
            mode: if frame == 10 { 2 } else { 1 },
            distance: 0.018,
        }).to_vec();
        d.physics.gravity = [11, 41].map(|frame| GravityKey {
            frame,
            acceleration: if frame == 11 { 5. } else { 9. },
            ..d.physics.sample(0.)
        }).to_vec();
        d.scene.actors[0].motion.switches = vec![
            SwitchKey {
                frame: 12,
                visible: false,
                ik: [("補助IK".into(), false)].into(),
                ..Default::default()
            },
            SwitchKey {
                frame: 42,
                visible: true,
                ik: [("足IK".into(), true)].into(),
                parents: Some(Default::default()),
                ..Default::default()
            },
        ];
        d.select_controls(10, 12);
        d.control_cmd(&Cmd::Copy)?;
        d.frame = 40;
        assert!(d.plan_paste_events(40, 10, false).is_err());
        assert!(d.undo.is_empty());
        d.control_cmd(&Cmd::Paste)?;
        assert_eq!(d.scene.shadows[1].mode, 2);
        assert_eq!(d.physics.gravity[1].acceleration, 5.);
        let key = &d.scene.actors[0].motion.switches[1];
        assert!(!key.visible && !key.ik["補助IK"] && key.ik["足IK"]);
        assert_eq!(key.parents, Some(Default::default()));
        d.history(false);
        assert_eq!(d.scene.shadows[1].mode, 1);
        assert_eq!(d.physics.gravity[1].acceleration, 9.);
        let old = &d.scene.actors[0].motion.switches[1];
        assert!(old.visible && !old.ik.contains_key("補助IK"));
        Ok(())
    }

    #[test]
    fn pasted_release_is_checked_at_later_parent_changes() -> anyhow::Result<()> {
        use super::Cmd;
        use crate::motion::{ParentLink, SwitchKey};
        let mut scene = crate::scene::blank();
        let mut model = crate::model::Model::default();
        model.bones.push(crate::model::Bone {
            name: "root".into(),
            ..Default::default()
        });
        scene.actors = vec![
            Actor {
                model,
                motion: Motion::default(),
                accessory: vec![]
            };
            3
        ];
        let event = |frame, target: Option<usize>| SwitchKey {
            frame,
            visible: true,
            parent_only: true,
            parents: Some(
                target
                    .map(|i| {
                        (
                            -1,
                            ParentLink {
                                parent: Some((i, 0)),
                                ..Default::default()
                            },
                        )
                    })
                    .into_iter()
                    .collect(),
            ),
            ..Default::default()
        };
        scene.actors[0].motion.switches = vec![event(10, Some(1)), event(15, None)];
        scene.actors[1].motion.switches = vec![event(54, Some(2))];
        let mut d = Document::new(scene, None);
        d.timeline
            .controls
            .pick
            .insert(Lane::Switch(0), Selection::from([10]));
        d.control_cmd(&Cmd::Copy)?;
        d.actor = 2;
        d.frame = 48;
        assert!(d.control_cmd(&Cmd::Paste).is_err());
        assert!(d.undo.is_empty() && d.scene.actors[2].motion.switches.is_empty());
        d.timeline
            .controls
            .pick
            .insert(Lane::Switch(0), Selection::from([10, 15]));
        d.control_cmd(&Cmd::Copy)?;
        d.control_cmd(&Cmd::Paste)?;
        assert_eq!(Lane::Switch(2).times(&d), [48, 53]);
        assert_eq!(Lane::Switch(2).times_in(&d, 49, 53), (2, vec![53]));
        d.timeline
            .controls
            .pick
            .insert(Lane::Switch(2), Selection::from([53]));
        assert!(d.control_shift(3, false).is_err());
        assert_eq!(Lane::Switch(2).times(&d), [48, 53]);
        Ok(())
    }
    #[test]
    fn unarmed_camera_and_accessory_leave_the_other_tracks_pending() -> anyhow::Result<()> {
        use crate::motion::AccessoryKey;
        let mut scene = crate::test_scene::scene();
        let prop = scene.actors.len();
        scene.actors.push(Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: vec![AccessoryKey { opacity: 1., scale: 1., ..Default::default() }],
        });
        let mut d = Document::new(scene, None);
        d.seek(15);
        d.choose(Target::Face(0, "あ".into()));
        d.stage_face(0.75);
        d.draft.accessories.insert(prop, AccessoryKey {
            frame: 15, opacity: 0.25, scale: 1., ..Default::default()
        });
        for target in [Target::Camera, Target::Accessory(prop)] {
            d.choose(target.clone());
            d.sync_recording();
            assert_eq!(d.recording_count(), 1);
            assert_eq!(d.record_scene_group()?, None);
            d.record_active_track()?;
            assert!(target.has_key(&d.scene, 15));
            assert_eq!(d.draft.faces[&(0, "あ".into())], 0.75);
        }
        assert_eq!(d.draft_count(), 1);
        assert!(!Target::Face(0, "あ".into()).has_key(&d.scene, 15));
        assert_eq!(d.scene.actors[prop].accessory[1].opacity, 0.25);
        Ok(())
    }
    #[test]
    fn scene_record_drafts_merge_armed_accessory_and_undo_together() -> anyhow::Result<()> {
        use super::RecordTarget::*;
        use crate::{
            model::{Bone, Morph},
            motion::AccessoryKey,
            track::Keys,
        };
        let mut scene = crate::scene::blank();
        let mut model = crate::model::Model::default();
        model.bones.push(Bone {
            name: "腕".into(),
            ..Default::default()
        });
        model.morphs.push(Morph {
            name: "笑い".into(),
            ..Default::default()
        });
        let mut motion = Motion::default();
        let original = BoneKey {
            frame: 21,
            pos: glam::Vec3::Y,
            curves: [[10, 20, 90, 110]; 4],
            ..Default::default()
        };
        motion.bones.insert("腕".into(), vec![original.clone()]);
        scene.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        scene.actors.push(Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: vec![AccessoryKey {
                scale: 1.,
                opacity: 1.,
                ..Default::default()
            }],
        });
        let mut d = Document::new(scene, None);
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.draft.manual = true;
        d.seek(21);
        d.choose(Target::Bone(0, "腕".into()));
        let moved = BoneKey {
            pos: glam::Vec3::X,
            rot: glam::Quat::from_rotation_y(0.4),
            ..original.clone()
        };
        d.stage_bone(&Keys::Bone(vec![moved.clone()]));
        d.choose(Target::Face(0, "笑い".into()));
        d.stage_face(0.7);
        d.choose(Target::Accessory(1));
        let prop = AccessoryKey {
            frame: 21,
            parent: Some((0, 0)),
            pos: glam::Vec3::Y,
            rotation: glam::Vec3::Z,
            scale: 0.5,
            opacity: 0.8,
            shadow: true,
            ..Default::default()
        };
        d.stage_accessory(&Keys::Accessory(vec![prop.clone()]));
        d.choose(Target::Camera);
        for t in [Light, Shadow, Gravity, Accessory(1)] {
            d.arm_target(Some(t))?;
        }
        assert_eq!(d.recording_count(), 7);
        assert_eq!(d.record_scene_group()?, Some(7));
        assert!(d.draft.manual && !d.has_drafts());
        assert_eq!(d.timeline.group_count(), 7);
        assert_eq!(d.undo.len(), 1);
        let check = |d: &Document| {
            assert_eq!(d.scene.actors[0].motion.bones["腕"], [moved.clone()]);
            assert_eq!(d.scene.actors[0].motion.faces["笑い"][0].value, 0.7);
            assert_eq!(d.scene.actors[1].accessory.len(), 2);
            let actual = &d.scene.actors[1].accessory[1];
            assert_eq!(actual.frame, prop.frame);
            assert_eq!(actual.parent, prop.parent);
            assert_eq!(actual.pos, prop.pos);
            assert_eq!(actual.rotation, prop.rotation);
            assert_eq!(actual.scale, prop.scale);
            assert_eq!(actual.opacity, prop.opacity);
            assert_eq!(actual.shadow, prop.shadow);
            assert!(d.scene.camera.iter().any(|k| k.frame == 21));
            assert!(d.scene.lights.iter().any(|k| k.frame == 21));
            assert!(d.scene.shadows.iter().any(|k| k.frame == 21));
            assert!(d.physics.gravity.iter().any(|k| k.frame == 21));
        };
        check(&d);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.bones["腕"], [original]);
        assert!(
            Target::Face(0, "笑い".into())
                .read(&d.scene)
                .frames()
                .is_empty()
        );
        assert_eq!(d.scene.actors[1].accessory.len(), 1);
        assert!(!d.scene.camera.iter().any(|k| k.frame == 21));
        assert!(!d.scene.lights.iter().any(|k| k.frame == 21));
        assert!(!d.scene.shadows.iter().any(|k| k.frame == 21));
        assert!(!d.physics.gravity.iter().any(|k| k.frame == 21));
        d.history(true);
        check(&d);
        Ok(())
    }
    #[test]
    fn scene_record_drafts_reject_invalid_parent_before_writing() -> anyhow::Result<()> {
        use super::RecordTarget::*;
        use crate::{motion::AccessoryKey, track::Keys};
        let mut scene = crate::scene::blank();
        let base = AccessoryKey {
            scale: 1.,
            opacity: 1.,
            ..Default::default()
        };
        scene.actors.push(Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: vec![base.clone()],
        });
        let mut d = Document::new(scene, None);
        d.seek(12);
        d.choose(Target::Accessory(0));
        let pending = AccessoryKey {
            frame: 12,
            parent: Some((4, 8)),
            ..base.clone()
        };
        d.stage_accessory(&Keys::Accessory(vec![pending.clone()]));
        d.arm_target(Some(Camera))?;
        d.arm_target(Some(Gravity))?;
        let changed = d.changed;
        assert!(d.record_scene_group().is_err());
        assert!(d.has_drafts());
        assert_eq!(d.draft.accessories[&0].parent, pending.parent);
        assert_eq!(d.draft.accessories[&0].frame, pending.frame);
        assert_eq!(d.scene.actors[0].accessory.len(), 1);
        assert_eq!(d.scene.actors[0].accessory[0].frame, base.frame);
        assert_eq!(d.scene.actors[0].accessory[0].parent, base.parent);
        assert!(!d.scene.camera.iter().any(|k| k.frame == 12));
        assert!(!d.physics.gravity.iter().any(|k| k.frame == 12));
        assert!(d.undo.is_empty());
        assert_eq!(d.changed, changed);
        d.draft.accessories.get_mut(&0).unwrap().parent = None;
        assert_eq!(d.record_scene_group()?, Some(3));
        Ok(())
    }
    #[test]
    fn scene_record_distinguishes_same_name_props_through_copy_paste_and_undo() -> anyhow::Result<()> {
        use super::RecordTarget::Accessory;
        use crate::sheet::{Filter, Mode};
        let mut scene = crate::scene::blank();
        for scale in [1.25, 2.5] {
            let mut prop = Actor {
                model: Default::default(),
                motion: Default::default(),
                accessory: vec![crate::motion::AccessoryKey { scale, opacity: 1., ..Default::default() }],
            };
            prop.model.name = "小物".into();
            scene.actors.push(prop);
        }
        let mut d = Document::new(scene, None);
        d.choose(Target::Camera);
        d.timeline.mode = Mode::Overview;
        d.timeline.filter = Filter::Keys;
        d.seek(18);
        for i in 0..2 {
            d.arm_target(Some(Accessory(i)))?;
        }
        assert_eq!(d.record_scene_group()?, Some(3));
        assert!(d.timeline.filter == Filter::Scene);
        assert_eq!(d.timeline.group_count(), 3);
        let labels = d.recording_menu();
        for i in 0..2 {
            let title = d.sheet_track_title(&Target::Accessory(i));
            assert_eq!(title, format!("{}   小物", i + 1));
            assert!(labels.iter().any(|(label, _)| label.ends_with(&title)));
        }
        assert_eq!(d.copy_group()?, 3);
        d.seek(33);
        d.paste_group(33)?;
        for (i, scale) in [1.25, 2.5].into_iter().enumerate() {
            assert!(d.scene.actors[i].accessory.iter().any(|k| k.frame == 33 && k.scale == scale));
        }
        assert!(d.scene.camera.iter().any(|k| k.frame == 33));
        d.history(false);
        assert!(!d.scene.camera.iter().any(|k| k.frame == 33));
        for prop in &d.scene.actors {
            assert_eq!(prop.accessory.iter().map(|k| k.frame).collect::<Vec<_>>(), [0, 18]);
        }
        Ok(())
    }

    #[test]
    fn scene_record_arms_five_tracks_and_undo_restores_each_one() -> anyhow::Result<()> {
        use super::RecordTarget::*;
        let mut scene = crate::scene::blank();
        scene.actors.push(Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: vec![crate::motion::AccessoryKey {
                scale: 1.5,
                opacity: 0.6,
                ..Default::default()
            }],
        });
        let mut d = Document::new(scene, None);
        d.choose(Target::Camera);
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.seek(31);
        for t in [Light, Shadow, Gravity, Accessory(0)] {
            d.arm_target(Some(t))?;
        }
        assert_eq!(d.record_scene_group()?, Some(5));
        assert_eq!(d.timeline.group_count(), 5);
        assert_eq!(d.undo.len(), 1);
        assert!(d.scene.camera.iter().any(|k| k.frame == 31));
        assert!(d.scene.lights.iter().any(|k| k.frame == 31));
        assert!(d.scene.shadows.iter().any(|k| k.frame == 31));
        assert!(d.physics.gravity.iter().any(|k| k.frame == 31));
        assert!(
            d.scene.actors[0]
                .accessory
                .iter()
                .any(|k| k.frame == 31 && k.scale == 1.5 && k.opacity == 0.6)
        );
        d.history(false);
        assert!(!d.scene.camera.iter().any(|k| k.frame == 31));
        assert!(!d.scene.lights.iter().any(|k| k.frame == 31));
        assert!(!d.scene.shadows.iter().any(|k| k.frame == 31));
        assert!(!d.physics.gravity.iter().any(|k| k.frame == 31));
        assert_eq!(d.scene.actors[0].accessory.len(), 1);
        assert_eq!(d.timeline.group_count(), 0);
        assert!(d.sel.is_empty());
        d.history(true);
        assert_eq!(d.timeline.group_count(), 5);
        d.remap_group(|f| f.checked_add(4))?;
        assert!(d.scene.camera.iter().any(|k| k.frame == 35));
        assert!(d.scene.shadows.iter().any(|k| k.frame == 35));
        assert!(d.physics.gravity.iter().any(|k| k.frame == 35));
        assert!(d.scene.actors[0].accessory.iter().any(|k| k.frame == 35));
        d.history(false);
        assert!(d.scene.shadows.iter().any(|k| k.frame == 31));
        assert!(d.scene.camera.iter().any(|k| k.frame == 31));
        assert!(d.step_record_target(1));
        assert_eq!(d.target, Target::Light);
        assert_eq!(d.recording_count(), 1);
        Ok(())
    }
    #[test]
    fn gravity_reset_scopes_to_scene_or_current_frame_and_undo() {
        let mut d = Document::new(crate::scene::blank(), None);
        d.scene.end = 60;
        d.frame = 12;
        d.physics.mode = crate::physics::Mode::Trace;
        d.physics.seed = -123;
        d.physics.hz = 120;
        d.physics.floor = false;
        d.physics.acceleration = 3.;
        d.physics.direction = glam::Vec3::X;
        d.physics.noise = true;
        d.physics.noise_strength = 5.;
        let before = d.physics.clone();
        let default = crate::physics::Options::default().sample(0.);
        d.reset_gravity();
        assert_eq!(d.physics.sample(0.), default);
        assert!(d.physics.gravity.is_empty());
        assert_eq!((d.physics.seed, d.physics.hz, d.physics.floor), (-123, 120, false));
        assert_eq!(d.physics.mode, before.mode);
        d.history(false);
        assert_eq!(d.physics, before);

        let start = before.sample(0.);
        d.physics.gravity = vec![start, GravityKey { frame: 24, ..start }];
        let keyed = d.physics.clone();
        let mut expected = keyed.clone();
        expected.gravity.insert(1, GravityKey { frame: 12, ..default });
        d.reset_gravity();
        d.reset_gravity();
        assert_eq!(d.physics, expected);
        d.history(false);
        assert_eq!(d.physics, keyed);
    }
    #[test]
    fn panel_gravity_follows_interpolation_and_edits_the_current_key() {
        let mut d = Document::new(crate::scene::blank(), None);
        d.scene.end = 60;
        d.frame = 20;
        d.physics.acceleration = 4.;
        d.record_panel_gravity();
        d.edit_panel_gravity(|g| g.acceleration = 10.);
        d.seek(10);
        assert_eq!(d.adjacent_gravity_frame(false), Some(0));
        assert_eq!(d.adjacent_gravity_frame(true), Some(20));
        assert_eq!(d.panel_gravity().acceleration, 7.);
        d.record_panel_gravity();
        assert_eq!(d.physics.gravity[1].acceleration, 7.);
        d.edit_panel_gravity(|g| g.noise = true);
        assert!(d.panel_gravity().noise);
        assert_eq!(d.physics.gravity.len(), 3);
        assert_eq!(d.physics.acceleration, 4.);
        assert_eq!(d.physics.gravity[2].acceleration, 10.);
        assert!(!d.physics.gravity[2].noise);
        d.history(false);
        assert!(!d.panel_gravity().noise);
        d.seek(0);
        assert_eq!(d.adjacent_gravity_frame(false), None);
        d.seek(20);
        assert_eq!(d.adjacent_gravity_frame(true), None);
    }
    #[test]
    fn panel_first_gravity_key_undo_redo_preserves_initial_settings() {
        let mut d = Document::new(crate::scene::blank(), None);
        d.scene.end = 60;
        d.frame = 18;
        d.physics.acceleration = 3.5;
        d.physics.direction = glam::Vec3::X;
        d.physics.noise = true;
        d.physics.noise_strength = 2.;
        let initial = d.physics.sample(0.);
        let keyed = [
            initial,
            GravityKey {
                frame: 18,
                ..initial
            },
        ];
        d.record_panel_gravity();
        assert_eq!(d.physics.gravity, keyed);
        assert_eq!(d.undo.len(), 1);
        assert_eq!(d.timeline.controls.pick[&Lane::Gravity], Selection::from([18]));
        d.record_panel_gravity();
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        assert!(d.physics.gravity.is_empty());
        assert!(d.timeline.controls.pick.is_empty());
        assert_eq!(d.physics.sample(0.), initial);
        d.history(true);
        assert_eq!(d.physics.gravity, keyed);
    }
    #[test]
    fn control_marquee_subtracts_and_restores_only_enclosed_keys() {
        use super::{Area, ControlDrag, Pick, ROW, RULER, Vec2};
        let mut d = Document::new(crate::scene::blank(), None);
        d.timeline.mode = crate::sheet::Mode::Controls;
        d.graph.left = 0.;
        d.graph.span = 100.;
        d.scene.shadows = [10, 20].map(|frame| ShadowKey { frame, ..Default::default() }).into();
        let before = Pick::from([
            (Lane::Shadow, Selection::from([10, 20])),
            (Lane::Gravity, Selection::from([10])),
        ]);
        d.timeline.controls.pick = before.clone();
        let anchor = Vec2::new(28., ROW * 0.5 + 9.);
        let mut drag = ControlDrag {
            anchor, tip: anchor, selection: super::Marquee::Remove(Pick::new()), shift: None,
            grip: super::KeyGrip::new(0, false), previous_lane: Lane::Shadow,
            limits: None, conflict: None,
        };
        let area = Area { w: 400., h: RULER + ROW * 2., ..Default::default() };
        let end = Vec2::new(45., ROW * 0.5 - 5.);
        d.control_move(&mut drag, end, area);
        assert_eq!(d.timeline.controls.pick[&Lane::Shadow], Selection::from([20]));
        assert_eq!(d.timeline.controls.pick[&Lane::Gravity], Selection::from([10]));
        d.control_move(&mut drag, anchor + Vec2::new(5., 0.), area);
        assert_eq!(d.timeline.controls.pick, before);
        d.control_move(&mut drag, end, area);
        d.control_end(drag, false).unwrap();
        assert_eq!(d.timeline.controls.pick[&Lane::Shadow], Selection::from([20]));
        assert_eq!(Lane::Shadow.times(&d), [10, 20]);
        assert!(d.undo.is_empty());
    }

    #[test]
    fn control_drag_conflicts_protect_all_rows_and_valid_moves_undo_together() {
        use super::{Area, ControlDrag, Pick, Vec2};
        let mut d = Document::new(crate::scene::blank(), None);
        d.timeline.mode = crate::sheet::Mode::Controls;
        d.scene.end = 60;
        d.graph.span = 100.;
        d.scene.shadows = [10, 20].map(|frame| ShadowKey { frame, mode: 2, distance: 0.015 }).into();
        d.physics.gravity = vec![GravityKey {
            frame: 10, acceleration: 13., direction: d.physics.direction, noise: true, noise_strength: 0.1,
        }];
        let before = Pick::from([
            (Lane::Shadow, Selection::from([10])),
            (Lane::Gravity, Selection::from([10])),
        ]);
        d.timeline.controls.pick = before.clone();
        let make_drag = |d: &Document| ControlDrag {
            anchor: Vec2::new(40., 12.), tip: Vec2::ZERO,
            selection: super::Marquee::Replace(before.clone()), shift: Some(0),
            grip: super::KeyGrip::new(10, false), previous_lane: Lane::Shadow,
            limits: d.sheet_limits(), conflict: None,
        };
        let area = Area { w: 400., h: 120., ..Default::default() };
        let mut drag = make_drag(&d);
        d.control_move(&mut drag, Vec2::new(-90., 12.), area);
        assert_eq!(drag.shift, Some(-10));
        d.control_move(&mut drag, Vec2::new(320., 12.), area);
        assert_eq!(drag.shift, Some(50));
        d.control_move(&mut drag, Vec2::new(80., 12.), area);
        assert_eq!(drag.conflict, Some((Lane::Shadow, 20)));
        d.control_end(drag, false).unwrap();
        assert_eq!(Lane::Shadow.times(&d), [20]);
        assert_eq!(d.scene.shadows[0].mode, 2);
        assert_eq!(Lane::Gravity.times(&d), [20]);
        d.history(false);
        assert_eq!(Lane::Shadow.times(&d), [10, 20]);
        assert_eq!(Lane::Gravity.times(&d), [10]);
        assert_eq!(d.timeline.controls.pick, before);
        assert!(d.undo.is_empty());
        let mut drag = make_drag(&d);
        d.control_move(&mut drag, Vec2::new(60., 12.), area);
        assert!(drag.conflict.is_none());
        d.control_end(drag, false).unwrap();
        assert_eq!(Lane::Shadow.times(&d), [15, 20]);
        assert_eq!(Lane::Gravity.times(&d), [15]);
        assert_eq!(d.physics.gravity[0].acceleration, 13.);
        assert_eq!(d.scene.shadows[0].mode, 2);
        assert_eq!(d.undo.len(), 1);
        let moved = d.timeline.controls.pick.clone();
        d.timeline.controls.pick.clear();
        d.history(false);
        assert_eq!(Lane::Shadow.times(&d), [10, 20]);
        assert_eq!(Lane::Gravity.times(&d), [10]);
        assert_eq!(d.timeline.controls.pick, before);
        d.history(true);
        assert_eq!(d.timeline.controls.pick, moved);
        assert_eq!(d.time_field_count(), 2);
        d.history(false);
        d.timeline.controls.pick.insert(Lane::Shadow, Selection::from([10, 20]));
        assert_eq!(d.control_shift_conflict(10), None);
    }

    #[test]
    fn image_and_gravity_controls_retime_as_one_edit() {
        let mut d = Document::new(crate::scene::blank(), None);
        d.timeline.mode = crate::sheet::Mode::Controls;
        d.frame = 10;
        d.gravity_key(true);
        d.frame = 20;
        d.set_shadow(ShadowKey {
            frame: 20,
            mode: 2,
            distance: 0.018,
        });
        d.select_controls(0, 25);
        d.nudge_selection(7).unwrap();
        assert_eq!((d.frame, d.time_field_count()), (17, 2));
        assert_eq!(Lane::Gravity.times(&d), [17]);
        assert_eq!(Lane::Shadow.times(&d), [27]);
        d.history(false);
        assert_eq!(Lane::Gravity.times(&d), [10]);
        assert_eq!(Lane::Shadow.times(&d), [20]);
    }
}
// WPF SceneRecording groups only scene-wide channels and accessories.
// The owner is reset when focus changes. Individual insertions, including
// double-clicks in the graph, stay local to the clicked lane.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[derive(serde::Serialize,serde::Deserialize)]
pub(crate) enum RecordTarget {
    Camera,
    Light,
    Shadow,
    Gravity,
    Accessory(usize),
}
impl RecordTarget {
    fn track(self) -> Option<Target> {
        match self {
            Self::Camera => Some(Target::Camera),
            Self::Light => Some(Target::Light),
            Self::Accessory(i) => Some(Target::Accessory(i)),
            _ => None,
        }
    }
    pub(super) fn from_track(t: &Target) -> Option<Self> {
        match t {
            Target::Camera => Some(Self::Camera),
            Target::Light => Some(Self::Light),
            Target::Accessory(i) => Some(Self::Accessory(*i)),
            _ => None,
        }
    }
    fn available(self, d: &Document) -> bool {
        match self {
            Self::Accessory(i) => d
                .scene
                .actors
                .get(i)
                .is_some_and(|a| !a.accessory.is_empty()),
            _ => true,
        }
    }
}
#[derive(Default)]
pub(super) struct Recording {
    owner: Option<RecordTarget>,
    extra: std::collections::BTreeSet<RecordTarget>,
}
impl Document {
    fn recording_owner(&self) -> Option<RecordTarget> {
        if self.timeline.mode == super::Mode::Overview
            && let Some(lane) = self.timeline.controls.focus
        {
            return lane.recording_target();
        }
        if self.timeline.mode == super::Mode::Controls {
            return match self.timeline.controls.active {
                Lane::Shadow => Some(RecordTarget::Shadow),
                Lane::Gravity => Some(RecordTarget::Gravity),
                Lane::Switch(_) => None,
            };
        }
        RecordTarget::from_track(&self.target).filter(|v| v.available(self))
    }
    pub(super) fn sync_recording(&mut self) {
        let owner = self.recording_owner();
        let record = &mut self.timeline.recording;
        if owner != record.owner {
            record.extra.clear();
            record.owner = owner;
        }
        record.extra.retain(|item| match item {
            RecordTarget::Accessory(i) => self
                .scene
                .actors
                .get(*i)
                .is_some_and(|a| !a.accessory.is_empty()),
            _ => true,
        });
    }
    // The row counter describes the scene tracks armed by the user. The
    // register action can additionally include uncommitted pose channels.
    pub(super) fn armed_row_count(&self) -> usize {
        let Some(owner) = self.recording_owner() else {
            return 0;
        };
        let record = &self.timeline.recording;
        if record.owner == Some(owner) { 1 + record.extra.len() } else { 1 }
    }

    pub(crate) fn recording_count(&self) -> usize {
        let Some(owner) = self.recording_owner() else {
            return 0;
        };
        let extra = (self.timeline.recording.owner == Some(owner))
            .then_some(&self.timeline.recording.extra);
        let mut count = 1 + extra.map_or(0, |set| set.len());
        if count > 1 && self.has_drafts() {
            count += self.draft.changes.len() + self.draft.faces.len();
            count += self
                .draft
                .accessories
                .keys()
                .filter(|&&i| {
                    let item = RecordTarget::Accessory(i);
                    item != owner && !extra.is_some_and(|set| set.contains(&item))
                })
                .count();
        }
        count
    }
    pub(crate) fn arrows_step_bones(&self) -> bool {
        !self.control_row_active()
            && (self.mmd_keys || matches!(self.target, Target::Bone(..)))
    }
    pub(crate) fn arrows_step_recording(&self) -> bool {
        self.mmd_keys && self.arrows_step_bones() && self.recording_owner().is_some()
    }
    pub(crate) fn step_record_target(&mut self, delta: i32) -> bool {
        let Some(owner) = self.recording_owner() else {
            return false;
        };
        if self.has_drafts() {
            return true;
        }
        let mut targets = vec![RecordTarget::Camera, RecordTarget::Light];
        let lanes = self.sheet_lanes();
        targets.extend(lanes.iter().filter_map(|l| l.recording_target()));
        targets.extend(
            self.scene.actors.iter().enumerate().filter_map(|(i, a)| {
                (!a.accessory.is_empty()).then_some(RecordTarget::Accessory(i))
            }),
        );
        let Some(i) = targets.iter().position(|&t| t == owner) else {
            return false;
        };
        let next = targets[i
            .saturating_add_signed(delta as isize)
            .min(targets.len() - 1)];
        if next == owner {
            return true;
        }
        self.timeline.controls.pick.clear();
        self.set_group(Default::default());
        if let Some(target) = next.track() {
            self.pick_sheet(target);
        } else if let Some(&lane) = lanes.iter().find(|l| l.recording_target() == Some(next)) {
            self.sheet_focus(lane);
        }
        self.sync_recording();
        if self.timeline.mode == super::Mode::Overview {
            let mut rows = self.row_targets();
            if next.track().is_some_and(|t| !rows.contains(&t)) {
                self.timeline.filter = super::Filter::Scene;
                rows = self.row_targets();
            }
            let lanes = self.sheet_lanes();
            let row = (0..rows.len() + lanes.len()).find(|&i| {
                let (t, e) = super::split_row(&rows, &lanes, i);
                t.and_then(RecordTarget::from_track)
                    .or_else(|| e.and_then(|v| v.recording_target()))
                    == Some(next)
            });
            self.timeline.scroll = row.unwrap_or(0).saturating_sub(2);
        }
        true
    }
    pub(super) fn armed(&self, item: RecordTarget) -> bool {
        self.recording_owner().is_some_and(|owner| {
            owner == item
                || self.timeline.recording.owner == Some(owner)
                    && self.timeline.recording.extra.contains(&item)
        })
    }
    pub(super) fn arm_target(&mut self, choice: Option<RecordTarget>) -> Result<()> {
        self.sync_recording();
        let owner = self
            .timeline
            .recording
            .owner
            .context("シーンの記録対象を選択してください")?;
        if let Some(item) = choice {
            ensure!(item.available(self), "対象のアクセサリがありません");
            if item != owner {
                let extra = &mut self.timeline.recording.extra;
                if !extra.remove(&item) {
                    extra.insert(item);
                }
            }
        } else {
            self.timeline.recording.extra.clear();
        }
        Ok(())
    }
    pub(super) fn recording_menu(&self) -> Vec<(String, RecordTarget)> {
        use RecordTarget::*;
        let mut choices = vec![Camera, Light, Shadow, Gravity];
        choices.extend(
            self.scene
                .actors
                .iter()
                .enumerate()
                .filter_map(|(i, a)| (!a.accessory.is_empty()).then_some(Accessory(i))),
        );
        let mut rows = vec![];
        for item in choices {
            let label = match item {
                Shadow => if self.english_ui {
                    "Self shadow"
                } else {
                    "セルフ影"
                }
                .to_owned(),
                Gravity => if self.english_ui { "Gravity" } else { "重力" }.to_owned(),
                _ => self.sheet_track_title(&item.track().unwrap()),
            };
            rows.push((label, item));
        }
        rows
    }
    pub(crate) fn validate_recording_drafts(&self) -> Result<()> {
        let draft = &self.draft;
        ensure!(
            draft.frame == self.frame,
            "未登録の変更が別のフレームにあります"
        );
        self.validate_bone_drafts(None)?;
        let mut owner = None;
        let mut names = std::collections::HashSet::<&str>::new();
        for ((i, name), value) in &draft.faces {
            let actor = self.scene.actors.get(*i).context("表情のモデルが見つかりません")?;
            let valid = if draft.faces.len() <= 2 {
                actor.model.morphs.iter().any(|m| m.name == *name)
            } else {
                if owner != Some(*i) {
                    owner = Some(*i);
                    names.clear();
                    names.extend(actor.model.morphs.iter().map(|m| m.name.as_str()));
                }
                names.contains(name.as_str())
            };
            ensure!(valid, "未登録の表情「{name}」が見つかりません");
            ensure!(value.is_finite(), "表情「{name}」の未登録の値を確認してください");
        }
        for (&i, key) in &draft.accessories {
            self.validate_accessory_draft(i, key)?;
        }
        Ok(())
    }
    pub(crate) fn validate_bone_drafts(&self, only: Option<usize>) -> Result<()> {
        // Draft keys are ordered by actor. Resolve a whole selection in one
        // pass through its skeleton, keeping the single-bone case allocation free.
        let mut owner = None;
        let mut names = std::collections::HashSet::<&str>::new();
        for ((i, name), key) in &self.draft.changes {
            if only.is_some_and(|wanted| *i != wanted) { continue; }
            let actor = self.scene.actors.get(*i).context("ボーンのモデルが見つかりません")?;
            let valid = if self.draft.changes.len() <= 2 {
                actor.model.bones.iter().any(|b| b.name == *name)
            } else {
                if owner != Some(*i) {
                    owner = Some(*i);
                    names.clear();
                    names.extend(actor.model.bones.iter().map(|b| b.name.as_str()));
                }
                names.contains(name.as_str())
            };
            ensure!(
                valid,
                "未登録のボーン「{name}」が見つかりません"
            );
            ensure!(
                key.frame == self.frame
                    && key.pos.is_finite()
                    && key.rot.is_finite()
                    && key.rot.length_squared() > 0.,
                "ボーン「{name}」の未登録の値を確認してください"
            );
        }
        Ok(())
    }
    pub(crate) fn validate_accessory_draft(&self, i: usize, key: &crate::motion::AccessoryKey) -> Result<()> {
        ensure!(
            RecordTarget::Accessory(i).available(self),
            "未登録のアクセサリが見つかりません"
        );
        ensure!(
            key.frame == self.frame
                && key.pos.is_finite()
                && key.rotation.is_finite()
                && key.scale.is_finite()
                && key.opacity.is_finite(),
            "アクセサリの未登録の値を確認してください"
        );
        if let Some((parent, bone)) = key.parent {
            ensure!(
                parent != i
                    && self
                        .scene
                        .actors
                        .get(parent)
                        .is_some_and(|a| bone < a.model.bones.len()),
                "未登録のアクセサリの親ボーンが見つかりません"
            );
        }
        Ok(())
    }
    pub(super) fn record_scene_group(&mut self) -> Result<Option<usize>> {
        // Validate every pending change before consuming the draft or writing
        // a key. History must contain the original row exactly once, including
        // accessories that are both armed and manually posed.
        let current = self.recording_owner();
        if current.is_some() && self.timeline.recording.owner == current {
            ensure!(
                self.timeline
                    .recording
                    .extra
                    .iter()
                    .all(|item| item.available(self)),
                "記録対象のアクセサリが見つかりません"
            );
        }
        self.sync_recording();
        let Some(owner) = self.timeline.recording.owner else {
            return Ok(None);
        };
        // Without an explicitly armed second track, Enter targets the current
        // row. Pending edits on other tracks do not arm group recording.
        if self.timeline.recording.extra.is_empty() {
            return Ok(None);
        }
        if self.draft_count() != 0 {
            self.validate_recording_drafts()?;
        }
        let mut armed = self.timeline.recording.extra.clone();
        armed.insert(owner);
        ensure!(
            self.frame <= 1_000_000,
            "記録できるフレーム範囲を超えています"
        );
        // Track keys and control events share a single selection in the sheet.
        // Capture both sides before recording can change the visible rows.
        let prior_id = self.changed;
        let selection = Some(self.sheet_pick());
        let mut undo = self.snapshot();
        let mut prior = Events::new();
        let mut after = Events::new();
        let mut pick = Pick::new();
        let mut selected = super::Group::new();
        let frame = self.frame;
        let mut staged = Vec::new();
        for &item in &armed {
            if let Some(target) = item.track() {
                if matches!(item, RecordTarget::Accessory(i) if self.draft.accessories.contains_key(&i))
                {
                    continue;
                }
                let mut keys = target.read(&self.scene);
                if target != self.target {
                    undo.remember(&self.scene, target.clone(), keys.clone());
                }
                let mode = if target == Target::Camera {
                    self.timeline.camera_insertion
                } else {
                    crate::track::Insertion::Linear
                };
                keys.seed_camera(&self.scene, frame);
                let value = keys.value(frame as f32, 0);
                ensure!(value.is_finite(), "記録対象の値を確認してください");
                keys.put_mode(frame, 0, value, mode);
                staged.push((target, keys));
                continue;
            }
            let (lane, key) = if item == RecordTarget::Gravity {
                (
                    Lane::Gravity,
                    Record::Gravity(GravityKey {
                        frame,
                        ..self.physics.sample(frame as f32)
                    }),
                )
            } else {
                (Lane::Shadow, Record::Shadow(self.shadow_for_edit(frame)))
            };
            let mut row = lane.read(self);
            prior.insert(lane, row.clone());
            row.entry(frame).or_insert(key);
            after.insert(lane, row);
            pick.insert(lane, Selection::from([frame]));
        }
        // Compare with the tracks the user was looking at before inserting keys.
        // Writing the first key can itself make a row pass the keyed filter.
        let overview = self.timeline.mode == super::Mode::Overview;
        if overview {
            self.cache_rows();
        }
        for target in self.write_pose_channels(&mut undo) {
            selected.insert(target, Selection::from([frame]));
        }
        for (target, keys) in staged {
            target.write(&mut self.scene, keys);
            selected.insert(target, Selection::from([frame]));
        }
        for (&lane, row) in &after {
            lane.write(self, row);
        }
        if overview {
            let model_keys = selected.keys().any(|t| matches!(t, Target::Bone(..) | Target::Face(..)));
            let other_prop = !model_keys && self.timeline.filter != super::Filter::Scene
                && selected.keys().any(|t| matches!(t, Target::Accessory(_)) && t != &self.target);
            let hidden = self.timeline.rows.as_ref().is_none_or(|rows| {
                after.keys().any(|lane| !rows.events.contains(lane))
                    || selected.keys().any(|target| !rows.targets.contains(target))
            });
            if other_prop || hidden {
                self.timeline.filter = if model_keys {
                    super::Filter::All
                } else {
                    super::Filter::Scene
                };
                self.timeline.scroll = 0;
            }
        }
        let count = selected.len() + pick.len();
        self.set_group(selected);
        self.timeline.controls.pick = pick;
        self.extend(frame);
        self.commit(undo);
        self.remember_retimed_pick(prior_id, selection);
        if !after.is_empty() {
            let changes = &mut self.timeline.changes.events;
            changes.insert(self.changed, (prior, after));
            while changes.len() > crate::edit::HISTORY_LIMIT {
                changes.pop_first();
            }
        }
        Ok(Some(count))
    }
}
impl Lane {
    pub(super) fn recording_target(self) -> Option<RecordTarget> {
        match self {
            Self::Shadow => Some(RecordTarget::Shadow),
            Self::Gravity => Some(RecordTarget::Gravity),
            Self::Switch(_) => None,
        }
    }
    pub(super) fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Shadow, true) => "Self shadow",
            (Self::Gravity, true) => "Gravity",
            (Self::Switch(_), true) => "Display / IK",
            (Self::Shadow, false) => "セルフ影",
            (Self::Gravity, false) => "重力",
            (Self::Switch(_), false) => "表示・IK",
        }
    }
}
impl Document {
    pub(super) fn sheet_lanes(&self) -> Vec<Lane> {
        if self.timeline.mode != super::Mode::Overview {
            return vec![];
        }
        self.filter_lanes(self.timeline.filter)
    }
    pub(super) fn filter_lanes(&self, filter: super::Filter) -> Vec<Lane> {
        use super::Filter;
        match filter {
            Filter::Scene => vec![Lane::Shadow, Lane::Gravity],
            Filter::All | Filter::Events => self.lanes(),
            Filter::Keys => self
                .lanes()
                .into_iter()
                .filter(|&l| l.has_keys(self))
                .collect(),
            _ => vec![],
        }
    }
    pub(super) fn sheet_focus(&mut self, lane: Lane) {
        self.timeline.controls.focus = Some(lane);
        self.timeline.controls.active = lane;
    }
    pub(super) fn sheet_event_record(&mut self, lane: Lane, frame: u32) {
        let mut row = lane.read(self);
        if !row.contains_key(&frame) {
            let key = match lane {
                Lane::Shadow => Record::Shadow(self.shadow_for_edit(frame)),
                Lane::Gravity => Record::Gravity(GravityKey {
                    frame,
                    ..self.physics.sample(frame as f32)
                }),
                Lane::Switch(_) => {
                    let mut k = self.switches_at_frame(frame);
                    k.parents = None;
                    Record::Switch(k)
                }
            };
            row.insert(frame, key);
        }
        self.timeline.group.clear();
        self.sel.clear();
        self.commit_controls(
            Events::from([(lane, row)]),
            Pick::from([(lane, Selection::from([frame]))]),
        );
    }
}
#[derive(Default)]
pub(super) struct EventEdit {
    events: Events,
    pick: Pick,
}
impl EventEdit {
    pub(super) fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}
impl Document {
    pub(crate) fn sheet_limits(&self) -> Option<(u32, u32)> {
        let mut span = match self.timeline.mode {
            super::Mode::Controls => None,
            super::Mode::Overview => super::limits(&self.timeline.group),
            _ => self.sel.first().copied().zip(self.sel.last().copied()),
        };
        if matches!(
            self.timeline.mode,
            super::Mode::Overview | super::Mode::Controls
        ) {
            for set in self.timeline.controls.pick.values() {
                if let (Some(&lo), Some(&hi)) = (set.first(), set.last()) {
                    span = Some(span.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
                }
            }
        }
        span
    }
    pub(super) fn plan_sheet_events(
        &mut self,
        remap: impl Fn(u32) -> Option<u32>,
        delete: bool,
        column: Option<(u32, u32, bool)>,
        replace: bool,
    ) -> Result<EventEdit> {
        let mut plan = EventEdit::default();
        if self.timeline.mode != super::Mode::Overview {
            return Ok(plan);
        }
        let pick = &self.timeline.controls.pick;
        for lane in self.sheet_lanes() {
            if column.is_none() && !pick.contains_key(&lane) {
                continue;
            }
            let mut old = lane.read(self);
            let source = if let Some((at, _, _)) = column {
                old.range(at..).map(|(&f, _)| f).collect::<Selection>()
            } else {
                pick[&lane].clone()
            };
            let mut batch = Vec::new();
            let mut changed = false;
            for frame in source {
                if self.mmd_keys && frame == 0 {
                    ensure!(
                        delete || remap(0) == Some(0),
                        "MMD 操作では 0 F のキーは移動できません"
                    );
                    plan.pick.entry(lane).or_default().insert(0);
                    continue;
                }
                let key = old
                    .remove(&frame)
                    .context("選択した制御キーが見つかりません")?;
                let to = if let Some((at, n, insert)) = column {
                    if insert {
                        frame.checked_add(n)
                    } else if frame >= at + n {
                        frame.checked_sub(n)
                    } else {
                        changed = true;
                        continue;
                    }
                } else if delete {
                    changed = true;
                    continue;
                } else {
                    remap(frame)
                };
                let to = to
                    .filter(|&n| n <= super::LIMIT)
                    .context("制御キーの移動先が範囲外です")?;
                batch.push((to, key));
                changed = true;
            }
            for (to, key) in batch {
                ensure!(
                    old.insert(to, key).is_none() || replace,
                    "{}", lane.collision(to, self.english_ui)
                );
                if column.is_none() {
                    plan.pick.entry(lane).or_default().insert(to);
                }
            }
            if changed {
                plan.events.insert(lane, old);
            }
        }
        self.validate_switch_edits(&mut plan.events)?;
        Ok(plan)
    }
    pub(super) fn apply_sheet_batch(
        &mut self,
        channels: Vec<(Target, crate::track::Keys)>,
        selected: super::Group,
        plan: EventEdit,
    ) -> Result<()> {
        if channels.is_empty() && !plan.events.is_empty() {
            self.set_group(selected);
            self.commit_controls(plan.events, plan.pick);
        } else {
            self.apply_batch(channels, selected)?;
            if self.timeline.mode == super::Mode::Overview {
                self.timeline.controls.pick = plan.pick;
            }
            if !plan.events.is_empty() {
                let mut prior = Events::new();
                for (&lane, row) in &plan.events {
                    prior.insert(lane, lane.read(self));
                    lane.write(self, row);
                    if let Some((&end, _)) = row.last_key_value() {
                        self.extend(end);
                    }
                }
                let history = &mut self.timeline.changes.events;
                history.insert(self.changed, (prior, plan.events));
                while history.len() > crate::edit::HISTORY_LIMIT {
                    history.pop_first();
                }
            }
        }
        Ok(())
    }
}

impl Document {
    pub(super) fn clear_copied_events(&mut self) {
        self.timeline.controls.copied.clear();
    }
    pub(super) fn duplicate_range(&self) -> Result<(u32, u32)> {
        let en = self.english_ui;
        let (first, last) = self.sheet_limits().filter(|_| self.time_field_count() > 0).context(if en {
            "Select keys to duplicate"
        } else {
            "複製するキーを選択してください"
        })?;
        let at = last.checked_add(1)
            .filter(|f| f.checked_add(last - first).is_some_and(|end| end <= super::LIMIT))
            .context(if en { "Duplicate would exceed the frame limit" } else { "複製先が範囲外です" })?;
        // The copy starts strictly after the selection. None of the source
        // keys can be mistaken for a destination that will be vacated.
        if let Some((track, frame)) = self.sheet_shift_conflict((at - first) as i32) {
            anyhow::bail!(if en { format!("Cannot duplicate. {track} already has a key at {frame} F.") }
                else { format!("「{track}」の {frame} F にキーがあるため複製できません") });
        }
        Ok((at, at + (last - first)))
    }
    /// Duplicate a selection as a single edit without replacing the user's
    /// copied channels, physics flags or control rows, even on a collision.
    pub(crate) fn duplicate_selection(&mut self) -> Result<()> {
        let en = self.english_ui;
        let (at, _) = self.duplicate_range()?;
        let keys = std::mem::take(&mut self.timeline.copied);
        let flags = std::mem::take(&mut self.timeline.copied_flags);
        let controls = std::mem::take(&mut self.timeline.controls.copied);
        let result = (|| -> Result<()> {
            if self.timeline.mode == super::Mode::Controls {
                self.control_cmd(&Cmd::Copy)?;
            } else {
                self.copy_group()?;
            }
            ensure!(self.paste_summary(at)?.2 == 0, if en {
                "Keys already exist at the destination. Use Copy and Paste to choose a frame."
            } else {
                "複製先にキーがあります。位置を指定するにはコピーと貼り付けを使ってください"
            });
            self.paste_group(at)
        })();
        self.timeline.copied = keys;
        self.timeline.copied_flags = flags;
        self.timeline.controls.copied = controls;
        result?;
        self.reveal_retimed_start(at);
        Ok(())
    }
    pub(super) fn first_copied_event(&self) -> Option<u32> {
        self.timeline
            .controls
            .copied
            .values()
            .filter_map(|r| r.keys().next())
            .copied()
            .min()
    }
    pub(super) fn copied_event_lanes(&self) -> impl Iterator<Item = Lane> + '_ {
        self.timeline.controls.copied.iter()
            .filter_map(|(&lane, row)| (!row.is_empty()).then_some(lane))
    }
    pub(super) fn event_summary(&self, rows: &Events, at: u32, first: u32) -> Result<(u32, usize, usize)> {
        let (mut last, mut count, mut conflicts) = (at, 0, 0);
        for (&lane, events) in rows {
            let times = lane.times(self);
            for &key in events.keys() {
                let to = at + key - first;
                ensure!(to <= super::LIMIT, "制御キーの貼り付け先が範囲外です");
                last = last.max(to);
                count += 1;
                if times.binary_search(&to).is_ok() {
                    conflicts += 1;
                }
            }
        }
        Ok((last, count, conflicts))
    }
    pub(super) fn plan_paste_events(
        &mut self,
        at: u32,
        first: u32,
        overwrite: bool,
    ) -> Result<EventEdit> {
        let mut plan = EventEdit::default();
        for (&source, events) in &self.timeline.controls.copied {
            let lane = match source {
                Lane::Switch(_) => Lane::Switch(self.actor),
                _ => source,
            };
            let mut keys = lane.read(self);
            for (&f, k) in events {
                let to = at + f - first;
                ensure!(to <= super::LIMIT, "制御キーの貼り付け先が範囲外です");
                ensure!(
                    overwrite || !keys.contains_key(&to),
                    "既存の制御キーがあります"
                );
                let mut key = if let (Lane::Switch(i), Record::Switch(key)) = (source, k) {
                    Record::Switch(self.pasted_switch(i, self.actor, key.clone(), keys.get(&to))?)
                } else {
                    k.clone()
                };
                // Compare the same destination frames that Lane::write will persist.
                match &mut key {
                    Record::Shadow(k) => k.frame = to,
                    Record::Gravity(k) => k.frame = to,
                    Record::Switch(k) => k.frame = to,
                }
                keys.insert(to, key);
                plan.pick.entry(lane).or_default().insert(to);
            }
            plan.events.insert(lane, keys);
        }
        self.validate_switch_edits(&mut plan.events)?;
        Ok(plan)
    }
}

// Discrete tracks share the same selection and history as curve keys. Keep
// the property target intact when a shadow or gravity row gains keyboard focus.
impl Document {
    pub(crate) fn studio_events(&self) -> serde_json::Value {
        use serde_json::json;
        let focus = self.transport_lane();
        let rows = self.lanes().into_iter().map(|lane| {
            let selected = matches!(self.timeline.mode, super::Mode::Overview | super::Mode::Controls)
                .then(|| self.timeline.controls.pick.get(&lane)).flatten();
            json!({"target":lane,"kind":"event","name":lane.label(self.english_ui),
                "frames":lane.times(self),"selected":selected.cloned().unwrap_or_default(),
                "group":0,"bands":[]})
        }).collect::<Vec<_>>();
        let owner = self.recording_owner();
        let mut choices = Vec::new();
        if owner.is_some() {
            for (label,item) in self.recording_menu() {
                choices.push(json!({"id":item,"label":label,"active":self.armed(item),"owner":Some(item)==owner}));
            }
        }
        let (mode, range) = self.shadow_edit_state();
        json!({"rows":rows,"active":focus,"count":self.time_field_count(),
            "armed":self.armed_row_count(),"choices":choices,
            "shadow":{"mode":mode,"range":range}})
    }
    pub(crate) fn set_armed_row(&mut self, target:Option<RecordTarget>) -> Result<()> {
        self.arm_target(target)
    }
    pub(crate) fn studio_record(&mut self) -> Result<()> {
        if self.armed_row_count()>1 {
            let prior=self.timeline.mode;
            if prior!=super::Mode::Overview {self.timeline.controls.focus=self.transport_lane();}
            self.timeline.mode=super::Mode::Overview;
            match self.record_scene_group() {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => self.timeline.mode=prior,
                Err(e) => {self.timeline.mode=prior;return Err(e)}
            }
        }
        if let Some(lane) = self.transport_lane() {
            ensure!(self.lanes().contains(&lane),"対象のモデルを選び直してください");
            self.sheet_event_record(lane,self.frame);
            return Ok(())
        }
        self.record_active_track()
    }
    pub(crate) fn record_event_row(&mut self,lane:Lane)->Result<()> {
        self.check_event_row(lane)?;
        self.finish_event_selection(Some(lane),Pick::default());
        self.sheet_event_record(lane,self.frame);
        Ok(())
    }
    pub(crate) fn event_selection(&self) -> Pick {
        match self.timeline.mode {
            super::Mode::Controls | super::Mode::Overview => self.timeline.controls.pick.clone(),
            _ => Pick::default()
        }
    }
    pub(crate) fn check_event_row(&self, lane:Lane) -> Result<()> {
        ensure!(self.lanes().contains(&lane),"対象のトラックを選び直してください");
        Ok(())
    }
    pub(crate) fn finish_event_selection(&mut self, focus:Option<Lane>, mut pick:Pick) {
        self.timeline.mode=super::Mode::Overview;
        let lanes=self.lanes();
        pick.retain(|lane,selection| {
            if !lanes.contains(lane) {return false}
            let keys=lane.times(self);
            selection.retain(|f|keys.binary_search(f).is_ok());
            !selection.is_empty()
        });
        self.timeline.controls.pick=pick;
        self.timeline.controls.focus=None;
        if let Some(lane)=focus.filter(|l|lanes.contains(l)){self.sheet_focus(lane)}
        self.sync_recording();
    }
}
