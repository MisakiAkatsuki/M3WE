use super::*;
use crate::{edit::Document, motion::Actor};
use anyhow::{Context as _, ensure};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[path = "model_export.rs"]
pub(crate) mod model_export;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Bone,
    Face,
    Ik,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AssignAction {
    Source(usize),
    Destination(usize),
    Clear(bool),
    Transfer,
}

#[derive(Default)]
pub struct State {
    pub source_query: String,
    pub target_query: String,
    owner: Option<usize>,
    source: Option<(Kind, String)>,
    target: Option<String>,
    cached: RefCell<Option<Cached>>,
}
struct Cached {
    owner: usize,
    version: u64,
    queries: (String, String),
    source: Option<(Kind, String)>,
    target: Option<String>,
    options: Options,
    catalog: Catalog,
}

// Selection and text input do not change the model or its sparse IK events.
// Keep one inventory per document revision, indexing each kind on first use.
struct Catalog {
    sources: SearchList<Unassigned>,
    targets: [Option<SearchList<String>>; 3],
}

struct SearchList<T> {
    items: Arc<[T]>,
    folded: std::cell::OnceCell<Vec<String>>,
}

impl<T: Clone> SearchList<T> {
    fn new(items: Vec<T>) -> Self {
        Self { items: items.into(), folded: Default::default() }
    }

    fn matching(&self, query: &str, name: impl Fn(&T) -> &str) -> Arc<[T]> {
        let query = query.trim();
        if query.is_empty() {
            return self.items.clone();
        }
        let needle = query.to_lowercase();
        let names = self.folded.get_or_init(|| self.items.iter().map(|v| name(v).to_lowercase()).collect());
        self.items.iter().zip(names).filter(|(_, n)| n.contains(&needle))
            .map(|(v, _)| v.clone()).collect()
    }
}
impl State {
    /// A filter can expose a different first source or hide the chosen track.
    /// Never keep a transfer armed across a change of either candidate list.
    pub(crate) fn filter_changed(&mut self, destination: bool) {
        if !destination {
            self.source = None;
        }
        self.target = None;
    }

    pub(crate) fn detach_actor(&mut self, removed: usize) {
        match self.owner {
            Some(i) if i == removed => *self = Self::default(),
            Some(i) if i > removed => self.owner = Some(i - 1),
            _ => {}
        }
        self.cached.get_mut().take();
    }
    fn options<'s>(&'s self, actor: &Actor, i: usize, version: u64) -> std::cell::Ref<'s, Options> {
        let source = if self.owner == Some(i) {
            self.source.as_ref()
        } else {
            None
        };
        let target = if self.owner == Some(i) {
            self.target.as_ref()
        } else {
            None
        };
        // Looking up unmatched IK can scan every visibility event. Keep that
        // cost off the playback path while the inspector remains open.
        let valid = self.cached.borrow().as_ref().is_some_and(|v| {
            v.owner == i
                && v.version == version
                && v.queries.0 == self.source_query
                && v.queries.1 == self.target_query
                && v.source.as_ref() == source
                && v.target.as_ref() == target
        });
        if !valid {
            let mut catalog = self.cached.take()
                .filter(|c| c.owner == i && c.version == version)
                .map(|c| c.catalog)
                .unwrap_or_else(|| Catalog {
                    sources: SearchList::new(pending(actor)),
                    targets: Default::default(),
                });
            let options = Options::new(actor, i, self, &mut catalog);
            self.cached.replace(Some(Cached {
                owner: i,
                version,
                queries: (self.source_query.clone(), self.target_query.clone()),
                source: source.cloned(),
                target: target.cloned(),
                options,
                catalog,
            }));
        }
        std::cell::Ref::map(self.cached.borrow(), |it| &it.as_ref().unwrap().options)
    }
}

