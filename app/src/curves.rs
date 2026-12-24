//! Numeric timeline edits. The original keys are kept until a single
//! validated transaction can be applied across every selected row.

#[path = "center_bias.rs"]
mod center_bias;

#[path = "adjustment.rs"]
pub(crate) mod adjustment;

#[path = "curve_files.rs"]
pub(crate) mod curve_files;
use super::{Action,Document,Group,Mode,limits};
use crate::track::Target;
use crate::transfer::selection_export::{Choice, Review};
use crate::ui::assign::model_export;
use crate::ui::ease_library::CurveReadout;
use anyhow::{Context as _, Result, ensure};
use curve_files::Library;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dialog {
    ModelExport,
    ExportSelection,
    Bones,
    Camera,
    CameraDistance,
    CameraFov,
    Face,
    Center,
    PasteAt,
    Clean,
    CleanModel,
    Shadow,
    Gravity,
    Curve,
    Library,
    Marker,
    Range,
    Move,
    Insert,
    Delete,
    Scale,
    Value,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CameraScope {
    Selected,
    Playback,
    All,
}

#[path = "range_picker.rs"]
mod range_picker;

pub(super) struct Form {
    model_export: Option<model_export::Review>,
    export: Option<Review>,
    camera_export: Option<bool>,
    correction: Option<CorrectionScope>,
    column_target: Option<bool>,
    camera_scope: CameraScope,
    timing: Option<Timing>,
    targets: Group,
    scope: Scope,
    range: Option<range_picker::Tracks>,
    preview_values: [f32; 8],
    preview_source: Option<(Target, u32)>,
    correction_error: Option<String>,
    corrected_keys: usize,
    version: u64,
    kind: Dialog,
    fields: Vec<(&'static str, String)>,
    current: usize,
    fresh: bool,
    source: u32,
    curve_source: Option<Box<CurveSource>>,
    library: Library,
    library_io: LibraryState,
    saved: Option<usize>,
    overwrite_at: Option<u32>,
}

// The dialog covers the timeline only. Changing an axis in the inspector
// must never transfer an edit to a different set of curves.
struct CurveSource {
    base: CurveReadout,
    target: Target,
    axis: usize,
    mask: u8,
    selection: crate::edit::Selection,
    rows: Option<super::SheetSelection>,
}

impl CurveSource {
    fn capture(d: &Document, base: CurveReadout) -> Box<Self> {
        Box::new(Self {
            base, target: d.target.clone(), axis: d.axis, mask: crate::ui::ease_library::lane_mask(d),
            selection: d.sel.clone(),
            rows: (d.timeline.mode == Mode::Overview).then(|| d.timeline.group.clone()),
        })
    }
    fn matches(&self, d: &Document) -> bool {
        self.target == d.target && self.axis == d.axis && self.mask == crate::ui::ease_library::lane_mask(d)
            && self.selection == d.sel
            && self.rows.as_ref() == (d.timeline.mode == Mode::Overview).then_some(&d.timeline.group)
    }
}

// None means keep the coordinate of each original curve, even if it differs
// from the one being previewed. An explicit value can match the preview.
struct CurveChanges([Option<u8>; 4]);

// Typed values must be exact. Only dragging and the step buttons saturate
// at the edge. Accept pasted whole numbers such as "46.0" without rounding.
pub(crate) fn curve_coordinate(text: &str) -> Option<u8> {
    let whole = match text.split_once('.') {
        Some((n, decimal)) if decimal.bytes().all(|b| b == b'0') => n,
        _ => text,
    };
    whole.parse::<u8>().ok().filter(|&n| n <= 127)
}

pub(crate) fn coordinate_error(label: &str, en: bool) -> String {
    if en { format!("{label} must be an integer from 0 to 127.") }
    else { format!("{label} は 0 ～ 127 の整数で入力してください") }
}

impl CurveChanges {
    fn empty(&self) -> bool { self.0.iter().all(Option::is_none) }
    fn apply(&self, base: [u8; 4]) -> [u8; 4] {
        std::array::from_fn(|i| self.0[i].unwrap_or(base[i]))
    }
}

struct CorrectionScope {
    actor: usize,
    tracks: Vec<Target>,
    selected: Group,
    feet: bool,
    weight_preview: std::cell::Cell<Option<WeightPreview>>,
}

#[derive(Clone, Copy)]
struct WeightPreview {
    pair: (f32, f32),
    track: usize,
    frame: u32,
    before: f32,
    after: f32,
    changed: usize,
}

fn corrected_weight(value: f32, (scale, offset): (f32, f32)) -> f32 {
    if (scale, offset) == (1., 0.) { value } else { (value * scale + offset).clamp(0., 1.) }
}

impl CorrectionScope {
    fn faces(d: &Document) -> Result<Self> {
        let actor = d.actor;
        let a = d
            .scene
            .actors
            .get(actor)
            .context("補正するモデルを選択してください")?;
        ensure!(a.accessory.is_empty(), "補正するモデルを選択してください");
        let selected: Group = match d.timeline.mode {
            Mode::Overview => d
                .timeline
                .group
                .iter()
                .filter(|(t, set)| matches!(t,Target::Face(i,_) if *i==actor) && !set.is_empty())
                .map(|(t, set)| (t.clone(), set.clone()))
                .collect(),
            Mode::Controls => Group::new(),
            _ if matches!(d.target,Target::Face(i,_) if i==actor) => d.current_keys(),
            _ => Group::new(),
        };
        // With no explicit keys, an active morph restricts the operation to
        // that lane. With a bone or camera active, offer all keyed morphs.
        let active = if let Target::Face(i, n) = &d.target
            && *i == actor
            && selected.is_empty()
        {
            Some(n.as_str())
        } else {
            None
        };
        let mut tracks = vec![];
        for morph in &a.model.morphs {
            let name = &morph.name;
            if active.is_some_and(|v| v != name)
                || !a
                    .motion
                    .faces
                    .get(name)
                    .is_some_and(|lane| !lane.is_empty())
            {
                continue;
            }
            let t = Target::Face(actor, name.clone());
            if !selected.is_empty() && !selected.contains_key(&t) {
                continue;
            }
            ensure!(
                !d.draft.faces.contains_key(&(actor, name.clone())),
                "「{name}」の未登録の変更を登録または破棄してください"
            );
            tracks.push(t);
        }
        ensure!(
            !tracks.is_empty(),
            "補正対象に登録された表情キーがありません"
        );
        Ok(Self {
            actor,
            tracks,
            selected,
            feet: false,
            weight_preview: Default::default(),
        })
    }
    fn center(d: &Document) -> Result<Self> {
        let a = d
            .scene
            .actors
            .get(d.actor)
            .context("補正するモデルを選択してください")?;
        ensure!(a.accessory.is_empty(), "補正するモデルを選択してください");
        let bones = center_bias::targets(&a.model, true)
            .into_iter()
            .map(|n| Target::Bone(d.actor, n))
            .collect::<Vec<_>>();
        ensure!(
            !bones.is_empty(),
            "センターボーンが見つからないか、同名のボーンが複数あります"
        );
        ensure!(bones.iter().any(|t| matches!(t,Target::Bone(_, n) if a.motion.bones.get(n).is_some_and(|v| !v.is_empty()))), "先にセンターの位置を登録してください");
        ensure!(
            !bones.iter().any(
                |t| matches!(t, Target::Bone(i,n) if d.draft.changes.contains_key(&(*i, n.clone())))
            ),
            "補正するボーンの未登録の変更を登録または破棄してください"
        );
        let mut selected = if d.timeline.mode == Mode::Overview {
            bones
                .iter()
                .filter_map(|t| Some((t.clone(), d.timeline.group.get(t)?.clone())))
                .collect()
        } else if d.timeline.mode == Mode::Controls {
            Group::new()
        } else {
            d.current_keys()
        };
        selected.retain(|t, f| bones.contains(t) && !f.is_empty());
        Ok(Self {
            actor: d.actor,
            feet: bones.len() > 1,
            tracks: bones,
            selected,
            weight_preview: Default::default(),
        })
    }
    fn active(&self) -> &[Target] {
        if self.feet || matches!(self.tracks.first(), Some(Target::Face(..))) {
            &self.tracks
        } else {
            &self.tracks[..1]
        }
    }
    fn sample<'a>(&'a self, targets: &Group) -> Option<(&'a Target, u32)> {
        self.active()
            .iter()
            .filter_map(|t| Some((t, *targets.get(t)?.first()?)))
            .min_by_key(|(_, f)| *f)
    }
    fn preview(&self, d: &Document, targets: &Group) -> [f32; 8] {
        let mut values = [0.; 8];
        if let Some((Target::Bone(_, name), frame)) = self.sample(targets)
            && let Some(keys) = d.scene.actors[self.actor].motion.bones.get(name)
            && let Ok(k) = keys.binary_search_by_key(&frame, |v| v.frame)
        {
            values[..3].copy_from_slice(&keys[k].pos.to_array());
        } else if let Some((Target::Face(_, name), frame)) = self.sample(targets)
            && let Some(keys) = d.scene.actors[self.actor].motion.faces.get(name)
            && let Ok(k) = keys.binary_search_by_key(&frame, |v| v.frame)
        {
            values[0] = keys[k].value;
        }
        values
    }
    fn keys(&self, d: &Document, scope: CameraScope) -> Group {
        self.active()
            .iter()
            .filter_map(|t| {
                let times: super::Selection = match scope {
                    CameraScope::Selected => self.selected.get(t)?.clone(),
                    CameraScope::Playback => t
                        .frames_in(&d.scene, d.start, d.last)
                        .1
                        .into_iter()
                        .collect(),
                    CameraScope::All => t
                        .frames_in(&d.scene, 0, super::LIMIT)
                        .1
                        .into_iter()
                        .collect(),
                };
                (!times.is_empty()).then(|| (t.clone(), times))
            })
            .collect()
    }
}

struct Timing {
    left: u32,
    right: u32,
    by_percent: bool,
    lock_first: bool,
    events: super::control::Pick,
    key_count: usize,
    error: Option<String>,
}

// Keep the original input ratio. Using the rounded end position for a
// percentage edit can shift interior keys by an extra frame.
#[derive(Clone, Copy)]
struct Retime {
    first: u32,
    numerator: f64,
    denominator: f64,
}

impl Retime {
    fn at(self, distance: u32) -> u32 {
        self.first + (f64::from(distance) * self.numerator / self.denominator).round() as u32
    }
}

#[derive(Default)]
enum LibraryState {
    #[default]
    Ready,
    Loading(Arc<()>),
    Writing(Arc<()>),
    Unavailable(String),
}

impl super::Timeline {
    pub(crate) fn camera_review(&self) -> Option<(u64, bool)> {
        let form = self.form.as_ref()?;
        Some((form.version, form.camera_export?))
    }
    pub(crate) fn reviewing_vmd(&self) -> bool {
        self.form.as_ref().is_some_and(|f| f.export.is_some())
    }
    pub(crate) fn selection_review(&self) -> Option<&Review> {
        self.form.as_ref()?.export.as_ref()
    }
    pub(crate) fn close_selection_review(&mut self) {
        if self.reviewing_vmd() {
            self.form = None;
        }
    }
}

impl Form {
    pub(super) fn open(d: &Document, kind: Dialog) -> Result<Self> {
        Self::open_at(d, kind, d.frame)
    }
    pub(super) fn open_at(d: &Document, kind: Dialog, source: u32) -> Result<Self> {
        let mut timing = None;
        let library = Library::new();
        let mut targets = Group::new();
        let mut correction = None;
        let mut camera_scope = CameraScope::Playback;
        let mut preview_values = [0.; 8];
        let mut preview_source = None;
        let mut curve_base = None;
        let fields = match kind {
            Dialog::ModelExport | Dialog::ExportSelection => vec![],
            Dialog::CameraDistance | Dialog::CameraFov => {
                ensure!(!d.scene.camera.is_empty(), "カメラキーがありません");
                let mut selected = if d.timeline.mode == Mode::Controls {
                    Default::default()
                } else {
                    d.current_keys().remove(&Target::Camera).unwrap_or_default()
                };
                if selected.is_empty()
                    && d.target == Target::Camera
                    && d.timeline.mode != Mode::Controls
                    && d.scene
                        .camera
                        .binary_search_by_key(&source, |k| k.frame)
                        .is_ok()
                {
                    selected.insert(source);
                }
                if !selected.is_empty() {
                    targets.insert(Target::Camera, selected);
                    camera_scope = CameraScope::Selected;
                }
                vec![(
                    if kind == Dialog::CameraFov {
                        "画角に加算（°）"
                    } else {
                        "距離に加算"
                    },
                    "0".to_owned(),
                )]
            }
            Dialog::PasteAt => {
                ensure!(
                    !d.timeline.copied.is_empty() || d.first_copied_event().is_some(),
                    "キーをコピーしてください"
                );
                vec![("貼り付け先 F", d.frame.to_string())]
            }
            Dialog::Clean | Dialog::CleanModel => {
                ensure!(
                    !d.has_drafts(),
                    "未登録のポーズを登録するか破棄してください"
                );
                let full = kind == Dialog::CleanModel;
                let collect = |target: Target| {
                    let keys = target.read(&d.scene);
                    let values = keys.redundant(d.bone_flags(&target), full);
                    (target, values)
                };
                if full {
                    let actor = d
                        .scene
                        .actors
                        .get(d.actor)
                        .filter(|a| a.accessory.is_empty())
                        .context("モデルを選択してください")?;
                    for b in &actor.model.bones {
                        if let Some(keys) = actor.motion.bones.get(&b.name).filter(|v| v.len() > 1)
                        {
                            let target = Target::Bone(d.actor, b.name.clone());
                            let redundant = crate::track::Keys::redundant_bones(
                                keys,
                                d.bone_flags(&target),
                                true,
                            );
                            if !redundant.is_empty() {
                                targets.insert(target, redundant);
                            }
                        }
                    }
                } else {
                    for (target, set) in d.current_keys() {
                        let (target, mut redundant) = collect(target);
                        redundant.retain(|f| set.contains(f));
                        if !redundant.is_empty() {
                            targets.insert(target, redundant);
                        }
                    }
                }
                ensure!(
                    !targets.is_empty(),
                    "同じ値・補間・物理設定の不要キーはありません"
                );
                Vec::new()
            }
            Dialog::Center | Dialog::Face => {
                let group = if kind == Dialog::Center {
                    CorrectionScope::center(d)?
                } else {
                    CorrectionScope::faces(d)?
                };
                if !group.selected.is_empty() {
                    camera_scope = CameraScope::Selected;
                }
                targets = group.keys(d, camera_scope);
                preview_values = group.preview(d, &targets);
                correction = Some(group);
                let labels: &[&'static str] = if kind == Dialog::Center {
                    &["位置 X", "位置 Y", "位置 Z"]
                } else {
                    &["強さ"]
                };
                labels
                    .iter()
                    .copied()
                    .flat_map(|label| [(label, "1".into()), (label, "0".into())])
                    .collect()
            }
            Dialog::Bones | Dialog::Camera => {
                // Only a single-track editor may fall back to the playhead.
                // An empty overview or a control-only selection must never
                // edit a bone left active by a previous view.
                match d.timeline.mode {
                    Mode::Graph | Mode::Axes => {
                        targets = d.current_keys();
                        if targets.is_empty() && d.target.has_key(&d.scene, source) {
                            targets.insert(d.target.clone(), super::Selection::from([source]));
                        }
                    }
                    Mode::Overview => targets = d.current_keys(),
                    _ => {}
                }
                targets.retain(|t, _| match kind {
                    Dialog::Bones => matches!(t, Target::Bone(..)),
                    Dialog::Camera => matches!(t, Target::Camera),
                    _ => false,
                });
                // The preview describes the first key in time, even if its
                // track comes last in the sheet or the model hierarchy.
                let (first, _, target) = targets.iter()
                    .filter_map(|(target, frames)| {
                        let name = match target { Target::Bone(_, name) => name.as_str(), _ => "" };
                        Some((*frames.first()?, name, target))
                    })
                    .min()
                    .context(match (kind == Dialog::Camera, d.english_ui) {
                        (true, true) => "Select camera keys to adjust.",
                        (true, false) => "補正するカメラキーを選択してください",
                        (false, true) => "Select bone keys to adjust.",
                        (false, false) => "補正するボーンキーを選択してください",
                    })?;
                preview_values = target.values_at(&d.scene, first);
                preview_source = Some((target.clone(), first));
                target
                    .labels()
                    .iter()
                    .flat_map(|&label| [(label, "1".into()), (label, "0".into())])
                    .collect()
            }
            Dialog::Shadow => {
                let key = d.shadow_for_edit(source);
                vec![
                    ("モード 0 / 1 / 2", key.mode.to_string()),
                    ("距離", key.distance.to_string()),
                ]
            }
            Dialog::Gravity => {
                let g = d.physics.sample(source as f32);
                vec![
                    ("加速度", g.acceleration.to_string()),
                    ("方向 X", g.direction.x.to_string()),
                    ("方向 Y", g.direction.y.to_string()),
                    ("方向 Z", g.direction.z.to_string()),
                    (
                        "ノイズ量",
                        if g.noise {
                            g.noise_strength.to_string()
                        } else {
                            "0".into()
                        },
                    ),
                ]
            }
            Dialog::Curve | Dialog::Library => {
                d.check_curve_axis()?;
                ensure!(
                    d.target.curve_lane(d.axis).is_some(),
                    "ボーン・カメラの軸か、小物の移動・回転を選択してください"
                );
                curve_base = d.target.curve_segment(&d.scene, source, &d.sel)
                    .and_then(|(_, end)| d.curve_readout(end, end, 0));
                let ranges = curve_base.map_or_else(|| crate::scene::LINE.map(|v| [v, v]), |base| base.fields);
                let mut fields: Vec<_> = ["X1", "Y1", "X2", "Y2"]
                    .into_iter()
                    .zip(ranges.map(|[lo, hi]| if lo == hi { lo.to_string() } else { String::new() }))
                    .collect();
                if kind == Dialog::Library {
                    fields.push(("名前", format!("カーブ {}", library.len() + 1)));
                }
                fields
            }
            Dialog::Marker => vec![
                ("フレーム", source.to_string()),
                (
                    "名前",
                    d.markers
                        .get(&source)
                        .cloned()
                        .unwrap_or(format!("F_{source:04}")),
                ),
            ],
            Dialog::Range => vec![
                ("開始 F", d.start.to_string()),
                ("終了 F", d.last.to_string()),
                ("名前で絞り込み", String::new()),
            ],
            Dialog::Move => vec![(
                "先頭キーの移動先 F",
                d.sheet_limits()
                    .context("キーを選択してください")?
                    .0
                    .to_string(),
            )],
            Dialog::Insert | Dialog::Delete => {
                vec![("開始 F", source.to_string()), ("列数", "1".into())]
            }
            Dialog::Scale => {
                let (left, right) = d.sheet_limits().context("キーを選択してください")?;
                ensure!(left < right, if d.english_ui { "Select keys at two or more times." }
                    else { "異なる時刻のキーを2つ以上選択してください" });
                targets = d.current_keys();
                timing = Some(Timing {
                    left,
                    right,
                    by_percent: false,
                    lock_first: d.mmd_keys && left == 0,
                    events: d.timeline.controls.pick.clone(),
                    key_count: d.time_field_count(),
                    error: None,
                });
                vec![
                    ("新しい開始 F", left.to_string()),
                    ("新しい終了 F", right.to_string()),
                    ("長さ（%）", "100".to_owned()),
                ]
            }
            Dialog::Value => {
                ensure!(!d.sel.is_empty(), "軸のキーを選択してください");
                vec![("倍率", "1".into()), ("加算", "0".into())]
            }
        };
        let (scope, range) = if kind == Dialog::Range {
            let (scope, tracks) = range_picker::Tracks::initial(d);
            (scope, Some(tracks))
        } else {
            (Scope::Visible, None)
        };
        Ok(Self {
            targets,
            model_export: None,
            export: None,
            camera_export: None,
            correction,
            camera_scope,
            timing,
            column_target: None,
            scope,
            range,
            preview_values,
            preview_source,
            correction_error: None,
            corrected_keys: 0,
            version: d.version,
            kind,
            fields,
            current: match kind {
                Dialog::Scale => 2,
                Dialog::Center | Dialog::Marker => 1,
                _ => 0,
            },
            fresh: true,
            source,
            curve_source: curve_base.map(|base| CurveSource::capture(d, base)),
            library,
            library_io: LibraryState::Ready,
            saved: None,
            overwrite_at: None,
        })
    }
    pub(super) fn activate(&mut self, i: usize) {
        if self.locked(i) {
            return;
        }
        self.current = i;
        self.fresh = true
    }
    fn locked(&self, i: usize) -> bool {
        i == 0 && self.timing.as_ref().is_some_and(|s| s.lock_first)
    }
    fn timing_plan(&self, t: &Timing, en: bool) -> Result<Retime> {
        let first = self.frame(0).ok().filter(|&f| f < super::LIMIT).context(if en {
            "Start must be a whole frame between 0 and 999,999."
        } else {
            "開始は 0 ～ 999,999 F の整数で指定してください"
        })?;
        ensure!(
            !t.lock_first || first == 0,
            if en { "Frame 0 is locked in MMD mode." } else { "MMD 操作では開始は 0 F 固定です" }
        );
        let end_error = || if en {
            format!("End must be a whole frame between {} and 1,000,000.", first + 1)
        } else {
            format!("終了は {} ～ 1,000,000 F の整数で指定してください", first + 1)
        };
        let (numerator, denominator) = if t.by_percent {
            let amount = self.fields[2].1.parse::<f64>().unwrap_or(f64::NAN);
            ensure!(
                (0.01..=10000.).contains(&amount),
                if en { "Enter a length between 0.01 and 10,000%." }
                else { "長さは 0.01 ～ 10,000 % で指定してください" }
            );
            (amount, 100.)
        } else {
            let end = self.frame(1).ok().filter(|&f| f > first).with_context(end_error)?;
            (f64::from(end - first), f64::from(t.right - t.left))
        };
        let map = Retime {
            first,
            numerator,
            denominator,
        };
        let end = map.at(t.right - t.left);
        ensure!(end > first && end <= super::LIMIT, end_error());
        Ok(map)
    }
    fn frame(&self, i: usize) -> Result<u32> {
        let n = self.fields[i]
            .1
            .parse::<u32>()
            .context("整数を指定してください")?;
        ensure!(n <= 1_000_000, "時刻の上限は 1000000 F です");
        Ok(n)
    }
    fn curve_changes(&self, base: CurveReadout) -> Result<CurveChanges, usize> {
        let mut changes = CurveChanges([None; 4]);
        for (i, slot) in changes.0.iter_mut().enumerate() {
            let text = &self.fields[i].1;
            if text.is_empty() { continue; }
            let n = curve_coordinate(text).ok_or(i)?;
            if base.fields[i] != [n, n] { *slot = Some(n); }
        }
        Ok(changes)
    }
    fn invalid_coordinate(&self, i: usize, en: bool) -> String {
        coordinate_error(self.fields[i].0, en)
    }
    pub(super) fn perform(&mut self, d: &mut Document, action: &Action) -> Result<bool> {
        if let Some(local) = &mut self.camera_export {
            if let Action::VmdChoice(Choice::LocalCamera(value)) = action {
                *local = *value;
            }
            return Ok(false);
        }
        if let Some(review) = &mut self.model_export {
            if let Action::ModelVmd(choice) = action { review.choose(*choice); }
            return Ok(false);
        }
        if let Some(review) = &mut self.export {
            if let Action::VmdChoice(choice) = action {
                review.choose(*choice);
            }
            return Ok(false);
        }
        if matches!(action, Action::DeleteFormMarker) {
            ensure!(
                self.kind == Dialog::Marker && self.version == d.version
                    && d.markers.contains_key(&self.source),
                "マーカーが変更されています。ダイアログを開き直してください"
            );
            // The draft may already name a different or occupied frame.
            d.set_marker(self.source, self.source, None)?;
            return Ok(true);
        }
        if matches!(self.kind, Dialog::Insert | Dialog::Delete) {
            match *action {
                Action::ColumnTarget(kind) => {
                    self.column_target = kind;
                    return Ok(false);
                }
                Action::ApplyColumns(insert) => {
                    self.kind = if insert { Dialog::Insert } else { Dialog::Delete };
                    return self.perform(d, &Action::ApplyForm);
                }
                _ => {}
            }
        }
        if self.kind == Dialog::Range {
            match *action {
                Action::RangeScope(scope) => {
                    self.scope = scope;
                    self.range = Some(range_picker::Tracks::new(d, scope));
                    self.fields[2].1.clear();
                    return Ok(false);
                }
                Action::RangePage(first) => {
                    if let Some(tracks) = &mut self.range {
                        tracks.first = first;
                    }
                    return Ok(false);
                }
                Action::RangeRow(index) => {
                    if let Some(tracks) = &mut self.range {
                        tracks.toggle(index);
                    }
                    return Ok(false);
                }
                Action::RangeAll(selected) => {
                    if let Some(tracks) = &mut self.range {
                        tracks.select_all(selected);
                    }
                    return Ok(false);
                }
                Action::RangePreset(a, b) => {
                    self.fields[0].1 = a.to_string();
                    self.fields[1].1 = b.to_string();
                    self.activate(0);
                    return Ok(false);
                }
                _ => {}
            }
        }
        match action {
            Action::CameraScope(_) | Action::CenterFeet if self.correction.is_some() => {
                let group = self.correction.as_mut().unwrap();
                ensure!(
                    group.actor == d.actor && self.version == d.version,
                    "対象が変わりました。補正を開き直してください"
                );
                if let Action::CameraScope(scope) = action {
                    self.camera_scope = *scope;
                } else if self.kind == Dialog::Center {
                    group.feet = !group.feet;
                }
                self.targets = group.keys(d, self.camera_scope);
                group.weight_preview.set(None);
                self.preview_values = group.preview(d, &self.targets);
                self.fresh = true;
                return Ok(false);
            }
            Action::CameraScope(scope) if self.is_camera_bias() => {
                self.camera_scope = *scope;
                self.fresh = true;
                return Ok(false);
            }
            Action::ConfirmPaste if self.kind == Dialog::PasteAt => {
                let at = self.frame(0)?;
                self.overwrite_at = (self.overwrite_at != Some(at)).then_some(at);
                return Ok(false);
            }
            Action::ResetTransform => {
                self.correction_error = None;
                for (i, (_, value)) in self.fields.iter_mut().enumerate() {
                    *value = if i % 2 == 0 { "1".into() } else { "0".into() }
                }
                self.fresh = true;
                return Ok(false);
            }
            Action::UniformPosition => {
                self.correction_error = None;
                if self.fields.len() >= 6 {
                    self.fields[2].1 = self.fields[0].1.clone();
                    self.fields[4].1 = self.fields[0].1.clone();
                }
                self.fresh = true;
                return Ok(false);
            }
            Action::UseSaved(i) => {
                if let Some((name, c)) = self.library.iter().nth(*i) {
                    for j in 0..4 {
                        self.fields[j].1 = c[j].to_string()
                    }
                    self.fields[4].1 = name.clone();
                    self.saved = Some(*i);
                    self.fresh = true;
                }
                return Ok(false);
            }
            Action::SaveNamed | Action::RemoveSaved(_) => {
                anyhow::bail!("カーブの登録または削除はライブラリから実行してください");
            }
            _ => {}
        }
        ensure!(
            self.version == d.version,
            "キーが変更されています。ダイアログを開き直してください"
        );
        match self.kind {
            Dialog::ModelExport | Dialog::ExportSelection => unreachable!("handled before numeric edits"),
            Dialog::CameraDistance | Dialog::CameraFov => self.apply_camera_bias(d)?,
            Dialog::PasteAt => {
                let at = self.frame(0)?;
                let (_, _, overlap) = d.paste_summary(at)?;
                ensure!(
                    overlap == 0 || self.overwrite_at == Some(at),
                    "既存の {overlap} キーの置換を確認してください"
                );
                d.paste_named(at, overlap > 0)?;
                d.seek(at);
                if (at as f32) < d.graph.left || at as f32 > d.graph.left + d.graph.span {
                    d.graph.left = at as f32 - d.graph.span * 0.45;
                }
                d.reveal_pasted_keys();
            }
            Dialog::Clean | Dialog::CleanModel => {
                let mut changes = Vec::new();
                let mut preserve = d.current_keys();
                let mut flags = Vec::new();
                for (target, frames) in &self.targets {
                    let mut keys = target.read(&d.scene);
                    keys.remove(frames);
                    if let Some(selection) = preserve.get_mut(target) {
                        selection.retain(|f| !frames.contains(f));
                    }
                    let prev = d.bone_flags(target);
                    if !prev.is_empty() {
                        flags.push((
                            target.clone(),
                            prev.iter()
                                .copied()
                                .filter(|f| !frames.contains(f))
                                .collect(),
                        ));
                    }
                    changes.push((target.clone(), keys));
                }
                d.apply_batch(changes, preserve)?;
                for (target, next) in flags {
                    d.record_flags(&target, next);
                }
            }
            Dialog::Bones | Dialog::Camera | Dialog::Center | Dialog::Face => {
                self.corrected_keys = 0;
                let mut pairs = Vec::new();
                for pair in self.fields.chunks_exact(2) {
                    let scale = pair[0].1.parse::<f32>()?;
                    let add = pair[1].1.parse::<f32>()?;
                    ensure!(
                        scale.is_finite() && add.is_finite(),
                        "倍率と加算値を確認してください"
                    );
                    pairs.push((scale, add));
                }
                if self.correction.is_some() {
                    ensure!(
                        self.correction.as_ref().is_some_and(|g| g.actor == d.actor),
                        "対象が変わりました。補正を開き直してください"
                    );
                    ensure!(
                        !self.targets.is_empty(),
                        "この範囲に補正できるキーがありません"
                    );
                }
                if self.kind == Dialog::Center {
                    pairs.resize(6, (1., 0.));
                } else if self.kind == Dialog::Face {
                    ensure!(
                        pairs[0].0.abs() <= 1000. && pairs[0].1.abs() <= 1000.,
                        "倍率と加算は −1000 ～ 1000 で指定してください"
                    );
                }
                if pairs.iter().all(|p| *p == (1., 0.)) {
                    return Ok(true);
                }
                let mut output = vec![];
                let mut total_changed = 0;
                for (target, frames) in &self.targets {
                    let mut keys = target.read(&d.scene);
                    let changed = if let crate::track::Keys::Face(keys) = &mut keys {
                        let mut changed = 0;
                        for k in keys.iter_mut().filter(|k| frames.contains(&k.frame)) {
                            let next = corrected_weight(k.value, pairs[0]);
                            changed += usize::from(next != k.value);
                            k.value = next;
                        }
                        changed
                    } else {
                        let Some(count) = keys.correct(frames, &pairs, self.kind == Dialog::Center) else {
                            let name = d.display_target(target);
                            let message = if d.english_ui {
                                format!("Out of range on {name}. No keys were changed.")
                            } else {
                                format!("「{name}」の補正値が範囲外です。すべてのキーを元の値に保ちました")
                            };
                            self.correction_error = Some(message.clone());
                            anyhow::bail!("{message}");
                        };
                        count
                    };
                    if changed > 0 {
                        total_changed += changed;
                        output.push((target.clone(), keys));
                    }
                }
                if output.is_empty() {
                    return Ok(true);
                }
                if self.preview_source.is_some()
                    || (self.kind == Dialog::Face && self.camera_scope == CameraScope::Selected)
                {
                    d.apply_transform_batch(output, Some(self.targets.clone()))?;
                } else {
                    d.apply_batch(output, self.targets.clone())?;
                }
                self.corrected_keys = total_changed;
                d.fit_graph_axes();
            }
            Dialog::Shadow => {
                let mode = self.frame(0)?;
                let distance = self.fields[1].1.parse::<f32>()?;
                ensure!(
                    mode <= 2 && distance.is_finite() && (0.0..=1.).contains(&distance),
                    "モードは 0 〜 2、距離は 0 〜 1 にしてください"
                );
                d.set_shadow(crate::motion::ShadowKey {
                    frame: d.frame,
                    mode: mode as u8,
                    distance,
                });
            }
            Dialog::Gravity => {
                let fields = self
                    .fields
                    .iter()
                    .map(|(_, s)| s.parse::<f32>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let direction = glam::Vec3::from_slice(&fields[1..4]);
                ensure!(
                    direction.is_finite()
                        && direction.length_squared() > 1e-12
                        && (0.0..=1000.).contains(&fields[0])
                        && (0.0..=1000.).contains(&fields[4]),
                    "重力の数値を確認してください"
                );
                d.set_gravity(crate::physics::GravityKey {
                    frame: d.frame,
                    acceleration: fields[0],
                    direction,
                    noise: fields[4] > 0.,
                    noise_strength: fields[4],
                });
            }
            Dialog::Marker => {
                let at = self.frame(0)?;
                d.set_marker(self.source, at, Some(self.fields[1].1.clone()))?;
                if at != d.frame {
                    d.scrub(at);
                }
                d.timeline.selected_marker = Some(at);
            }
            Dialog::Range => {
                let (left, right) = self.range_interval(d)?;
                let rows = self.range.as_ref().context("対象トラックがありません")?;
                let (group, events, first) = rows.picked(d, left, right);
                // Applying the selection can focus a different model or the camera.
                let owner = d.range_owner();
                self.scope.apply_picked(d, group, events, first, left, right)?;
                d.timeline.range_scopes.insert(owner, self.scope);
            }
            Dialog::Curve | Dialog::Library => {
                d.check_curve_axis()?;
                ensure!(d.target.curve_segment(&d.scene, self.source, &d.sel).is_some(),
                    "補間には2つ以上のキーが必要です");
                let origin = self.curve_source.as_ref().context("補間する区間を選択してください")?;
                ensure!(origin.matches(d), if d.english_ui { "Selection changed. Reopen the dialog." }
                    else { "選択が変わりました。ダイアログを開き直してください" });
                let changes = self.curve_changes(origin.base)
                    .map_err(|i| anyhow::anyhow!(self.invalid_coordinate(i, d.english_ui)))?;
                ensure!(!changes.empty(), if d.english_ui { "No coordinates changed" } else { "変更する座標を入力してください" });
                let mask = crate::ui::ease_library::lane_mask(d);
                d.transform_curves_at(self.source, mask, |_, shape| changes.apply(shape));
            }
            Dialog::Move => {
                let start = d.sheet_limits().context("キーを選択してください")?.0;
                let shift = self.frame(0)? as i32 - start as i32;
                if shift != 0 {
                    d.nudge_selection(shift)?;
                }
            }
            Dialog::Insert | Dialog::Delete => {
                d.edit_columns_for(
                    self.frame(0)?, self.frame(1)?, self.kind == Dialog::Insert, self.column_target,
                )?;
            }
            Dialog::Scale => {
                let t = self
                    .timing
                    .as_ref()
                    .context("選択したキーを確認してください")?;
                ensure!(
                    d.current_keys() == self.targets
                        && d.timeline.controls.pick == t.events
                        && d.sheet_limits() == Some((t.left, t.right)),
                    "選択が変わりました。時間の伸縮を開き直してください"
                );
                let plan = self.timing_plan(t, d.english_ui)?;
                if plan.first == t.left && plan.numerator == plan.denominator {
                    return Ok(false);
                }
                if let Err(error) = d.remap_group(|f| f.checked_sub(t.left).map(|n| plan.at(n))) {
                    if let Some(t) = self.timing.as_mut() {
                        t.error = Some(error.to_string());
                    }
                    return Err(error);
                }
                d.reveal_retimed_start(plan.first);
            }
            Dialog::Value => {
                let scale = self.fields[0].1.parse::<f32>()?;
                let delta = self.fields[1].1.parse::<f32>()?;
                ensure!(
                    scale.is_finite() && delta.is_finite(),
                    "数値を入力してください"
                );
                let mut keys = d.keys();
                keys.transform_values(&d.sel, d.axis, |v| v * scale + delta)
                    .context("値の範囲を超えました")?;
                d.apply_batch(
                    vec![(d.target.clone(), keys)],
                    Group::from([(d.target.clone(), d.sel.clone())]),
                )?;
                d.fit_graph_axes();
            }
        }
        Ok(true)
    }
}

impl Form {
    fn correction_pair(&self, axis: usize) -> Option<(f32, f32)> {
        let scale = self.fields[axis * 2].1.parse::<f32>().ok()?;
        let offset = self.fields[axis * 2 + 1].1.parse::<f32>().ok()?;
        if self.kind == Dialog::Face && !(scale.abs() <= 1000. && offset.abs() <= 1000.) {
            return None;
        }
        Some((scale, offset))
    }
    fn preview_axis(&self, axis: usize) -> Option<f32> {
        let pair = self.correction_pair(axis)?;
        let old = self.preview_values[axis];
        if self.kind == Dialog::Face {
            return Some(corrected_weight(old, pair));
        }
        crate::track::Keys::corrected_value(axis, old, pair, self.kind == Dialog::Center)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    ModelAndScene,
    Visible,
    SelectedBones,
    Bones,
    SelectedFaces,
    Faces,
    Scene,
    Tracks,
    Controls,
}

impl Scope {
    fn rows(self, d: &Document) -> Vec<Target> {
        use self::Scope::*;
        if self == Visible {
            return if d.timeline.mode == Mode::Overview {
                d.row_targets()
            } else if d.timeline.mode == Mode::Controls {
                Vec::new()
            } else {
                vec![d.target.clone()]
            };
        }
        let mut rows = Vec::new();
        if matches!(self, Scene | Tracks | ModelAndScene) {
            rows.extend([Target::Camera, Target::Light]);
            if !d.scene.wind.is_empty() { rows.push(Target::Wind); }
        }
        if matches!(self, Scene | Tracks) {
            rows.extend(
                d.scene
                    .actors
                    .iter()
                    .enumerate()
                    .filter_map(|(i, a)| (!a.accessory.is_empty()).then_some(Target::Accessory(i))),
            );
        }
        // WPF's "All" means the current actor plus camera, lighting and
        // event lanes. Other accessories belong to the wider Tracks scope.
        if self == ModelAndScene
            && d.scene.actors.get(d.actor).is_some_and(|a| !a.accessory.is_empty())
        {
            rows.push(Target::Accessory(d.actor));
        }
        if let Some(actor) = d
            .scene
            .actors
            .get(d.actor)
            .filter(|a| a.accessory.is_empty())
        {
            // Existing key selections can span unrelated rows. Only the
            // explicit row selection and the active bone belong to this scope.
            let chosen = |t: &Target| d.timeline.selected_rows.contains(t) || &d.target == t;
            if matches!(self, Bones | SelectedBones | Tracks | ModelAndScene) {
                rows.extend(
                    actor
                        .model
                        .bones
                        .iter()
                        .map(|b| Target::Bone(d.actor, b.name.clone()))
                        .filter(|t| self != SelectedBones || chosen(t)),
                );
            }
            if self == SelectedFaces {
                // Use the same default and explicit choices as the four
                // expression controls (eyes, mouth, brow and other).
                let choices = [2, 3, 1, 4].map(|panel| d.choice(panel));
                for (index, m) in actor.model.morphs.iter().enumerate() {
                    if choices.contains(&Some(index))
                        || matches!(&d.target, Target::Face(i, name) if *i == d.actor && *name == m.name)
                    {
                        rows.push(Target::Face(d.actor, m.name.clone()));
                    }
                }
            } else if matches!(self, Faces | Tracks | ModelAndScene) {
                rows.extend(
                    actor
                        .model
                        .morphs
                        .iter()
                        .map(|m| Target::Face(d.actor, m.name.clone())),
                );
            }
        }
        rows
    }
    #[cfg(test)]
    fn group(self, d: &Document, lo: u32, hi: u32) -> Group {
        self.rows(d)
            .into_iter()
            .filter_map(|t| {
                let keys = t.frames_in(&d.scene, lo, hi).1;
                (!keys.is_empty()).then(|| (t, keys.into_iter().collect()))
            })
            .collect()
    }
    #[cfg(test)]
    fn events(self, d: &Document, lo: u32, hi: u32) -> super::control::Pick {
        self.lanes(d)
            .into_iter()
            .filter_map(|lane| {
                let times: crate::edit::Selection = lane
                    .times(d)
                    .into_iter()
                    .filter(|f| (lo..=hi).contains(f))
                    .collect();
                (!times.is_empty()).then_some((lane, times))
            })
            .collect()
    }
    #[cfg(test)]
    fn apply(self, d: &mut Document, lo: u32, hi: u32) -> Result<()> {
        let group = self.group(d, lo, hi);
        let events = self.events(d, lo, hi);
        let first = self.rows(d).into_iter().find(|t| group.contains_key(t));
        self.apply_picked(d, group, events, first, lo, hi)
    }
    fn lanes(self, d: &Document) -> Vec<super::control::Lane> {
        use super::control::Lane;
        match self {
            Self::Scene => vec![Lane::Shadow, Lane::Gravity],
            Self::Visible if d.timeline.mode == Mode::Controls => d.lanes(),
            Self::Visible => d.sheet_lanes(),
            Self::Tracks | Self::ModelAndScene | Self::Controls => d.lanes(),
            _ => vec![],
        }
    }
    fn apply_picked(
        self,
        d: &mut Document,
        group: Group,
        events: super::control::Pick,
        first: Option<Target>,
        lo: u32,
        hi: u32,
    ) -> Result<()> {
        ensure!(
            lo <= hi && hi <= d.scene.end,
            "開始・終了フレームを確認してください"
        );
        let controls = self == Scope::Controls && d.timeline.mode != Mode::Overview
            || self == Scope::Visible && d.timeline.mode == Mode::Controls;
        if controls {
            ensure!(!events.is_empty(), "指定範囲に該当する制御キーがありません");
        }
        let left = group
            .values()
            .chain(events.values())
            .filter_map(|v| v.first().copied())
            .min()
            .context("指定範囲に該当するキーがありません")?;
        let right = group
            .values()
            .chain(events.values())
            .filter_map(|v| v.last().copied())
            .max()
            .unwrap_or(left);
        if controls {
            d.set_group(Group::new());
            d.timeline.mode = Mode::Controls;
            if !events.contains_key(&d.timeline.controls.active)
                && let Some(&lane) = events.keys().next()
            {
                d.timeline.controls.active = lane;
            }
            d.timeline.controls.focus = None;
            d.timeline.controls.pick = events;
            d.timeline.last_target = Some(d.target.clone());
            d.timeline.last_actor = Some(d.actor);
            super::frame_window(&mut d.graph, left, right);
            return Ok(());
        }
        let focused = d.timeline.controls.focus.filter(|lane| events.contains_key(lane));
        // A switch lane belongs to the current model. Activating an accessory
        // would drop that lane from the sheet, so focus the switch in this case.
        let switch = super::control::Lane::Switch(d.actor);
        let focus = focused.or_else(|| {
            if group.is_empty() {
                events.keys().next().copied()
            } else if events.contains_key(&switch)
                && group.keys().all(|t| matches!(t, Target::Accessory(_)))
            {
                Some(switch)
            } else {
                None
            }
        });
        if let Some(lane) = focus {
            d.set_group(group);
            d.sheet_focus(lane);
        } else {
            d.timeline.controls.focus = None;
            // Group is keyed by name. The first matching row in the dialog
            // should become active when the old target is outside the range.
            if !group.contains_key(&d.target) && let Some(target) = first {
                d.pick_sheet(target);
            }
            d.assign(group);
        }
        if self != Scope::Visible {
            d.timeline.mode = Mode::Overview;
            d.timeline.filter = match self {
                Scope::Controls => super::Filter::Events,
                Scope::Scene => super::Filter::Scene,
                _ if events.is_empty() && d.timeline.group.keys().all(|t| matches!(t, Target::Face(..)))
                    => super::Filter::Face,
                _ if events.is_empty() && d.timeline.group.keys().all(|t| matches!(t, Target::Bone(..)))
                    => super::Filter::Selected,
                Scope::ModelAndScene => super::Filter::Keys,
                Scope::Tracks => super::Filter::All,
                _ => super::Filter::Selected,
            };
            if d.timeline.filter == super::Filter::Selected {
                d.timeline.selected_rows = d.timeline.group.keys().cloned().collect();
            } else {
                d.timeline.selected_rows.clear();
            }
        }
        d.timeline.controls.pick = events;
        d.timeline.last_target = Some(d.target.clone());
        d.timeline.last_actor = Some(d.actor);
        if d.timeline.mode == Mode::Overview {
            d.cache_rows();
            let cache = d.timeline.rows.as_ref().expect("overview has a row cache");
            let index = (0..cache.count(d))
                .find(|&i| {
                    let (target, lane) = super::split_row(&cache.targets, &cache.events, i);
                    if let Some(active) = focus {
                        lane == Some(active)
                    } else {
                        target == Some(&d.target)
                    }
                })
                .unwrap_or_default();
            d.timeline.scroll = index.saturating_sub(2);
        }
        super::frame_window(&mut d.graph, left, right);
        d.fit_graph_axes();
        Ok(())
    }
}

struct BiasPreview {
    amount: f32,
    count: usize,
    first: (u32, f32),
    last: (u32, f32),
}

impl Form {
    fn is_camera_bias(&self) -> bool {
        matches!(self.kind, Dialog::CameraDistance | Dialog::CameraFov)
    }
    fn camera_in_scope(&self, frame: u32, start: u32, last: u32) -> bool {
        match self.camera_scope {
            CameraScope::Selected => self
                .targets
                .get(&Target::Camera)
                .is_some_and(|set| set.contains(&frame)),
            CameraScope::Playback => (start..=last).contains(&frame),
            CameraScope::All => true,
        }
    }
    fn camera_bias_preview(&self, d: &Document) -> Result<BiasPreview> {
        let fov = self.kind == Dialog::CameraFov;
        let bound = if fov { 178. } else { 200_000. };
        let amount = self.fields[0]
            .1
            .parse::<f32>()
            .context("加算する数値を入力してください")?;
        ensure!(
            amount.is_finite() && amount.abs() <= bound,
            "−{bound} ～ {bound} の範囲で入力してください"
        );
        let mut first = None;
        let mut last = (0, 0.);
        let mut count = 0;
        for k in &d.scene.camera {
            if !self.camera_in_scope(k.frame, d.start, d.last) {
                continue;
            }
            let value = if fov { k.fov } else { k.distance };
            let result = value + amount;
            let range = if fov {
                1.0..=179.0
            } else {
                -100_000.0..=100_000.0
            };
            ensure!(
                range.contains(&result),
                "{} F の{}が範囲外です（{result:.3}）",
                k.frame,
                if fov { "視野角" } else { "距離" }
            );
            last = (k.frame, value);
            first.get_or_insert(last);
            count += 1;
        }
        Ok(BiasPreview {
            amount,
            count,
            first: first.context("対象のカメラキーがありません。範囲を変更してください")?,
            last,
        })
    }
    fn apply_camera_bias(&self, d: &mut Document) -> Result<()> {
        let amount = self.camera_bias_preview(d)?.amount;
        ensure!(amount != 0., "0 以外の補正量を入力してください");
        let mut before = d.snapshot();
        if d.target != Target::Camera {
            before
                .channels
                .push((Target::Camera, Target::Camera.read(&d.scene)));
        }
        for key in &mut d.scene.camera {
            if !self.camera_in_scope(key.frame, d.start, d.last) {
                continue;
            }
            if self.kind == Dialog::CameraFov {
                key.fov += amount;
            } else {
                key.distance += amount;
            }
        }
        d.commit(before);
        if d.target == Target::Camera {
            d.fit_graph_axes();
        }
        Ok(())
    }
}

fn marker_interval(d: &Document) -> (u32, u32) {
    let first = d
        .markers
        .range(..=d.frame)
        .next_back()
        .map_or(0, |(&f, _)| f);
    let last = d
        .markers
        .range(d.frame.saturating_add(1)..)
        .next()
        .map_or(d.scene.end, |(&f, _)| f);
    (first, last)
}
use crate::sheet::Timeline;
impl Timeline {
    pub(crate) fn model_review(&self) -> Option<&model_export::Review> {
        self.form.as_ref()?.model_export.as_ref()
    }
    pub(crate) fn take_model_review(&mut self) -> Option<model_export::Review> {
        self.model_review()?;
        self.form.take()?.model_export
    }
}

impl crate::edit::Document {
    // The native file picker is the second step. Going back must not reset
    // the track choices, search query or page in the first step.
    pub(crate) fn show_model_review(&mut self, review: model_export::Review) -> Result<()> {
        if self.timeline.form.is_some() {
            return Ok(());
        }
        let mut form = Form::open(self, Dialog::ModelExport)?;
        form.model_export = Some(review);
        self.timeline.form = Some(form);
        Ok(())
    }
}

#[cfg(test)]
mod range_tests {
    use super::{Document, Scope, Target, marker_interval};
    use crate::motion::{CameraKey, LightKey};

    #[test]
    fn marker_form_applies_time_and_deletes_original_without_moving_cursor() -> anyhow::Result<()> {
        use super::{Action, Dialog, Form};
        let mut scene = crate::scene::blank();
        scene.end = 90;
        let mut d = Document::new(scene, None);
        d.markers.insert(20, "A".into());
        d.markers.insert(40, "B".into());
        let mut form = Form::open_at(&d, Dialog::Marker, 20)?;
        assert_eq!(form.current, 1);
        form.fields[0].1 = "40".into();
        assert!(form.perform(&mut d, &Action::ApplyForm).is_err());
        assert_eq!((d.frame, d.undo.len()), (0, 0));
        form.fields[0].1 = "30".into();
        form.fields[1].1 = "C".into();
        assert!(form.perform(&mut d, &Action::ApplyForm)?);
        assert_eq!((d.frame, d.timeline.selected_marker), (30, Some(30)));
        assert_eq!(d.markers[&30], "C");
        assert!(!d.markers.contains_key(&20));

        d.seek(5);
        let mut form = Form::open_at(&d, Dialog::Marker, 30)?;
        form.fields[0].1 = "40".into();
        form.fields[1].1.clear();
        assert!(form.perform(&mut d, &Action::DeleteFormMarker)?);
        assert_eq!((d.frame, d.timeline.selected_marker), (5, None));
        assert_eq!(d.markers[&40], "B");
        assert!(!d.markers.contains_key(&30));
        d.history(false);
        assert_eq!(d.markers[&30], "C");
        Ok(())
    }

    #[test]
    fn column_dialog_changes_scope_without_editing_then_applies_once() -> anyhow::Result<()> {
        use super::{Action, Dialog, Form};
        let mut scene = crate::scene::blank();
        scene.end = 90;
        scene.camera = vec![CameraKey { frame: 21, ..Default::default() }];
        scene.lights = [20, 25, 40].map(|frame| LightKey { frame, ..Default::default() }).to_vec();
        let mut d = Document::new(scene, None);
        d.choose(Target::Camera);
        let before = (d.scene.camera.clone(), d.scene.lights.clone(), d.version);
        let mut form = Form::open_at(&d, Dialog::Insert, 20)?;
        form.fields[1].1 = "6".into();
        assert!(!form.perform(&mut d, &Action::ColumnTarget(Some(false)))?);
        let impact = d.column_impact(form.frame(0)?, form.frame(1)?, false, form.column_target)?;
        assert_eq!((impact.tracks, impact.removed), (1, 2));
        assert_eq!((d.scene.camera.clone(), d.scene.lights.clone(), d.version), before);
        assert!(form.perform(&mut d, &Action::ApplyColumns(false))?);
        assert_eq!(d.scene.camera, before.0);
        assert_eq!(d.scene.lights.len(), 1);
        assert_eq!(d.scene.lights[0].frame, 34);
        d.history(false);
        assert_eq!(d.scene.lights, before.1);
        Ok(())
    }

    #[test]
    fn model_and_scene_range_leaves_other_accessories_out_of_edits() -> anyhow::Result<()> {
        use super::{Action, Dialog, Form};
        use crate::motion::{AccessoryKey, Actor};
        use super::super::control::Lane;
        let mut scene = crate::test_scene::scene();
        let first = scene.actors.len();
        for _ in 0..2 {
            scene.actors.push(Actor {
                model: Default::default(),
                motion: Default::default(),
                accessory: vec![AccessoryKey::default()],
            });
        }
        scene.camera = vec![CameraKey { frame: 9, ..Default::default() }];
        scene.lights = vec![LightKey { frame: 11, ..Default::default() }];
        let mut d = Document::new(scene, None);
        d.choose(Target::Bone(0, "右腕".into()));
        d.seek(8);
        let before = (d.changed, d.frame);
        let scope = Scope::ModelAndScene;
        assert_eq!(scope.lanes(&d), vec![Lane::Shadow, Lane::Gravity, Lane::Switch(0)]);
        let mut form = Form::open(&d, Dialog::Range)?;
        assert!(!form.perform(&mut d, &Action::RangeScope(scope))?);
        assert!(form.perform(&mut d, &Action::ApplyForm)?);
        let group = &d.timeline.group;
        assert!(group.contains_key(&Target::Camera) && group.contains_key(&Target::Light));
        assert!(group.contains_key(&Target::Bone(0, "右腕".into())));
        assert!(!group.keys().any(|t| matches!(t, Target::Accessory(_))));
        assert!(d.timeline.filter == super::super::Filter::Keys);
        assert_eq!((d.changed, d.frame), before);
        assert!(Scope::Tracks.group(&d, 0, 15).contains_key(&Target::Accessory(first + 1)));
        d.choose(Target::Accessory(first));
        let prop = scope.group(&d, 0, 15);
        assert!(prop.contains_key(&Target::Accessory(first)));
        assert!(!prop.contains_key(&Target::Accessory(first + 1)));
        assert_eq!(scope.lanes(&d), vec![Lane::Shadow, Lane::Gravity]);
        Ok(())
    }

    #[test]
    fn picked_range_keeps_model_order_and_reuses_rows_until_selection_changes() -> anyhow::Result<()> {
        use crate::{model::Bone, motion::{Actor, BoneKey}, sheet::Filter};
        let mut scene = crate::scene::blank();
        scene.end = 60;
        let mut actor = Actor {
            model: Default::default(), motion: Default::default(), accessory: vec![],
        };
        for name in ["Z", "B", "A", "C"] {
            actor.model.bones.push(Bone { name: name.into(), ..Default::default() });
            actor.motion.bones.insert(name.into(), vec![BoneKey { frame: 9, ..Default::default() }]);
        }
        scene.actors.push(actor);
        let mut d = Document::new(scene, None);
        d.choose(Target::Camera);
        d.seek(29);
        let bone = |name: &str| Target::Bone(0, name.into());
        Scope::Bones.apply(&mut d, 0, 10)?;
        assert_eq!(d.target, bone("Z"));
        assert!(d.timeline.filter == Filter::Selected);
        assert_eq!(d.row_targets(), ["Z", "B", "A", "C"].map(bone));
        let cache = d.timeline.rows.as_ref().unwrap();
        let page = cache.page(&d, 0..3);
        d.cache_rows();
        assert!(std::sync::Arc::ptr_eq(&page, &d.timeline.rows.as_ref().unwrap().page(&d, 0..3)));
        d.timeline.selected_rows.remove(&bone("B"));
        d.cache_rows();
        assert_eq!(d.timeline.rows.as_ref().unwrap().targets, ["Z", "A", "C"].map(bone));
        d.timeline.selected_rows.remove(&bone("A"));
        d.timeline.selected_rows.insert(bone("B"));
        d.cache_rows();
        assert_eq!(d.timeline.rows.as_ref().unwrap().targets, ["Z", "B", "C"].map(bone));
        assert_eq!(d.frame, 29);
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn picked_range_of_morphs_keeps_the_other_faces_visible_but_unselected() -> anyhow::Result<()> {
        use crate::{model::Morph, motion::{Actor, FaceKey}, sheet::Filter};
        let mut scene = crate::scene::blank();
        scene.end = 60;
        let mut actor = Actor {
            model: Default::default(), motion: Default::default(), accessory: vec![],
        };
        for (name, frame, panel) in [("笑い", 15, 2), ("あ", 8, 3), ("い", 39, 3)] {
            actor.model.morphs.push(Morph { name: name.into(), panel, ..Default::default() });
            actor.motion.faces.insert(name.into(), vec![FaceKey { frame, value: 0.7 }]);
        }
        scene.actors.push(actor);
        let mut d = Document::new(scene, None);
        d.choose(Target::Camera);
        let face = |name: &str| Target::Face(0, name.into());
        Scope::Faces.apply(&mut d, 0, 15)?;
        assert_eq!(d.target, face("笑い"));
        assert!(d.timeline.filter == Filter::Face);
        assert_eq!(d.row_targets(), ["笑い", "あ", "い"].map(face));
        assert_eq!(d.timeline.group_count(), 2);
        assert!(!d.timeline.group.contains_key(&face("い")));
        assert!(d.timeline.selected_rows.is_empty() && d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn picked_range_focuses_only_the_chosen_track_without_editing() -> anyhow::Result<()> {
        let mut scene = crate::scene::blank();
        scene.camera = vec![CameraKey { frame: 9, ..Default::default() }];
        scene.lights = vec![LightKey { frame: 11, ..Default::default() }];
        let mut d = Document::new(scene, None);
        d.seek(8);
        let revision = d.changed;
        let mut group = Scope::Scene.group(&d, 0, 15);
        group.remove(&Target::Camera);
        Scope::Scene.apply_picked(&mut d, group, Default::default(), None, 0, 15)?;
        assert_eq!(d.target, Target::Light);
        assert_eq!(d.timeline.group.len(), 1);
        assert!(d.sel.contains(&11));
        assert_eq!(d.frame, 8);
        assert_eq!(d.changed, revision);
        assert_eq!(d.scene.camera[0].frame, 9);
        assert_eq!(d.scene.lights[0].frame, 11);
        Ok(())
    }

    #[test]
    fn correction_uses_earliest_key_and_skips_unchanged_rotations() -> anyhow::Result<()> {
        use super::{Action, Dialog, Form, Mode};
        let mut scene = crate::test_scene::scene();
        let rows = &mut scene.actors[0].motion.bones;
        let mut first = rows["右腕"][1].clone();
        first.pos.x = 3.;
        let mut second = rows["右腕"][2].clone();
        second.pos.x = 0.;
        rows.insert("Z".into(), vec![first.clone()]);
        rows.insert("A".into(), vec![second.clone()]);
        let mut d = Document::new(scene, None);
        let a = Target::Bone(0, "A".into());
        let z = Target::Bone(0, "Z".into());
        d.choose(z.clone());
        d.timeline.mode = Mode::Overview;
        d.set_group([(a, [second.frame].into()), (z.clone(), [first.frame].into())].into());
        let selected = d.current_keys();
        let mut form = Form::open(&d, Dialog::Bones)?;
        assert_eq!(form.preview_source, Some((z, first.frame)));
        assert_eq!(form.preview_values[0], 3.);
        form.fields[6].1 = "2".into(); // X rotation is zero on both keys
        form.perform(&mut d, &Action::ApplyForm)?;
        assert_eq!(form.corrected_keys, 0);
        assert!(d.undo.is_empty());
        assert_eq!(d.scene.actors[0].motion.bones["Z"][0], first);
        form.fields[0].1 = "2".into();
        assert_eq!(form.preview_axis(0), Some(6.));
        form.perform(&mut d, &Action::ApplyForm)?;
        assert_eq!(form.corrected_keys, 1);
        assert_eq!(d.scene.actors[0].motion.bones["Z"][0].pos.x, 6.);
        assert_eq!(d.scene.actors[0].motion.bones["Z"][0].rot, first.rot);
        assert_eq!(d.scene.actors[0].motion.bones["A"][0], second);
        assert_eq!(d.current_keys(), selected);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.bones["Z"][0], first);
        Ok(())
    }

    #[test]
    fn correction_scope_requires_sheet_keys_and_keeps_the_focused_track_through_undo() -> anyhow::Result<()> {
        use super::{Action, Dialog, Form, Mode};
        use crate::motion::BoneKey;
        use super::super::control::Lane;
        let mut scene = crate::test_scene::scene();
        let key = |frame, angle: f32| BoneKey {
            frame, rot: glam::Quat::from_rotation_z(angle.to_radians()),
            curves: [[11, 13, 107, 111]; 4], ..Default::default()
        };
        let arm = Target::Bone(0, "右腕".into());
        let elbow = Target::Bone(0, "右ひじ".into());
        let rows = &mut scene.actors[0].motion.bones;
        rows.insert("右腕".into(), vec![key(0, 30.), key(18, -12.), key(36, -58.)]);
        rows.insert("右ひじ".into(), vec![key(0, 0.), key(36, 34.)]);
        let original = rows.clone();
        let mut d = Document::new(scene, None);
        d.timeline.mode = Mode::Graph;
        d.choose(arm.clone());
        d.frame = 36;
        assert!(Form::open(&d, Dialog::Bones).is_ok());
        d.timeline.mode = Mode::Overview;
        assert!(Form::open(&d, Dialog::Bones).is_err());
        d.timeline.controls.pick.insert(Lane::Shadow, [0].into());
        assert!(Form::open(&d, Dialog::Bones).is_err());
        d.choose(Target::Camera);
        d.axis = 7;
        let picked = super::Group::from([(arm.clone(), [18, 36].into()), (elbow.clone(), [36].into())]);
        let mut prior = picked.clone();
        prior.insert(Target::Camera, [0].into());
        d.set_group(prior.clone());
        let mut form = Form::open(&d, Dialog::Bones)?;
        form.fields[10].1 = "0.5".into();
        form.fields[11].1 = "9".into();
        assert!(form.perform(&mut d, &Action::ApplyForm)?);
        assert_eq!(form.corrected_keys, 3);
        assert_eq!(d.target, Target::Camera);
        assert_eq!(d.axis, 7);
        assert_eq!(d.current_keys(), picked);
        assert!(d.timeline.controls.pick.is_empty());
        assert!((arm.values_at(&d.scene, 36)[5] + 20.).abs() < 0.001);
        assert!((elbow.values_at(&d.scene, 36)[5] - 26.).abs() < 0.001);
        assert_eq!(d.scene.actors[0].motion.bones["右腕"][0], original["右腕"][0]);
        assert_eq!(d.scene.actors[0].motion.bones["右腕"][2].curves, original["右腕"][2].curves);
        d.choose(arm);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.bones, original);
        assert_eq!(d.target, Target::Camera);
        assert_eq!(d.axis, 7);
        assert_eq!(d.current_keys(), prior);
        assert!(d.timeline.controls.pick.contains_key(&Lane::Shadow));
        d.history(true);
        assert_eq!(d.target, Target::Camera);
        assert_eq!(d.current_keys(), picked);
        assert!(d.timeline.controls.pick.is_empty());
        Ok(())
    }

    #[test]
    fn scoped_face_correction_clamps_and_leaves_other_morphs_alone() -> anyhow::Result<()> {
        use super::{Action, CameraScope, Dialog, Form};
        use crate::motion::FaceKey;
        let mut d = Document::new(crate::test_scene::scene(), None);
        let a = &mut d.scene.actors[0];
        let names: Vec<_> = a
            .model
            .morphs
            .iter()
            .take(2)
            .map(|m| m.name.clone())
            .collect();
        assert_eq!(names.len(), 2);
        a.motion.faces.clear();
        for name in &names {
            a.motion.faces.insert(
                name.clone(),
                vec![
                    FaceKey {
                        frame: 1,
                        value: 0.1,
                    },
                    FaceKey {
                        frame: 4,
                        value: 0.9,
                    },
                ],
            );
        }
        d.choose(Target::Face(0, names[0].clone()));
        d.timeline.mode = super::Mode::Graph;
        d.sel = [4].into();
        let mut form = Form::open(&d, Dialog::Face)?;
        assert_eq!(form.targets.len(), 1);
        assert_eq!(form.preview_values[0], 0.9);
        form.fields[0].1 = "2".into();
        form.fields[1].1 = "-0.25".into();
        form.perform(&mut d, &Action::ApplyForm)?;
        assert_eq!(d.scene.actors[0].motion.faces[&names[0]][1].value, 1.);
        assert_eq!(d.scene.actors[0].motion.faces[&names[0]][0].value, 0.1);
        assert_eq!(d.scene.actors[0].motion.faces[&names[1]][1].value, 0.9);
        d.history(false);
        d.choose(Target::Camera);
        let mut all = Form::open(&d, Dialog::Face)?;
        all.perform(&mut d, &Action::CameraScope(CameraScope::All))?;
        assert_eq!(all.targets.len(), 2);
        all.fields[1].1 = "-0.2".into();
        all.perform(&mut d, &Action::ApplyForm)?;
        for name in &names {
            let keys = &d.scene.actors[0].motion.faces[name];
            assert_eq!(keys[0].value, 0.);
            assert!((keys[1].value - 0.7).abs() < 1e-6);
        }
        d.history(false);
        for name in &names {
            assert_eq!(d.scene.actors[0].motion.faces[name][1].value, 0.9);
        }
        Ok(())
    }

    #[test]
    fn center_bias_respects_scope_and_undo_without_rewriting_curves() -> anyhow::Result<()> {
        use super::{Action, CameraScope, Dialog, Form};
        use crate::model::{Bone, Model};
        use crate::motion::{Actor, BoneKey, Motion};
        let mut scene = crate::scene::blank();
        scene.end = 60;
        let mut model = Model::default();
        let mut motion = Motion::default();
        for (name, parent) in [
            ("センター", None),
            ("左足ＩＫ", None),
            ("右足ＩＫ", Some(0)),
        ] {
            model.bones.push(Bone {
                name: name.into(),
                parent,
                ..Default::default()
            });
            motion.bones.insert(
                name.into(),
                [0, 20, 40]
                    .into_iter()
                    .map(|frame| BoneKey {
                        frame,
                        pos: glam::Vec3::new(1., 2., frame as f32),
                        rot: glam::Quat::from_rotation_y(0.3),
                        curves: [[9, 16, 42, 88]; 4],
                        ..Default::default()
                    })
                    .collect(),
            );
        }
        scene.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.choose(Target::Bone(0, "センター".into()));
        d.timeline.mode = super::Mode::Graph;
        d.sel = [40].into();
        d.start = 10;
        d.last = 30;
        let mut form = Form::open(&d, Dialog::Center)?;
        assert_eq!(form.targets.len(), 1);
        assert!(form.targets[&d.target].contains(&40));
        form.perform(&mut d, &Action::CameraScope(CameraScope::All))?;
        assert_eq!(form.targets.values().map(|s| s.len()).sum::<usize>(), 6);
        form.perform(&mut d, &Action::CenterFeet)?;
        assert_eq!(form.targets.len(), 1);
        form.perform(&mut d, &Action::CenterFeet)?;
        form.perform(&mut d, &Action::CameraScope(CameraScope::Playback))?;
        form.fields[1].1 = "3.5".into();
        assert!(form.perform(&mut d, &Action::ApplyForm)?);
        for (name, lane) in &d.scene.actors[0].motion.bones {
            assert_eq!(lane[0].pos.x, 1.);
            assert_eq!(lane[1].pos.x, if name == "右足ＩＫ" { 1. } else { 4.5 });
            assert_eq!(lane[2].pos.x, 1.);
            assert_eq!(lane[1].rot, lane[0].rot);
            assert_eq!(lane[1].curves, [[9, 16, 42, 88]; 4]);
        }
        d.history(false);
        assert!(
            d.scene.actors[0]
                .motion
                .bones
                .values()
                .all(|v| v[1].pos.x == 1.)
        );
        Ok(())
    }

    #[test]
    fn camera_bias_preserves_selection_and_rejects_the_whole_invalid_range() -> anyhow::Result<()> {
        use super::{CameraScope, Dialog, Form};
        let mut s = crate::scene::blank();
        s.end = 72;
        s.camera = [0, 18, 36, 72]
            .into_iter()
            .map(|frame| CameraKey {
                frame,
                distance: -35.,
                fov: if frame == 72 { 90. } else { 30. },
                perspective: frame != 36,
                curves: [crate::scene::LINE; 6],
                ..Default::default()
            })
            .collect();
        let original = s.camera.clone();
        let mut d = Document::new(s, None);
        d.timeline.mode = crate::sheet::Mode::Graph;
        d.choose(Target::Camera);
        d.start = 18;
        d.last = 36;
        d.sel = [0, 36].into_iter().collect();
        let mut form = Form::open(&d, Dialog::CameraDistance)?;
        form.fields[0].1 = "5".into();
        assert_eq!(form.camera_bias_preview(&d)?.count, 2);
        form.apply_camera_bias(&mut d)?;
        let mut expected = original.clone();
        expected[0].distance += 5.;
        expected[2].distance += 5.;
        assert_eq!(d.scene.camera, expected);
        assert_eq!(d.sel, crate::edit::Selection::from([0, 36]));
        let mut fov = Form::open(&d, Dialog::CameraFov)?;
        fov.fields[0].1 = "90".into();
        fov.camera_scope = CameraScope::All;
        assert!(fov.apply_camera_bias(&mut d).is_err());
        assert_eq!(d.scene.camera, expected);
        fov.camera_scope = CameraScope::Playback;
        fov.apply_camera_bias(&mut d)?;
        assert_eq!(
            d.scene.camera.iter().map(|k| k.fov).collect::<Vec<_>>(),
            vec![30., 120., 120., 90.]
        );
        d.history(false);
        assert_eq!(d.scene.camera, expected);
        d.history(false);
        assert_eq!(d.scene.camera, original);
        Ok(())
    }

    #[test]
    fn select_between_markers_keeps_cursor_and_collects_light_and_camera() -> anyhow::Result<()> {
        let mut s = crate::scene::blank();
        s.camera = vec![
            CameraKey {
                frame: 19,
                ..Default::default()
            },
            CameraKey {
                frame: 32,
                ..Default::default()
            },
        ];
        s.lights = vec![LightKey {
            frame: 21,
            ..Default::default()
        }];
        let mut d = Document::new(s, None);
        d.markers.insert(15, "A".into());
        d.markers.insert(30, "B".into());
        d.seek(20);
        let (lo, hi) = marker_interval(&d);
        assert_eq!((lo, hi), (15, 30));
        Scope::Scene.apply(&mut d, lo, hi)?;
        assert_eq!(d.frame, 20);
        assert_eq!(d.timeline.group[&Target::Camera].len(), 1);
        assert!(d.timeline.group[&Target::Light].contains(&21));
        assert!(Scope::Scene.apply(&mut d, 24, 27).is_err());
        assert_eq!(d.timeline.group_count(), 2);
        Ok(())
    }
}
