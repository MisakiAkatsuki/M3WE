//! Viewport guides use authored poses and baked physics. A point drag only
//! changes the guide until release, when it commits one positional edit.
use crate::{
    edit::{Document, Selection},
    scene::{self, Joint},
    track::Target,
    ui::view_tools::project,
};
use glam::{Vec2, Vec3};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[path = "foot_contact.rs"]
mod foot_contact;

#[path="desktop/motion_paths.rs"]
mod native;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Radius(u32),
    Ghost(u32),
    Tip(bool),
    Numbers,
    InspectFoot,
    CorrectFoot,
}

#[derive(Clone, Copy)]
struct Sample {
    at: Vec3,
    key: bool,
}

struct Ghost {
    frame: u32,
    rig: Vec<Joint>,
}

// A key drag changes Document::version on every mouse move. The committed
// revision stays the same until release, so the previous guides can remain
// visible while the viewport shows the new pose.
#[derive(Clone, Copy, PartialEq, Eq)]
struct GuideView {
    revision: u64,
    frame: u32,
    bone: Option<usize>,
    tip: bool,
    radius: u32,
    ghost: u32,
}

pub struct Paths {
    pub radius: u32,
    pub tip: bool,
    pub numbers: bool,
    pub ghost: u32,
    owner: Option<(u64, u64, usize)>,
    displayed: Option<(GuideView, bool)>,
    point: Option<(usize, bool)>,
    tip_offset: Vec3,
    samples: BTreeMap<u32, Sample>,
    neighbors: Vec<Ghost>,
    hits: Vec<(u32, Vec2, bool)>,
    hover: Option<u32>,
    contact: Option<foot_contact::Check>,
}

impl Default for Paths {
    fn default() -> Self {
        Self {
            radius: 0,
            tip: false,
            numbers: true,
            ghost: 0,
            owner: None,
            displayed: None,
            point: None,
            tip_offset: Vec3::ZERO,
            samples: BTreeMap::new(),
            neighbors: vec![],
            hits: Vec::new(),
            hover: None,
            contact: None,
        }
    }
}