#[derive(Clone)]
struct Unassigned {
    kind: Kind,
    name: String,
    count: usize,
    first: u32,
    last: u32,
}
impl Unassigned {
    fn label(&self, english: bool) -> &'static str {
        match (self.kind, english) {
            (Kind::Ik, _) => "IK",
            (Kind::Bone, false) => "ボーン",
            (Kind::Face, false) => "表情",
            (Kind::Bone, true) => "Bone",
            (Kind::Face, true) => "Morph",
        }
    }
    fn count_label(&self, english: bool) -> String {
        let unit = match (self.kind == Kind::Ik, english, self.count) {
            (true, true, 1) => "switch",
            (true, true, _) => "switches",
            (false, true, 1) => "key",
            (false, true, _) => "keys",
            (true, false, _) => "件",
            (false, false, _) => "キー",
        };
        format!("{} {unit}", self.count)
    }
    fn span(&self) -> String {
        if self.first == self.last {
            format!("{} F", self.first)
        } else {
            format!("{} – {} F", self.first, self.last)
        }
    }
}
fn possible_targets(actor: &Actor, kind: Kind) -> Vec<String> {
    let mut all = BTreeMap::new();
    if kind == Kind::Face {
        for morph in &actor.model.morphs {
            *all.entry(morph.name.as_str()).or_insert(0usize) += 1;
        }
    } else {
        for bone in &actor.model.bones {
            *all.entry(bone.name.as_str()).or_insert(0usize) += 1;
        }
    }
    let available = |name: &str| !name.trim().is_empty() && all.get(name) == Some(&1);
    match kind {
        Kind::Bone => actor
            .model
            .bones
            .iter()
            .filter(|b| {
                available(&b.name)
                    && actor.motion.bones.get(&b.name).is_none_or(Vec::is_empty)
                    && actor
                        .motion
                        .physics_off
                        .get(&b.name)
                        .is_none_or(Vec::is_empty)
            })
            .map(|b| b.name.clone())
            .collect(),
        Kind::Face => actor
            .model
            .morphs
            .iter()
            .filter(|m| {
                available(&m.name) && actor.motion.faces.get(&m.name).is_none_or(Vec::is_empty)
            })
            .map(|m| m.name.clone())
            .collect(),
        Kind::Ik => {
            let occupied = actor.motion.switches.iter()
                .flat_map(|s| s.ik.keys())
                .collect::<BTreeSet<_>>();
            actor.model.iks.iter()
                .filter_map(|i| actor.model.bones.get(i.target))
                .filter(|b| available(&b.name) && !occupied.contains(&b.name))
                .map(|b| b.name.clone())
                .collect()
        }
    }
}

pub(super) fn pending_count(actor:&Actor)->usize{
    pending(actor).len()
}
fn pending(actor: &Actor) -> Vec<Unassigned> {
    pending_channels(actor, false)
}
fn pending_channels(actor: &Actor, for_export: bool) -> Vec<Unassigned> {
    let mut out = Vec::new();
    let model = &actor.model;
    let known = model.bones.iter().map(|b| &b.name).collect::<BTreeSet<_>>();
    let faces = model
        .morphs
        .iter()
        .map(|b| &b.name)
        .collect::<BTreeSet<_>>();
    let controllers = model
        .iks
        .iter()
        .filter_map(|i| model.bones.get(i.target))
        .map(|b| &b.name)
        .collect::<BTreeSet<_>>();
    for (name, keys) in &actor.motion.bones {
        if !known.contains(name)
            && let (Some(a), Some(b)) = (keys.first(), keys.last())
        {
            out.push(Unassigned {
                kind: Kind::Bone,
                name: name.clone(),
                first: a.frame,
                last: b.frame,
                count: keys.len(),
            })
        }
    }
    for (name, keys) in &actor.motion.faces {
        if !faces.contains(name)
            && let (Some(a), Some(b)) = (keys.first(), keys.last())
        {
            out.push(Unassigned {
                kind: Kind::Face,
                name: name.clone(),
                first: a.frame,
                last: b.frame,
                count: keys.len(),
            })
        }
    }
    let mut switches = BTreeMap::new();
    for k in &actor.motion.switches {
        if for_export && k.parent_only { continue; }
        for name in k.ik.keys() {
            if controllers.contains(name) {
                continue;
            }
            let v = switches.entry(name).or_insert_with(|| Unassigned {
                kind: Kind::Ik,
                name: name.clone(),
                first: k.frame,
                last: k.frame,
                count: 0,
            });
            v.last = k.frame;
            v.count += 1;
        }
    }
    out.extend(switches.into_values());
    out
}

const ROW_HEIGHT: f32 = 26.;

#[derive(Clone, Copy, Debug)]
struct ListBar {
    height: f32,
    count: usize,
}
impl ListBar {
    fn thumb(&self) -> f32 {
        (self.height * self.height / (self.count as f32 * ROW_HEIGHT)).max(14.).min(self.height)
    }
    fn top(&self, offset: f32) -> f32 {
        let max = (self.count as f32 * ROW_HEIGHT - self.height).max(1.);
        (offset / max).clamp(0., 1.) * (self.height - self.thumb())
    }
    fn row(&self, top: f32) -> usize {
        let fraction = (top / (self.height - self.thumb()).max(1.)).clamp(0., 1.);
        let last = self.count.saturating_sub((self.height / ROW_HEIGHT) as usize);
        (fraction * last as f32).round() as usize
    }
}

