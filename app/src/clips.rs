//! FrameWeave studio clips are editable sources. The motion tracks carry
//! their rendered keys for playback and VMD/PMM export.
use crate::{
    edit::{Document, HistoryAction},
    lip::Region,
    motion::{BoneKey, FaceKey, Scene},
    track::{Keys, Target},
};
use anyhow::{Context as _, Result, bail, ensure};
use glam::Quat;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
const MAX: u32 = 1_000_000;

pub(crate) fn clip_bounds(a: u32, b: u32) -> (u32, u32) {
    let lo = a.min(b).min(MAX - 1);
    (lo, a.max(b).clamp(lo + 1, MAX))
}

#[path = "clip_audition.rs"]
pub(crate) mod audition;
#[path = "composer.rs"]
pub(crate) mod composer;
#[path = "pose_shelf.rs"]
pub(crate) mod pose_shelf;
#[path = "clip_timeline.rs"]
pub(crate) mod timeline;
#[path = "preset_placement.rs"]
pub(crate) mod placement;
#[path = "clip_layers.rs"]
pub(crate) mod layers;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Lane {
    Face {
        name: String,
        keys: Vec<FaceKey>,
    },
    Bone {
        name: String,
        keys: Vec<BoneKey>,
        off: Vec<u32>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StudioClip {
    pub actor: usize,
    pub name: String,
    pub id: String,
    pub link: Option<String>,
    pub start: u32,
    pub duration: u32,
    pub anchor: u32,
    pub gain: f32,
    pub envelope: bool,
    pub text: String,
    pub lanes: Vec<Lane>,
    pub lyrics: Option<Region>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) layer: Option<layers::Overlay>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipField {
    Start,
    End,
    Position,
    Duration,
    Gain,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Audition(audition::Command),
    Compose(composer::Command),
    Shelf(pose_shelf::Command),
    Library(usize),
    Save,
    SaveShelfPose,
    ToggleFavorite,
    PickBlink(bool),
    SetBlink(usize),
    Eye(i32),
    Placement(Placement),
    Select(usize),
    ListTop(usize),
    New,
    MakeMotion,
    ToggleMotion,
    Capture,
    Reset,
    Focus(usize),
    Cursor(i32),
    Gain(i32),
    SetClip(ClipField, f32),
    Duration(i32),
    HoldOnly(bool),
    Anchor(i32),
    Position(i32),
    Jump,
    Edit,
    TrackEdit,
    Place,
    Detach,
    RemoveClip,
    Unlink,
    Duplicate,
    Preview,
    AtCursor,
    CopyHere,
    Bind,
    Key(i32),
    Value(i32),
    Timing(i32),
    Link,
    ApplyLinked,
    Confirm,
    Cancel,
}
pub(crate) fn clip_shortcut(key: &str, control: bool) -> Option<Action> {
    match (control, key) {
        (true, "d") => Some(Action::Duplicate),
        (false, "delete") => Some(Action::RemoveClip),
        _ => None,
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum Placement {
    #[default]
    Independent,
    Linked,
    Keys,
}
enum ClipDestination {
    Moved(u32),
    Detached,
    Deleted,
}

#[derive(Default)]
pub struct State {
    pub(crate) audition: audition::Audition,
    pub(crate) blink_choice: Option<(String, String)>,
    pub(crate) picking_blink: bool,
    pub composer: composer::Picker,
    pub(crate) gain_drag_limit: Option<f32>,
    pub shelf: pose_shelf::Shelf,
    // The combined inspector starts on poses until a clip is opened in this document.
    pub(crate) visited_clips: bool,
    pub(crate) editing_clip: bool,
    destinations: BTreeMap<usize, ClipDestination>,
    pub name: String,
    pub tags: String,
    pub favorite: bool,
    pub current: Option<usize>,
    pub selected_lane: usize,
    pub selected_key: usize,
    pub(crate) hold_only: bool,
    pub draft: Option<StudioClip>,
    pub preview: Option<u32>,
    pub linked: bool,
    pub from_library: bool,
    // A saved clip opened for comparison can be replaced until it is edited.
    // Keep the adapted values (actor, timing, gain), not the source file.
    library_original: Option<Box<(StudioClip, String, bool)>>,
    pub placement: Placement,
    pub conflict: Option<Conflict>,
    edits: BTreeMap<u64, History>,
}
pub struct Conflict {
    pub count: usize,
    action: Action,
    version: u64,
    actor: usize,
    frame: u32,
}
struct History {
    label: Option<HistoryAction>,
    focus: Option<(usize, usize)>,
    old: Vec<(usize, Option<StudioClip>)>,
    new: Vec<(usize, Option<StudioClip>)>,
    lyrics: Option<(Vec<Region>, Vec<Region>)>,
}
impl Lane {
    pub fn name(&self) -> &str {
        match self {
            Self::Face { name, .. } | Self::Bone { name, .. } => name,
        }
    }
    pub fn len(&self) -> usize {
        match self {
            Self::Face { keys, .. } => keys.len(),
            Self::Bone { keys, .. } => keys.len(),
        }
    }
    pub fn frame(&self, i: usize) -> Option<u32> {
        match self {
            Self::Face { keys, .. } => keys.get(i).map(|k| k.frame),
            Self::Bone { keys, .. } => keys.get(i).map(|k| k.frame),
        }
    }
    pub(crate) fn target(&self, i: usize) -> Target {
        match self {
            Self::Face { name, .. } => Target::Face(i, name.clone()),
            Self::Bone { name, .. } => Target::Bone(i, name.clone()),
        }
    }
}
// Keep original GUIDs. Native ids are strings, so map each one to a stable
// 128-bit identifier. Linked clips on other actors must use the same mapping.
pub(crate) fn clip_guid(id: &str) -> String {
    if id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
        && id != "00000000-0000-0000-0000-000000000000"
    {
        return id.to_ascii_lowercase();
    }
    let mut h = 0x6c62272e07bb014262b821756295c58du128;
    for b in b"M3WE:clip:".iter().copied().chain(id.bytes()) {
        h = (h ^ u128::from(b)).wrapping_mul(0x1000000000000000000013b);
    }
    let h = (h & !(0xf_u128 << 76 | 0x3_u128 << 62)) | 8_u128 << 76 | 2_u128 << 62;
    let h = format!("{h:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

// Presets may already be linked to a GUID in a saved M3WE project.
fn same_source(a: &str, b: &str) -> bool {
    a == b
        || ((a.len() == 36 || b.len() == 36)
            && clip_guid(a) == clip_guid(b))
}

pub(crate) fn id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("clip-{now:x}-{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}
fn shifted(f: u32, delta: i32) -> u32 {
    f.saturating_add_signed(delta).min(MAX)
}
fn checked_frame(f: u32, origin: u32) -> Result<u32> {
    f.checked_add(origin)
        .filter(|&v| v <= MAX)
        .context("クリップが最大フレームを超えています")
}
pub fn validate(scene: &Scene, clips: &[StudioClip]) -> Result<()> {
    let mut ids = BTreeSet::new();
    let mut total = 0usize;
    for c in clips {
        ensure!(
            c.actor < scene.actors.len() && ids.insert((c.actor, &c.id)),
            "クリップの対象または識別子が不正です"
        );
        c.validate()?;
        c.check_overlay()?;
        if let Some(layer) = &c.layer { total += layer.under.iter().map(Lane::len).sum::<usize>(); }
        total += c.lanes.iter().map(Lane::len).sum::<usize>();
        ensure!(total <= 4_000_000, "クリップ内のキー数が上限を超えています");
    }
    Ok(())
}
impl StudioClip {
    pub(crate) fn linked_to(&self, preset_id: &str) -> bool {
        self.link
            .as_deref()
            .is_some_and(|link| same_source(link, preset_id))
    }
    pub fn end(&self) -> u32 {
        self.start.saturating_add(self.duration)
    }
    pub(crate) fn duplicate_span(&self, frame: u32) -> Result<(u32, u32)> {
        // The endpoints are inclusive. If the copy would touch the original,
        // put it one frame after the last key instead.
        let start = if (self.start.saturating_sub(self.duration)..=self.end()).contains(&frame) {
            checked_frame(self.end(), 1)?
        } else {
            frame
        };
        Ok((start, checked_frame(start, self.duration)?))
    }
    pub fn cursor(&self) -> u32 {
        self.start.saturating_add(self.anchor)
    }
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty()
                && self.id.len() < 512
                && self.name.len() <= 4096
                && self.anchor <= self.duration
                && self.end() <= MAX
                && (0.0..=10.).contains(&self.gain)
                && (1..=65536).contains(&self.lanes.len()),
            "クリップ名・時間・強さが不正です"
        );
        let mut seen = BTreeSet::new();
        for lane in &self.lanes {
            ensure!(
                !lane.name().is_empty()
                    && !lane.name().chars().any(char::is_control)
                    && lane.len() > 0
                    && seen.insert(lane.target(self.actor)),
                "クリップの対象が空か重複しています"
            );
            let mut prior = None;
            for i in 0..lane.len() {
                let f = lane.frame(i).unwrap();
                ensure!(
                    f <= self.duration && prior.is_none_or(|p| p < f),
                    "「{}」のキーが重なるか範囲外です",
                    lane.name()
                );
                prior = Some(f);
            }
            match lane {
                Lane::Face { keys, .. } => ensure!(
                    keys.iter()
                        .all(|k| k.value.is_finite() && k.value.abs() <= 1e7),
                    "表情の強さが不正です"
                ),
                Lane::Bone { keys, off, .. } => {
                    ensure!(
                        keys.iter().all(|k| k.pos.is_finite()
                            && k.pos.abs().max_element() <= 1e7
                            && k.rot.is_finite()
                            && (k.rot.length_squared() - 1.).abs() <= 0.002
                            && k.curves.iter().flatten().all(|&p| p <= 127)),
                        "ボーンの位置・回転・補間を確認してください"
                    );
                    ensure!(
                        off.windows(2).all(|w| w[0] < w[1])
                            && off
                                .iter()
                                .all(|f| keys.binary_search_by_key(f, |k| k.frame).is_ok()),
                        "物理オフの指定が不正です"
                    );
                }
            }
        }
        if let Some(r) = &self.lyrics {
            ensure!(
                r.actor == self.actor
                    && r.start == self.start
                    && r.end == self.end()
                    && !r.notes.is_empty()
                    && r.gain.is_finite(),
                "クリップの口パク区間が不正です"
            );
            let mut end = r.start;
            for n in &r.notes {
                ensure!(
                    n.lo >= end
                        && n.hi > n.lo
                        && n.hi <= r.end
                        && n.level.is_finite()
                        && n.vowel.is_none_or(|v| v < 5),
                    "発音時刻か強さが不正です"
                );
                end = n.hi;
            }
        }
        Ok(())
    }
    fn compatible(&self, s: &Scene, actor: usize) -> Result<()> {
        let a = s
            .actors
            .get(actor)
            .filter(|a| a.accessory.is_empty())
            .context("配置先のモデルを選んでください")?;
        // While dragging a weight this check runs for every change. Index
        // just the requested names and skip unrelated model data entirely.
        let mut bones = BTreeMap::new();
        let mut faces = BTreeMap::new();
        for lane in &self.lanes {
            match lane {
                Lane::Face { name, .. } => faces.insert(name.as_str(), 0usize),
                Lane::Bone { name, .. } => bones.insert(name.as_str(), 0usize),
            };
        }
        if !bones.is_empty() {
            for bone in &a.model.bones {
                if let Some(count) = bones.get_mut(bone.name.as_str()) {
                    *count += 1;
                }
            }
        }
        if !faces.is_empty() {
            for morph in &a.model.morphs {
                if let Some(count) = faces.get_mut(morph.name.as_str()) {
                    *count += 1;
                }
            }
        }
        for lane in &self.lanes {
            let names = if matches!(lane, Lane::Face { .. }) { &faces } else { &bones };
            ensure!(
                names.get(lane.name()) == Some(&1),
                "「{}」がモデルにないか同名の対象が複数あります",
                lane.name()
            );
        }
        Ok(())
    }
    pub(crate) fn reposition(&mut self, start: u32, actor: usize) -> Result<()> {
        let end = checked_frame(start, self.duration)?;
        if let Some(region) = &mut self.lyrics {
            for note in &mut region.notes {
                note.lo = start + (note.lo - self.start);
                note.hi = start + (note.hi - self.start);
            }
            region.actor = actor;
            region.start = start;
            region.end = end;
        }
        self.start = start;
        self.actor = actor;
        Ok(())
    }
    pub(crate) fn set_gain(&mut self, gain: f32) {
        self.gain = gain.clamp(0., 10.);
        if let Some(region) = &mut self.lyrics {
            region.gain = self.gain;
        }
    }
    pub(crate) fn field_value(&self, field: ClipField) -> f32 {
        match field {
            ClipField::Start | ClipField::Position => self.start as f32,
            ClipField::End => self.end() as f32,
            ClipField::Duration => self.duration as f32,
            ClipField::Gain => self.gain * 100.,
        }
    }

    // Each endpoint holds the opposite end still. Position +/- continues
    // to translate the entire clip. A pose has a single editable time.
    fn set_field(&mut self, field: ClipField, value: f32, hold_only: bool) -> Result<()> {
        if field == ClipField::Gain {
            ensure!((0.0..=1000.0).contains(&value), "全体の強さは 0 ～ 1000 % で指定してください");
            self.set_gain(value / 100.);
            return Ok(());
        }
        ensure!(
            value.fract() == 0. && (0.0..=MAX as f32).contains(&value),
            "フレームは 0 ～ 1000000 F の整数で指定してください"
        );
        let frame = value as u32;
        // A single translation never rounds the intermediate key times;
        // editing both endpoints separately would stretch the clip twice.
        if field == ClipField::Position {
            return self.reposition(frame, self.actor);
        }
        if field == ClipField::Duration {
            return self.resize(frame, hold_only);
        }
        if self.duration == 0 {
            ensure!(field == ClipField::Start, "ポーズは開始フレームを指定してください");
            return self.reposition(frame, self.actor);
        }
        let (start, end) = match field {
            ClipField::Start => (frame, self.end()),
            ClipField::End => (self.start, frame),
            ClipField::Gain | ClipField::Position | ClipField::Duration => unreachable!(),
        };
        ensure!(start < end, "終了を開始より後にしてください");
        if start == self.start {
            return self.resize(end - start, hold_only);
        }
        // Move to zero first so a left stretch near MAX has no temporary
        // overflow. Leave the original untouched if rounded keys collide.
        let mut next = self.clone();
        next.reposition(0, self.actor)?;
        next.resize(end - start, hold_only)?;
        next.reposition(start, self.actor)?;
        *self = next;
        Ok(())
    }
    /// A linked placement owns its target, timing, gain and identity. Work at
    /// 0 F while scaling so a late placement can accept a longer source.
    fn at_placement(&self, placed: &StudioClip) -> Result<Self> {
        let mut copy = self.clone();
        copy.id = placed.id.clone();
        copy.layer = placed.layer.clone();
        copy.link = placed.link.clone();
        copy.reposition(0, placed.actor)?;
        if placed.duration > 0 && copy.duration > 0 {
            copy.stretch(placed.duration)?;
        }
        copy.set_gain(placed.gain);
        copy.reposition(placed.start, placed.actor)?;
        Ok(copy)
    }
    pub(crate) fn retimed_frame(&self, frame: u32, duration: u32) -> u32 {
        crate::presets::scaled_frame(frame, self.duration, duration)
    }
    // Imported blinks can be ordinary face lanes, without the composer flag.
    // Only offer a hold edit if every lane can be rebuilt without losing keys.
    pub(crate) fn hold_minimum(&self) -> Option<u32> {
        if self.lyrics.is_some() || self.lanes.is_empty() {
            return None;
        }
        self.lanes.iter().try_fold(0, |minimum, lane| {
            let shape = composer::Shape::read(lane, self.duration)?;
            Some(minimum.max(shape.delay + shape.rise + shape.fall))
        })
    }
    fn resize(&mut self, duration: u32, hold_only: bool) -> Result<()> {
        if !hold_only || duration == self.duration {
            return self.stretch(duration);
        }
        let minimum = self.hold_minimum().context("保持時間を変更できる表情を選択してください")?;
        ensure!(duration >= minimum, "入りと戻りを保つには {minimum} F 以上必要です");
        let end = checked_frame(duration, self.start)?;
        let shapes = self.expression_shapes()?;
        let mut next = self.clone();
        next.fit_expression_bounds(self.start, end, &shapes)?;
        next.anchor = shapes[0].hold_frame(self.anchor, self.duration, duration);
        next.validate()?;
        *self = next;
        Ok(())
    }
    pub(crate) fn stretch(&mut self, duration: u32) -> Result<()> {
        if duration == self.duration {
            return Ok(());
        }
        ensure!(
            duration > 0 && self.duration > 0,
            "長さのあるクリップを選んでください"
        );
        let end = checked_frame(duration, self.start)?;
        let scale = |f| self.retimed_frame(f, duration);
        let mut draft = self.clone();
        draft.anchor = scale(self.anchor);
        draft.duration = duration;
        if let Some(layer)=&mut draft.layer{layer.blend=layer.blend.fit(duration);}
        for lane in &mut draft.lanes {
            match lane {
                Lane::Face { keys, .. } => {
                    for k in keys {
                        k.frame = scale(k.frame)
                    }
                }
                Lane::Bone { keys, off, .. } => {
                    for k in keys {
                        k.frame = scale(k.frame)
                    }
                    for f in off {
                        *f = scale(*f)
                    }
                }
            }
        }
        if let Some(r) = &mut draft.lyrics {
            r.end = end;
            for n in &mut r.notes {
                n.lo = self.start + scale(n.lo - self.start);
                n.hi = self.start + scale(n.hi - self.start);
            }
        }
        draft
            .validate()
            .context("短くするとキーや発音が重なります")?;
        *self = draft;
        Ok(())
    }
    // Preserve imported out-of-range values at unity. With a gain applied,
    // use the same limit for the track readout and the written keys.
    pub(crate) fn face_value(&self, value: f32) -> f32 {
        if self.gain == 1. {
            value
        } else {
            (value * self.gain).clamp(0., 1.)
        }
    }

    fn rendered(&self, lane: &Lane) -> Keys {
        match lane {
            Lane::Face { keys, .. } => Keys::Face(
                keys.iter()
                    .map(|k| FaceKey {
                        frame: self.start + k.frame,
                        value: self.face_value(k.value),
                    })
                    .collect(),
            ),
            Lane::Bone { keys, .. } => Keys::Bone(
                keys.iter()
                    .map(|k| BoneKey {
                        frame: self.start + k.frame,
                        pos: k.pos * self.gain,
                        rot: if self.gain == 1. {
                            k.rot
                        } else {
                            Quat::IDENTITY.slerp(k.rot, self.gain).normalize()
                        },
                        curves: k.curves,
                        vmd_layout: k.vmd_layout.clone(),
                    })
                    .collect(),
            ),
        }
    }
    fn edit_key(
        &mut self,
        lane: usize,
        key: usize,
        value: Option<i32>,
        time: Option<i32>,
    ) -> Result<()> {
        ensure!(self.lyrics.is_none(), "表情エディターで発音を調整してください");
        let lane = self
            .lanes
            .get_mut(lane)
            .context("トラックを選んでください")?;
        let old = lane.frame(key).context("キーを選んでください")?;
        let frame = shifted(old, time.unwrap_or(0));
        ensure!(
            frame <= self.duration
                && (key == 0 || lane.frame(key - 1).is_some_and(|p| p < frame))
                && lane.frame(key + 1).is_none_or(|n| frame < n),
            "隣のキーと重なるか範囲外です"
        );
        match lane {
            Lane::Face { keys, .. } => {
                keys[key].frame = frame;
                if let Some(v) = value {
                    keys[key].value = (keys[key].value + v as f32 / 100.).clamp(0., 1.)
                }
            }
            Lane::Bone { keys, off, .. } => {
                ensure!(value.is_none(), "ボーンの強さはクリップ全体で調整できます");
                keys[key].frame = frame;
                if let Ok(i) = off.binary_search(&old) {
                    off[i] = frame;
                }
            }
        }
        Ok(())
    }
}
struct Buffer {
    keys: Keys,
    off: BTreeSet<u32>,
}
impl Buffer {
    fn load(d: &Document, t: &Target) -> Self {
        let mut off = BTreeSet::new();
        if let Target::Bone(i, name) = t
            && let Some(bits) = d.scene.actors[*i].motion.physics_off.get(name)
        {
            off.extend(bits)
        }
        Self {
            keys: t.read(&d.scene),
            off,
        }
    }
    fn range(c: &StudioClip, lane: &Lane) -> (u32, u32) {
        if c.layer.is_some() { return (c.start, c.end()); }
        (
            c.start + lane.frame(0).unwrap(),
            c.start + lane.frame(lane.len() - 1).unwrap(),
        )
    }
    fn remove_original(&mut self, c: &StudioClip, lane: &Lane) -> Result<()> {
        let (lo, hi) = Self::range(c, lane);
        let expected = c.rendered(lane);
        let same = match (&self.keys, &expected) {
            (Keys::Face(all), Keys::Face(old)) => {
                let from = all.partition_point(|k| k.frame < lo);
                let until = all.partition_point(|k| k.frame <= hi);
                until - from == old.len()
                    && all[from..until]
                        .iter()
                        .zip(old)
                        .all(|(a, b)| a.frame == b.frame && (a.value - b.value).abs() <= 1e-6)
            }
            (Keys::Bone(all), Keys::Bone(old)) => {
                let from = all.partition_point(|k| k.frame < lo);
                let until = all.partition_point(|k| k.frame <= hi);
                let Lane::Bone { off, .. } = lane else {
                    unreachable!()
                };
                until - from == old.len()
                    && all[from..until].iter().zip(old).all(|(a, b)| {
                        a.frame == b.frame
                            && a.pos.abs_diff_eq(b.pos, 1e-5)
                            && (a.rot.dot(b.rot).abs() - 1.).abs() <= 1e-5
                            && a.curves == b.curves
                            && self.off.contains(&a.frame)
                                == off.binary_search(&(a.frame - c.start)).is_ok()
                    })
            }
            _ => false,
        };
        ensure!(
            same,
            "「{}」は配置後に編集されています。キーに変換してから再登録してください",
            lane.name()
        );
        let frames = expected.frames().into_iter().collect();
        self.keys.remove(&frames);
        self.off.retain(|f| !frames.contains(f));
        Ok(())
    }
    fn insert(&mut self, c: &StudioClip, lane: &Lane) -> usize {
        let (lo, hi) = Self::range(c, lane);
        // Rendered keys are already sorted in absolute frame coordinates.
        // Replace the inclusive interval without sorting the entire track.
        match (&mut self.keys, c.rendered(lane)) {
            (Keys::Face(track), Keys::Face(keys)) => {
                let a = track.partition_point(|k| k.frame < lo);
                let b = track.partition_point(|k| k.frame <= hi);
                track.splice(a..b, keys);
                b - a
            }
            (Keys::Bone(track), Keys::Bone(keys)) => {
                let a = track.partition_point(|k| k.frame < lo);
                let b = track.partition_point(|k| k.frame <= hi);
                for old in track.splice(a..b, keys) {
                    self.off.remove(&old.frame);
                }
                if let Lane::Bone { off, .. } = lane {
                    self.off.extend(off.iter().map(|f| c.start + f));
                }
                b - a
            }
            _ => unreachable!("a clip lane always targets its own track type"),
        }
    }
}
type Update = (usize, Option<StudioClip>);
impl History {
    fn update(&self, clips: &mut Vec<StudioClip>, redo: bool) {
        for step in 0..self.old.len() {
            // Timeline edits may detach multiple clips, in descending index
            // order. Undo must restore them in the opposite order.
            let j = if redo {
                step
            } else {
                self.old.len() - 1 - step
            };
            let (index, prior) = &self.old[j];
            let (_, next) = &self.new[j];
            let (before, after) = if redo { (prior, next) } else { (next, prior) };
            match (before, after) {
                (None, Some(v)) if *index <= clips.len() => clips.insert(*index, v.clone()),
                (Some(_), None) if *index < clips.len() => {
                    clips.remove(*index);
                }
                (Some(_), Some(v)) if *index < clips.len() => clips[*index] = v.clone(),
                _ => {}
            }
        }
    }
}
// The catalog is shared across tabs. Remember the original editable clip
// because the serialized preset has a new ID and is relative to frame zero.
pub(crate) struct MixRegistration {
    document: u64,
    revision: u64,
    model: std::path::PathBuf,
    destination: String,
    draft: StudioClip,
    name: String,
    tags: String,
    favorite: bool,
    placement: Placement,
    from_library: bool,
}

impl Document {
    fn independent_mix(&self) -> Option<&StudioClip> {
        let state = &self.clip_state;
        let clip = state.draft.as_ref()?;
        (self.timeline.mode == crate::sheet::Mode::Expressions
            && self.lyrics.mixing
            && clip.envelope
            && clip.actor == self.actor
            && clip.link.is_none()
            && state.current.is_none()
            && state.conflict.is_none()
            && !state.linked
            && state.placement != Placement::Linked)
            .then_some(clip)
    }

    pub(crate) fn begin_mix_registration(
        &self,
        item: &crate::presets::Item,
    ) -> Option<MixRegistration> {
        let draft = self.independent_mix()?;
        let actor = self.scene.actors.get(self.actor)?;
        let state = &self.clip_state;
        let source = item.source_clip()?;
        if source.id == draft.id
            || source.actor != 0
            || source.start != 0
            || source.name != state.name.trim()
            || item.tags() != state.tags.trim()
            || item.favorite() != state.favorite
        {
            return None;
        }
        // clip_snapshot gives the saved copy its own name and ID and
        // removes its location. Everything else must match the live mix.
        let original = StudioClip {
            layer: None,
            actor: draft.actor,
            start: draft.start,
            id: draft.id.clone(),
            name: draft.name.clone(),
            ..source.clone()
        };
        if &original != draft {
            return None;
        }
        Some(MixRegistration {
            document: self.mcp_id,
            revision: self.version,
            model: actor.model.path.clone(),
            destination: source.id.clone(),
            draft: original,
            name: state.name.clone(),
            tags: state.tags.clone(),
            favorite: state.favorite,
            placement: state.placement,
            from_library: state.from_library,
        })
    }

    pub(crate) fn finish_mix_registration(
        &mut self,
        mut pending: MixRegistration,
        saved: &StudioClip,
    ) -> bool {
        let state = &self.clip_state;
        if self.mcp_id != pending.document
            || self.version != pending.revision
            || !saved.envelope
            || saved.id != pending.destination
            || self.independent_mix() != Some(&pending.draft)
            || self.scene.actors.get(self.actor).is_none_or(|a| {
                !a.accessory.is_empty() || a.model.path != pending.model
            })
            || state.name != pending.name
            || state.tags != pending.tags
            || state.favorite != pending.favorite
            || state.placement != pending.placement
            || state.from_library != pending.from_library
        {
            return false;
        }
        // Update only the identity and the comparison baseline. Restaging
        // would reset the selected morph, preview position, filters and timing.
        let state = &mut self.clip_state;
        let Some(draft) = state.draft.as_mut() else {
            return false;
        };
        draft.id.clone_from(&saved.id);
        if saved.name != pending.name.trim() {
            // Library registration may assign a suffix to a duplicate name.
            state.name.clone_from(&saved.name);
            pending.name.clone_from(&saved.name);
        }
        draft.name.clone_from(&state.name);
        pending.draft.id.clone_from(&draft.id);
        pending.draft.name = pending.name;
        state.library_original = Some(Box::new((pending.draft, pending.tags, pending.favorite)));
        state.from_library = true;
        true
    }

    pub(crate) fn can_switch_expression(&self) -> bool {
        let s = &self.clip_state;
        if !self.has_clip_draft() {
            return true;
        }
        s.from_library
            && s.current.is_none()
            && s.conflict.is_none()
            && !s.linked
            && s.library_original.as_deref().is_some_and(|(original, tags, favorite)| {
                s.draft.as_ref() == Some(original)
                    && s.name == original.name
                    && &s.tags == tags
                    && s.favorite == *favorite
            })
    }

    pub(crate) fn clip_switch_hint(&self, english: bool) -> Option<&'static str> {
        if self.can_switch_expression() {
            return None;
        }
        let s = &self.clip_state;
        let (ja, en) = if s.conflict.is_some() {
            ("重なるキーの扱いを選んでください", "Resolve the key overlap first")
        } else if s.current.is_some() {
            ("編集中　「更新」で反映、「戻す」で取り消し", "Update or revert to switch clips")
        } else if s.from_library || s.draft.as_ref().is_some_and(|clip| clip.envelope) {
            ("編集中　「配置」か「戻す」を選んでください", "Place or revert to switch clips")
        } else {
            ("作成中　「登録」で確定、「戻す」で取り消し", "Set or revert to switch clips")
        };
        Some(if english { en } else { ja })
    }
    pub(crate) fn has_clip_draft(&self) -> bool {
        let state = &self.clip_state;
        if state.conflict.is_some() {
            return true;
        }
        let Some(draft) = state.draft.as_ref() else {
            return false;
        };
        state
            .current
            .and_then(|i| self.clips.get(i))
            .is_none_or(|original| {
                original != draft
                    || original.name != state.name
                    || original.link.is_some() != state.linked
            })
    }
    fn select_clip(&mut self, index: usize) -> Result<()> {
        let clip = self
            .clips
            .get(index)
            .context("クリップを選択してください")?;
        self.timeline.clip_range = None;
        self.clip_state = State {
            current: Some(index),
            visited_clips: self.clip_state.visited_clips,
            hold_only: self.clip_state.hold_only
                && self.clip_state.current == Some(index) && clip.hold_minimum().is_some(),
            blink_choice: self.clip_state.blink_choice.take(),
            shelf: std::mem::take(&mut self.clip_state.shelf),
            draft: Some(clip.clone()),
            name: clip.name.clone(),
            linked: clip.link.is_some(),
            edits: std::mem::take(&mut self.clip_state.edits),
            ..Default::default()
        };
        Ok(())
    }
    pub(crate) fn clear_clip(&mut self) {
        self.clip_state = State {
            visited_clips: self.clip_state.visited_clips,
            blink_choice: self.clip_state.blink_choice.take(),
            shelf: std::mem::take(&mut self.clip_state.shelf),
            edits: std::mem::take(&mut self.clip_state.edits),
            ..Default::default()
        };
    }
    pub(crate) fn set_clip_range(&mut self, a: u32, b: u32) -> Result<()> {
        ensure!(!self.has_clip_draft(), "編集中のクリップを反映するか「戻す」で取り消してください");
        // The working interval can extend past the last key. Only placing
        // the clip commits that change to the scene and its undo history.
        let (lo, hi) = clip_bounds(a, b);
        if self.clip_state.current.is_some() {
            self.clear_clip();
        }
        self.timeline.clip_range = Some((self.actor, lo, hi));
        if self.clip_state.composer.open && self.clip_state.draft.is_none() {
            self.clip_state.composer.pending_bounds = Some((lo, hi));
        }
        Ok(())
    }

    pub(crate) fn explicit_clip_range(&self) -> Option<(u32, u32)> {
        let (actor, first, last) = self.timeline.clip_range?;
        (actor == self.actor && first < last && last <= MAX).then_some((first, last))
    }
    pub(crate) fn has_clip_history(&self, version: u64) -> bool {
        self.clip_state.edits.contains_key(&version)
    }
    pub(crate) fn clip_history_label(&self, version: u64) -> Option<HistoryAction> {
        self.clip_state.edits.get(&version)?.label
    }
    pub(crate) fn clip_history(&mut self, version: u64, redo: bool) {
        let Some(edit) = self.clip_state.edits.get(&version) else {
            return;
        };
        edit.update(&mut self.clips, redo);
        if let Some((before, after)) = &edit.lyrics {
            let selected = self.lyrics.active.filter(|&i| {
                if before.len() != after.len() {
                    return false;
                }
                let Some((a, b)) = before.get(i).zip(after.get(i)) else {
                    return false;
                };
                a == b || (a.actor == b.actor && edit.new.len() == 1 && edit.old.len() == 1)
            });
            self.lyrics.regions = if redo { after.clone() } else { before.clone() };
            self.lyrics.active = selected;
            self.lyrics.selected = selected.map_or(0, |i| {
                self.lyrics
                    .selected
                    .min(self.lyrics.regions[i].notes.len().saturating_sub(1))
            });
        }
        // Restoring or deleting a lower index can renumber every later
        // placement, including the one that moved into the freed frames.
        let restored = if redo { &edit.new } else { &edit.old };
        let focus = edit.focus.and_then(|(index, lane)| restored.iter()
            .find(|(i, _)| *i == index).and_then(|(_, c)| c.as_ref().map(|c| (c, lane))));
        let idx = focus.or_else(|| restored.iter().find_map(|(_, c)| c.as_ref().map(|c| (c, 0))))
            .and_then(|(c, lane)| self.clips.iter().position(|clip| clip.id == c.id)
                .map(|index| (index, lane.min(c.lanes.len().saturating_sub(1)))));
        self.clear_clip();
        if let Some((index, lane)) = idx && self.select_clip(index).is_ok() {
            self.clip_state.selected_lane = lane;
        }
    }
    pub(crate) fn clip_preview(&mut self, frame: f32) -> Option<Vec<crate::scene::Pose>> {
        let relative = self.clip_state.preview?;
        let lens = self.audition_lens();
        let solo = (self.clip_state.audition.library.is_some() && lens != audition::Lens::Scene)
            || (lens == audition::Lens::Face && self.previewing_expression_mix());
        let c = self
            .clip_state
            .audition
            .library
            .as_ref()
            .map(|(_, clip)| clip)
            .or(self.clip_state.draft.as_ref())?;
        let actor = self.scene.actors.get_mut(self.actor)?;
        // A face-on audition of a mix needs the same neutral pose as the
        // library, even when the scene's dancer has turned away. The Scene
        // lens still shows this mix on the actual pose and other face keys.
        let original = solo.then(|| std::mem::take(&mut actor.motion));
        // An audition temporarily replaces only its own channels. Other clips
        // on the actor continue to play normally in the scene preview.
        let saved_layers = (!actor.motion.overlays.is_empty()).then(|| actor.motion.overlays.clone());
        if saved_layers.is_some() {
            let view = std::sync::Arc::make_mut(&mut actor.motion.overlays);
            for lane in &c.lanes {
                match lane {
                    Lane::Face { name, .. } => { view.faces.remove(name); }
                    Lane::Bone { name, .. } => { view.bones.remove(name); }
                }
            }
        }
        let mut faces = Vec::new();
        let mut bones = Vec::new();
        // Only single-frame samples enter the live model, for one evaluation.
        // Neither the authored motion nor the physics cache is committed.
        for lane in &c.lanes {
            match lane {
                Lane::Face { name, keys } => {
                    let weight = crate::scene::face(keys, relative as f32) * c.gain;
                    let old = actor.motion.faces.insert(
                        name.clone(),
                        vec![FaceKey {
                            frame: 0,
                            value: weight.clamp(0., 1.),
                        }],
                    );
                    faces.push((name.clone(), old));
                }
                Lane::Bone { name, keys, .. } => {
                    let (pos, rot) = crate::scene::bone(keys, relative as f32);
                    let value = BoneKey {
                        frame: 0,
                        pos: pos * c.gain,
                        rot: Quat::IDENTITY.slerp(rot, c.gain).normalize(),
                        curves: [crate::scene::LINE; 4],
                        ..Default::default()
                    };
                    let old = actor.motion.bones.insert(name.clone(), vec![value]);
                    bones.push((name.clone(), old));
                }
            }
        }
        // Face and body lenses isolate the mesh even when a draft retains
        // its authored pose. The scene lens must still skin all actors.
        let pose = if lens == audition::Lens::Scene {
            crate::scene::pose(&self.scene, frame)
        } else {
            crate::scene::audition_pose(&self.scene, frame, self.actor)
        };
        let motion = &mut self.scene.actors[self.actor].motion;
        if let Some(saved) = saved_layers { motion.overlays = saved; }
        if let Some(original) = original {
            *motion = original;
            return Some(pose);
        }
        for (name, prev) in faces {
            if let Some(v) = prev {
                motion.faces.restore(name, v);
            } else {
                motion.faces.remove(&name);
            }
        }
        for (name, prev) in bones {
            if let Some(v) = prev {
                motion.bones.restore(name, v);
            } else {
                motion.bones.remove(&name);
            }
        }
        Some(pose)
    }
    fn write_clips(
        &mut self,
        updates: Vec<Update>,
        action: Action,
        confirmed: bool,
        keys_only: bool,
    ) -> Result<bool> {
        let Some(count) =
            self.commit_clips(updates, Some(action), confirmed, keys_only, || Ok(()))?
        else {
            return Ok(true);
        };
        self.clip_state.conflict = Some(Conflict {
            count,
            version: self.version,
            action,
            actor: self.actor,
            frame: self.frame,
        });
        Ok(false)
    }

    /// A library revision has its own confirmation dialog. Build a fresh
    /// transaction on each attempt, without arming Action::Confirm.
    pub(crate) fn revise_linked(
        &mut self,
        link: &str,
        source: &StudioClip,
        confirmed: bool,
        persist: impl FnOnce() -> Result<()>,
    ) -> Result<std::result::Result<usize, usize>> {
        let mut updates = Vec::new();
        for (i, placed) in self.clips.iter().enumerate() {
            if !placed.linked_to(link) {
                continue;
            }
            if updates.is_empty() {
                ensure!(
                    !self.has_drafts(),
                    "未登録の変更を登録または破棄してください"
                );
                ensure!(
                    self.clip_state.conflict.is_none(),
                    "クリップの配置を確定または取り消してください"
                );
                source.validate()?;
            }
            updates.push((i, Some(source.at_placement(placed)?)));
        }
        if updates.is_empty() {
            persist()?;
            return Ok(Ok(0));
        }
        let count = updates.len();
        let refresh = self.clip_state.current.filter(|&current| {
            updates.iter().any(|&(i, _)| i == current) && !self.has_clip_draft()
        });
        if let Some(conflicts) = self.commit_clips(updates, None, confirmed, false, persist)? {
            return Ok(Err(conflicts));
        }
        // The library operation does not navigate to a different model or
        // time. Refresh only a clean selection that was actually replaced.
        if let Some(i) = refresh {
            let _ = self.select_clip(i);
        }
        Ok(Ok(count))
    }

    /// Some(count) means confirmation is required and nothing was written.
    /// None for 'action' keeps the library's own selection and confirmation path.
    fn commit_clips(
        &mut self,
        mut updates: Vec<Update>,
        action: Option<Action>,
        confirmed: bool,
        keys_only: bool,
        persist: impl FnOnce() -> Result<()>,
    ) -> Result<Option<usize>> {
        if keys_only {
            ensure!(
                matches!(action, Some(Action::Place | Action::CopyHere))
                    && updates.len() == 1
                    && updates[0].0 == self.clips.len()
                    && updates[0].1.is_some(),
                "キー配置が無効です"
            );
        }
        for (i, next) in updates.iter_mut().filter_map(|(i, v)| v.as_mut().map(|c| (*i, c))) {
            if !keys_only && i == self.clips.len() && next.lyrics.is_none() && !next.envelope
                && (matches!(action, Some(Action::Bind | Action::MakeMotion))
                    || next.lanes.iter().any(|l| matches!(l, Lane::Bone { .. })) || next.layer.is_some())
            {
                let blend=next.layer.as_ref().map(|l|l.blend).unwrap_or_default();
                next.layer = Some(layers::Overlay{blend,..Default::default()});
            }
        }
        let keep = matches!(action, Some(Action::Detach));
        let mut buffers = BTreeMap::<Target, Buffer>::new();
        let mut before = Vec::new();
        let mut changed = BTreeSet::new();
        for (index, _) in &updates {
            ensure!(
                *index <= self.clips.len() && changed.insert(*index),
                "クリップの選択を確認してください"
            );
            let old = self.clips.get(*index).cloned();
            if keep && let Some(c)=&old && let Some(layer)=&c.layer
                && (layer.blend.head>0 || layer.blend.tail>0) {
                ensure!((u64::from(c.duration)+1)*c.lanes.len() as u64<=4_000_000,
                    "キー数の上限を超えます。短い区間に分けてください");
                for lane in &c.lanes {
                    let t=lane.target(c.actor);
                    let mut buf=Buffer::load(self,&t);
                    buf.bake_join(self,&t,c)?;
                    buffers.insert(t,buf);
                }
            }
            if !keep && let Some(prior) = &old {
                prior.compatible(&self.scene, prior.actor)?;
                for (i, lane) in prior.lanes.iter().enumerate() {
                    if !prior.projected(i) { continue; }
                    let t = lane.target(prior.actor);
                    let buf = buffers.entry(t.clone()).or_insert_with(|| Buffer::load(self, &t));
                    buf.remove_original(prior, lane)?;
                    buf.restore_under(prior, i);
                }
            }
            before.push((*index, old));
        }
        let mut occupied = BTreeMap::<Target, Vec<(u32, u32)>>::new();
        for (index, c) in self.clips.iter().enumerate() {
            if changed.contains(&index) {
                continue;
            }
            for lane in &c.lanes {
                occupied
                    .entry(lane.target(c.actor))
                    .or_default()
                    .push(Buffer::range(c, lane));
            }
        }
        let mut conflicts = 0;
        let mut end = self.scene.end;
        let mut lyrics_changed = false;
        let mut lyrics = Vec::new();
        let mut lyric_slot = None;
        if !keep
            && !keys_only
            && before
                .iter()
                .chain(&updates)
                .any(|(_, item)| item.as_ref().is_some_and(|v| v.lyrics.is_some()))
        {
            lyrics_changed = true;
            lyrics = self.lyrics.regions.clone();
            for (_, item) in &before {
                if let Some(region) = item.as_ref().and_then(|v| v.lyrics.as_ref()) {
                    let i = lyrics
                        .iter()
                        .position(|r| r == region)
                        .context("口パクが変更されています。表情エディターで調整してください")?;
                    if updates.len() == 1 {
                        lyric_slot = Some(i);
                    }
                    lyrics.remove(i);
                }
            }
        }
        for (_, item) in &mut updates {
            let Some(next) = item else { continue };
            next.validate()?;
            next.compatible(&self.scene, next.actor)?;
            if !keep
                && !keys_only
                && let Some(region) = &next.lyrics
            {
                ensure!(
                    !lyrics.iter().any(|r| r.actor == region.actor
                        && r.start < region.end
                        && region.start < r.end),
                    "既存の口パクと重なります。配置位置を変更してください"
                );
                lyrics.insert(lyric_slot.unwrap_or(lyrics.len()), region.clone());
            }
            end = end.max(next.end());
            let mut under = Vec::new();
            for (i, lane) in next.lanes.iter().enumerate() {
                let t = lane.target(next.actor);
                let (lo, hi) = Buffer::range(next, lane);
                let ranges = occupied.entry(t.clone()).or_default();
                ensure!(
                    !ranges.iter().any(|&(a, b)| a <= hi && b >= lo),
                    "「{}」に別のクリップがあります。位置をずらすか先にキーに変換してください",
                    lane.name()
                );
                ranges.push((lo, hi));
                let buf = buffers
                    .entry(t.clone())
                    .or_insert_with(|| Buffer::load(self, &t));
                if next.layer.is_some() {
                    let project = next.projected(i);
                    under.push(buf.segment(lane, lo, hi, project));
                    if project { buf.insert(next, lane); }
                } else if keep {
                    let mut copy = Buffer::load(self, &t);
                    copy.remove_original(next, lane)?;
                } else {
                    conflicts += buf.insert(next, lane);
                }
            }
            if let Some(layer) = &mut next.layer {
                layer.under = under;
                layer.base.retain(|i| *i < next.lanes.len());
            }
        }
        if conflicts > 0 && !confirmed {
            return Ok(Some(conflicts));
        }
        persist()?;
        let mut placement = None;
        let snapshot = if buffers.is_empty() {
            self.snapshot()
        } else {
            let mut before = self.snapshot_tracks(buffers.keys());
            if let Some(action @ (Action::Place | Action::CopyHere | Action::Duplicate)) = action
                && let [(_, Some(clip))] = updates.as_slice()
            {
                placement = self.placement_pick(clip, action == Action::Duplicate, &mut before);
            }
            if placement.is_none() {
                before.selection.clear();
            }
            before
        };
        let mut flags = Vec::new();
        if !buffers.is_empty() {
            for (t, buffer) in buffers {
                t.write(&mut self.scene, buffer.keys);
                if matches!(t, Target::Bone(..)) {
                    flags.push((t, buffer.off.into_iter().collect()));
                }
            }
        }
        let lyric_edit = if lyrics_changed {
            self.lyrics.active = None;
            self.lyrics.selected = 0;
            Some((
                std::mem::replace(&mut self.lyrics.regions, lyrics.clone()),
                lyrics,
            ))
        } else {
            None
        };
        // An ordinary-key placement shares the full collision and undo path
        // but creates neither a clip owner nor a lyric region.
        let focus = if keys_only && placement.is_none() {
            updates[0]
                .1
                .as_ref()
                .map(|clip| (clip.lanes[0].target(clip.actor), clip.cursor()))
        } else {
            None
        };
        let label = match action {
            _ if keys_only => HistoryAction::Keys,
            Some(Action::Bind | Action::MakeMotion) => HistoryAction::ClipBind,
            Some(Action::Detach) => HistoryAction::ClipExpand {
                clips: 1,
                tracks: before.iter().filter_map(|(_, c)| c.as_ref()).map(|c| c.lanes.len()).sum(),
                by_keys: false,
            },
            Some(Action::RemoveClip) => HistoryAction::ClipDelete,
            Some(Action::Duplicate) => HistoryAction::ClipDuplicate,
            Some(Action::Unlink) => HistoryAction::ClipUnlink,
            Some(Action::Place | Action::CopyHere) => HistoryAction::ClipPlace,
            _ => HistoryAction::ClipUpdate,
        };
        let entry = History {
            label: Some(label),
            focus: self.clip_state.current.map(|i| (i, self.clip_state.selected_lane)),
            old: before,
            new: if keys_only {
                vec![(updates[0].0, None)]
            } else {
                updates
            },
            lyrics: lyric_edit,
        };
        entry.update(&mut self.clips, true);
        let index = entry.new.first().and_then(|(i, v)| v.as_ref().map(|_| *i));
        self.extend(end);
        self.clip_state.editing_clip = true;
        self.commit(snapshot);
        for (t, values) in flags {
            self.record_flags(&t, values);
        }
        self.clip_state.editing_clip = false;
        layers::refresh(&mut self.scene, &self.clips);
        let edits = &mut self.clip_state.edits;
        edits.insert(self.changed, entry);
        while edits.len() > crate::edit::HISTORY_LIMIT {
            edits.pop_first();
        }
        let Some(action) = action else {
            return Ok(None);
        };
        if action == Action::MakeMotion {
            self.select_clip(index.context("クリップを選択できません")?)?;
            return Ok(None);
        }
        if let Some(pick) = placement {
            if let Some(index) = index {
                self.select_clip(index)?;
                self.clip_state.selected_lane = pick.lane;
            } else {
                self.clear_clip();
            }
            self.reveal_placement(pick);
            return Ok(None);
        }
        if action == Action::Place {
            self.timeline.clear_key_pick();
        }
        if let Some(index) = index {
            let lane = self.clip_state.selected_lane;
            self.select_clip(index)?;
            let clip = &self.clips[index];
            let editing = matches!(
                action,
                Action::Edit | Action::TrackEdit | Action::ApplyLinked | Action::Unlink
            );
            if editing {
                self.clip_state.selected_lane = lane.min(clip.lanes.len() - 1);
            }
            if action == Action::TrackEdit {
                return Ok(None);
            }
            let f = if editing || action == Action::Duplicate {
                self.frame.clamp(clip.start, clip.end())
            } else {
                clip.cursor()
            };
            let target = clip.lanes[self.clip_state.selected_lane].target(clip.actor);
            let range = (clip.start, clip.end());
            let clip_view = matches!(
                self.timeline.mode,
                crate::sheet::Mode::Expressions | crate::sheet::Mode::Clips
            );
            let (left, span) = (self.graph.left, self.graph.span);
            if !clip_view {
                self.timeline.reveal_assignment(false);
            }
            self.choose(target);
            if clip_view {
                if left <= range.0 as f32 && left + span >= range.1 as f32 {
                    self.graph.left = left;
                    self.graph.span = span;
                } else {
                    crate::sheet::frame_window(&mut self.graph, range.0, range.1);
                }
            }
            self.seek(f);
        } else {
            self.clear_clip();
            if let Some((target, frame)) = focus {
                if self.timeline.mode != crate::sheet::Mode::Expressions {
                    self.timeline.reveal_assignment(false);
                }
                self.choose(target);
                self.seek(frame);
            }
        }
        Ok(None)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureSource {
    SelectionSpan,
    WorkArea,
    SelectedKeys,
}

impl Document {
    pub(crate) fn capture_selected_preset(&self) -> Result<StudioClip> {
        self.capture_from(CaptureSource::SelectedKeys)
    }

    /// Temporary display suffixes are local to a model. A preset must be
    /// able to identify the source channel on another model by name alone.
    fn ambiguous_sources<'a>(names: impl Iterator<Item = &'a str>) -> BTreeSet<&'a str> {
        let mut seen = BTreeSet::new();
        names.filter(|&name| name.is_empty() || !seen.insert(name)).collect()
    }

    /// FrameWeave's ExportPose samples every named channel, including neutral
    /// channels. A receiving model may already have a non-neutral pose.
    pub(crate) fn capture_current_preset_pose(&self) -> Result<StudioClip> {
        let actor = self.scene.actors.get(self.actor)
            .filter(|a| a.accessory.is_empty())
            .context("モデルを選択してください")?;
        let model = &actor.model;
        let draft = (self.draft.frame == self.frame).then_some(&self.draft);
        let mut lanes = Vec::with_capacity(model.bones.len() + model.morphs.len());
        let bones = Self::ambiguous_sources((0..model.bones.len()).map(|i| model.bone_source(i)));
        for (i, bone) in model.bones.iter().enumerate() {
            let name = model.bone_source(i);
            let track = actor.motion.bones.get(&bone.name).map(Vec::as_slice).unwrap_or_default();
            let pending = draft.and_then(|d| d.changes.get(&(self.actor, bone.name.clone())));
            if bones.contains(name) {
                ensure!(track.is_empty() && pending.is_none(), "空欄または同名のボーン「{name}」を区別できません");
                continue;
            }
            let (pos, rot) = pending.map(|k| (k.pos, k.rot))
                .unwrap_or_else(|| crate::scene::bone(track, self.frame as f32));
            lanes.push(Lane::Bone {
                name: name.to_owned(),
                keys: vec![BoneKey { frame: 0, pos, rot, curves: [crate::scene::LINE; 4], ..Default::default() }],
                off: Vec::new(),
            });
        }
        let faces = Self::ambiguous_sources((0..model.morphs.len()).map(|i| model.face_source(i)));
        for (i, morph) in model.morphs.iter().enumerate() {
            let name = model.face_source(i);
            let track = actor.motion.faces.get(&morph.name).map(Vec::as_slice).unwrap_or_default();
            let pending = draft.and_then(|d| d.faces.get(&(self.actor, morph.name.clone())));
            if faces.contains(name) {
                ensure!(track.is_empty() && pending.is_none(), "空欄または同名の表情「{name}」を区別できません");
                continue;
            }
            let value = pending.copied().unwrap_or_else(|| crate::scene::face(track, self.frame as f32));
            lanes.push(Lane::Face {
                name: name.to_owned(),
                keys: vec![FaceKey { frame: 0, value }],
            });
        }
        ensure!(!lanes.is_empty(), "登録できるボーンや表情がありません");
        let clip = StudioClip {
            layer: None,
            actor: self.actor,
            id: id(),
            name: format!("{}　{} F", model.name, self.frame),
            link: None,
            start: 0,
            duration: 0,
            anchor: 0,
            gain: 1.,
            envelope: false,
            text: String::new(),
            lyrics: None,
            lanes,
        };
        clip.validate()?;
        Ok(clip)
    }

    pub(crate) fn capture_clip(&self, range: bool) -> Result<StudioClip> {
        self.capture_from(if range {
            CaptureSource::WorkArea
        } else {
            CaptureSource::SelectionSpan
        })
    }

    fn capture_from(&self, source: CaptureSource) -> Result<StudioClip> {
        let mut selection = if source == CaptureSource::WorkArea {
            Default::default()
        } else {
            (*self.timeline.group).clone()
        };
        if source == CaptureSource::WorkArea {
            let targets = if self.timeline.selected_rows.is_empty() {
                BTreeSet::from([self.target.clone()])
            } else {
                self.timeline.selected_rows.clone()
            };
            for t in targets {
                let (_, frames) = t.frames_in(&self.scene, self.start, self.last);
                if !frames.is_empty() {
                    selection.insert(t, frames.into_iter().collect());
                }
            }
        } else if selection.is_empty() {
            ensure!(
                !self.sel.is_empty(),
                "グラフかキー一覧でボーンまたは表情のキーを選択してください"
            );
            selection.insert(self.target.clone(), self.sel.clone());
        }
        let mut first = MAX;
        let mut last = 0;
        for (t, frames) in &selection {
            ensure!(
                matches!(t,Target::Bone(i,_)|Target::Face(i,_) if *i==self.actor),
                "同じモデルのボーンまたは表情を選択してください"
            );
            if let (Some(&a), Some(&b)) = (frames.first(), frames.last()) {
                first = first.min(a);
                last = last.max(b);
            }
        }
        ensure!(last >= first, "選択範囲にキーがありません");
        let mut lanes = Vec::new();
        for (t, frames) in selection {
            let (Some(&lo), Some(&hi)) = (frames.first(), frames.last()) else {
                continue;
            };
            let name = t.caption(&self.scene);
            // Binding a clip protects hand corrections in its interval. A
            // preset copies only the keys explicitly chosen by the user.
            let data = if source == CaptureSource::SelectionSpan {
                t.read(&self.scene)
            } else {
                t.read_selected(&self.scene, &frames)
            };
            match data {
                Keys::Bone(mut keys) => {
                    if source == CaptureSource::SelectionSpan {
                        keys.retain(|k| lo <= k.frame && k.frame <= hi);
                    }
                    ensure!(source != CaptureSource::SelectedKeys || keys.len() == frames.len(),
                        "キーを選択し直してください");
                    if keys.is_empty() {
                        continue;
                    }
                    let mut off = Vec::new();
                    let flags = self.scene.actors[self.actor].motion.physics_off.get(&name);
                    for k in &mut keys {
                        let disabled =
                            flags.is_some_and(|flags| flags.binary_search(&k.frame).is_ok());
                        k.frame -= first;
                        if disabled {
                            off.push(k.frame);
                        }
                    }
                    lanes.push(Lane::Bone { name, keys, off });
                }
                Keys::Face(mut keys) => {
                    if source == CaptureSource::SelectionSpan {
                        keys.retain(|k| lo <= k.frame && k.frame <= hi);
                    }
                    ensure!(source != CaptureSource::SelectedKeys || keys.len() == frames.len(),
                        "キーを選択し直してください");
                    if keys.is_empty() {
                        continue;
                    }
                    for k in &mut keys {
                        k.frame -= first;
                    }
                    lanes.push(Lane::Face { name, keys });
                }
                _ => unreachable!(),
            }
        }
        let first_lane = lanes.first().context("範囲内にキーがありません")?;
        let anchor = if (first..=last).contains(&self.frame) {
            self.frame - first
        } else if let Lane::Face { keys, .. } = first_lane {
            keys.iter()
                .max_by(|a, b| a.value.total_cmp(&b.value))
                .map_or(0, |k| k.frame)
        } else {
            0
        };
        let src = StudioClip {
            layer: None,
            actor: self.actor,
            id: id(),
            name: format!("{}  {}–{} F", first_lane.name(), first, last),
            link: None,
            start: first,
            duration: last - first,
            anchor,
            gain: 1.,
            envelope: false,
            text: String::new(),
            lyrics: None,
            lanes,
        };
        src.validate()?;
        Ok(src)
    }
    fn publish_clip(&mut self, action: Action, confirmed: bool) -> Result<bool> {
        let state = &self.clip_state;
        let mut next = state.draft.clone().context("クリップを選択してください")?;
        let name = state.name.trim();
        ensure!(
            !name.is_empty() && !name.chars().any(char::is_control),
            "クリップ名を入力してください"
        );
        next.name = name.to_owned();
        let source = state.current.and_then(|i| self.clips.get(i));
        if !state.linked {
            next.link = None;
        }
        let mut updates = Vec::new();
        match action {
            Action::Bind => {
                ensure!(source.is_none(), "新しい選択範囲を取り込んでください");
                updates.push((self.clips.len(), Some(next)));
            }
            Action::Detach | Action::RemoveClip | Action::Unlink | Action::Duplicate => {
                let origin = source.filter(|clip| clip.id == next.id)
                    .context("配置済みのクリップを選択してください")?;
                ensure!(origin.actor == self.actor, "クリップを配置したモデルを選択してください");
                let index = state.current.unwrap();
                match action {
                    Action::Duplicate => {
                        let (start, _) = origin.duplicate_span(self.frame)?;
                        next.reposition(start, origin.actor)?;
                        next.id = id();
                        updates.push((self.clips.len(), Some(next)));
                    }
                    Action::Unlink => {
                        ensure!(origin.link.is_some(), "リンクされたクリップを選択してください");
                        next.link = None;
                        updates.push((index, Some(next)));
                    }
                    _ => updates.push((index, None)),
                }
            }
            Action::Edit | Action::TrackEdit => {
                let i = state
                    .current
                    .context("編集するクリップを選択してください")?;
                ensure!(
                    self.clips.get(i).is_some_and(|c| c.id == next.id),
                    "配置元が変更されました"
                );
                updates.push((i, Some(next)));
            }
            Action::Place | Action::CopyHere => {
                let at = if matches!(action, Action::CopyHere) {
                    self.frame
                        .checked_sub(next.anchor)
                        .context("基準位置までフレームが足りません")?
                } else {
                    next.start
                };
                next.reposition(at, self.actor)?;
                let preset_id = next.id.clone();
                next.id = id();
                if state.from_library && state.placement == Placement::Linked {
                    next.link = Some(preset_id);
                } else if state.linked
                    && let Some(origin) = source
                {
                    let link = origin.link.clone().unwrap_or_else(|| origin.id.clone());
                    next.link = Some(link)
                } else {
                    next.link = None
                }
                updates.push((self.clips.len(), Some(next)));
            }
            Action::ApplyLinked => {
                let origin = source.context("リンク元を選んでください")?;
                let link = origin.link.as_ref().unwrap_or(&origin.id);
                for (i, c) in self.clips.iter().enumerate() {
                    if !c.linked_to(link) && !same_source(&c.id, link) {
                        continue;
                    }
                    let copy = if c.id == origin.id {
                        let mut edited = next.clone();
                        edited.id = c.id.clone();
                        edited.link = c.link.clone();
                        edited
                    } else {
                        next.at_placement(c)?
                    };
                    updates.push((i, Some(copy)))
                }
                ensure!(updates.len() > 1, "連動しているクリップがありません");
                updates.sort_by_key(|(i, _)| Some(*i) != state.current);
            }
            _ => bail!("配置モードが不正です"),
        }
        let keys_only = state.from_library && state.placement == Placement::Keys;
        self.write_clips(updates, action, confirmed, keys_only)
    }

    pub(crate) fn clip_track_blocker(&self, english: bool) -> Option<&'static str> {
        if self.has_drafts() {
            Some(if english { "Key or discard pending edits first." }
                else { "未登録の変更を登録または破棄してください" })
        } else if self.clip_state.current.is_some() || self.clip_state.conflict.is_some() {
            self.clip_switch_hint(english)
        } else {
            None
        }
    }

    // The clip's overall span can include unrelated keys before the first
    // key or after the last key of a shorter lane. Select only owned times.
    fn placed_graph_keys(&self) -> Result<(Target, BTreeSet<u32>)> {
        let clip = self.clip_state.current.and_then(|i| self.clips.get(i))
            .context("配置済みのクリップを選択してください")?;
        let lane = clip.lanes.get(self.clip_state.selected_lane)
            .context("クリップのトラックを選択してください")?;
        let target = lane.target(clip.actor);
        let frames = (0..lane.len()).filter_map(|i| lane.frame(i))
            .map(|offset| clip.start + offset)
            .filter(|&frame| target.has_key(&self.scene, frame))
            .collect();
        Ok((target, frames))
    }

    fn show_clip_keys(&mut self, target: Target, frames: BTreeSet<u32>) {
        self.clip_state.preview = None;
        self.timeline.reveal_assignment(false);
        self.timeline.speed = false;
        self.choose(target);
        self.sel = frames;
        if matches!(self.target, Target::Bone(..)) && self.sel.len() > 1 {
            // Prefer a changing channel, including translation-only clips.
            if let Some(axis) = [5, 4, 3, 0, 1, 2].into_iter().find(|&axis| {
                self.target.selected_bounds(&self.scene, &self.sel, axis)
                    .is_some_and(|(lo, hi)| hi - lo > 1e-5)
            }) {
                self.axis = axis;
            }
        }
        self.fit_selected_graph();
    }

    pub(crate) fn clip_action_inner(&mut self, action: Action) -> Result<String> {
        if matches!(action, Action::Jump | Action::Detach | Action::RemoveClip | Action::Duplicate | Action::Unlink)
            && let Some(reason) = self.clip_track_blocker(self.english_ui)
        {
            bail!("{reason}");
        }
        match action {
            Action::MakeMotion => return self.create_motion(),
            Action::ToggleMotion => return self.toggle_motion(),
            Action::PickBlink(open) => {
                self.clip_state.picking_blink = open;
                return Ok(String::new());
            }
            Action::SetBlink(index) => {
                let model = &self.scene.actors.get(self.actor)
                    .context("モデルを選択してください")?.model;
                let name = model.morphs.get(index).filter(|m| m.panel == 2)
                    .context("目のモーフを選んでください")?.name.clone();
                self.assign_blink_target(&name)?;
                return Ok(String::new());
            }
            _ => {}
        }
        if self.clip_state.audition.library.is_some() {
            self.clip_state.preview = None;
            self.clip_state.audition = audition::Audition::default();
        }
        self.clip_state.audition.started = None;
        if let Action::Shelf(command) = action {
            return self.shelf_command(command);
        }
        self.clip_state.shelf.cancel_preview();
        self.clip_state.shelf.open = false;
        if let Action::Compose(command) = action {
            return self.compose_expression(command);
        }
        use Action::*;
        let mut answer = String::new();
        let confirmed = action == Confirm;
        let conflict = self.clip_state.conflict.take();
        if action == Cancel
            && conflict.as_ref().is_some_and(|c| c.action == TrackEdit)
            && let Some(index) = self.clip_state.current
        {
            let lane = self.clip_state.selected_lane;
            self.select_clip(index)?;
            self.clip_state.selected_lane = lane.min(self.clips[index].lanes.len() - 1);
            return Ok("クリップの移動・伸縮を取り消しました".into());
        }
        let action = if confirmed {
            let item = conflict.context("配置位置を確認してください")?;
            ensure!(
                item.actor == self.actor
                    && item.version == self.version
                    && item.frame == self.frame,
                "内容が変わりました。配置位置を確認してください"
            );
            item.action
        } else {
            action
        };
        if matches!(
            action,
            Edit | TrackEdit
                | Detach
                | RemoveClip
                | Duplicate
                | Unlink
                | CopyHere
                | Place
                | Bind
                | ApplyLinked
                | Capture
                | New
                | Preview
                | Cursor(_)
                | Jump
        ) {
            ensure!(
                !self.has_drafts(),
                "編集中のポーズを登録するか破棄してください"
            );
        }
        match action {
            Select(i) => self.select_clip(i)?,
            ToggleFavorite => self.clip_state.favorite = !self.clip_state.favorite,
            Placement(mode) => self.clip_state.placement = mode,
            Capture | New => {
                let src = self.capture_clip(action == New)?;
                self.clear_clip();
                self.clip_state.name = src.name.clone();
                self.clip_state.draft = Some(src);
                answer = "対象トラックのキーを取り込みました".into();
            }
            Edit | TrackEdit | Detach | RemoveClip | Duplicate | Unlink | CopyHere | Place | Bind | ApplyLinked => {
                let layered = self.clip_state.current.and_then(|i| self.clips.get(i)).is_some_and(|c| c.layer.is_some());
                if action == Detach && layered {
                    let clip = &self.clips[self.clip_state.current.unwrap()];
                    ensure!(!clip.muted(), "クリップを有効にしてからキーに変換してください");
                    let targets = clip.lanes.iter().map(|l| l.target(clip.actor)).collect::<Vec<_>>();
                    for t in targets { self.edit_motion_source(&t,false)?; }
                }
                // Resolve the lane before publishing removes the clip.
                let expand = if action == Detach {
                    Some(self.placed_graph_keys()?)
                } else {
                    None
                };
                let keys_only = self.clip_state.from_library
                    && self.clip_state.placement == self::Placement::Keys;
                answer = if !self.publish_clip(action, confirmed)? {
                    "同じ範囲にキーがあります。置き換え前に件数を確認してください"
                } else if let Some((target, frames)) = expand {
                    self.show_clip_keys(target, frames);
                    "クリップを通常のキーに展開しました"
                } else if action == RemoveClip && layered {
                    if self.english_ui { "Clip deleted. Original motion restored." } else { "クリップを削除し、元の動きに戻しました" }
                } else if action == RemoveClip {
                    "クリップとそのキーを削除しました"
                } else if action == Unlink {
                    "クリップのリンクを解除しました"
                } else if action == Duplicate {
                    "クリップを複製しました"
                } else if matches!(action, Edit | TrackEdit | ApplyLinked) {
                    "クリップとモーションを更新しました"
                } else if action == Bind {
                    "選択したキーをクリップに登録しました"
                } else if keys_only {
                    "通常のキーを配置しました"
                } else {
                    "クリップを配置しました"
                }
                .into()
            }
            Reset => {
                if let Some(i) = self.clip_state.current {
                    // Reverting a mix can restore removed lanes or undo their
                    // reordering. Stay on the same bone or morph if it exists.
                    let state = &self.clip_state;
                    let old = state.draft.as_ref().and_then(|c| c.lanes.get(state.selected_lane));
                    let restored = self.clips.get(i).and_then(|c| {
                        let track = old?;
                        let lane = c.lanes.iter().position(|v|
                            std::mem::discriminant(v) == std::mem::discriminant(track) && v.name() == track.name())?;
                        Some((lane, state.selected_key.min(c.lanes[lane].len().saturating_sub(1))))
                    });
                    self.select_clip(i)?;
                    if let Some((lane, key)) = restored {
                        self.clip_state.selected_lane = lane;
                        self.clip_state.selected_key = key;
                    }
                    answer = "クリップを編集前の状態に戻しました".into();
                } else {
                    self.clear_clip();
                    answer = "配置前の編集を取り消しました".into();
                }
            }
            Jump if self.clip_state.current.is_some() => {
                let clip = &self.clips[self.clip_state.current.unwrap()];
                let layered = clip.layer.is_some();
                ensure!(!clip.muted(), "クリップを有効にしてから編集してください");
                if layered {
                    let t = clip.lanes.get(self.clip_state.selected_lane).context("トラックを選択してください")?.target(clip.actor);
                    self.edit_motion_source(&t, false)?;
                }
                let (target, frames) = self.placed_graph_keys()?;
                let (&first, &last) = frames.first().zip(frames.last())
                    .context("このトラックのキーが見つかりません")?;
                let anchor = self.clip_state.draft.as_ref().context("クリップを選んでください")?.cursor();
                let frame = if (first..=last).contains(&self.frame) { self.frame }
                    else { anchor.clamp(first, last) };
                self.show_clip_keys(target, frames);
                self.seek(frame);
                let count = self.sel.len();
                let unit = if count == 1 { "key" } else { "keys" };
                answer = if layered && self.english_ui {
                    format!("{} · {count} clip {unit} selected. Edits keep the original motion.", self.title())
                } else if layered {
                    format!("{}　クリップの {count} キーを選択　元の動きは残ります", self.title())
                } else if self.english_ui {
                    format!("{} · {count} {unit} selected. Editing individual values converts the clip to keys.", self.title())
                } else {
                    format!("{}　{count} キーを選択　値を個別に編集するとクリップ全体が通常のキーになります", self.title())
                };
            }
            Jump => {
                let clip = self
                    .clip_state
                    .draft
                    .as_ref()
                    .context("クリップを選んでください")?;
                let t = clip.lanes[self.clip_state.selected_lane].target(clip.actor);
                let frame = clip.cursor();
                self.clip_state.preview = None;
                self.timeline.reveal_assignment(false);
                self.choose(t);
                self.seek(frame);
            }
            _ => {
                let state = &mut self.clip_state;
                let draft = state.draft.as_mut().context("クリップを選択してください")?;
                match action {
                    Eye(direction) => {
                        ensure!(
                            state.from_library && crate::presets::is_blink(draft),
                            "目ぱちを選択してください"
                        );
                        let model = &self
                            .scene
                            .actors
                            .get(draft.actor)
                            .context("モデルを選択してください")?
                            .model;
                        let eyes = model
                            .morphs
                            .iter()
                            .filter(|m| m.panel == 2)
                            .collect::<Vec<_>>();
                        ensure!(!eyes.is_empty(), "目のモーフがありません");
                        if let Lane::Face { name, .. } = &mut draft.lanes[0] {
                            let index = eyes.iter().position(|m| m.name == *name).unwrap_or(0);
                            let to =
                                (index as i64 + direction as i64).rem_euclid(eyes.len() as i64);
                            *name = eyes[to as usize].name.clone();
                        }
                        state.preview = Some(draft.anchor);
                    }
                    Focus(i) => {
                        ensure!(i < draft.lanes.len(), "対象を確認してください");
                        state.selected_lane = i;
                        if draft.envelope && self.timeline.mode == crate::sheet::Mode::Expressions {
                            state.selected_key = 1;
                            if state.preview.is_some() && !state.composer.manual_preview {
                                state.preview = draft.lanes[i].frame(1);
                            }
                        } else {
                            state.selected_key = 0;
                        }
                    }
                    Anchor(delta) => {
                        let anchor = shifted(draft.anchor, delta).min(draft.duration);
                        if state.from_library && state.current.is_none() {
                            let start = self.frame.checked_sub(anchor)
                                .context("基準が 0 F より前になります。現在位置を後ろに移動してください")?;
                            draft.reposition(start, draft.actor)?;
                            state.preview = Some(anchor);
                        }
                        draft.anchor = anchor;
                    }
                    Position(delta) => {
                        draft.reposition(shifted(draft.start, delta), draft.actor)?
                    }
                    Gain(delta) => draft.set_gain(draft.gain + delta as f32 / 100.),
                    HoldOnly(on) => {
                        ensure!(!on || draft.hold_minimum().is_some(), "保持時間を変更できる表情を選択してください");
                        state.hold_only = on;
                    }
                    SetClip(..) | Duration(_) => {
                        let (field, value) = match action {
                            SetClip(field, value) => (field, value),
                            Duration(delta) => (ClipField::Duration, shifted(draft.duration, delta) as f32),
                            _ => unreachable!(),
                        };
                        let duration = draft.duration;
                        let lane = &draft.lanes[state.selected_lane];
                        let shape = state.hold_only.then(|| composer::Shape::read(lane, duration)).flatten();
                        let last_key = state.selected_key == lane.len() - 1;
                        draft.set_field(field, value, state.hold_only)?;
                        if duration != draft.duration {
                            let last = draft.lanes[state.selected_lane].len() - 1;
                            state.selected_key = if last_key { last } else { state.selected_key.min(last.saturating_sub(1)) };
                            if let Some(frame) = &mut state.preview {
                                *frame = if let Some(shape) = shape {
                                    shape.hold_frame(*frame, duration, draft.duration)
                                } else {
                                    crate::presets::scaled_frame(*frame, duration, draft.duration)
                                };
                            }
                        }
                    }
                    AtCursor => {
                        let start = self
                            .frame
                            .checked_sub(draft.anchor)
                            .context("配置位置が 0 F より前です")?;
                        draft.reposition(start, draft.actor)?;
                    }
                    Link => state.linked = !state.linked,
                    Preview => {
                        state.composer.manual_preview = false;
                        state.preview = if state.preview.is_some() {
                            None
                        } else {
                            draft.compatible(&self.scene, self.actor)?;
                            Some(draft.anchor)
                        };
                    }
                    Cursor(delta) => {
                        draft.compatible(&self.scene, self.actor)?;
                        state.composer.manual_preview = draft.envelope;
                        state.preview = Some(
                            shifted(state.preview.unwrap_or(draft.anchor), delta)
                                .min(draft.duration),
                        );
                    }
                    Key(delta) => {
                        let lane = &draft.lanes[state.selected_lane];
                        state.selected_key = state
                            .selected_key
                            .saturating_add_signed(delta as isize)
                            .min(lane.len() - 1);
                        if state.preview.is_some() {
                            state.preview = lane.frame(state.selected_key)
                        }
                    }
                    Value(delta) => draft.edit_key(
                        state.selected_lane,
                        state.selected_key,
                        Some(delta),
                        None,
                    )?,
                    Timing(delta) => {
                        draft.edit_key(
                            state.selected_lane,
                            state.selected_key,
                            None,
                            Some(delta),
                        )?;
                        if state.preview.is_some() {
                            state.preview =
                                draft.lanes[state.selected_lane].frame(state.selected_key)
                        }
                    }
                    _ => {}
                }
                if state.hold_only && matches!(action, Value(_) | Timing(_)) {
                    state.hold_only = draft.hold_minimum().is_some();
                }
            }
        }
        if self.timeline.mode == crate::sheet::Mode::Clips && matches!(action, Select(_) | Focus(_)) {
            self.locate_placed_clip();
        }
        Ok(answer)
    }
}
impl Document {
    // Only warn for lanes that actually overlap. A blink may share an
    // interval with a lip movement, even when the two clips have the same actor.
    pub(crate) fn expression_overlap(&self) -> Option<(&str, &str, u32, u32)> {
        let pending = self.clip_state.draft.as_ref()?;
        if !pending.envelope || self.clip_state.from_library {
            return None;
        }
        for (index, clip) in self.clips.iter().enumerate() {
            if self.clip_state.current == Some(index)
                || clip.actor != self.actor
                || clip.end() < pending.start
                || clip.start > pending.end()
            {
                continue;
            }
            for lane in &pending.lanes {
                let (lo, hi) = Buffer::range(pending, lane);
                for other in &clip.lanes {
                    if !matches!(other, Lane::Face { .. }) || lane.name() != other.name() {
                        continue;
                    }
                    let (a, b) = Buffer::range(clip, other);
                    if a <= hi && b >= lo {
                        return Some((lane.name(), &clip.name, a, b));
                    }
                }
            }
        }
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Model, Morph},
        motion::{Actor, Motion},
    };
    fn sample() -> Document {
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        for name in ["まばたき", "あ"] {
            model.morphs.push(Morph {
                name: name.into(),
                ..Default::default()
            });
        }
        let mut motion = Motion::default();
        motion.faces.insert(
            "まばたき".into(),
            vec![
                FaceKey {
                    frame: 12,
                    value: 0.,
                },
                FaceKey {
                    frame: 14,
                    value: 1.,
                },
                FaceKey {
                    frame: 20,
                    value: 0.,
                },
            ],
        );
        motion.faces.insert(
            "あ".into(),
            vec![FaceKey {
                frame: 52,
                value: 0.84,
            }],
        );
        scene.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.choose(Target::Face(0, "まばたき".into()));
        d.sel = BTreeSet::from([12, 14, 20]);
        d.seek(14);
        d
    }
    #[test]
    fn current_preset_pose_includes_neutral_and_draft_channels_without_editing() -> Result<()> {
        let mut d = sample();
        d.sel.clear();
        let actor = &mut d.scene.actors[0];
        actor.model.bones.push(crate::model::Bone { name: "腕".into(), ..Default::default() });
        actor.model.morphs.push(Morph { name: "笑い".into(), ..Default::default() });
        d.draft.frame = d.frame;
        d.draft.changes.insert((0, "腕".into()), BoneKey {
            frame: d.frame,
            pos: glam::Vec3::X,
            rot: Quat::IDENTITY,
            ..Default::default()
        });
        d.draft.faces.insert((0, "あ".into()), 0.35);
        let original = (d.frame, d.changed, d.undo.len());
        let clip = d.capture_current_preset_pose()?;
        assert_eq!((clip.start, clip.duration, clip.anchor), (0, 0, 0));
        assert_eq!(clip.lanes.len(), 4);
        assert!(clip.lanes.iter().all(|l| l.len() == 1 && l.frame(0) == Some(0)));
        assert!(matches!(&clip.lanes[0], Lane::Bone { keys, off, .. }
            if keys[0].pos == glam::Vec3::X && keys[0].curves == [crate::scene::LINE; 4] && off.is_empty()));
        let faces: BTreeMap<_, _> = clip.lanes.iter().filter_map(|lane| match lane {
            Lane::Face { name, keys } => Some((name.as_str(), keys[0].value)),
            _ => None,
        }).collect();
        assert_eq!(faces, BTreeMap::from([("まばたき", 1.), ("あ", 0.35), ("笑い", 0.)]));
        assert_eq!(original, (d.frame, d.changed, d.undo.len()));
        assert_eq!(d.draft_count(), 2);
        assert!(d.scene.actors[0].motion.bones.is_empty());
        assert_eq!(d.scene.actors[0].motion.faces["あ"][0].value, 0.84);
        Ok(())
    }

    #[test]
    fn selected_clip_registration_detaches_without_changing_placed_blink() -> Result<()> {
        use crate::presets::Registration;
        let mut d = sample();
        d.timeline.mode = crate::sheet::Mode::Clips;
        d.clip_action_inner(Action::Capture)?;
        d.clip_action_inner(Action::Bind)?;
        d.clips[0].link = Some("blink-library".into());
        d.clip_action_inner(Action::Select(0))?;
        let original = d.clips[0].clone();
        let revisions = d.undo.len();
        let pending = Registration::from_selected_clip(&d)?;
        d.clear_clip();
        let item = pending.finish(&d, "目ぱちの複製")?;
        let clip = item.source_clip().unwrap();
        assert_eq!(clip.start, 0);
        assert_eq!(clip.name, "目ぱちの複製");
        assert_eq!(clip.lanes, original.lanes);
        assert_eq!((clip.anchor, clip.duration), (original.anchor, original.duration));
        assert_ne!(clip.id, original.id);
        assert!(clip.link.is_none());
        assert_eq!(d.clips[0], original);
        assert_eq!(d.undo.len(), revisions);
        assert!(Registration::from_selected_clip(&d).is_err());
        Ok(())
    }

    #[test]
    fn selected_key_preset_omits_unselected_corrections_without_changing_the_clip() -> Result<()> {
        let mut d = sample();
        d.sel = BTreeSet::from([12, 20]);
        let original = (d.frame, d.changed, d.undo.len());
        let pending = crate::presets::Registration::from_selection(&d)?;
        let preview = pending.preview(&d)?;
        assert_eq!(preview.source_clip().unwrap().lanes[0].len(), 2);
        // Naming the preset must never reread a later selection.
        d.sel.insert(14);
        let item = pending.finish(&d, "両端")?;
        let clip = item.source_clip().unwrap();
        assert_eq!(clip.name, "両端");
        assert_eq!((clip.start, clip.duration, clip.anchor), (0, 8, 2));
        assert_eq!((clip.lanes[0].frame(0), clip.lanes[0].frame(1)), (Some(0), Some(8)));
        assert_eq!(clip.lanes[0].len(), 2);
        d.sel.remove(&14);
        let binding = d.capture_clip(false)?;
        assert_eq!(binding.lanes[0].len(), 3);
        assert_eq!(binding.lanes[0].frame(1), Some(2));
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"][1].value, 1.);
        assert_eq!(original, (d.frame, d.changed, d.undo.len()));
        d.sel.insert(16);
        assert!(d.capture_selected_preset().is_err());
        Ok(())
    }

    #[test]
    fn isolated_library_preview_preserves_edit_and_transport() -> Result<()> {
        let mut d = sample();
        d.scene.actors[0].model.morphs[0].panel = 2;
        let mut clip = crate::presets::blink()?.clip_for(&d, 1., 1., true)?;
        let keys = d.scene.actors[0].motion.faces.clone();
        let before = (d.frame, d.changed, d.undo.len());
        d.clip_state.draft = Some(clip.clone());
        clip.name = "プレビュー".into();
        d.clip_state.audition.library = Some((0, clip));
        d.clip_state.audition.lens = audition::Lens::Face;
        d.clip_state.preview = Some(2);
        assert!(d.clip_preview(d.frame as f32).is_some());
        assert_eq!(d.scene.actors[0].motion.faces, keys);
        assert_eq!((d.frame, d.changed, d.undo.len()), before);
        assert_eq!(d.audition_clip().unwrap().name, "プレビュー");
        assert_ne!(d.clip_state.draft.as_ref().unwrap().name, "プレビュー");
        Ok(())
    }
    #[test]
    fn isolated_audition_skins_only_selected_mesh_and_keeps_camera_joints() -> Result<()> {
        use crate::model::{Bone, Vertex};
        use glam::Vec3;

        let mut d = sample();
        let mut actor = d.scene.actors[0].clone();
        actor.model.vertices.push(Vertex {
            pos: Vec3::X,
            normal: Vec3::Y,
            ..Default::default()
        });
        actor.model.morphs[0].panel = 2;
        actor.model.morphs[0].offsets.push((0, Vec3::Z));
        actor.model.bones.push(Bone {
            name: "頭".into(),
            pos: Vec3::Y * 10.,
            ..Default::default()
        });
        d.scene.actors = vec![actor; 31];
        d.scene.actors[30].motion.bones.insert(
            "頭".into(),
            vec![BoneKey {
                pos: Vec3::X,
                rot: Quat::IDENTITY,
                ..Default::default()
            }],
        );
        d.scene.camera = vec![crate::motion::CameraKey {
            parent: Some((30, 0)),
            ..Default::default()
        }];
        d.choose(Target::Face(15, "まばたき".into()));
        let clip = crate::presets::blink()?.clip_for(&d, 1., 1., true)?;
        let keys = d.scene.actors[15].motion.faces.clone();
        d.clip_state.audition.library = Some((0, clip));
        d.clip_state.preview = Some(2);
        let full = d.clip_preview(14.).unwrap();
        assert!(full.iter().all(|pose| pose.positions.len() == 1));
        let camera = crate::scene::view_with_pose(&d.scene, 14., &full);
        for lens in [audition::Lens::Face, audition::Lens::Body] {
            d.clip_state.audition.lens = lens;
            let poses = d.clip_preview(14.).unwrap();
            assert_eq!(poses.len(), 31);
            for (i, pose) in poses.iter().enumerate() {
                assert_eq!(pose.joints, full[i].joints);
                assert_eq!(pose.orientations, full[i].orientations);
                if i == 15 {
                    assert_eq!(pose.positions, full[i].positions);
                    assert_eq!(pose.normals, full[i].normals);
                } else {
                    assert!(pose.positions.is_empty() && pose.normals.is_empty());
                    assert_eq!(pose.opacity, 0.);
                }
            }
            let mounted = crate::scene::view_with_pose(&d.scene, 14., &poses);
            assert_eq!(mounted.target, camera.target);
            assert_eq!(mounted.rotation, camera.rotation);
            assert_eq!(d.scene.actors[15].motion.faces, keys);
        }
        Ok(())
    }

    #[test]
    fn face_mix_preview_is_front_facing_without_moving_the_scene() -> Result<()> {
        let mut d = sample();
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.lyrics.mixing = true;
        d.start = 12;
        d.last = 36;
        let actor = &mut d.scene.actors[0];
        actor.model.bones.push(crate::model::Bone {
            name: "頭".into(),
            ..Default::default()
        });
        let turn = Quat::from_rotation_y(std::f32::consts::PI);
        actor.motion.bones.insert("頭".into(), vec![BoneKey {
            frame: 14,
            rot: turn,
            ..Default::default()
        }]);
        let original = actor.motion.bones.clone();
        let faces = actor.motion.faces.clone();
        let state = (d.frame, d.changed, d.undo.len());
        d.clip_action_inner(Action::Compose(composer::Command::AddMorph(0)))?;
        assert_eq!(d.audition_lens(), audition::Lens::Face);
        let front = d.clip_preview(14.).unwrap();
        assert!(front[0].orientations[0].dot(Quat::IDENTITY).abs() > 0.999);
        d.clip_state.audition.lens = audition::Lens::Scene;
        let scene = d.clip_preview(14.).unwrap();
        assert!(scene[0].orientations[0].dot(turn).abs() > 0.999);
        assert_eq!(d.scene.actors[0].motion.bones, original);
        assert_eq!(d.scene.actors[0].motion.faces, faces);
        assert_eq!((d.frame, d.changed, d.undo.len()), state);
        Ok(())
    }
    #[test]
    fn saved_mix_registration_selects_the_new_copy_without_resetting_preview() -> Result<()> {
        use composer::Command::AddMorph;
        let mut d = sample();
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.lyrics.mixing = true;
        (d.start, d.last) = (32, 48);
        let faces = d.scene.actors[0].motion.faces.clone();
        d.clip_action_inner(Action::Compose(AddMorph(0)))?;
        let first = crate::presets::clip_snapshot(&d)?;
        let source = first.source_clip().unwrap();
        let pending = d.begin_mix_registration(&first).unwrap();
        assert!(d.finish_mix_registration(pending, source));
        assert!(d.can_switch_expression());

        d.clip_action_inner(Action::Reset)?;
        d.stage_library_clip(first.clip_for(&d, 1., 1., true)?, String::new(), false)?;
        d.clip_action_inner(Action::Compose(AddMorph(1)))?;
        d.clip_state.name = "目と口".into();
        d.clip_state.composer.search = "目".into();
        assert!(!d.can_switch_expression());
        let copy = crate::presets::clip_snapshot(&d)?;
        assert!(d.begin_mix_registration(&first).is_none());
        let pending = d.begin_mix_registration(&copy).unwrap();
        d.clip_action_inner(Action::Cursor(1))?;
        let preview = d.clip_state.preview;
        let mut expected = d.clip_state.draft.clone().unwrap();
        let saved = copy.source_clip().unwrap();
        assert_ne!(source.id, saved.id);
        expected.id.clone_from(&saved.id);
        expected.name = "目と口".into();
        assert!(d.finish_mix_registration(pending, saved));
        assert_eq!(d.clip_state.draft.as_ref(), Some(&expected));
        assert_eq!(d.clip_state.name, "目と口");
        assert_eq!(d.clip_state.composer.search, "目");
        assert_eq!(d.clip_state.selected_lane, 1);
        assert_eq!(d.clip_state.preview, preview);
        assert!(d.can_switch_expression());
        assert_eq!(d.scene.actors[0].motion.faces, faces);
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn delayed_mix_registration_leaves_other_tabs_and_later_edits_untouched() -> Result<()> {
        use composer::Command::{AddMorph, Amount};
        let mut d = sample();
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.lyrics.mixing = true;
        (d.start, d.last) = (32, 48);
        d.clip_action_inner(Action::Compose(AddMorph(0)))?;
        let item = crate::presets::clip_snapshot(&d)?;
        let saved = item.source_clip().unwrap();
        let mut other = sample();
        other.timeline.mode = d.timeline.mode;
        other.lyrics.mixing = true;
        other.clip_state.draft = d.clip_state.draft.clone();
        other.clip_state.name = d.clip_state.name.clone();
        assert!(!other.finish_mix_registration(d.begin_mix_registration(&item).unwrap(), saved));
        assert_eq!(other.clip_state.draft, d.clip_state.draft);
        let pending = d.begin_mix_registration(&item).unwrap();
        d.lyrics.mixing = false;
        assert!(!d.finish_mix_registration(pending, saved));
        d.lyrics.mixing = true;
        let pending = d.begin_mix_registration(&item).unwrap();
        d.scene.actors[0].model.path = "replacement.pmx".into();
        assert!(!d.finish_mix_registration(pending, saved));
        let pending = d.begin_mix_registration(&item).unwrap();
        d.clip_state.name.push('2');
        assert!(!d.finish_mix_registration(pending, saved));
        assert!(d.begin_mix_registration(&item).is_none());
        d.clip_state.name.pop();
        let pending = d.begin_mix_registration(&item).unwrap();
        d.clip_action_inner(Action::Compose(Amount(-5)))?;
        let edited = d.clip_state.draft.clone();
        assert!(!d.finish_mix_registration(pending, saved));
        assert_eq!(d.clip_state.draft, edited);
        assert!(!d.can_switch_expression());
        assert!(d.begin_mix_registration(&item).is_none());
        let edited = crate::presets::clip_snapshot(&d)?;
        d.clip_state.placement = Placement::Linked;
        assert!(d.begin_mix_registration(&edited).is_none());
        d.clip_state.placement = Placement::Independent;
        d.clip_state.current = Some(0);
        assert!(d.begin_mix_registration(&edited).is_none());
        Ok(())
    }

    #[test]
    fn saved_mix_honors_only_explicit_bounds_and_keeps_them_for_comparison() -> Result<()> {
        use composer::{Command, Field};
        let mut d = sample();
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.lyrics.mixing = true;
        (d.start, d.last) = (0, 64);
        let before = d.scene.actors[0].motion.faces.clone();
        d.clip_action_inner(Action::Compose(Command::AddMorph(0)))?;
        let saved = crate::presets::clip_snapshot(&d)?;
        d.clip_action_inner(Action::Reset)?;
        let source = saved.clip_for(&d, 1., 1., true)?;
        let recall = |d: &mut Document| d.stage_library_clip(source.clone(), String::new(), false);

        d.clip_action_inner(Action::Compose(Command::Set(Field::Start, 20.)))?;
        d.clip_action_inner(Action::Compose(Command::ClearBounds))?;
        assert_eq!(d.clip_state.composer.pending_bounds, None);
        assert_eq!(d.expression_value(Field::Start), 0.);
        d.clip_action_inner(Action::Compose(Command::Set(Field::Start, 30.)))?;
        d.clip_action_inner(Action::Compose(Command::Set(Field::End, 33.)))?;
        assert!(recall(&mut d).is_err());
        assert_eq!(d.clip_state.composer.pending_bounds, Some((30, 33)));
        assert!(d.clip_state.draft.is_none());
        d.clip_action_inner(Action::Compose(Command::Set(Field::End, 46.)))?;
        for _ in 0..2 {
            recall(&mut d)?;
            let preview = d.clip_state.draft.as_ref().unwrap();
            assert_eq!((preview.start, preview.end()), (30, 46));
            assert_eq!(preview.expression_shapes()?, source.expression_shapes()?);
            assert!(d.can_switch_expression());
        }
        d.clip_action_inner(Action::Reset)?;
        recall(&mut d)?;
        assert_eq!(d.clip_state.draft.as_ref(), Some(&source));
        assert_eq!((d.start, d.last), (0, 64));
        assert_eq!(d.scene.actors[0].motion.faces, before);
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn saved_mix_comparison_protects_changes_and_keeps_keys_intact() -> Result<()> {
        use composer::Command::{AddMorph, Amount};
        let mut d = sample();
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.lyrics.mixing = true;
        d.start = 32;
        d.last = 48;
        let before = d.scene.actors[0].motion.faces.clone();
        d.clip_action_inner(Action::Compose(AddMorph(0)))?;
        d.clip_action_inner(Action::Compose(AddMorph(1)))?;
        assert!(!d.can_switch_expression(), "an unsaved mix is protected");
        let first = d.clip_state.draft.clone().unwrap();
        let mut next = first.clone();
        next.name = "次の表情".into();
        next.lanes.remove(1);
        d.clip_action_inner(Action::Reset)?;
        d.stage_library_clip(first, "目と口".into(), true)?;
        d.clip_action_inner(Action::Placement(Placement::Keys))?;
        d.clip_state.composer.search = "ばたき".into();
        d.clip_action_inner(Action::Focus(1))?;
        d.clip_action_inner(Action::Cursor(1))?;
        assert!(d.can_switch_expression());
        d.stage_library_clip(next, String::new(), false)?;
        assert!(d.can_switch_expression());
        assert_eq!(d.clip_state.name, "次の表情");
        assert_eq!(d.clip_state.placement, Placement::Keys);
        assert_eq!(d.clip_state.composer.search, "ばたき");
        d.clip_action_inner(Action::ToggleFavorite)?;
        assert!(!d.can_switch_expression());
        d.clip_action_inner(Action::ToggleFavorite)?;
        d.clip_state.name.push('A');
        assert!(!d.can_switch_expression());
        d.clip_state.name.pop();
        assert!(d.can_switch_expression());
        d.clip_action_inner(Action::Compose(Amount(-5)))?;
        assert!(!d.can_switch_expression());
        assert!(d.clip_action_inner(Action::Compose(composer::Command::New)).is_err());
        d.clip_action_inner(Action::Compose(composer::Command::Level(80)))?;
        d.clip_action_inner(Action::Compose(composer::Command::New))?;
        assert!(d.clip_state.draft.is_none());
        assert!(d.clips.is_empty() && d.undo.is_empty());
        assert_eq!(d.scene.actors[0].motion.faces, before);
        Ok(())
    }
    #[test]
    fn saved_mix_recall_shows_last_peak_without_moving_the_anchor() -> Result<()> {
        use composer::Command::{AddMorph, Amount, Delay};
        let mut d = sample();
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.lyrics.mixing = true;
        (d.start, d.last) = (35, 69);
        let frame = d.frame;
        let before = d.scene.actors[0].motion.faces.clone();
        for command in [AddMorph(0), AddMorph(1), Delay(4)] {
            d.clip_action_inner(Action::Compose(command))?;
        }
        let saved = crate::presets::clip_snapshot(&d)?;
        d.clip_action_inner(Action::Reset)?;
        let clip = saved.clip_for(&d, 1., 1., true)?;
        let start = clip.start;
        d.stage_library_clip(clip, String::new(), false)?;
        let staged = d.clip_state.draft.as_ref().unwrap();
        assert_eq!((staged.start, staged.anchor), (start, 4));
        assert_eq!(d.clip_state.preview, Some(8));
        d.clip_action_inner(Action::Compose(Amount(-5)))?;
        assert_eq!(d.clip_state.preview, Some(8));
        assert_eq!(d.frame, frame);
        assert_eq!(d.scene.actors[0].motion.faces, before);
        assert!(d.undo.is_empty());
        Ok(())
    }
    #[test]
    fn mix_manual_frame_survives_focus_and_edits_until_peak() -> Result<()> {
        use composer::Command::{AddMorph, Amount, FullPeak, Rise, Set};
        let mut d = sample();
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.lyrics.mixing = true;
        (d.start, d.last) = (35, 69);
        let frame = d.frame;
        let before = d.scene.actors[0].motion.faces.clone();
        d.clip_action_inner(Action::Compose(AddMorph(0)))?;
        d.clip_action_inner(Action::Compose(AddMorph(1)))?;
        d.clip_action_inner(Action::Cursor(26))?;
        assert_eq!(d.clip_state.preview, Some(30));
        d.clip_action_inner(Action::Focus(0))?;
        d.clip_action_inner(Action::Compose(Amount(-5)))?;
        d.clip_action_inner(Action::Compose(Rise(3)))?;
        assert_eq!(d.clip_state.preview, Some(30));
        d.clip_action_inner(Action::Compose(Set(composer::Field::End, 55.)))?;
        assert_eq!(d.clip_state.preview, Some(20));
        d.clip_action_inner(Action::Compose(FullPeak))?;
        assert_eq!(d.clip_state.preview, Some(7));
        d.clip_action_inner(Action::Compose(Rise(1)))?;
        assert_eq!(d.clip_state.preview, Some(8));
        assert_eq!(d.frame, frame);
        assert!(d.undo.is_empty());
        assert_eq!(d.scene.actors[0].motion.faces, before);
        Ok(())
    }
    #[test]
    fn studio_composer_reopens_fades_without_touching_lips() -> Result<()> {
        use composer::Command::*;
        let mut d = sample();
        d.scene.actors[0].model.morphs[0].panel = 2;
        d.scene.actors[0].model.morphs.push(Morph {
            name: "にこり".into(),
            panel: 1,
            ..Default::default()
        });
        d.start = 32;
        d.last = 48;
        let before = d.scene.actors[0].motion.faces.clone();
        for command in [
            Open,
            Panel(1),
            Add,
            Panel(2),
            Add,
            Delay(2),
            Rise(-1),
            Fall(1),
            Amount(-10),
        ] {
            d.clip_action_inner(Action::Compose(command))?;
        }
        let staged = d.clip_state.draft.clone().unwrap();
        let shape = composer::Shape::read(&staged.lanes[1], staged.duration).unwrap();
        assert_eq!((shape.delay, shape.rise, shape.fall), (2, 3, 5));
        assert!((shape.amount - 0.7).abs() < 0.0001);
        assert_eq!(staged.anchor, 4);
        assert_eq!(d.clip_state.preview, Some(5));
        assert!(d.clip_action_inner(Action::Compose(Rise(30))).is_err());
        assert_eq!(d.clip_state.draft.as_ref(), Some(&staged));
        assert_eq!(d.scene.actors[0].motion.faces, before);
        d.clip_action_inner(Action::Place)?;
        assert_eq!(d.undo.len(), 1);
        assert!(d.clips[0].envelope);
        assert_eq!(d.scene.actors[0].motion.faces["あ"], before["あ"]);
        let placed = d.scene.actors[0].motion.faces["まばたき"].clone();
        d.clip_action_inner(Action::Focus(1))?;
        d.clip_action_inner(Action::Compose(Fall(-1)))?;
        d.clip_action_inner(Action::Edit)?;
        assert_eq!(d.clips.len(), 1);
        assert_ne!(d.scene.actors[0].motion.faces["まばたき"], placed);
        assert_eq!(d.scene.actors[0].motion.faces["あ"], before["あ"]);
        d.clip_action_inner(Action::Compose(New))?;
        assert!(d.clip_state.composer.open && d.clip_state.draft.is_none());
        assert_eq!(d.clips.len(), 1);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"], placed);
        d.history(false);
        assert!(d.clips.is_empty());
        assert_eq!(d.scene.actors[0].motion.faces["あ"], before["あ"]);
        assert_eq!(
            d.scene.actors[0].motion.faces["まばたき"],
            before["まばたき"]
        );
        Ok(())
    }
    #[test]
    fn studio_shelf_blends_selected_drafts_from_the_original_pose() -> Result<()> {
        use pose_shelf::Command::*;
        let mut d = sample();
        let actor = &mut d.scene.actors[0];
        for name in ["腕", "手"] {
            actor.model.bones.push(crate::model::Bone {
                name: name.into(),
                ..Default::default()
            });
            actor.motion.bones.insert(
                name.into(),
                vec![
                    BoneKey {
                        pos: glam::Vec3::X * 8.,
                        rot: Quat::from_rotation_y(1.),
                        ..Default::default()
                    },
                    BoneKey {
                        frame: 30,
                        ..Default::default()
                    },
                ],
            );
        }
        d.choose(Target::Bone(0, "腕".into()));
        d.timeline
            .selected_rows
            .insert(Target::Bone(0, "手".into()));
        d.seek(0);
        d.shelf_command(Toggle)?;
        d.clip_state.shelf.name = "テスト".into();
        d.shelf_command(Store)?;
        d.shelf_command(Remove)?;
        assert!(d.shelf_slots().unwrap().items.is_empty());
        d.shelf_command(Restore)?;
        assert_eq!(d.shelf_slots().unwrap().items[0].bones.len(), 2);
        d.seek(30);
        d.timeline.selected_rows.clear();
        d.shelf_command(Scope(true))?;
        d.shelf_command(Weight(1000))?;
        d.shelf_command(Weight(500))?;
        let pose = d.shelf_overlay().unwrap();
        let arm = (0, "腕".to_string());
        assert_eq!(pose.len(), 1);
        assert_eq!(pose[&arm].pos.x, 4.);
        assert!(pose[&arm].rot.dot(Quat::from_rotation_y(0.5)).abs() > 0.9999);
        assert_eq!(d.scene.actors[0].motion.bones["腕"][1].pos.x, 0.);
        d.shelf_command(Commit)?;
        assert_eq!(d.scene.actors[0].motion.bones["腕"][1].pos.x, 4.);
        assert_eq!(d.scene.actors[0].motion.bones["手"][1].pos.x, 0.);
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.bones["腕"][1].pos.x, 0.);
        d.draft.manual = true;
        d.draft.frame = d.frame;
        d.draft.faces.insert((0, "あ".into()), 0.7);
        d.draft.changes.insert(
            arm.clone(),
            BoneKey {
                frame: d.frame,
                pos: glam::Vec3::X * 2.,
                ..Default::default()
            },
        );
        d.shelf_command(Weight(500))?;
        d.shelf_command(Commit)?;
        assert_eq!(d.draft.changes[&arm].pos.x, 5.);
        assert_eq!(d.draft.faces[&(0, "あ".into())], 0.7);
        assert_eq!(d.scene.actors[0].motion.bones["腕"][1].pos.x, 0.);
        Ok(())
    }
    #[test]
    fn column_deletion_keeps_only_the_arriving_lyric_clip() -> Result<()> {
        let mut model = Model::default();
        for name in ["あ", "い"] {
            model.morphs.push(Morph { name: name.into(), panel: 3, ..Default::default() });
        }
        let mut scene = crate::scene::blank();
        scene.end = 200;
        scene.actors.push(Actor { model, motion: Motion::default(), accessory: vec![] });
        let mut d = Document::new(scene, None);
        d.choose(Target::Face(0, "あ".into()));
        let mut notes = crate::lip::revision("あい", 140, 148, None)?;
        notes[0].lock = true;
        notes[1].level = 0.5;
        let phrase = Region {
            actor: 0, start: 140, end: 148, text: "あい".into(), gain: 1.,
            mapping: ["あ", "い", "", "", ""].map(str::to_owned), notes, layer: None, score_timing: false, blends: Default::default(),
        };
        let lanes = phrase.curves().into_iter().map(|(name, values)| Lane::Face {
            name,
            keys: values.into_iter().map(|(frame, value)| FaceKey {
                frame: frame - phrase.start, value,
            }).collect(),
        }).collect();
        let mut first = StudioClip {
            layer: None,
            actor: 0, id: "deleted".into(), name: "A".into(), text: phrase.text.clone(),
            start: 140, duration: 8, anchor: 2, gain: 0.8, link: Some("preset".into()),
            envelope: false, lanes, lyrics: Some(phrase),
        };
        first.set_gain(0.8);
        assert_eq!(first.lanes.len(), 2);
        let mut arriving = first.clone();
        arriving.id = "arriving".into();
        arriving.name = "B".into();
        arriving.reposition(160, 0)?;
        let mut earlier = first.clone();
        earlier.id = "untouched".into();
        earlier.reposition(40, 0)?;
        d.clips = vec![first, arriving.clone(), earlier.clone()];
        for clip in [&earlier, &d.clips[0], &arriving] {
            d.lyrics.regions.push(clip.lyrics.clone().unwrap());
            for lane in &clip.lanes {
                let Keys::Face(keys) = clip.rendered(lane) else { unreachable!() };
                d.scene.actors[0].motion.faces.entry(lane.name().to_owned()).or_default().extend(keys);
            }
        }
        d.select_clip(1)?;
        let before = (d.clips.clone(), d.lyrics.regions.clone(), d.scene.actors[0].motion.faces.clone());
        d.edit_columns_for(140, 20, false, Some(false))?;
        arriving.reposition(140, 0)?;
        assert_eq!(d.undo.len(), 1);
        for redo in [false, true] {
            if redo {
                d.history(true);
            }
            assert_eq!(d.clips, [arriving.clone(), earlier.clone()]);
            assert_eq!(d.clip_state.current, Some(0));
            assert_eq!(d.lyrics.regions, [earlier.lyrics.clone().unwrap(), arriving.lyrics.clone().unwrap()]);
            for lane in &arriving.lanes {
                let Keys::Face(keys) = arriving.rendered(lane) else { unreachable!() };
                let track = &d.scene.actors[0].motion.faces[lane.name()];
                assert_eq!(&track[track.partition_point(|k| k.frame < 140)..], keys.as_slice());
            }
            d.history(false);
            assert_eq!(d.clips, before.0);
            assert_eq!(d.lyrics.regions, before.1);
            assert_eq!(d.scene.actors[0].motion.faces, before.2);
        }
        Ok(())
    }

    #[test]
    fn blend_keeps_base_keys_and_matches_baked_motion() -> Result<()> {
        use Action::*;
        let mut scene=crate::test_scene::scene();
        let _model=crate::test_scene::ModelFile::attach(&mut scene)?;
        let mut d=Document::new(scene,None);
        let target=Target::Face(0,"あ".into());
        d.choose(target.clone());
        d.sel=[30,45,54].into();
        let original=d.scene.actors[0].motion.faces["あ"].clone();
        d.clip_action_inner(MakeMotion)?;
        d.key_at(30,1.);
        let at=|d:&Document,frame:f32| d.scene.actors[0].motion.corrected_face("あ",frame,0.);
        assert_eq!(at(&d,30.),1.);
        d.configure_blend(0,layers::Blend{head:3,tail:4,smooth:false})?;
        let base=crate::scene::face(&original,30.);
        let expected=base+(1.-base)*0.25;
        assert!((at(&d,30.)-expected).abs()<1e-5);
        d.history(false);
        assert_eq!(at(&d,30.),1.);
        d.history(true);
        assert!((at(&d,30.)-expected).abs()<1e-5);
        let baked=crate::project::model_motion_snapshot(&d.scene.actors[0],d.scene.end)?;
        for f in 0..=d.scene.end {
            let f=f as f32;
            assert!((crate::scene::face(&baked.faces["あ"],f)-at(&d,f)).abs()<0.0001);
        }
        d.clip_action_inner(ToggleMotion)?;
        assert_eq!(d.scene.actors[0].motion.faces["あ"],original);
        d.clip_action_inner(ToggleMotion)?;
        let saved=std::env::temp_dir().join(format!("m3we-blend-{}.m3we",crate::project::guid()?));
        d.save_snapshot()?.write(&saved,false)?;
        let loaded=Document::open(&saved)?;
        std::fs::remove_file(saved)?;
        assert!((at(&loaded,30.)-expected).abs()<1e-5);
        d.clip_action_inner(Detach)?;
        assert!((crate::scene::face(&d.scene.actors[0].motion.faces["あ"],30.)-expected).abs()<1e-5);
        d.history(false);
        assert!((at(&d,30.)-expected).abs()<1e-5);
        Ok(())
    }

    #[test]
    fn motion_overlay_reveals_base_on_move_trim_mute_removal_and_reload() -> Result<()> {
        use Action::*;
        let mut scene = crate::test_scene::scene();
        let _model = crate::test_scene::ModelFile::attach(&mut scene)?;
        let mut d = Document::new(scene, None);
        let t = Target::Face(0,"あ".into());
        d.choose(t.clone());
        let original = d.scene.actors[0].motion.clone();
        d.sel = [30,45,54].into();
        d.clip_action_inner(MakeMotion)?;
        d.key_at(45,0.25);
        assert_eq!(d.clips.len(),1);
        let value = |d: &Document, f: u32| {
            let m = &d.scene.actors[0].motion;
            m.corrected_face("あ", f as f32, crate::scene::face(&m.faces["あ"],f as f32))
        };
        assert_eq!(value(&d,45),0.25);
        d.history(false);
        assert_eq!(value(&d,45),0.8);
        d.history(true);
        assert_eq!(value(&d,45),0.25);
        let history = (d.changed,d.undo.len());
        d.edit_motion_source(&t,true)?;
        assert_eq!(history,(d.changed,d.undo.len()));
        d.key_at(45,0.65);
        assert_eq!(value(&d,45),0.25);
        d.edit_motion_source(&t,false)?;
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces["あ"][2].value,0.8);
        d.history(true);
        assert_eq!(d.scene.actors[0].motion.faces["あ"][2].value,0.65);
        d.edit_motion_source(&t,false)?;
        d.clip_action_inner(ToggleMotion)?;
        assert_eq!(value(&d,45),0.65);
        assert_eq!(d.scene.actors[0].motion.faces["笑い"],original.faces["笑い"]);
        d.clip_action_inner(ToggleMotion)?;
        d.clip_action_inner(SetClip(ClipField::Position,40.))?;
        d.clip_action_inner(TrackEdit)?;
        assert!((value(&d,39)-0.39).abs()<0.0001);
        assert_eq!(value(&d,55),0.25);
        let output = crate::project::model_motion_snapshot(&d.scene.actors[0],d.scene.end)?;
        for f in 0..=d.scene.end {
            assert!((crate::scene::face(&output.faces["あ"],f as f32)-value(&d,f)).abs()<0.0001,"{f}");
        }
        d.clip_action_inner(SetClip(ClipField::Duration,4.))?;
        d.clip_action_inner(TrackEdit)?;
        assert_eq!(value(&d,45),0.65);
        let file = std::env::temp_dir().join(format!("m3we-clip-{}.m3we", id()));
        d.save_snapshot()?.write(&file,false)?;
        let reopened = Document::open(&file);
        let _ = std::fs::remove_file(&file);
        let mut reopened = reopened?;
        assert_eq!(value(&reopened,43),value(&d,43));
        reopened.clip_action_inner(Select(0))?;
        reopened.clip_action_inner(RemoveClip)?;
        assert_eq!(value(&reopened,45),0.65);
        assert_eq!(reopened.scene.actors[0].motion.faces["あ"].len(),4);
        assert_eq!(reopened.scene.actors[0].motion.bones,original.bones);
        reopened.history(false);
        assert_eq!(value(&reopened,43),value(&d,43));
        reopened.history(true);
        assert!(reopened.clips.is_empty());
        Ok(())
    }

    #[test]
    fn legacy_translation_preserves_clip_and_partial_edit_detaches() -> Result<()> {
        let mut d = sample();
        // Simulate a file saved before overlay metadata was introduced.
        d.clips.push(d.capture_clip(false)?);
        d.select_clip(0)?;
        d.sel = BTreeSet::from([12, 14, 20]);
        let snapshot = d.snapshot();
        let mut keys = d.keys();
        d.sel = keys
            .retime(&snapshot.selection, &|f| f.checked_add(10))
            .unwrap();
        d.target.write(&mut d.scene, keys);
        d.commit_graph_key(snapshot);
        assert_eq!(d.clips[0].start, 22);
        d.seek(24);
        d.key(0.42);
        assert!(d.clips.is_empty());
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"][1].value, 0.42);
        d.history(false);
        assert_eq!(d.clips[0].start, 22);
        d.history(false);
        assert_eq!(d.clips[0].start, 12);
        assert_eq!(d.scene.actors[0].motion.faces["あ"][0].value, 0.84);
        Ok(())
    }
    #[test]
    fn clip_strip_switches_from_an_unmodified_library_preview_only() -> Result<()> {
        let mut d = sample();
        d.clip_action_inner(Action::Capture)?;
        d.clip_action_inner(Action::Bind)?;
        let clip = d.clips[0].clone();
        let item = timeline::Item { index: 0, lane: 0 };
        let count = d.undo.len();
        d.stage_library_clip(clip.clone(), String::new(), false)?;
        d.pick_clip_track(item, None)?;
        assert_eq!(d.clip_state.current, Some(0));
        d.stage_library_clip(clip.clone(), String::new(), false)?;
        d.clip_action_inner(Action::Gain(-5))?;
        let pending = d.clip_state.draft.clone();
        assert!(d.pick_clip_track(item, Some(14)).is_err());
        assert_eq!(d.clip_state.draft, pending);
        assert_eq!(d.clips, [clip]);
        assert_eq!(d.undo.len(), count);
        Ok(())
    }
    #[test]
    fn library_preview_switches_until_the_first_edit() -> Result<()> {
        let mut d = sample();
        let clip = d.capture_clip(false)?;
        assert!(!clip.envelope);
        d.stage_library_clip(clip, String::new(), false)?;
        assert_eq!(d.clip_switch_hint(false), None);
        d.clip_action_inner(Action::Cursor(1))?;
        assert_eq!(d.clip_switch_hint(false), None);
        d.clip_action_inner(Action::Gain(-5))?;
        assert!(d.clip_switch_hint(false).unwrap().contains("配置"));
        d.clip_action_inner(Action::Reset)?;
        assert_eq!(d.clip_switch_hint(false), None);
        assert!(d.clips.is_empty() && d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn editing_a_library_anchor_keeps_the_current_frame_and_preview_aligned() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.frame = 60;
        let clip = crate::presets::blink()?.clip_for(&d, 1., 1., true)?;
        d.stage_preset_clip(clip, true)?;
        d.clip_action_inner(Action::Anchor(6))?;
        let draft = d.clip_state.draft.as_ref().unwrap();
        assert_eq!((draft.start, draft.end(), draft.anchor), (52, 60, 8));
        assert_eq!(d.clip_state.preview, Some(8));
        assert!(d.undo.is_empty());
        d.clip_action_inner(Action::Place)?;
        assert_eq!((d.clips[0].start, d.clips[0].end()), (52, 60));
        assert_eq!(d.frame, 60);
        Ok(())
    }

    #[test]
    fn clip_shortcuts_duplicate_unlink_and_remove_only_owned_keys() -> Result<()> {
        use Action::*;
        let mut d = sample();
        d.timeline.mode = crate::sheet::Mode::Clips;
        d.clip_action_inner(Capture)?;
        d.clip_action_inner(Bind)?;
        d.clips[0].link = Some("blink-library".into());
        d.clip_action_inner(Select(0))?;
        let source = d.clips[0].clone();
        let keys = d.scene.actors[0].motion.faces["まばたき"].clone();
        d.seek(source.start - source.duration);
        d.clip_action_inner(clip_shortcut("d", true).unwrap())?;
        assert_eq!(d.clips.len(), 2);
        assert_eq!(d.clips[1].start, source.end() + 1);
        assert_eq!(d.frame, source.end() + 1);
        assert!(d.timeline.mode == crate::sheet::Mode::Clips);
        assert_eq!(d.clips[1].link, source.link);
        assert_ne!(d.clips[1].id, source.id);
        let copy = d.clips[1].clone();
        d.clip_action_inner(Unlink)?;
        assert!(d.timeline.mode == crate::sheet::Mode::Clips);
        assert!(d.clips[1].link.is_none());
        assert_eq!(d.clips[0], source);
        d.clip_action_inner(clip_shortcut("delete", false).unwrap())?;
        assert_eq!(d.clips.len(), 1);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"], keys);
        assert_eq!(d.scene.actors[0].motion.faces["あ"][0].value, 0.84);
        d.history(false);
        assert_eq!(d.clips.len(), 2);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"].len(), 6);
        d.history(false);
        assert_eq!(d.clips[1], copy);
        d.history(false);
        d.clip_action_inner(Select(0))?;
        d.seek(52);
        d.clip_action_inner(Duplicate)?;
        assert_eq!(d.clips[1].start, 52);
        assert_eq!(clip_shortcut("d", false), None);
        assert_eq!(clip_shortcut("delete", true), None);
        Ok(())
    }

    #[test]
    fn clip_weight_label_matches_fractional_and_limited_keys() -> Result<()> {
        let mut d = sample();
        d.clip_action_inner(Action::Capture)?;
        let clip = d.clip_state.draft.as_mut().unwrap();
        for (value, gain, expected) in [
            (0.62, 0.75, "46.5"),
            (0.82, 0.75, "61.5"),
            (0.82, 1.5, "100"),
            (1.25, 1.0, "125"),
        ] {
            clip.set_gain(gain);
            let lane = Lane::Face {
                name: "あ".into(),
                keys: vec![FaceKey { frame: 0, value }],
            };
            let Keys::Face(keys) = clip.rendered(&lane) else { unreachable!() };
            let applied = clip.face_value(value);
            assert_eq!(applied, keys[0].value);
            assert_eq!(composer::weight_label(applied * 100.), expected);
        }
        Ok(())
    }

    #[test]
    fn showing_clip_keys_edits_the_clip_and_preserves_the_original() -> Result<()> {
        use Action::*;
        let mut d = sample();
        d.clip_action_inner(Capture)?;
        d.clip_action_inner(Bind)?;
        d.timeline.mode = crate::sheet::Mode::Clips;
        d.timeline.speed = true;
        d.seek(18);
        d.clip_action_inner(Preview)?;
        let before = (d.clips.clone(), d.undo.len(), d.changed);
        let message = d.clip_action_inner(Jump)?;
        assert!(message.contains("元の動き"));
        assert_eq!((d.clips.clone(), d.undo.len(), d.changed), before);
        assert_eq!((d.frame, d.clip_state.preview), (18, None));
        assert!(d.timeline.mode == crate::sheet::Mode::Graph && !d.timeline.speed);
        assert_eq!(d.sel, BTreeSet::from([12, 14, 20]));
        d.seek(14);
        d.key(0.42);
        assert_eq!(d.clips.len(),1);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"][1].value,0.42);
        assert_eq!(d.scene.actors[0].motion.overlays.faces["まばたき"].base[1].value,1.);
        d.history(false);
        assert_eq!(d.clips, before.0);
        assert!(d.clip_history_blocker(true).is_none());
        d.clip_action_inner(Gain(-5))?;
        assert!(d.clip_history_blocker(true).is_some());
        d.clip_action_inner(Reset)?;
        assert!(d.clip_history_blocker(true).is_none());
        Ok(())
    }

    #[test]
    fn clip_update_keeps_the_edited_lane_and_cursor_for_expansion() -> Result<()> {
        use Action::*;
        let mut d = sample();
        d.clip_action_inner(Capture)?;
        let draft = d.clip_state.draft.as_mut().unwrap();
        draft.lanes.push(Lane::Face {
            name: "あ".into(),
            keys: vec![
                FaceKey { frame: 0, value: 0.1 },
                FaceKey { frame: 8, value: 0.8 },
            ],
        });
        d.clip_action_inner(Place)?;
        d.clip_action_inner(Confirm)?;
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.seek(19);
        d.graph.left = 10.;
        d.graph.span = 14.;
        d.clip_action_inner(Focus(1))?;
        d.clip_action_inner(Key(1))?;
        d.clip_action_inner(Gain(-5))?;
        d.clip_action_inner(Reset)?;
        assert_eq!((d.clip_state.selected_lane, d.clip_state.selected_key), (1, 1));
        d.clip_action_inner(SetClip(ClipField::Gain, 75.))?;
        d.clip_action_inner(Edit)?;
        assert_eq!(d.frame, 19);
        assert_eq!(d.clip_state.selected_lane, 1);
        assert_eq!((d.graph.left, d.graph.span), (10., 14.));
        assert!(d.target == Target::Face(0, "あ".into()));
        assert!(d.timeline.mode == crate::sheet::Mode::Expressions);
        d.clip_action_inner(Detach)?;
        assert_eq!(d.frame, 19);
        assert_eq!(d.sel, BTreeSet::from([12, 20]));
        assert_eq!(d.scene.actors[0].motion.faces["あ"][2].frame, 52);
        Ok(())
    }
    #[test]
    fn hold_only_blink_keeps_attack_release_preview_and_undo() -> Result<()> {
        use Action::*;
        let mut d = sample();
        d.scene.actors[0].motion.faces.remove("まばたき");
        let mut blink = crate::presets::blink()?.source_clip().unwrap().clone();
        blink.reposition(12, 0)?;
        d.apply_preset_clip(blink)?;
        d.clip_action_inner(Select(0))?;
        let before = d.clips[0].clone();
        let keys = d.scene.actors[0].motion.faces.clone();
        d.clip_action_inner(HoldOnly(true))?;
        d.clip_action_inner(Preview)?;
        d.clip_action_inner(Cursor(1))?;
        assert_eq!(d.clip_state.preview, Some(3));
        d.clip_action_inner(SetClip(ClipField::Duration, 14.))?;
        let after = d.clip_state.draft.clone().unwrap();
        assert_eq!((after.duration, after.anchor), (14, 2));
        assert_eq!(d.clip_state.preview, Some(9));
        assert_eq!((0..4).map(|i| after.lanes[0].frame(i).unwrap()).collect::<Vec<_>>(), [0, 2, 9, 14]);
        assert!(d.clip_action_inner(SetClip(ClipField::Duration, 6.)).is_err());
        assert!(d.clip_action_inner(SetClip(ClipField::Duration, MAX as f32)).is_err());
        assert_eq!(d.clip_state.draft.as_ref(), Some(&after));
        assert_eq!(d.scene.actors[0].motion.faces, keys);
        d.clip_action_inner(Edit)?;
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"][2].frame, 21);
        d.history(false);
        assert_eq!(d.clips[0], before);
        assert_eq!(d.scene.actors[0].motion.faces, keys);
        d.history(true);
        assert_eq!(d.clips[0], after);
        Ok(())
    }

    #[test]
    fn clip_fields_stretch_preserve_preview_and_commit_together() -> Result<()> {
        use Action::*;
        let mut d = sample();
        d.clip_action_inner(Capture)?;
        d.clip_action_inner(Bind)?;
        let saved = d.clips[0].clone();
        let keys = d.scene.actors[0].motion.faces["まばたき"].clone();
        d.clip_action_inner(Preview)?;
        d.clip_action_inner(SetClip(ClipField::End, (saved.end() + 8) as f32))?;
        d.clip_action_inner(SetClip(ClipField::Gain, 82.5))?;
        assert_eq!(d.clip_state.preview, Some(4));
        let next = d.clip_state.draft.clone().unwrap();
        assert!(d.clip_action_inner(Detach).is_err());
        assert_eq!(d.clips[0], saved);
        assert_eq!(d.clip_state.draft.as_ref(), Some(&next));
        assert_eq!(next.anchor, 4);
        assert_eq!(next.duration, 16);
        assert_eq!(next.gain, 0.825);
        for invalid in [next.end() as f32, (next.end() - 1) as f32, -1., 0.5] {
            assert!(d.clip_action_inner(SetClip(ClipField::Start, invalid)).is_err());
            assert_eq!(d.clip_state.draft.as_ref(), Some(&next));
        }
        d.clip_action_inner(SetClip(ClipField::Start, (saved.start + 8) as f32))?;
        assert_eq!(d.clips[0], saved);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"], keys);
        d.clip_action_inner(Edit)?;
        assert_eq!(d.clips[0].start, saved.start + 8);
        assert_eq!(d.clips[0].end(), saved.end() + 8);
        assert_eq!(d.clips[0].anchor, 2);
        let track = &d.scene.actors[0].motion.faces["まばたき"];
        assert_eq!(track.iter().find(|k| k.frame == 14).unwrap().value, 1.);
        assert_eq!(track.iter().find(|k| k.frame == 22).unwrap().value, 0.825);
        d.history(false);
        assert_eq!(d.clips[0], saved);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"], keys);
        Ok(())
    }
    #[test]
    fn expanding_a_single_expression_key_centers_the_value_graph() -> Result<()> {
        use Action::*;
        let mut d = sample();
        d.seek(52);
        d.choose(Target::Face(0, "あ".into()));
        d.sel = BTreeSet::from([52]);
        d.clip_action_inner(Capture)?;
        d.clip_action_inner(Bind)?;
        d.timeline.speed = true;
        d.timeline.mode = crate::sheet::Mode::Clips;
        d.clip_action_inner(Detach)?;
        assert!(!d.timeline.speed);
        assert!(d.timeline.mode == crate::sheet::Mode::Graph);
        assert_eq!(d.sel, BTreeSet::from([52]));
        assert_eq!((d.graph.left, d.graph.span), (41., 22.));
        assert_eq!(d.scene.actors[0].motion.faces["あ"][0].value, 0.84);
        Ok(())
    }
    #[test]
    fn clip_anchor_adjustment_and_preview_keep_other_channels() -> Result<()> {
        use Action::*;
        let mut d = sample();
        d.clip_action_inner(Capture)?;
        d.clip_action_inner(Bind)?;
        assert_eq!(d.clips[0].anchor, 2);
        d.seek(52);
        d.clip_action_inner(Preview)?;
        let old = d.changed;
        assert!(d.clip_preview(52.).is_some());
        assert_eq!(d.changed, old);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"].len(), 3);
        d.clip_action_inner(Gain(-25))?;
        d.clip_action_inner(Link)?;
        d.clip_action_inner(CopyHere)?;
        assert_eq!((d.clips[1].start, d.clips[1].cursor()), (50, 52));
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"][4].value, 0.75);
        assert_eq!(d.scene.actors[0].motion.faces["あ"][0].value, 0.84);
        d.clip_action_inner(Key(1))?;
        d.clip_action_inner(Value(-20))?;
        d.clip_action_inner(ApplyLinked)?;
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"][1].value, 0.8);
        assert!((d.scene.actors[0].motion.faces["まばたき"][4].value - 0.6).abs() < 1e-6);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"][4].value, 0.75);
        d.history(false);
        assert_eq!(d.clips.len(), 1);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"].len(), 3);
        d.history(true);
        assert_eq!(d.clips.len(), 2);
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.choose(Target::Face(0, "あ".into()));
        d.seek(31);
        d.timeline.speed = true;
        d.clip_action_inner(Detach)?;
        assert!(d.timeline.mode == crate::sheet::Mode::Graph);
        assert!(!d.timeline.speed);
        assert!(d.target == Target::Face(0, "まばたき".into()));
        assert_eq!(d.sel, BTreeSet::from([50, 52, 58]));
        assert_eq!(d.frame, 31);
        assert!(d.graph.left > 20. && d.graph.left <= 50. && d.graph.left + d.graph.span >= 58.);
        assert_eq!(d.clips.len(), 1);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"].len(), 6);
        d.history(false);
        assert_eq!(d.clips.len(), 2);
        Ok(())
    }
    #[test]
    fn direct_placement_checks_the_whole_lane_before_replacing_keys() -> Result<()> {
        for mode in [Placement::Independent, Placement::Linked, Placement::Keys] {
            let mut d = sample();
            d.sel = BTreeSet::from([12, 20]);
            let source = d.capture_selected_preset()?;
            let original = d.scene.actors[0].motion.faces["まばたき"].clone();
            let revision = d.version;
            assert_eq!(d.place_library_clip(source.clone(), mode, false)?, Some(3));
            assert_eq!(d.version, revision);
            assert!(d.clips.is_empty() && d.undo.is_empty() && d.clip_state.conflict.is_none());
            assert_eq!(d.scene.actors[0].motion.faces["まばたき"], original);
            assert_eq!(d.place_library_clip(source.clone(), mode, true)?, None);
            assert_eq!(d.scene.actors[0].motion.faces["まばたき"].len(), 2);
            assert_eq!(d.scene.actors[0].motion.faces["あ"][0].value, 0.84);
            if mode == Placement::Keys {
                assert!(d.clips.is_empty());
            } else {
                assert_eq!(d.clips.len(), 1);
                assert_eq!(d.clips[0].link.as_deref(),
                    (mode == Placement::Linked).then_some(source.id.as_str()));
                assert!(d.place_library_clip(source, Placement::Keys, true).is_err());
            }
            assert_eq!(d.undo.len(), 1);
            d.history(false);
            assert_eq!(d.scene.actors[0].motion.faces["まばたき"], original);
            assert!(d.clips.is_empty());
        }
        Ok(())
    }

    #[test]
    fn library_keys_or_link_at_the_same_anchor() -> Result<()> {
        use Action::{CopyHere, Placement as SetPlacement};
        let mut d = sample();
        let clip = d.capture_clip(false)?;
        d.seek(52);
        d.stage_preset_clip(clip.clone(), true)?;
        d.clip_action_inner(SetPlacement(Placement::Keys))?;
        d.clip_action_inner(CopyHere)?;
        assert!(d.clips.is_empty());
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"].len(), 6);
        assert_eq!(d.scene.actors[0].motion.faces["あ"][0].value, 0.84);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"].len(), 3);
        for at in [52, 85] {
            d.seek(at);
            d.stage_preset_clip(clip.clone(), true)?;
            d.clip_action_inner(SetPlacement(Placement::Linked))?;
            d.clip_action_inner(CopyHere)?;
        }
        assert_eq!(d.clips.len(), 2);
        assert!(
            d.clips
                .iter()
                .all(|c| c.link.as_ref() == Some(&clip.id) && c.id != clip.id)
        );
        d.clip_action_inner(Action::Key(1))?;
        d.clip_action_inner(Action::Value(-15))?;
        d.clip_action_inner(Action::ApplyLinked)?;
        let eyes = &d.scene.actors[0].motion.faces["まばたき"];
        assert!((eyes[4].value - 0.85).abs() < 1e-6 && eyes[4].value == eyes[7].value);
        Ok(())
    }
    fn linked_sample(at: &[u32]) -> Result<(Document, StudioClip)> {
        let mut d = sample();
        let clip = d.capture_clip(false)?;
        for &frame in at {
            d.seek(frame);
            d.stage_preset_clip(clip.clone(), false)?;
            d.clip_action_inner(Action::Placement(Placement::Linked))?;
            d.clip_action_inner(Action::Gain(-25))?;
            d.clip_action_inner(Action::CopyHere)?;
        }
        Ok((d, clip))
    }
    #[test]
    fn revise_linked_single_placement_keeps_timing_gain_and_id() -> Result<()> {
        let (mut d, mut source) = linked_sample(&[52])?;
        let prior = d.clips[0].clone();
        let before = d.scene.actors[0].motion.faces.clone();
        let depth = d.undo.len();
        let mut writes = 0;
        assert_eq!(
            d.revise_linked("unplaced", &source, false, || {
                writes += 1;
                Ok(())
            })?,
            Ok(0)
        );
        assert_eq!((writes, d.undo.len()), (1, depth));
        source.stretch(16)?;
        source.set_gain(0.2);
        let Lane::Face { keys, .. } = &mut source.lanes[0] else {
            unreachable!()
        };
        keys[1].value = 0.5;
        d.seek(71);
        assert_eq!(
            d.revise_linked(&source.id, &source, false, || {
                writes += 1;
                Ok(())
            })?,
            Ok(1)
        );
        assert_eq!((writes, d.undo.len(), d.frame), (2, depth + 1, 71));
        let revised = &d.clips[0];
        assert_eq!(revised.id, prior.id);
        assert_eq!(revised.link, prior.link);
        assert_eq!(
            (revised.actor, revised.start, revised.duration, revised.gain),
            (0, 50, 8, 0.75)
        );
        let after = &d.scene.actors[0].motion.faces;
        assert_eq!(
            after["まばたき"][4],
            FaceKey {
                frame: 52,
                value: 0.375
            }
        );
        assert_eq!(after["あ"], before["あ"]);
        assert_eq!(d.clip_state.draft.as_ref(), Some(revised));
        d.history(false);
        assert_eq!(d.clips[0], prior);
        assert_eq!(d.scene.actors[0].motion.faces, before);
        Ok(())
    }
    #[test]
    fn revise_linked_conflict_defers_save_and_commits_once() -> Result<()> {
        let (mut d, mut source) = linked_sample(&[52, 85])?;
        let before = d.scene.actors[0].motion.faces.clone();
        let clips = d.clips.clone();
        let depth = d.undo.len();
        let version = d.version;
        let Lane::Face { name, .. } = &mut source.lanes[0] else {
            unreachable!()
        };
        *name = "あ".into();
        let result = d.revise_linked(&source.id, &source, false, || panic!("unconfirmed save"))?;
        assert_eq!(result, Err(1));
        assert!(d.clip_state.conflict.is_none());
        assert_eq!((d.version, d.undo.len()), (version, depth));
        assert_eq!(d.clips, clips);
        assert_eq!(d.scene.actors[0].motion.faces, before);
        let mut writes = 0;
        assert_eq!(
            d.revise_linked(&source.id, &source, true, || {
                writes += 1;
                Ok(())
            })?,
            Ok(2)
        );
        assert_eq!((writes, d.undo.len()), (1, depth + 1));
        let after = &d.scene.actors[0].motion.faces;
        assert_eq!(after["まばたき"].len(), 3);
        assert_eq!(after["あ"].len(), 6);
        assert_eq!((after["あ"][1].frame, after["あ"][4].frame), (52, 85));
        d.history(false);
        assert_eq!(d.clips, clips);
        assert_eq!(d.scene.actors[0].motion.faces, before);
        Ok(())
    }
    #[test]
    fn revise_linked_save_failure_preserves_scene_and_draft() -> Result<()> {
        let (mut d, mut source) = linked_sample(&[52, 85])?;
        d.clip_action_inner(Action::Gain(5))?;
        let before = d.scene.actors[0].motion.faces.clone();
        let clips = d.clips.clone();
        let draft = d.clip_state.draft.clone();
        let state = (d.version, d.changed, d.undo.len(), d.redo.len(), d.frame);
        source.name = "改訂".into();
        let mut writes = 0;
        let result = d.revise_linked(&source.id, &source, false, || {
            writes += 1;
            bail!("save failed")
        });
        assert!(result.is_err());
        assert_eq!(writes, 1);
        assert_eq!(
            (d.version, d.changed, d.undo.len(), d.redo.len(), d.frame),
            state
        );
        assert_eq!(d.clips, clips);
        assert_eq!(d.clip_state.draft, draft);
        assert!(d.clip_state.conflict.is_none());
        assert_eq!(d.scene.actors[0].motion.faces, before);
        Ok(())
    }
    #[test]
    fn clip_rejects_stale_keys_and_duplicate_time() -> Result<()> {
        use Action::*;
        let mut d = sample();
        d.clips.push(d.capture_clip(false)?);
        d.select_clip(0)?;
        assert!(d.clip_action_inner(Duration(-7)).is_err());
        assert_eq!(d.clip_state.draft.as_ref().unwrap().duration, 8);
        d.scene.actors[0].motion.faces.get_mut("まばたき").unwrap()[1].value = 0.42;
        d.clip_action_inner(Gain(-10))?;
        assert!(d.clip_action_inner(Edit).is_err());
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"][1].value, 0.42);
        d.scene.actors[0]
            .motion
            .faces
            .get_mut("まばたき")
            .unwrap()
            .push(FaceKey {
                frame: 41,
                value: 0.4,
            });
        d.seek(41);
        d.clip_action_inner(CopyHere)?;
        assert_eq!(d.clip_state.conflict.as_ref().unwrap().count, 1);
        assert_eq!(d.clips.len(), 1);
        d.clip_action_inner(Confirm)?;
        assert_eq!(d.clips.len(), 2);
        assert_eq!(d.scene.actors[0].motion.faces["まばたき"][4].value, 0.9);
        Ok(())
    }
}
impl Document {
    fn stage_library_clip(&mut self, mut clip: StudioClip, tags: String, favorite: bool) -> Result<()> {
        let comparing = clip.envelope && self.timeline.mode == crate::sheet::Mode::Expressions;
        let previous = &self.clip_state;
        let bounds = if comparing && self.lyrics.mixing {
            previous.composer.pending_bounds
        } else {
            None
        };
        if let Some((start, end)) = bounds {
            let shapes = clip.expression_shapes()?;
            clip.fit_expression_bounds(start, end, &shapes)?;
        }
        let filters = comparing.then(|| {
            (previous.composer.panel, previous.composer.search.clone())
        });
        let placement = previous.library_original.as_ref().map(|_| previous.placement);
        let original = Box::new((clip.clone(), tags.clone(), favorite));
        self.stage_preset_clip(clip, true)?;
        if let Some((panel, search)) = filters {
            self.clip_state.composer.panel = panel;
            self.clip_state.composer.search = search;
            self.clip_state.composer.pending_bounds = bounds;
            self.clip_state.placement = placement.unwrap_or_default();
        }
        self.clip_state.library_original = Some(original);
        self.clip_state.tags = tags;
        self.clip_state.favorite = favorite;
        Ok(())
    }

    pub(crate) fn stage_preset_clip(&mut self, clip: StudioClip, preview: bool) -> Result<()> {
        clip.validate()?;
        clip.compatible(&self.scene, self.actor)?;
        self.clear_clip();
        self.clip_state.shelf.cancel_preview();
        self.clip_state.shelf.open = false;
        self.clip_state.from_library = true;
        self.clip_state.name = clip.name.clone();
        // A mix can bring in the eyes after the brows. Show the combined
        // expression on recall without changing the timing used for placement.
        self.clip_state.composer.follow_full_peak = preview && clip.envelope;
        self.clip_state.preview = preview.then(|| {
            if clip.envelope {
                clip.lanes
                    .iter()
                    .filter_map(|lane| lane.frame(1))
                    .max()
                    .unwrap_or(clip.anchor)
            } else {
                clip.anchor
            }
        });
        self.clip_state.draft = Some(clip);
        Ok(())
    }
    pub(crate) fn apply_preset_clip(&mut self, clip: StudioClip) -> Result<usize> {
        let n = clip.lanes.len();
        if let Some(count) = self.place_library_clip(clip, Placement::Independent, false)? {
            bail!("既存キー {count} 件と重なります。「編集」で配置位置を変更するか、置き換えるキーを確認してください")
        }
        Ok(n)
    }

    pub(crate) fn place_library_clip(
        &mut self,
        clip: StudioClip,
        placement: Placement,
        confirmed: bool,
    ) -> Result<Option<usize>> {
        let start = self
            .frame
            .checked_sub(clip.anchor)
            .context("基準位置が開始フレームよりも前です。現在位置を後ろに移動してください")?;
        self.place_library_clip_at(clip, placement, start, confirmed)
    }

    pub(crate) fn place_library_clip_at(
        &mut self,
        mut clip: StudioClip,
        placement: Placement,
        start: u32,
        confirmed: bool,
    ) -> Result<Option<usize>> {
        ensure!(!self.has_drafts(), "ポーズを登録するか破棄してください");
        clip.reposition(start, self.actor)?;
        clip.link = (placement == Placement::Linked).then(|| clip.id.clone());
        clip.id = id();
        self.commit_clips(
            vec![(self.clips.len(), Some(clip))],
            Some(Action::Place),
            confirmed,
            placement == Placement::Keys,
            || Ok(()),
        )
    }
}
impl Document {
    /// Track the proposed displacement of every key. Only a translation of
    /// the complete clip can keep its editing handles and link.
    pub(crate) fn map_clip_times(&mut self, destination: impl Fn(&Target, u32) -> Option<u32>) {
        let pending = &mut self.clip_state.destinations;
        pending.clear();
        for (i, clip) in self.clips.iter().enumerate() {
            let mut delta = None;
            let mut valid = true;
            let mut deleted = true;
            'lanes: for lane in &clip.lanes {
                let target = lane.target(clip.actor);
                for n in 0..lane.len() {
                    let f = clip.start + lane.frame(n).unwrap();
                    let Some(next) = destination(&target, f) else {
                        valid = false;
                        if !deleted {
                            break 'lanes;
                        }
                        continue;
                    };
                    deleted = false;
                    if !valid {
                        break 'lanes;
                    }
                    let shift = next as i32 - f as i32;
                    if delta.is_some_and(|v| v != shift) {
                        valid = false;
                        break 'lanes;
                    }
                    delta = Some(shift);
                }
            }
            if !valid {
                pending.insert(i, if deleted { ClipDestination::Deleted } else { ClipDestination::Detached });
            } else if let Some(shift) = delta.filter(|v| *v != 0) {
                let start = clip
                    .start
                    .checked_add_signed(shift)
                    .filter(|&n| n <= MAX - clip.duration);
                pending.insert(i, start.map_or(ClipDestination::Detached, ClipDestination::Moved));
            }
        }
    }
    pub(crate) fn sync_clip_edit(&mut self) {
        let pending = std::mem::take(&mut self.clip_state.destinations);
        if self.clips.is_empty() || self.clip_state.editing_clip {
            return;
        }
        let Some(snapshot) = self.undo.last().and_then(|entry| entry.tracks()) else {
            return;
        };
        let mut changed = BTreeMap::new();
        for (target, old) in &snapshot.channels {
            let differs = match (target, old) {
                (Target::Bone(i, n), Keys::Bone(v)) => self
                    .scene
                    .actors
                    .get(*i)
                    .and_then(|a| a.motion.bones.get(n))
                    .map_or(!v.is_empty(), |now| now != v),
                (Target::Face(i, n), Keys::Face(v)) => self
                    .scene
                    .actors
                    .get(*i)
                    .and_then(|a| a.motion.faces.get(n))
                    .map_or(!v.is_empty(), |now| now != v),
                _ => false,
            };
            if differs {
                changed.insert(target.clone(), old);
            }
        }
        if changed.is_empty() {
            return;
        }
        let mut before = Vec::new();
        let mut updates = Vec::new();
        let mut region_edits = BTreeMap::new();
        let mut end = self.scene.end;
        for (i, clip) in self.clips.iter().enumerate().rev() {
            if !clip
                .lanes
                .iter()
                .any(|l| changed.contains_key(&l.target(clip.actor)))
            {
                continue;
            }
            if clip.layer.is_some() {
                if clip.muted() { continue; }
                let touched = clip.lanes.iter().enumerate().any(|(j, l)| {
                    let t = l.target(clip.actor);
                    clip.projected(j) && changed.contains_key(&t) &&
                        Buffer::load(self, &t).remove_original(clip, l).is_err()
                });
                if touched {
                    let next = clip.from_editor(self);
                    before.push((i, Some(clip.clone())));
                    updates.push((i, Some(next)));
                }
                continue;
            }
            let mut moved = None;
            let destination = pending.get(&i);
            if let Some(ClipDestination::Moved(start)) = destination {
                let mut next = clip.clone();
                if next.reposition(*start, next.actor).is_ok() {
                    moved = Some(next);
                }
            }
            let candidate = moved.as_ref().unwrap_or(clip);
            // An explicit deletion cannot be undone by a different placement
            // arriving at the same frames with an identical rendered curve.
            let matches = (destination.is_none() || moved.is_some()) && candidate.lanes.iter().all(|lane| {
                let Some(previous) = changed.get(&lane.target(clip.actor)) else {
                    return moved.is_none();
                };
                let Some(actor) = self.scene.actors.get(clip.actor) else {
                    return false;
                };
                let (lo, hi) = Buffer::range(candidate, lane);
                // Verify both ends of a move against the same rendered values.
                // An out-of-date source cannot acquire another clip's identity.
                let offset = candidate.start as i32 - clip.start as i32;
                let source_lo = clip.start + (lo - candidate.start);
                let source_hi = clip.start + (hi - candidate.start);
                match (previous, candidate.rendered(lane)) {
                    (Keys::Bone(before), Keys::Bone(expected)) => {
                        let same = |v: &[BoneKey], first, last, shift: i32| {
                            let got = &v[v.partition_point(|k| k.frame < first)..v.partition_point(|k| k.frame <= last)];
                            got.len() == expected.len() && got.iter().zip(&expected).all(|(a, b)| {
                                a.frame as i32 + shift == b.frame as i32
                                    && a.curves == b.curves
                                    && a.pos.abs_diff_eq(b.pos, 1e-5)
                                    && (a.rot.dot(b.rot).abs() - 1.).abs() <= 1e-5
                            })
                        };
                        (offset == 0 || same(before, source_lo, source_hi, offset))
                            && actor.motion.bones.get(lane.name()).is_some_and(|v| same(v, lo, hi, 0))
                    }
                    (Keys::Face(before), Keys::Face(expected)) => {
                        let same = |v: &[FaceKey], first, last, shift: i32| {
                            let got = &v[v.partition_point(|k| k.frame < first)..v.partition_point(|k| k.frame <= last)];
                            got.len() == expected.len() && got.iter().zip(&expected).all(|(a, b)| {
                                a.frame as i32 + shift == b.frame as i32 && (a.value - b.value).abs() <= 1e-6
                            })
                        };
                        (offset == 0 || same(before, source_lo, source_hi, offset))
                            && actor.motion.faces.get(lane.name()).is_some_and(|v| same(v, lo, hi, 0))
                    }
                    _ => false,
                }
            });
            if !matches {
                moved = None;
            } else if moved.is_none() {
                continue;
            }
            if let Some(next) = &moved {
                end = end.max(next.end());
            }
            if let Some(old) = &clip.lyrics
                && let Some(pos) = self.lyrics.regions.iter().position(|r| r == old)
                // A manual adjustment detaches the generated clip. Keep the
                // lyric region as the reference for the editor's key merge.
                // Remove it only if its entire performance was removed.
                && (moved.is_some() || matches!(destination, Some(ClipDestination::Deleted))
                    || !self.scene.actors.get(clip.actor).is_some_and(|a| {
                    clip.lanes.iter().any(|l| {
                        matches!(l, Lane::Face { .. }) && a.motion.faces.get(l.name()).is_some_and(|v|{
                            let i=v.partition_point(|k|k.frame<old.start);
                            v.get(i).is_some_and(|k|k.frame<=old.end)
                        })
                    })
                }))
            {
                // Lookup always uses the unmodified list. Multiple identical
                // readings can pass through the same location in one edit.
                region_edits.insert(pos, moved.as_ref().and_then(|v| v.lyrics.clone()));
            }
            before.push((i, Some(clip.clone())));
            updates.push((i, moved));
        }
        // Removing the last clip key on a lane reveals the original row.
        // The ordinary track snapshot exchanges these keys together on undo.
        for (index, item) in &mut updates {
            let Some(next) = item.as_mut().filter(|c| c.layer.is_some()) else { continue };
            let clip = &self.clips[*index];
            let layer = next.layer.as_mut().unwrap();
            for j in (0..next.lanes.len()).rev() {
                if next.lanes[j].len() != 0 { continue; }
                let t = next.lanes[j].target(next.actor);
                let mut buf = Buffer::load(self, &t);
                buf.restore_under(clip, j);
                t.write(&mut self.scene, buf.keys);
                if let Target::Bone(actor, name) = t {
                    self.scene.actors[actor].motion.physics_off.insert(name, buf.off.into_iter().collect());
                }
                next.lanes.remove(j);
                layer.under.remove(j);
                layer.base = layer.base.iter().filter(|&&v| v != j).map(|&v| if v > j { v-1 } else { v }).collect();
            }
            if next.lanes.is_empty() { *item = None; }
        }
        if updates.is_empty() {
            return;
        }
        let lyrics = (!region_edits.is_empty()).then(|| {
            let mut next = self.lyrics.regions.clone();
            for (pos, replacement) in region_edits.into_iter().rev() {
                if let Some(region) = replacement {
                    next[pos] = region;
                } else {
                    next.remove(pos);
                }
            }
            self.lyrics.active = None;
            self.lyrics.selected = 0;
            let old = std::mem::replace(&mut self.lyrics.regions, next.clone());
            (old, next)
        });
        let mut removed = 0;
        let mut tracks = 0;
        for ((_, old), (_, new)) in before.iter().zip(&updates) {
            if let (Some(clip), None) = (old, new) {
                removed += 1;
                tracks += clip.lanes.len();
            }
        }
        let history = History {
            label: (removed > 0).then_some(HistoryAction::ClipExpand {
                clips: removed, tracks, by_keys: true,
            }),
            focus: self.clip_state.current.map(|i| (i, self.clip_state.selected_lane)),
            old: before,
            new: updates,
            lyrics,
        };
        let active = self
            .clip_state
            .current
            .and_then(|i| self.clips.get(i))
            .map(|v| v.id.clone());
        history.update(&mut self.clips, true);
        self.extend(end);
        let edits = &mut self.clip_state.edits;
        edits.insert(self.changed, history);
        while edits.len() > crate::edit::HISTORY_LIMIT {
            edits.pop_first();
        }
        if let Some(id) = active {
            if let Some(index) = self.clips.iter().position(|v| v.id == id) {
                let _ = self.select_clip(index);
            } else {
                self.clear_clip();
            }
        }
    }
}