impl Paths {
    fn sample_range(&self, frame: u32, end: u32) -> (u32, u32) {
        (frame.saturating_sub(self.radius), frame.saturating_add(self.radius).min(end))
    }
    fn ghost_frames(&self, d: &Document) -> [Option<u32>; 2] {
        let Some(actor) = d.scene.actors.get(d.actor) else { return [None; 2] };
        if self.ghost == 0 || actor.motion.hidden_all {
            return [None; 2];
        }
        [
            d.frame.checked_sub(self.ghost),
            d.frame.checked_add(self.ghost).filter(|&f| f <= d.scene.end),
        ]
        .map(|at| at.filter(|&f| {
            // A parent-only key does not change model visibility.
            let switches = &actor.motion.switches;
            let n = switches.partition_point(|k| k.frame <= f);
            switches[..n].iter().rev().find(|k| !k.parent_only).is_none_or(|k| k.visible)
        }))
    }
    pub(crate) fn description(&self, d: &Document, playing: bool, preview: bool) -> String {
        let tr = |ja: &'static str, en: &'static str| if d.english_ui { en } else { ja };
        if self.radius == 0 && self.ghost == 0 {
            return tr("操作ビューでボーンを選び、軌跡を表示する範囲か、残像を表示する間隔を指定してください。",
                      "Select a bone in the work view. Set the range of its path or the interval between ghost frames.").into();
        }
        if preview || d.using_output(playing) {
            return tr("軌跡と残像は操作ビューで確認できます。", "Switch to the work view to see motion paths and ghost frames.").into();
        }
        let Some(actor) = d.scene.actors.get(d.actor)
            .filter(|a| a.accessory.is_empty() && !a.model.bones.is_empty()) else {
            return tr("ボーンがあるモデルを選択してください。", "Select a model with bones.").into();
        };
        if d.hidden_in_work_view(d.actor) {
            return tr("操作ビューでモデルを表示してください。", "Show the model in the work view.").into();
        }
        let mut lines = Vec::with_capacity(2);
        if self.radius > 0 {
            if let Target::Bone(i, name) = &d.target && *i == d.actor {
                let (lo, hi) = self.sample_range(d.frame, d.scene.end);
                let point = if self.tip { tr("先端", "Tip") } else { tr("関節", "Joint") };
                lines.push(format!("{name}  ·  {point}   {lo}–{hi} F"));
            } else {
                lines.push(tr("軌跡を表示するボーンを選択してください。", "Select a bone to trace its path.").into());
            }
        }
        if self.ghost > 0 {
            let text = if playing {
                tr("残像は再生を止めると表示されます。", "Pause playback to see ghost frames.").into()
            } else {
                let past = tr("過去", "Past");
                let future = tr("未来", "Future");
                match self.ghost_frames(d) {
                    [Some(a), Some(b)] => format!("{past} {a} F    {future} {b} F"),
                    [Some(a), None] => format!("{past} {a} F"),
                    [None, Some(b)] => format!("{future} {b} F"),
                    [None, None] => tr("指定した間隔で表示できる残像がありません。", "There are no visible ghost frames at this interval.").into(),
                }
            };
            lines.push(if self.radius == 0 { format!("{}  ·  {text}", actor.model.name) } else { text });
        }
        lines.join("\n")
    }
    fn reset(&mut self) {
        self.owner = None;
        self.displayed = None;
        self.point = None;
        self.samples.clear();
        self.neighbors.clear();
        self.hits.clear();
        self.hover = None;
    }
    // None hides both guides. Some(false) still draws the neighboring poses
    // while the path is being sampled. Never show an incomplete path.
    fn prepare(
        &mut self,
        d: &Document,
        bone: Option<usize>,
        playing: bool,
        editing: bool,
        budget: Duration,
    ) -> Option<bool> {
        let actor = d.scene.actors.get(d.actor)?;
        let view = GuideView {
            revision: d.changed,
            frame: d.frame,
            bone,
            tip: self.tip,
            radius: self.radius,
            ghost: if playing || actor.motion.hidden_all {
                0
            } else {
                self.ghost
            },
        };
        if let Some((tab, version, slot)) = self.owner
            && tab == d.mcp_id
            && slot == d.actor
            && let Some((previous, complete)) = self.displayed
            && previous == view
            && (editing || (complete && version == d.version))
        {
            return Some(complete);
        }
        if editing {
            return None;
        }
        let complete = self.refresh(d, bone, playing, budget);
        self.displayed = Some((view, complete));
        Some(complete)
    }
    fn refresh(
        &mut self,
        d: &Document,
        bone: Option<usize>,
        playing: bool,
        budget: Duration,
    ) -> bool {
        let stamp = Some((d.mcp_id, d.version, d.actor));
        if self.owner != stamp {
            self.reset();
            self.owner = stamp;
        }
        let actor = &d.scene.actors[d.actor];
        let now = d.frame;
        let model = &actor.model;
        let begin = Instant::now();
        if self.ghost > 0 && !playing && !actor.motion.hidden_all {
            let frames = self.ghost_frames(d);
            self.neighbors.retain(|g| frames.contains(&Some(g.frame)));
            for f in frames.into_iter().flatten() {
                if self.neighbors.iter().any(|g| g.frame == f) {
                    continue;
                }
                let rig = d.cache.guide(&d.scene, d.actor, f);
                self.neighbors.push(Ghost {
                    frame: f,
                    rig: rig.to_vec(),
                });
            }
        } else {
            self.neighbors.clear()
        }
        // Sparse ghosts still need the selected joint when the path is hidden.
        let point = bone
            .filter(|&i| i < model.bones.len())
            .map(|i| (i, self.tip));
        if self.point != point {
            self.samples.clear();
            self.point = point;
            // The rest-pose offset is independent of the sampled frame.
            self.tip_offset = if let Some((index, true)) = point {
                model
                    .bones
                    .iter()
                    .filter(|b| b.parent == Some(index))
                    .map(|b| b.pos - model.bones[index].pos)
                    .find(|v| v.length_squared() >= 1e-8)
                    .unwrap_or(Vec3::ZERO)
            } else {
                Vec3::ZERO
            };
        }
        let Some((index, _)) = point.filter(|_| self.radius > 0) else {
            self.samples.clear();
            return true;
        };
        let (low, high) = self.sample_range(now, d.scene.end);
        self.samples.retain(|f, _| (low..=high).contains(f));
        let length = (high - low + 1) as usize;
        if self.samples.len() == length {
            return true;
        }
        let keys = actor.motion.bones.get(&model.bones[index].name);
        for frame in low..=high {
            if self.samples.contains_key(&frame) {
                continue;
            }
            let joint = self
                .neighbors
                .iter()
                .find(|g| g.frame == frame)
                .and_then(|g| g.rig.get(index))
                .copied()
                .unwrap_or_else(|| d.cache.guide(&d.scene, d.actor, frame)[index]);
            let key =
                keys.is_some_and(|k| k.binary_search_by_key(&frame, |item| item.frame).is_ok());
            self.samples.insert(
                frame,
                Sample {
                    at: joint.p + joint.q * self.tip_offset,
                    key,
                },
            );
            if begin.elapsed() >= budget {
                break;
            }
        }
        self.samples.len() == length
    }
}