// Allow two independent lists to share the panel. Keep space for the
// assignment preview and the action below them even on compact layouts.
fn assignment_layout(width: f32, height: f32, counts: [usize; 2]) -> (bool, [f32; 2]) {
    let split = width >= 490.;
    let rows = counts.map(|n| n.max(1));
    if split {
        let available = (((height - 199.) / ROW_HEIGHT) as usize).max(3);
        (true, [available.min(rows[0].max(rows[1])) as f32 * ROW_HEIGHT; 2])
    } else {
        let available = (((height - 285.) / ROW_HEIGHT) as usize).max(4);
        let source = rows[0].min(available - (available / 2).min(rows[1]));
        let target = rows[1].min(available - source);
        (false, [source as f32 * ROW_HEIGHT, target as f32 * ROW_HEIGHT])
    }
}
struct Options {
    sources: Arc<[Unassigned]>,
    targets: Arc<[String]>,
    selected: usize,
    destination: Option<usize>,
    count: usize,
}
impl Options {
    fn step(&self, dest: bool, key: &str, page: usize) -> Option<usize> {
        let (current, len) = if dest {
            (self.destination, self.targets.len())
        } else {
            (Some(self.selected), self.sources.len())
        };
        let last = len.checked_sub(1)?;
        let Some(i) = current else { return Some(0) };
        let step = if matches!(key, "pageup" | "pagedown") { page.max(1) } else { 1 };
        Some(if matches!(key, "up" | "pageup") {
            i.saturating_sub(step)
        } else {
            i.saturating_add(step).min(last)
        })
    }

    fn new(actor: &Actor, index: usize, state: &State, catalog: &mut Catalog) -> Self {
        let count = catalog.sources.items.len();
        let current = state.owner == Some(index);
        let sources = catalog.sources.matching(&state.source_query, |item| &item.name);
        let picked = current
            .then_some(state.source.as_ref())
            .flatten()
            .and_then(|(kind, name)| {
                sources
                    .iter()
                    .position(|item| item.kind == *kind && &item.name == name)
            });
        let selected = picked.unwrap_or(0);
        let targets = sources.get(selected).map_or_else(Arc::<[String]>::default, |item| {
            catalog.targets[item.kind as usize]
                .get_or_insert_with(|| SearchList::new(possible_targets(actor, item.kind)))
                .matching(&state.target_query, String::as_str)
        });
        let destination = picked
            .and_then(|_| state.target.as_ref())
            .and_then(|name| targets.iter().position(|t| name == t));
        Self {
            sources,
            targets,
            selected,
            destination,
            count,
        }
    }
}
impl Document {
    pub(crate) fn assignment_channels(&self)->anyhow::Result<serde_json::Value>{
        let a=self.scene.actors.get(self.actor).context("モデルを選んでください")?;
        let sources=pending(a).into_iter().map(|v|(v.kind as usize,v.name,v.count,v.first,v.last)).collect::<Vec<_>>();
        let targets=[Kind::Bone,Kind::Face,Kind::Ik].map(|k|possible_targets(a,k));
        Ok(serde_json::json!({"sources":sources,"targets":targets}))
    }
    pub(crate) fn attach_track(&mut self,kind:u8,name:&str,to:&str)->anyhow::Result<()> {
        let a=self.scene.actors.get(self.actor).context("モデルを選んでください")?;
        let from=pending(a).into_iter().find(|v|v.name==name && v.kind as u8==kind)
            .context("割り当て元のトラックが変わりました")?;
        self.assign_track(&from,to)
    }
    fn assign_track(&mut self, source: &Unassigned, to: &str) -> anyhow::Result<()> {
        ensure!(
            !self.has_drafts(),
            "未登録のポーズや表情を登録するか破棄してください"
        );
        let i = self.actor;
        let actor = self.scene.actors.get(i).context("モデルを選んでください")?;
        ensure!(
            pending(actor)
                .iter()
                .any(|item| item.kind == source.kind && item.name == source.name),
            "移動元のキーが見つかりません"
        );
        ensure!(
            possible_targets(actor, source.kind)
                .iter()
                .any(|name| name == to),
            "移動先には同じ種類の空きトラックを選んでください"
        );
        let ik = source.kind == Kind::Ik;
        let target = if source.kind == Kind::Face {
            Target::Face(i, to.to_string())
        } else {
            Target::Bone(i, to.to_string())
        };
        self.query.clear();
        self.group = 0;
        self.timeline.reveal_assignment(ik);
        self.choose(target.clone());
        if ik {
            self.move_switch_track(i, &source.name, to, source.first);
        } else {
            let mut before = self.snapshot();
            let (old, flags) = if source.kind == Kind::Face {
                (Target::Face(i, source.name.clone()), vec![])
            } else {
                (
                    Target::Bone(i, source.name.clone()),
                    self.scene.actors[i]
                        .motion
                        .physics_off
                        .get(&source.name)
                        .cloned()
                        .unwrap_or_default(),
                )
            };
            before.channels.push((old.clone(), old.read(&self.scene)));
            let motion = &mut self.scene.actors[i].motion;
            if source.kind == Kind::Bone {
                let keys = motion
                    .bones
                    .remove(&source.name)
                    .context("ボーンのキーがありません")?;
                motion.bones.restore(to.to_owned(), keys);
            } else {
                let keys = motion
                    .faces
                    .remove(&source.name)
                    .context("表情のキーがありません")?;
                motion.faces.restore(to.to_owned(), keys);
            }
            self.sel.insert(source.first);
            self.commit(before);
            self.record_flags(&old, Vec::new());
            self.record_flags(&target, flags);
        }
        self.seek(source.first);
        self.fit();
        self.assignment = State::default();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Actor, BTreeMap, Document, pending};
    use crate::{
        model::{Bone, Ik, Model, Morph},
        motion::{BoneKey, FaceKey, Motion, SwitchKey},
    };
    #[test]
    fn assignment_bar_maps_both_ends_and_never_exceeds_the_last_full_page() {
        for count in [4, 17, 7000] {
            let bar = super::ListBar { count, height: 3. * super::ROW_HEIGHT };
            assert_eq!(bar.row(-5.), 0);
            assert_eq!(bar.row(bar.top((count - 3) as f32 * super::ROW_HEIGHT)), count - 3);
            assert_eq!(bar.row(1000.), count - 3);
        }
    }