fn protected(d: &Document) -> bool {
    d.draft_count() != 0 || d.has_clip_draft() || d.clip_state.preview.is_some()
}

fn layered(d: &Document) -> bool {
    d.scene.actors.get(d.actor).is_some_and(|a|
        a.motion.corrections.iter().any(|layer| layer.enabled && layer.gain > 0))
}

fn select_point(d: &mut Document, frame: u32) {
    let from_sheet = d.timeline.mode == crate::sheet::Mode::Overview;
    d.timeline.clear_key_pick();
    d.timeline.mode = crate::sheet::Mode::Graph;
    d.sel = Selection::from([frame]);
    let g = &mut d.graph;
    let t = frame as f32;
    g.left = g.left.clamp(t - g.span * 0.96, t - g.span * 0.04);
    // Track changes in the key list defer value fitting until the graph opens.
    if from_sheet {
        d.fit_graph_axes();
    }
    d.reveal_selected_axis(frame);
}

pub(crate) struct PointDrag {
    owner: (u64, u64, usize),
    target: Target,
    frame: u32,
    anchor: Vec2,
    delta: Vec2,
    right: Vec3,
    down: Vec3,
}

impl PointDrag {
    fn begin(d: &Document, frame: u32, at: Vec3, anchor: Vec2, camera: scene::Camera, height: f32) -> Option<Self> {
        let Target::Bone(actor, name) = &d.target else { return None };
        let model = &d.scene.actors.get(*actor)?.model;
        let i = model.bones.iter().position(|b| b.name == *name)?;
        let bone = &model.bones[i];
        if *actor != d.actor || protected(d) || layered(d) || !bone.movable || (model.pmx && bone.axis.is_some())
            || !d.target.has_key(&d.scene, frame) || d.cache.pinned_at(*actor, i, frame)
        {
            return None;
        }
        let view = scene::rotate(-camera.rotation);
        let depth = if camera.perspective {
            (view.conjugate() * (at - camera.target)).z - camera.distance
        } else {
            camera.distance.abs()
        };
        let units = 2. * camera.half_height_ratio(camera.aspect) * depth / height;
        if depth < 0.1 || !units.is_finite() || units <= 0. { return None; }
        // The parent can have a different rotation at every key. The current
        // playhead's transform is unsuitable for an off-frame point.
        let rig = d.cache.guide(&d.scene, *actor, frame);
        let local = rig.key_space_rotation(i, model).conjugate() * view;
        Some(Self {
            owner: (d.mcp_id, d.version, *actor), target: d.target.clone(),
            frame, anchor, delta: Vec2::ZERO,
            right: local * Vec3::X * units,
            down: local * Vec3::NEG_Y * units,
        })
    }
    pub(crate) fn update(&mut self, screen: Vec2) {
        let delta = screen - self.anchor;
        self.delta = if delta.length_squared() < 9. { Vec2::ZERO } else { delta };
    }
    pub(crate) fn finish(self, d: &mut Document) {
        if self.delta == Vec2::ZERO || self.owner != (d.mcp_id, d.version, d.actor)
            || self.target != d.target || protected(d) || layered(d)
        {
            return;
        }
        let Target::Bone(actor, name) = &self.target else { return };
        let before = d.snapshot();
        let Some(keys) = d.scene.actors[*actor].motion.bones.get_mut(name) else { return };
        let Ok(i) = keys.binary_search_by_key(&self.frame, |k| k.frame) else { return };
        let pos = keys[i].pos + self.right * self.delta.x + self.down * self.delta.y;
        if !pos.is_finite() || pos == keys[i].pos { return; }
        keys[i].pos = pos;
        d.commit_graph_key(before);
        d.reveal_selected_axis(self.frame);
    }
}

impl Paths {
    fn show_ghost_joint(&self, sparse: bool, bone: usize) -> bool {
        !sparse || self.point.is_some_and(|(index, _)| index == bone)
    }
}