    #[test]
    fn assignment_layout_keeps_both_lists_and_the_apply_area_in_view() {
        let (split, compact) = super::assignment_layout(220., 442., [900, 300]);
        assert!(!split);
        assert!(compact.iter().all(|&h| h >= 2. * super::ROW_HEIGHT));
        assert_eq!(compact, [3. * super::ROW_HEIGHT; 2]);
        assert!(compact.iter().sum::<f32>() <= 442. - 285.);
        let (_, uneven) = super::assignment_layout(220., 442., [1, 300]);
        assert_eq!(uneven[0], super::ROW_HEIGHT);
        assert!(uneven[1] > compact[1]);
        let (split, wide) = super::assignment_layout(555., 442., [900, 1]);
        assert!(split);
        assert_eq!(wide, [9. * super::ROW_HEIGHT; 2]);
        for height in [355., 411., 496., 720., 850.] {
            for width in [230., 560.] {
                let (_, lists) = super::assignment_layout(width, height, [130, 200]);
                assert!(lists.iter().all(|h| h % super::ROW_HEIGHT == 0.));
            }
        }
    }

    #[test]
    fn assignment_search_reuses_tracks_and_moves_within_the_filtered_list() {
        let mut actor = Actor { model: Model::default(), motion: Motion::default(), accessory: vec![] };
        for i in 0..30 {
            actor.model.bones.push(Bone { name: format!("Bone{i:02}"), ..Default::default() });
            actor.motion.bones.insert(format!("Arm{i:02}"), vec![BoneKey::default()]);
        }
        let mut state = super::State { owner: Some(0), ..Default::default() };
        let all = state.options(&actor, 0, 1).sources.clone();
        {
            let list = state.options(&actor, 0, 1);
            assert_eq!(list.step(true, "down", 4), Some(0));
            assert_eq!(list.step(false, "up", 4), Some(0));
            assert_eq!(list.step(false, "pagedown", 4), Some(4));
        }
        state.source_query = " ARM2 ".into();
        state.target_query = "boNE11".into();
        state.filter_changed(false);
        {
            let list = state.options(&actor, 0, 1);
            assert_eq!(list.sources.len(), 10);
            assert_eq!(list.sources[0].name, "Arm20");
            assert_eq!(list.step(false, "pagedown", 25), Some(9));
            assert_eq!(&*list.targets, ["Bone11"]);
            assert_eq!(list.destination, None);
        }
        state.source_query = "absent".into();
        assert_eq!(state.options(&actor, 0, 1).step(true, "up", 4), None);
        state.source_query.clear();
        assert!(std::sync::Arc::ptr_eq(&all, &state.options(&actor, 0, 1).sources));
    }

    #[test]
    fn assignment_search_requires_an_explicit_destination_after_filtering() {
        let mut state = super::State {
            owner: Some(3),
            source: Some((super::Kind::Bone, "旧腕".into())),
            target: Some("右腕".into()),
            ..Default::default()
        };
        state.filter_changed(true);
        assert_eq!(state.source.as_ref().unwrap().1, "旧腕");
        assert!(state.target.is_none());
        state.target = Some("左腕".into());
        state.filter_changed(false);
        assert!(state.source.is_none() && state.target.is_none());
        assert_eq!(state.owner, Some(3));
    }

    #[test]
    fn assignment_list_rejects_a_destination_that_becomes_occupied() {
        let mut model = Model::default();
        for name in ["左腕", "右腕", "同名", "同名"] {
            model.bones.push(Bone { name: name.into(), ..Default::default() });
        }
        let mut actor = Actor { model, motion: Motion::default(), accessory: vec![] };
        for i in 0..=12 {
            actor.motion.bones.insert(format!("旧腕{i}"), vec![BoneKey::default()]);
        }
        let state = super::State {
            owner: Some(0),
            source: Some((super::Kind::Bone, "旧腕1".into())),
            target: Some("右腕".into()),
            ..Default::default()
        };
        {
            let choices = state.options(&actor, 0, 1);
            assert_eq!(&*choices.targets, ["左腕", "右腕"]);
            assert_eq!(choices.destination, Some(1));
        }
        assert_eq!(state.options(&actor, 0, 1).sources.len(), 13);
        assert_eq!(state.options(&actor, 0, 1).destination, Some(1));
        actor.motion.bones.insert("右腕".into(), vec![BoneKey::default()]);
        let choices = state.options(&actor, 0, 2);
        assert_eq!(&*choices.targets, ["左腕"]);
        assert_eq!(choices.destination, None);
    }

    #[test]
    fn assignment_preserves_curves_flags_and_sparse_switches() -> anyhow::Result<()> {
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        model.bones.push(Bone {
            name: "足ＩＫ".into(),
            ..Default::default()
        });
        model.iks.push(Ik {
            target: 0,
            ..Default::default()
        });
        model.morphs.push(Morph {
            name: "笑顔".into(),
            ..Default::default()
        });
        let mut motion = Motion::default();
        let curves = [[14, 25, 60, 120]; 4];
        motion.bones.insert(
            "旧足".into(),
            vec![BoneKey {
                frame: 17,
                curves,
                rot: glam::Quat::IDENTITY,
                ..Default::default()
            }],
        );
        motion.faces.insert(
            "旧笑顔".into(),
            vec![FaceKey {
                frame: 34,
                value: 0.7,
            }],
        );
        motion.physics_off.insert("旧足".into(), vec![17]);
        motion.switches.push(SwitchKey {
            frame: 8,
            parent_only: false,
            visible: false,
            ik: BTreeMap::from([("旧IK".into(), false)]),
            parents: Some(BTreeMap::new()),
        });
        motion.switches.push(SwitchKey {
            frame: 22,
            visible: true,
            ..Default::default()
        });
        scene.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        let source = pending(&d.scene.actors[0]);
        assert_eq!(source.len(), 3);
        d.assign_track(&source[0], "足ＩＫ")?;
        assert_eq!(d.frame, 17);
        assert_eq!(d.scene.actors[0].motion.bones["足ＩＫ"][0].curves, curves);
        assert_eq!(d.scene.actors[0].motion.physics_off["足ＩＫ"], vec![17]);
        d.assign_track(&source[1], "笑顔")?;
        assert_eq!(d.scene.actors[0].motion.faces["笑顔"][0].value, 0.7);
        d.assign_track(&source[2], "足ＩＫ")?;
        let switches = &d.scene.actors[0].motion.switches;
        assert_eq!(switches[0].ik.get("足ＩＫ"), Some(&false));
        assert!(!switches[0].visible && switches[0].parents.is_some() && switches[1].ik.is_empty());
        assert!(pending(&d.scene.actors[0]).is_empty());
        for _ in 0..3 {
            d.history(false);
        }
        assert_eq!(pending(&d.scene.actors[0]).len(), 3);
        assert_eq!(d.scene.actors[0].motion.physics_off["旧足"], vec![17]);
        assert_eq!(
            d.scene.actors[0].motion.switches[0].ik.get("旧IK"),
            Some(&false)
        );
        for _ in 0..3 {
            d.history(true);
        }
        assert!(pending(&d.scene.actors[0]).is_empty());
        Ok(())
    }
}
