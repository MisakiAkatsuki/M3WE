//! The timeline owns the editor mode, reference curves and grouped selections
//! for each document. Playhead, scale and edits are shared with the graph.
use crate::app::Cmd;
use crate::edit::{Document, Graph, Selection};
use crate::graph::Area;
use crate::track::{Insertion, Keys, Target};
use crate::ui::ease_library::{explicit_lanes,lane_mask};
use anyhow::{Context as _, Result, ensure};
use glam::Vec2;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[path = "sheet_clipboard.rs"]
mod clipboard;

#[path = "curves_control.rs"]
pub(crate) mod control;

#[path = "curves.rs"]
pub(crate) mod curves;

#[path = "sheet_graph.rs"]
mod inline;

#[path = "key_workspace.rs"]
mod key_workspace;

#[path = "performance_sheet.rs"]
mod performance;
pub(crate) use clipboard::{Clipboard,PasteKind};
use control::ControlAction;

pub const RULER: f32 = 22.;

pub(crate) const ROW: f32 = 24.;

// A short overview can fit every channel at 23 or 24 px. Longer lists
// keep the regular scroll step, as do the three-axis rows and graph rail.
fn sheet_row_height(mode: Mode, count: usize, available: f32) -> f32 {
    if mode == Mode::Overview && count > 0 && available >= 23. * count as f32 {
        (available / count as f32).floor().min(ROW)
    } else {
        ROW
    }
}

const LIMIT: u32 = 1_000_000;

pub type Group = BTreeMap<Target, Selection>;

// The timeline and undo entries often refer to the same selection, and
// consecutive edits share an endpoint. Only detach when the rows change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SheetSelection(std::sync::Arc<Group>);

impl SheetSelection {
    fn sync_track(&mut self, target: &Target, frames: &Selection) {
        if frames.is_empty() {
            if self.contains_key(target) { self.remove(target); }
        } else if self.get(target) != Some(frames) {
            self.insert(target.clone(), frames.clone());
        }
    }
    pub(crate) fn clear(&mut self) {
        if !self.is_empty() {
            *self = Self::default();
        }
    }
}

impl std::ops::Deref for SheetSelection {
    type Target = Group;
    fn deref(&self) -> &Group { &self.0 }
}

impl std::ops::DerefMut for SheetSelection {
    fn deref_mut(&mut self) -> &mut Group { std::sync::Arc::make_mut(&mut self.0) }
}

impl std::borrow::Borrow<Group> for SheetSelection {
    fn borrow(&self) -> &Group { self }
}

impl std::borrow::BorrowMut<Group> for SheetSelection {
    fn borrow_mut(&mut self) -> &mut Group { self }
}

impl From<Group> for SheetSelection {
    fn from(group: Group) -> Self { Self(group.into()) }
}

impl FromIterator<(Target, Selection)> for SheetSelection {
    fn from_iter<I: IntoIterator<Item = (Target, Selection)>>(iter: I) -> Self {
        Group::from_iter(iter).into()
    }
}

impl<const N: usize> From<[(Target, Selection); N]> for SheetSelection {
    fn from(rows: [(Target, Selection); N]) -> Self { Group::from(rows).into() }
}

impl<'a> IntoIterator for &'a SheetSelection {
    type Item = (&'a Target, &'a Selection);
    type IntoIter = std::collections::btree_map::Iter<'a, Target, Selection>;
    fn into_iter(self) -> Self::IntoIter { self.iter() }
}

impl PartialEq<Group> for SheetSelection {
    fn eq(&self, other: &Group) -> bool { **self == *other }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Graph,
    Expressions,
    #[default]
    Overview,
    Axes,
    Controls,
    Clips,
}

impl Mode {
    fn primary(self) -> Self {
        match self {
            Self::Axes | Self::Controls => Self::Overview,
            _ => self,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyStyle {
    #[default]
    Plain,
    Ae,
    Mmd,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Filter {
    #[default]
    All,
    Keys,
    Bones,
    Face,
    Scene,
    Events,
    Selected,
    Display,
}

impl Filter {
    fn label(self, english: bool) -> &'static str {
        let name = match self {
            Self::All => "全行",
            Self::Keys => "キーあり",
            Self::Bones => "ボーン",
            Self::Face => "表情",
            Self::Scene => "シーン",
            Self::Events => "制御キー",
            Self::Selected => "選択行",
            Self::Display => "表示枠",
        };
        if english { crate::language::translate(name) } else { name }
    }
}

#[derive(Clone)]
pub struct Reference {
    pub(crate) holds: crate::graph::BoneHolds,
    pub source: Target,
    pub axis: usize,
    pub keys: Keys,
}

impl Reference {
    pub(crate) fn sample(&self, at: f32, speed: bool, end: u32) -> f32 {
        self.holds.plot(&self.keys, at, speed, end)[self.axis]
    }
    pub fn compatible(&self, d: &Document) -> bool {
        fn unit(t: &Target, i: usize) -> u8 {
            match t {
                Target::Face(..) => 1,
                Target::Light | Target::Wind if i < 3 => 2,
                Target::Wind => 6,
                Target::Light => 3,
                Target::Camera if i == 7 => 4,
                _ if (3..=5).contains(&i) => 4,
                _ => 5,
            }
        }
        unit(&self.source, self.axis) == unit(&d.target, d.axis)
    }
}

// The main Edit stores the active track's selection only. A dope-sheet edit
// can move keys on many rows, including control events, in one transaction.
#[derive(Clone)]
struct SheetPick {
    overview_scroll: Option<usize>,
    focus: Option<control::Lane>,
    active: control::Lane,
    keys: SheetSelection,
    controls: control::Pick,
}

pub(crate) struct PlacementPick {
    pub(crate) lane: usize,
    target: Target,
    keys: Group,
    range: (u32, u32),
    frame: u32,
    prior_id: u64,
    prior: Option<SheetPick>,
}

// The graph already owns its vertical window and normalized scales. Track
// whether those scales still apply without copying the curves or selection.
struct GraphReturn {
    target: Target,
    version: u64,
    time: (f32, f32),
    channels: (Range<usize>, Option<usize>),
    speed: bool,
    normalized: bool,
    focus: Option<u32>,
    axis: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Framing {
    Curves(u32, u32),
    Selection,
    Offscreen,
}

// One reversible view change, local to this timeline. Only the interpolation
// command pins exact interval endpoints on the ruler.
struct FramedView {
    time: (f32, f32),
    source: Framing,
    previous: Graph,
    top: usize,
    values: Option<CurveValueView>,
}

// The vertical scale only makes sense for the original channels and units.
// Never restore the selected keys, edits, or playhead with this view.
struct CurveValueView {
    target: Target,
    channels: (Range<usize>, Option<usize>),
    speed: bool,
    normalized: bool,
    levels: [(f32, f32); 8],
}

// A temporary view of one track should not silently narrow a multi-row
// selection. Keep the inactive rows outside the live editing/clipboard paths.
struct KeyListReturn {
    target: Target,
    actor: usize,
    display: usize,
    filter: Filter,
    selected_rows: Option<BTreeSet<Target>>,
    revision: u64,
    active: control::Lane,
    controls: control::Pick,
    source: ReturnRows,
}

enum ReturnRows {
    All { scroll: usize, keys: SheetSelection, focus: Option<control::Lane> },
    // Only a guard for detecting a new selection in the graph. Do not
    // add these channel keys to a selection made in the control view.
    Controls { channel: Selection },
}

impl KeyListReturn {
    fn same_view(&self, d: &Document) -> bool {
        let t = &d.timeline;
        self.actor == d.actor && self.target == d.target
            && self.display == d.group && self.filter == t.filter
            && self.selected_rows.as_ref().is_none_or(|rows| *rows == t.selected_rows)
    }
    // Check on switching views, never while painting or playing back.
    fn matches(&self, d: &Document) -> bool {
        let t = &d.timeline;
        self.revision == d.changed && self.same_view(d)
            && (t.mode != Mode::Controls || self.controls == t.controls.pick)
            && match &self.source {
                ReturnRows::All { keys, .. } => keys.get(&d.target).map_or(d.sel.is_empty(), |keys| *keys == d.sel),
                ReturnRows::Controls { channel } => *channel == d.sel,
            }
    }
}

enum RevealRow {
    Open,
    Focus,
    Step,
}

#[derive(Default)]
pub struct Timeline {
    pub(crate) axis: Area,
    pub(crate) zoom_return: Option<(f32, f32)>,
    pub(crate) expression_detail: bool,
    pub(crate) expression_tree: bool,
    pub(crate) dialogue_search: String,
    pub(crate) expression_lane: Option<usize>,
    pub(crate) compare_boundary: Option<usize>,
    pub(crate) sheet_edge: f32,
    inline: inline::InlineGraph,
    expanded_motion: BTreeSet<Target>,
    /// Explicit IN/OUT in the Clips view. Independent of transport and output.
    pub(crate) clip_range: Option<(usize, u32, u32)>,
    pub(crate) clip_rows: crate::clips::timeline::RowCache,
    clip_revealed: Option<performance::ClipReveal>,
    retimed_picks: BTreeMap<u64, (SheetPick, SheetPick)>,
    key_list_return: Option<Box<KeyListReturn>>,
    graph_return: Option<GraphReturn>,
    framed_view: Option<FramedView>,
    rows: Option<RowCache>,
    controls: control::Controls,
    recording: control::Recording,
    pub(crate) changes: control::Changes,
    pub modifiers: (bool, bool),
    pub marker_rail_visible: bool,
    pub(crate) context_time: Option<u32>,
    pub(crate) selected_marker: Option<u32>,
    pub(crate) marker_query: String,
    pub(crate) marker_choice: usize,
    pub(crate) marker_clicked_page: Option<usize>,
    form: Option<curves::Form>,
    // Session-only choices. Camera and light share the scene entry (None).
    pub(crate) range_scopes: BTreeMap<Option<usize>, curves::Scope>,
    pub(crate) levels: [(f32, f32); 8],
    pub(crate) cache: Option<std::sync::Arc<crate::graph::CurveCache>>,
    pub(crate) projection_dirty: bool,
    pub mode: Mode,
    last_key_view: Option<Mode>,
    key_style: KeyStyle,
    pub speed: bool,
    pub solo: bool,
    pub region: bool,
    pub hide_hud: bool,
    pub(crate) hud_corner: std::cell::Cell<Option<usize>>,
    pub normalized: bool,
    pub reference: Option<Reference>,
    pub hide_reference: bool,
    pub reference_caption: String,
    pub reference_id: u64,
    pub group: SheetSelection,
    pub saved_frame: u32,
    pub selected_rows: BTreeSet<Target>,
    reveal_row: Option<RevealRow>,
    pub expanded: bool,
    pub(crate) curve_lanes: Option<(Target, u8)>,
    pub bone_insertion: Insertion,
    pub camera_insertion: Insertion,
    filter: Filter,
    before_display: Filter,
    scroll: usize,
    wheel_remainder: f32,
    popup: Option<(Menu, Vec2)>,
    preset_menu_selection: Option<SheetSelection>,
    layout: Area,
    copied: Vec<(Target, Keys, Selection)>,
    copied_flags: Group,
    last_target: Option<Target>,
    last_actor: Option<usize>,
    resized_rail: Option<f32>,
}

#[derive(PartialEq)]
struct RowStamp {
    actor: usize,
    group: usize,
    filter: Filter,
    version: u64,
    mode: Mode,
    target: Target,
}

struct RowCache {
    stamp: RowStamp,
    targets: Vec<Target>,
    // Indices in Target order for mapping a selection to painted rows.
    // The selected-only filter supplies this index when it builds the list.
    target_order: std::cell::OnceCell<Vec<usize>>,
    // Only allocated when a filter menu needs a selection preview. The
    // model, display group and document version are part of the row stamp.
    filter_index: std::cell::OnceCell<FilterIndex>,
    events: Vec<control::Lane>,
    page: std::cell::RefCell<Option<std::sync::Arc<SheetPage>>>,
    // Row indices expire with the row order. A changed filter must not
    // prevent the time scale from being restored independently.
    framed_top: Option<usize>,
}

#[derive(Default)]
struct FilterIndex {
    category: std::collections::HashMap<Target, Filter>,
    display: std::collections::HashSet<Target>,
}

struct SheetPage {
    band: (u32, u32),
    rows: Range<usize>,
    // Full key count for the label and just the visible times for painting.
    tracks: Vec<(usize, Vec<u32>)>,
}


impl RowCache {
    fn matches(&self, d: &Document) -> bool {
        let stamp = &self.stamp;
        stamp.actor == d.actor && stamp.group == d.group && stamp.version == d.version
            && stamp.filter == d.timeline.filter && stamp.mode == d.timeline.mode
            // The keyed filter includes an extra row for an active empty
            // track. Switching between two keyed tracks keeps the same rows,
            // including the position saved by a triangle jump.
            && (stamp.target == d.target || match (stamp.mode, stamp.filter) {
                (Mode::Overview, Filter::Keys) => {
                    stamp.target.frame_count(&d.scene) > 0 && d.target.frame_count(&d.scene) > 0
                }
                (Mode::Overview, _) => !d.scene.wind.is_empty()
                    || (stamp.target != Target::Wind && d.target != Target::Wind),
                _ => false,
            })
            && (stamp.mode != Mode::Overview || stamp.filter != Filter::Selected
                || self.target_order.get().is_some_and(|order| {
                    order.len() == d.timeline.selected_rows.len()
                        && order.iter().map(|&i| &self.targets[i]).eq(d.timeline.selected_rows.iter())
                }))
    }
    fn track_row(&self, target: &Target, lane: Option<control::Lane>) -> Option<usize> {
        let at = event_start(&self.targets);
        if let Some(lane) = lane {
            return self.events.iter().position(|&l| l == lane).map(|i| at + i);
        }
        // The status line asks once per selected track on every redraw.
        // Keep just the indices, without cloning model or morph names.
        let order = self.target_order.get_or_init(|| {
            let mut order: Vec<_> = (0..self.targets.len()).collect();
            order.sort_unstable_by_key(|&i| (&self.targets[i], i));
            order
        });
        let &i = order.get(order.partition_point(|&i| &self.targets[i] < target))?;
        if &self.targets[i] != target { return None; }
        Some(if i < at { i } else { i + self.events.len() })
    }
    fn count(&self, d: &Document) -> usize {
        if self.stamp.mode == Mode::Axes {
            d.axes().len() + 1
        } else {
            self.targets.len() + self.events.len()
        }
    }
    fn visible(&self, d: &Document, h: f32) -> Range<usize> {
        let count = self.count(d);
        let row = sheet_row_height(self.stamp.mode, count, h);
        let cap = (h / row).floor().max(1.) as usize;
        let start = d.timeline.scroll.min(count.saturating_sub(cap));
        start..(start + cap + 1).min(count)
    }
    // Adjacent equal targets represent the two sources of one expanded row.
    fn motion_source(&self, index: usize) -> Option<bool> {
        if self.stamp.mode != Mode::Overview { return None; }
        let (target, None) = split_row(&self.targets, &self.events, index) else { return None };
        let t = target?;
        if index > 0 && split_row(&self.targets,&self.events,index-1).0 == Some(t) { Some(true) }
        else if split_row(&self.targets,&self.events,index+1).0 == Some(t) { Some(false) }
        else { None }
    }
    fn row_frames(&self, d: &Document, index: usize, band: (u32, u32)) -> (usize, Vec<u32>) {
        let (target, event) = split_row(&self.targets, &self.events, index);
        if let Some(lane) = event {
            lane.times_in(d, band.0, band.1)
        } else if let (Some(t),Some(base)) = (target,self.motion_source(index)) {
            let bands = d.clip_bands(t);
            let mut frames = if base {
                let mut keys = t.frames_in(&d.scene,0,LIMIT).1;
                keys.retain(|f| !bands.iter().any(|s| (s.lo..=s.hi).contains(f)));
                keys.extend(bands.iter().flat_map(|s| s.base.iter().copied()));
                keys
            } else {
                bands.iter().flat_map(|s| s.front.iter().copied()).collect()
            };
            let count = frames.len();
            frames.retain(|f| (band.0..=band.1).contains(f));
            frames.sort_unstable();
            (count,frames)
        } else {
            target.unwrap_or(&d.target).frames_in(&d.scene, band.0, band.1)
        }
    }
    fn page(&self, d: &Document, visible: Range<usize>) -> std::sync::Arc<SheetPage> {
        let g = d.graph;
        let band = (
            g.left.max(0.).floor() as u32,
            (g.left + g.span).max(0.).ceil() as u32,
        );
        // Axis rows share the active track. The cursor, selection and drag
        // offset stay live, while edits and filter changes replace RowCache.
        let rows = if self.stamp.mode == Mode::Axes {
            0..1
        } else {
            visible
        };
        let mut cached = self.page.borrow_mut();
        if let Some(page) = cached.as_ref()
            && page.band == band
            && page.rows == rows
        {
            return page.clone();
        }
        let tracks = rows.clone().map(|i| self.row_frames(d, i, band)).collect();
        let page = std::sync::Arc::new(SheetPage { band, rows, tracks });
        *cached = Some(page.clone());
        page
    }
}

impl Timeline {
    fn use_display_group(&mut self, enabled: bool) {
        if enabled {
            if self.filter != Filter::Display {
                self.before_display = self.filter;
            }
            self.filter = Filter::Display;
        } else if self.filter == Filter::Display {
            self.filter = self.before_display;
        }
        self.scroll = 0;
        self.rows = None;
        self.clear_key_pick();
        self.selected_rows.clear();
    }
    pub(crate) fn clear_key_pick(&mut self) {
        self.key_list_return = None;
        self.group.clear();
        self.controls.focus = None;
        self.controls.pick.clear();
    }
    pub(crate) fn reveal_assignment(&mut self, ik: bool) {
        self.key_list_return = None;
        self.filter = Filter::All;
        self.rows = None;
        self.group.clear();
        self.selected_rows.clear();
        self.scroll = 0;
        self.mode = if ik { Mode::Controls } else { Mode::Graph };
    }
    pub fn group_count(&self) -> usize {
        self.group.values().map(Selection::len).sum::<usize>()
            + if self.mode == Mode::Overview {
                self.controls.pick.values().map(Selection::len).sum()
            } else {
                0
            }
    }
    pub fn current_reference(&self, d: &Document) -> Option<&Reference> {
        self.reference
            .as_ref()
            .filter(|r| !self.hide_reference && r.compatible(d))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Menu {
    ModePicker,
    KeyViews,
    GraphAxes,
    GraphView,
    CompactTools,
    ClipTools,
    PhraseTools,
    PhraseRange,
    PhraseInsert,
    PhraseTiming,
    Recording,
    Kind,
    Accessories,
    ShiftKeys,
    ControlTools,
    Correction,
    Timing,
    Comparison,
    PasteOptions,
    Range,
    Filter,
    Marker,
    Edit,
}

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Bones(usize),
    Faces(usize),
    Camera,
    Light,
    Wind,
    Event(control::Lane),
    Accessory(usize),
}

/// A graph command offered for one specific channel must never write to a
/// different channel, even when both are at the same frame.
#[derive(Clone)]
pub(crate) struct StateKey {
    document: u64,
    target: Target,
    frame: u32,
    version: u64,
}

#[derive(Clone)]
pub(crate) enum Action {
    SelectKind(Kind),
    DraftWeight(bool, StateKey),
    FaceKeyWeight(u8, u32, StateKey),
    Control(ControlAction),
    RegisterPhysics(bool, StateKey),
    CameraCut(u32),
    RegisterIk(usize, StateKey),
    Dialog(curves::Dialog),
    ColumnTarget(Option<bool>),
    ApplyColumns(bool),
    Field(usize),
    ApplyForm,
    VmdChoice(crate::transfer::selection_export::Choice),
    ModelVmd(crate::ui::assign::model_export::Choice),
    RangeScope(curves::Scope),
    RangeRow(usize),
    RangeAll(bool),
    RangePage(usize),
    CameraScope(curves::CameraScope),
    CenterFeet,
    RangePreset(u32, u32),
    ResetTransform,
    UniformPosition,
    CloseForm,
    UseSaved(usize),
    RemoveSaved(usize),
    SaveNamed,
    ReloadCurves,
    CurrentColumn,
    InsertColumns(u32),
    DeleteColumns(u32),
    TargetColumn(bool, bool),
    Mode(Mode),
    KeyStyle(KeyStyle),
    Speed(bool),
    Open(Menu),
    Interpolation(Insertion),
    AllPresetChannels,
    PresetLane(usize, bool),
    PresetXyz,
    SelectedCurve([u8; 4]),
    KeyMenu,
    Compare,
    ComparePrevious,
    FollowReference,
    FramePlayback,
    FrameCurves,
    RestoreTimelineView,
    FrameValues,
    Forget,
    ShowRef,
    Normalize,
    Region,
    Hud,
    IntervalLabels,
    KeyRow,
    InlineGraph,
    Dispatch(Cmd),
    SheetPreset([u8; 4]),
    SetFilter(Filter),
    Axis(usize, bool),
    Whole,
    Solo,
    SelectColumn,
    SelectRange,
    SelectRows,
    SelectAll,
    Clear,
    SelectEnds(Target, u32, u32),
    SetRange,
    FitRange,
    FitPerformance,
    ClipEdge(bool),
    Reverse,
    Duplicate,
    Mirror,
    PasteActive,
    ConfirmPaste,
    StepKey(i32, bool),
    ColumnScope(Filter),
    Nudge(i32),
    Expand,
    AddMarker,
    FindMarker,
    PrevMarker,
    NextMarker,
    GoToMarker(u32),
    Jump(u32),
    ClearMarker(u32),
    DeleteFormMarker,
}

impl Document {
    pub fn insertion(&self) -> Insertion {
        match self.target {
            Target::Camera => self.timeline.camera_insertion,
            Target::Bone(..) => self.timeline.bone_insertion,
            Target::Accessory(..) => Insertion::Split,
            _ => Insertion::Linear,
        }
    }
    fn display_members(&self, group: usize) -> impl Iterator<Item = Target> + '_ {
        use crate::model::DisplayMember;
        self.scene.actors.get(self.actor).into_iter().flat_map(move |actor| {
            let g = group.checked_sub(1).and_then(|i| actor.model.display_group(i));
            g.into_iter().flat_map(|g| g.ordered_members()).filter_map(move |member| match member {
                DisplayMember::Bone(i) => actor.model.bones.get(i)
                    .map(|b| Target::Bone(self.actor, b.name.clone())),
                DisplayMember::Face(i) => actor.model.morphs.get(i)
                    .map(|m| Target::Face(self.actor, m.name.clone())),
            })
        })
    }
    fn display_tracks(&self, group: usize) -> Vec<Target> {
        self.display_members(group).collect()
    }
    pub(crate) fn leave_display_group(&mut self) {
        if self.group != 0 || self.timeline.filter == Filter::Display {
            self.group = 0;
            self.timeline.use_display_group(false);
        }
    }
    pub(crate) fn sync_display_target(&mut self, target: &Target) {
        if self.group == 0 || matches!(target, Target::Camera | Target::Light | Target::Wind) {
            return;
        }
        let Some(actor) = self.scene.actors.get(self.actor) else {
            self.leave_display_group();
            return;
        };
        let inside = actor.model.display_group(self.group - 1).is_some_and(|g| match target {
            Target::Bone(index, name) if self.actor == *index => g.bones.iter()
                .any(|&i| actor.model.bones.get(i).is_some_and(|b| b.name == *name)),
            Target::Face(index, name) if self.actor == *index => g.faces.iter()
                .any(|&i| actor.model.morphs.get(i).is_some_and(|m| m.name == *name)),
            _ => false,
        });
        if !inside {
            self.leave_display_group();
        }
    }
    pub(crate) fn reveal_face_rows(&mut self) {
        let Target::Face(actor, _) = &self.target else {
            return;
        };
        let t = &mut self.timeline;
        t.mode = Mode::Overview;
        t.filter = Filter::Face;
        t.controls.focus = None;
        t.controls.pick.clear();
        // Keep the chosen row and the moved keys through the first repaint.
        t.last_actor = Some(*actor);
        t.last_target = Some(self.target.clone());
        t.scroll = 0;
        t.reveal_row = Some(RevealRow::Open);
    }
    fn sheet_track_title(&self, target: &Target) -> String {
        let name = self.display_target(target);
        match target {
            Target::Accessory(i) => format!("{}   {name}", i + 1),
            _ => name,
        }
    }
    fn selected_sheet_rows(&self) -> (Vec<Target>, Vec<usize>) {
        let picked = &self.timeline.selected_rows;
        let mut rows = Vec::with_capacity(picked.len());
        let mut order = vec![usize::MAX; picked.len()];
        if picked.len() > 1 && let Some(actor) = self.scene.actors.get(self.actor) {
            let mut selected: std::collections::HashMap<_, _> = picked.iter().enumerate()
                .filter_map(|(i, target)| match target {
                    Target::Bone(a, name) if *a == self.actor => Some(((false, name.as_str()), (i, target))),
                    Target::Face(a, name) if *a == self.actor => Some(((true, name.as_str()), (i, target))),
                    _ => None,
                }).collect();
            let bones = actor.model.bones.iter().map(|b| (false, b.name.as_str()));
            let faces = actor.model.morphs.iter().map(|m| (true, m.name.as_str()));
            for key in bones.chain(faces) {
                if selected.is_empty() { break; }
                if let Some((i, target)) = selected.remove(&key) {
                    order[i] = rows.len();
                    rows.push(target.clone());
                }
            }
        }
        // Retain other owners and unbound motion rows in their original set order.
        for (i, target) in picked.iter().enumerate() {
            if order[i] == usize::MAX {
                order[i] = rows.len();
                rows.push(target.clone());
            }
        }
        (rows, order)
    }
    fn row_targets(&self) -> Vec<Target> {
        if self.timeline.mode == Mode::Axes {
            return vec![self.target.clone()];
        }
        self.filter_targets(self.timeline.filter)
    }
    fn filter_targets(&self, filter: Filter) -> Vec<Target> {
        if filter == Filter::Selected {
            return self.selected_sheet_rows().0;
        }
        let mut rows = Vec::new();
        if filter == Filter::Display {
            return self.display_tracks(self.group);
        }
        if matches!(filter, Filter::All | Filter::Keys | Filter::Scene) {
            rows.extend([Target::Camera, Target::Light]);
            if !self.scene.wind.is_empty() || self.target == Target::Wind {
                rows.push(Target::Wind);
            }
            rows.extend(
                self.scene
                    .actors
                    .iter()
                    .enumerate()
                    .filter_map(|(i, a)| (!a.accessory.is_empty()).then_some(Target::Accessory(i))),
            );
        }
        if let Some(a) = self.scene.actors.get(self.actor) {
            if matches!(filter, Filter::All | Filter::Keys | Filter::Bones) {
                rows.extend(
                    a.model
                        .bones
                        .iter()
                        .map(|b| Target::Bone(self.actor, b.name.clone())),
                )
            }
            if matches!(filter, Filter::All | Filter::Keys | Filter::Face) {
                rows.extend(
                    a.model
                        .morphs
                        .iter()
                        .map(|b| Target::Face(self.actor, b.name.clone())),
                )
            }
        }
        if filter == Filter::Keys {
            rows.retain(|row| self.in_keyed_filter(row));
            // Keep face channels next to the phrase lane for dialogue.
            if self.lyrics.regions.iter().any(|r| r.actor == self.actor) {
                rows.sort_by_key(|row| match row {
                    Target::Face(..) => 0,
                    Target::Bone(..) => 1,
                    _ => 2,
                });
            }
        }
        rows
    }
    fn in_keyed_filter(&self, row: &Target) -> bool {
        *row == self.target || row.frame_count(&self.scene) > 0
    }
    pub(crate) fn sync_timeline_actor(&mut self) {
        if self.timeline.last_actor == Some(self.actor) {
            return;
        }
        self.timeline.key_list_return = None;
        self.clear_actor_control_selection();
        if self.group == 0 && self.timeline.filter == Filter::Display {
            self.timeline.use_display_group(false);
        }
        self.timeline.last_actor = Some(self.actor);
        self.timeline.selected_rows.clear();
        self.timeline.scroll = 0;
    }
    // Scene tree and viewport selections come from outside the key list.
    // Re-selecting a track should also find it after the user scrolled away.
    pub(crate) fn follow_scene_track(&mut self) {
        let t = &mut self.timeline;
        if t.mode != Mode::Overview { return; }
        t.clear_key_pick();
        if t.filter == Filter::Selected && t.selected_rows.is_empty() {
            t.selected_rows.insert(self.target.clone());
        }
        t.reveal_row = Some(RevealRow::Focus);
    }
    // A row selection can outlive a filter change (for example, when
    // adjusting facial expressions on a selected pose). Never retime only
    // part of that selection, or silently switch to all filtered tracks.
    pub(crate) fn column_row_blocker(&self) -> Option<(&'static str, &'static str)> {
        let t = &self.timeline;
        if t.mode != Mode::Overview || t.selected_rows.is_empty()
            || matches!(t.filter, Filter::All | Filter::Selected) {
            return None;
        }
        let hidden = if let Some(rows) = t.rows.as_ref().filter(|rows| rows.matches(self)) {
            t.selected_rows.iter().any(|target| rows.track_row(target, None).is_none())
        } else {
            let visible = self.row_targets().into_iter().collect::<BTreeSet<_>>();
            !t.selected_rows.is_subset(&visible)
        };
        hidden.then_some(("絞り込みで隠れた選択行があります。「選択行」に切り替えてください。",
            "Some selected rows are filtered out. Switch to Selected rows."))
    }
    pub(crate) fn has_selected_controls(&self) -> bool { !self.timeline.controls.pick.is_empty() }
    fn cache_rows(&mut self) {
        let t = &self.timeline;
        if !matches!(t.mode, Mode::Overview | Mode::Axes)
            || t.rows.as_ref().is_some_and(|rows| rows.matches(self))
        {
            return;
        }
        let stamp = RowStamp {
            actor: self.actor,
            group: self.group,
            filter: t.filter,
            version: self.version,
            mode: t.mode,
            target: self.target.clone(),
        };
        let (mut targets, mut selection_order) = if t.mode == Mode::Overview && t.filter == Filter::Selected {
            let (targets, order) = self.selected_sheet_rows();
            (targets, Some(order))
        } else {
            (self.row_targets(), None)
        };
        if t.mode == Mode::Overview && self.scene.actors.iter().any(|a| !a.motion.overlays.is_empty()) {
            let mut expanded = Vec::with_capacity(targets.len());
            let mut first = Vec::with_capacity(targets.len());
            for target in targets {
                first.push(expanded.len());
                if self.overlay_tracks(&target).is_some()
                    && (t.expanded_motion.contains(&target) || self.clip_bands(&target).iter().any(|b| b.editing_base)) {
                    expanded.push(target.clone());
                }
                expanded.push(target);
            }
            if let Some(order) = &mut selection_order {
                for i in order { *i = first[*i]; }
            }
            targets = expanded;
        }
        self.timeline.wheel_remainder = 0.;
        self.timeline.rows = Some(RowCache {
            stamp,
            targets,
            target_order: selection_order.map_or_else(Default::default, std::cell::OnceCell::from),
            filter_index: Default::default(),
            events: self.sheet_lanes(),
            page: Default::default(),
            framed_top: None,
        });
    }
    pub(crate) fn set_group(&mut self, mut group: Group) {
        group.retain(|_, set| !set.is_empty());
        self.sel = group.get(&self.target).cloned().unwrap_or_default();
        self.timeline.group = group.into();
    }
    fn graph_channels(&self) -> (Range<usize>, Option<usize>) {
        let axes = if self.timeline.solo { self.axis..self.axis + 1 } else { self.axes() };
        // A comparison curve contributes to the active axis's scale.
        (axes, self.timeline.current_reference(self).map(|_| self.axis))
    }
    fn first_visible_graph_key(&self) -> Option<u32> {
        let first = self.graph.left.ceil().max(0.) as u32;
        self.sel.range(first..).next().copied()
            .filter(|&f| f as f32 <= self.graph.left + self.graph.span)
    }
    fn return_to_graph(&mut self) {
        let g = self.graph;
        if let Some(saved) = self.timeline.graph_return.take()
            && saved.version == self.version && saved.target == self.target
            && saved.time == (g.left, g.span)
            && saved.speed == self.timeline.speed && saved.normalized == self.timeline.normalized
            && self.axis < self.target.labels().len() && saved.channels == self.graph_channels()
            && g.min.is_finite() && g.max.is_finite() && g.min < g.max
        {
            if let Some(frame) = self.first_visible_graph_key()
                && (saved.focus != Some(frame) || (saved.axis != self.axis && self.sel.len() == 1))
            {
                self.reveal_selected_axis(frame);
            }
        } else if self.timeline.mode == Mode::Graph {
            self.fit_graph_axes();
        } else {
            self.fit_visible_graph_values();
        }
    }
    fn save_key_list_return(&mut self, overview_scroll: Option<usize>) {
        let t = &mut self.timeline;
        let source = match overview_scroll {
            Some(scroll) => ReturnRows::All {
                scroll,
                keys: std::mem::take(&mut t.group),
                focus: t.controls.focus.take(),
            },
            None => ReturnRows::Controls { channel: self.sel.clone() },
        };
        t.key_list_return = Some(Box::new(KeyListReturn {
            target: self.target.clone(),
            actor: self.actor,
            display: self.group,
            filter: t.filter,
            selected_rows: (t.filter == Filter::Selected).then(|| t.selected_rows.clone()),
            revision: self.changed,
            active: t.controls.active,
            controls: std::mem::take(&mut t.controls.pick),
            source,
        }));
    }
    /// Returns the number of keys restored from the key list, when applicable.
    fn switch_timeline_view(&mut self, next: Mode) -> Option<usize> {
        let old = self.timeline.mode;
        if old == next { return None; }
        self.suspend_graph_view();
        // Entering Clips reveals an explicitly selected, fully hidden interval.
        if next == Mode::Clips {
            self.enter_clip_view();
        }
        let cleared_events = old == Mode::Controls && self.timeline.controls.pick.is_empty()
            && self.timeline.key_list_return.as_ref().is_some_and(|saved| !saved.controls.is_empty());
        let mut return_scroll = None;
        if old != Mode::Overview && let Some(saved) = self.timeline.key_list_return.as_ref()
            && !saved.matches(self)
        {
            // Selecting a different diamond or editing the curve invalidates
            // the old multi-row selection, but not the position of this row.
            if next == Mode::Overview && matches!(old, Mode::Graph | Mode::Axes)
                && let ReturnRows::All { scroll, focus: None, .. } = &saved.source
                && saved.same_view(self)
            {
                return_scroll = Some(*scroll);
            }
            self.timeline.key_list_return = None;
        }
        // An unchanged multi-row selection takes precedence. If the user
        // picked different control keys, save just those before leaving.
        let save_controls = old == Mode::Controls && next != Mode::Overview
            && self.timeline.key_list_return.is_none() && !self.timeline.controls.pick.is_empty();
        if old == Mode::Overview || save_controls {
            self.save_key_list_return((old == Mode::Overview).then_some(self.timeline.scroll));
        }

        let t = &mut self.timeline;
        t.group.clear();
        t.controls.focus = None;
        t.scroll = 0;
        t.wheel_remainder = 0.;
        t.reveal_row = None;
        if next.primary() == Mode::Overview {
            t.last_key_view = Some(next);
        } else if old.primary() == Mode::Overview {
            t.last_key_view = Some(old);
        }
        t.mode = next;
        if next == Mode::Overview {
            t.last_target = Some(self.target.clone());
            let mut from_controls = old == Mode::Controls;
            if let Some(saved) = t.key_list_return.take() {
                t.controls.pick = saved.controls;
                t.controls.active = saved.active;
                if let ReturnRows::All { scroll, keys, focus } = saved.source {
                    t.group = keys;
                    t.controls.focus = focus;
                    t.scroll = scroll;
                    return Some(t.group_count());
                }
                from_controls = true;
            }
            if from_controls && !t.controls.pick.is_empty() {
                // A new event selection replaces any previously hidden bone
                // selection. Make the selected rows visible before editing.
                self.sel.clear();
                let lanes = self.sheet_lanes();
                let t = &mut self.timeline;
                if t.controls.pick.keys().any(|lane| !lanes.contains(lane)) {
                    t.filter = Filter::Keys;
                    t.rows = None;
                }
                if !t.controls.pick.contains_key(&t.controls.active)
                    && let Some(&lane) = t.controls.pick.keys().next()
                {
                    t.controls.active = lane;
                }
                t.controls.focus = Some(t.controls.active);
                t.reveal_row = Some(RevealRow::Open);
                return None;
            }
            if cleared_events { self.sel.clear(); }
            t.controls.pick.clear();
            t.reveal_row = Some(if let Some(scroll) = return_scroll {
                t.scroll = scroll;
                RevealRow::Step
            } else {
                RevealRow::Open
            });
            if !self.sel.is_empty() {
                t.group.insert(self.target.clone(), self.sel.clone());
                if !matches!(t.filter, Filter::All | Filter::Keys)
                    && !self.row_targets().contains(&self.target)
                {
                    self.timeline.filter = Filter::Keys;
                    self.timeline.rows = None;
                    self.timeline.reveal_row = Some(RevealRow::Open);
                }
            }
            return None;
        }
        t.controls.pick.clear();
        if next == Mode::Controls && let Some(saved) = t.key_list_return.take() {
            t.controls.active = saved.active;
            if matches!(saved.source, ReturnRows::Controls { .. }) {
                t.controls.pick = saved.controls;
                return Some(self.time_field_count());
            }
            t.controls.pick.clone_from(&saved.controls);
            t.key_list_return = Some(saved);
        }
        if next == Mode::Graph {
            self.return_to_graph();
        }
        None
    }
    pub(crate) fn current_keys(&self) -> Group {
        if self.timeline.mode == Mode::Overview {
            Group::clone(&self.timeline.group)
        } else if self.sel.is_empty() {
            Group::new()
        } else {
            Group::from([(self.target.clone(), self.sel.clone())])
        }
    }
    fn assign(&mut self, mut chosen: Group) {
        chosen.retain(|_, set| !set.is_empty());
        if !chosen.contains_key(&self.target)
            && let Some((first, _)) = chosen.first_key_value()
        {
            self.pick_sheet(first.clone());
        }
        self.set_group(chosen);
    }
    fn pick_sheet(&mut self, target: Target) {
        self.timeline.controls.focus = None;
        if self.target != target {
            let g = self.graph;
            self.choose(target);
            self.timeline.last_target = Some(self.target.clone());
            self.graph.left = g.left;
            self.graph.span = g.span;
        }
    }
    // Changing focus within a batch must not reset a restricted preset to
    // all channels. A fresh selection on a different row uses its defaults.
    fn pick_sheet_key(&mut self, target: Target, keep_selection: bool) {
        let carry = keep_selection && self.timeline.mode == Mode::Overview
            && !self.timeline.group.is_empty() && self.target != target;
        let previous = self.axis;
        let scope = if carry { crate::ui::ease_library::preset_lanes(self, true) } else { None };
        self.pick_sheet(target);
        if let Some(mask) = scope {
            let local = mask & self.target.curve_mask();
            if local != 0 {
                let lane = self.target.curve_lane(previous).filter(|&i| local & (1 << i) != 0)
                    .unwrap_or_else(|| local.trailing_zeros() as usize);
                self.axis = crate::ui::ease_library::graph_axis(lane, previous);
            }
            self.timeline.curve_lanes = Some((self.target.clone(), mask));
        }
    }
    // Follow only the diamond the user actually picked. A control lane can
    // share its frame with a bone that is still part of a mixed selection.
    fn reveal_inline_key(&mut self, frame: u32) {
        if self.timeline.inline_plot().is_some()
            && self.timeline.controls.focus.is_none()
            && self.sel.contains(&frame)
        {
            self.reveal_selected_axis(frame);
        }
    }
    fn apply_batch(&mut self, mut output: Vec<(Target, Keys)>, mut chosen: Group) -> Result<()> {
        ensure!(!output.is_empty(), "キーを選択してください");
        if let Some(i) = output.iter().position(|(t, _)| *t == self.target) {
            output.swap(0, i);
        } else {
            self.pick_sheet(output[0].0.clone())
        }
        let before = self.replace_tracks(output);
        if let Some(end) = chosen.values().filter_map(|set| set.last()).copied().max() {
            self.extend(end)
        }
        chosen.retain(|_, s| !s.is_empty());
        self.set_group(chosen);
        self.commit(before);
        Ok(())
    }
    // A transform can affect only a subset of a multi-row selection. Keep
    // the active row even if its values were unchanged or it was filtered
    // out, and keep both selections for the corresponding undo and redo.
    // A curve preset changes no key times. Keep the complete selection, including
    // discrete controls, unless the caller supplies a replacement selection.
    fn apply_transform_batch(&mut self, output: Vec<(Target, Keys)>, chosen: Option<Group>) -> Result<()> {
        ensure!(!output.is_empty(), "キーを選択してください");
        let interpolation = chosen.is_none();
        let prior_id = self.changed;
        let prior = (self.timeline.mode == Mode::Overview).then(|| self.sheet_pick());
        let mut before = self.snapshot_tracks(std::iter::empty());
        before.view_target = Some(self.target.clone());
        for (target, keys) in output {
            // The corrected track already owns a fresh vector. Move the old
            // one into history instead of cloning it a second time.
            let original = match (&target, keys) {
                (Target::Camera, Keys::Camera(next)) => {
                    Some(Keys::Camera(std::mem::replace(&mut self.scene.camera, next)))
                }
                (Target::Bone(i, name), Keys::Bone(next)) => self.scene.actors.get_mut(*i)
                    .and_then(|actor| actor.motion.bones.get_mut(name))
                    .map(|lane| Keys::Bone(std::mem::replace(lane, next))),
                (Target::Face(i, name), Keys::Face(next)) => self.scene.actors.get_mut(*i)
                    .and_then(|actor| actor.motion.faces.get_mut(name))
                    .map(|lane| Keys::Face(std::mem::replace(lane, next))),
                (Target::Accessory(i), Keys::Accessory(next)) => self.scene.actors.get_mut(*i)
                    .map(|a| Keys::Accessory(std::mem::replace(&mut a.accessory, next))),
                _ => None,
            };
            let Some(original) = original else {
                for (t, original) in before.channels { t.write(&mut self.scene, original); }
                anyhow::bail!("編集対象のトラックが変わりました。対象を選び直してください");
            };
            before.channels.push((target, original));
        }
        if let Some(chosen) = chosen {
            if prior.is_some() {
                self.timeline.controls.pick.clear();
                self.timeline.controls.focus = None;
            }
            self.set_group(chosen);
        }
        if prior.is_some() {
            self.timeline.last_target = Some(self.target.clone());
        }
        before.graph_selection = Some(self.sel.clone());
        self.commit_keys(before);
        if interpolation { self.describe_edit(prior_id, crate::edit::HistoryAction::Interpolation); }
        self.remember_retimed_pick(prior_id, prior);
        Ok(())
    }
    pub(crate) fn time_field_count(&self) -> usize {
        // This runs on every transport redraw. Don't clone tracks or key sets.
        let controls = || {
            self.timeline
                .controls
                .pick
                .values()
                .map(|s| s.len())
                .sum::<usize>()
        };
        match self.timeline.mode {
            Mode::Overview => {
                self.timeline.group.values().map(|s| s.len()).sum::<usize>() + controls()
            }
            Mode::Controls => controls(),
            Mode::Expressions if !self.lyrics.mixing && !self.timeline.expression_detail
                && self.timeline.expression_lane.is_some_and(|i|self.active_morph(i)) && self.sel.len()==1 => 1,
            Mode::Clips | Mode::Expressions => 0,
            Mode::Graph | Mode::Axes => self.sel.len(),
        }
    }
    pub(crate) fn placement_pick(
        &self, clip: &crate::clips::StudioClip, duplicate: bool, before: &mut crate::edit::Edit,
    ) -> Option<PlacementPick> {
        let overview = match self.timeline.mode {
            Mode::Overview | Mode::Controls => true,
            Mode::Graph | Mode::Axes => false,
            Mode::Clips | Mode::Expressions => return None,
        };
        let lane = clip.lanes.iter().position(|l| l.target(clip.actor) == self.target).unwrap_or(0);
        let target = clip.lanes.get(lane)?.target(clip.actor);
        // Only the overview can operate on more than one row. Use each
        // lane's actual key times, not every existing key in the clip span.
        let keys: Group = clip.lanes.iter().enumerate()
            .filter(|(i, _)| overview || *i == lane)
            .map(|(_, l)| {
                let frames = (0..l.len()).filter_map(|i| l.frame(i)).map(|f| clip.start + f);
                (l.target(clip.actor), frames.collect())
            }).collect();
        before.view_target = Some(self.target.clone());
        if target != self.target {
            before.placed_track = Some(Box::new((target.clone(), Self::default_axis(&target))));
        }
        before.graph_selection = keys.get(&target).cloned();
        Some(PlacementPick {
            lane, target, keys, range: (clip.start, clip.end()),
            frame: if duplicate { self.frame.clamp(clip.start, clip.end()) } else { clip.cursor() },
            prior_id: self.changed,
            prior: overview.then(|| self.sheet_pick()),
        })
    }
    pub(crate) fn reveal_placement(&mut self, mut pick: PlacementPick) {
        let (left, span) = (self.graph.left, self.graph.span);
        self.timeline.clear_key_pick();
        if self.timeline.mode == Mode::Controls {
            self.switch_timeline_view(Mode::Overview);
        }
        if self.target != pick.target {
            self.choose(pick.target);
            if self.timeline.mode == Mode::Axes {
                self.timeline.scroll = 0;
            }
        }
        self.sync_timeline_actor();
        self.timeline.last_target = Some(self.target.clone());
        if self.timeline.mode == Mode::Overview {
            if !matches!(self.timeline.filter, Filter::All | Filter::Keys)
                && self.row_targets().iter().filter(|t| pick.keys.contains_key(*t)).count() != pick.keys.len()
            {
                self.timeline.filter = Filter::Keys;
            }
            self.set_group(pick.keys);
            self.timeline.reveal_row = Some(RevealRow::Focus);
            self.remember_retimed_pick(pick.prior_id, pick.prior);
        } else {
            self.sel = pick.keys.remove(&self.target).unwrap_or_default();
        }
        self.seek(pick.frame);
        let (first, last) = pick.range;
        self.graph.left = left;
        self.graph.span = span;
        reveal_time_window(&mut self.graph, first, last);
        self.reveal_pasted_keys();
    }
    fn sheet_pick(&self) -> SheetPick {
        SheetPick {
            overview_scroll: (self.timeline.mode == Mode::Overview).then_some(self.timeline.scroll),
            focus: self.timeline.controls.focus,
            active: self.timeline.controls.active,
            keys: self.timeline.group.clone(),
            controls: self.timeline.controls.pick.clone(),
        }
    }
    pub(crate) fn restore_retimed_pick(&mut self, id: u64, redo: bool) -> usize {
        let overview = self.timeline.mode == Mode::Overview;
        let Some(pair) = self.timeline.retimed_picks.get(&id) else {
            // Standalone graph edits restore only the channel selection.
            // Reconcile it now, before the next Delete or sync_graph_pick
            // during paint can act on a track excluded from the current list.
            if !overview || self.sel.is_empty() { return 0; }
            self.cache_rows();
            let hidden = if self.sheet_row_filtered(None) {
                let count = self.sel.len();
                self.sel.clear();
                count
            } else {
                self.timeline.reveal_row = Some(RevealRow::Focus);
                0
            };
            self.sync_graph_pick();
            return hidden;
        };
        let mut pick = if redo { pair.1.clone() } else { pair.0.clone() };
        // The user may have narrowed the list since making this edit. Don't
        // silently select a filtered-out row for the next move or deletion.
        let filter = self.timeline.filter;
        let mut hidden = 0;
        if (overview || pick.overview_scroll.is_some()) && !matches!(filter, Filter::All | Filter::Keys) {
            // The standalone Controls view has no overview scroll offset.
            // It still needs the current filter when undoing in the list.
            if !pick.keys.is_empty() {
                let visible: std::collections::HashSet<_> = self.filter_targets(filter).into_iter().collect();
                if pick.keys.keys().any(|t| !visible.contains(t)) {
                    pick.keys.retain(|t, keys| {
                        let show = visible.contains(t);
                        if !show { hidden += keys.len(); }
                        show
                    });
                }
            }
            let lanes = self.filter_lanes(filter);
            pick.controls.retain(|lane, keys| {
                let show = lanes.contains(lane);
                if !show { hidden += keys.len(); }
                show
            });
            pick.focus = pick.focus.filter(|lane| lanes.contains(lane));
        }
        self.timeline.group = pick.keys;
        self.timeline.controls.pick = pick.controls;
        self.timeline.controls.active = pick.active;
        self.timeline.controls.focus = pick.focus;
        // The restored selection belongs to this track. Don't let the next
        // paint treat the change back from a different row as a new click.
        self.timeline.last_target = Some(self.target.clone());
        if overview {
            self.sel = self.timeline.group.get(&self.target).cloned().unwrap_or_default();
            if pick.overview_scroll.is_none() && !self.timeline.controls.pick.is_empty() {
                let controls = &mut self.timeline.controls;
                if !controls.pick.contains_key(&controls.active) {
                    controls.active = *controls.pick.keys().next().unwrap();
                }
                controls.focus = Some(controls.active);
            }
            self.timeline.reveal_row = Some(RevealRow::Focus);
        } else if let Some(scroll) = pick.overview_scroll {
            // Undo from the dedicated graph must restore the list as well,
            // without making its other tracks editable in this view.
            let controls = self.timeline.mode == Mode::Controls;
            if matches!(self.timeline.mode, Mode::Graph | Mode::Axes) {
                self.sel = self.timeline.group.get(&self.target).cloned().unwrap_or_default();
            }
            self.save_key_list_return(Some(scroll));
            if controls && let Some(saved) = &self.timeline.key_list_return {
                self.timeline.controls.pick.clone_from(&saved.controls);
            }
        }
        if overview { hidden } else { 0 }
    }
    pub(crate) fn fit_keys_to_playback(&mut self) -> Result<()> {
        let en = self.english_ui;
        let (a, b) = self.sheet_limits().filter(|&(a, b)| a < b).context(if en {
            "Select keys at two or more times"
        } else {
            "異なる時刻のキーを2つ以上選択してください"
        })?;
        let (to, end) = (self.start, self.last);
        if to >= end {
            anyhow::bail!(if en { "Choose a playback range of at least two frames" }
                else { "再生範囲を2フレーム以上に広げてください" });
        }
        if (a, b) == (to, end) {
            anyhow::bail!(if en { "The selected keys already span the playback range" }
                else { "選択キーの両端は再生範囲と一致しています" });
        }
        let span = (end - to) as u64;
        let length = (b - a) as u64;
        self.remap_group(|f| {
            let offset = f.checked_sub(a)? as u64;
            Some(to + ((offset * span + length / 2) / length) as u32)
        })?;
        // Keep all transformed keys selected, even when the playhead used
        // to sit between them. Scrubbing here would select only the first.
        self.reveal_retimed_start(to);
        Ok(())
    }
    /// Move the playhead without replacing a multi-row selection or changing zoom.
    fn reveal_retimed_start(&mut self, first: u32) {
        self.seek(first);
        let frame = self.frame as f32;
        if !(self.graph.left..=self.graph.left + self.graph.span).contains(&frame) {
            self.graph.left = frame - self.graph.span * 0.45;
        }
        self.reveal_transport_value();
    }
    fn nudge_range(&self, delta: i32) -> Result<(u32, u32)> {
        let en = self.english_ui;
        let (first, last) = self.sheet_limits().filter(|_| self.time_field_count() > 0).context(if en {
            "Select keys to move"
        } else {
            "移動するキーを選択してください"
        })?;
        ensure!(!self.mmd_keys || first != 0, if en {
            "Frame 0 is locked. Deselect its keys before moving the others."
        } else {
            "0 F は固定です。ほかのキーを動かすには 0 F を選択から外してください"
        });
        let to = first.checked_add_signed(delta).context(if en {
            "Cannot move keys before frame 0"
        } else {
            "0 F より前には移動できません"
        })?;
        let end = last.checked_add_signed(delta).filter(|&v| v <= LIMIT).context(if en {
            "Cannot move keys past frame 1,000,000"
        } else {
            "1,000,000 F を超える位置には移動できません"
        })?;
        Ok((to, end))
    }
    pub(crate) fn nudge_selection(&mut self, delta: i32) -> Result<()> {
        let (to, _) = self.nudge_range(delta)?;
        self.move_keys_by(to, delta)
    }
    pub(crate) fn move_keys_by(&mut self, to: u32, delta: i32) -> Result<()> {
        self.remap_tracks(|f| f.checked_add_signed(delta), Some(delta))?;
        self.reveal_retimed_start(to);
        Ok(())
    }
    fn remember_retimed_pick(&mut self, prior_id: u64, prior: Option<SheetPick>) {
        if self.changed != prior_id
            && let Some(before) = prior
        {
            let after = self.sheet_pick();
            let entries = &mut self.timeline.retimed_picks;
            entries.insert(self.changed, (before, after));
            while entries.len() > crate::edit::HISTORY_LIMIT {
                entries.pop_first();
            }
        }
    }
    pub(crate) fn remap_group(&mut self, remap: impl Fn(u32) -> Option<u32>) -> Result<()> {
        self.remap_tracks(remap, None)
    }
    pub(crate) fn reverse_group(&mut self) -> Result<()> {
        let (a, b) = self.sheet_limits().filter(|(a, b)| a < b)
            .context("異なる時刻のキーを選択してください")?;
        self.remap_edited_tracks(|f| (a + b).checked_sub(f), None, None, Some((a, b)))
    }
    pub(crate) fn scale_graph_values(&mut self,axis:usize,upper:bool,by:f32)->Result<()> {
        ensure!(self.timeline.mode==Mode::Graph && axis==self.axis && self.sel.len()>=2
            && by.is_finite(),"高さを変えるキーを選び直してください");
        if by==0.{return Ok(())}
        let mut keys=self.keys();
        let (lo,hi)=keys.selected_limits(&self.sel,axis).filter(|(lo,hi)|hi-lo>1e-6)
            .context(if self.english_ui{"Select keys with different values."}else{"値の異なるキーを選択してください"})?;
        let before=self.snapshot();
        let origin=if upper{lo}else{hi};
        let ratio=1.+by/if upper{hi-lo}else{lo-hi};
        keys.transform_values(&self.sel,axis,|n|origin+(n-origin)*ratio)
            .context("値の範囲を確認してください")?;
        self.target.write(&mut self.scene,keys);
        self.commit_keys(before);
        Ok(())
    }
    // The key at a frame owns all of its axes. A time edit translates the
    // whole key, while a vertical edit applies only to the grabbed axis.
    pub(crate) fn drag_graph_keys(&mut self, axis:usize, frame:u32, delta:i32, value:f32) -> Result<()> {
        ensure!(self.timeline.mode==Mode::Graph && self.axis==axis && self.sel.contains(&frame)
            && axis<self.target.labels().len() && value.is_finite(), "キーを選び直してください");
        let mut keys=self.keys();
        let change=value-self.target.values_at(&self.scene,frame)[axis];
        ensure!(change.is_finite(),"変更後の値を確認してください");
        if delta==0 {
            if change==0.{return Ok(())}
            let before=self.snapshot();
            keys.transform_values(&self.sel,axis,|n|n+change).context("値の範囲を確認してください")?;
            self.target.write(&mut self.scene,keys);
            self.commit_keys(before);
            return Ok(())
        }
        let (to,_)=self.nudge_range(delta)?;
        self.remap_edited_tracks(|f|f.checked_add_signed(delta),Some(delta),Some((axis,change)),None)?;
        self.reveal_retimed_start(to);
        Ok(())
    }
    fn remap_tracks(&mut self, remap: impl Fn(u32) -> Option<u32>, translation: Option<i32>) -> Result<()> {
        self.remap_edited_tracks(remap,translation,None,None)
    }
    fn remap_edited_tracks(
        &mut self, remap: impl Fn(u32) -> Option<u32>, translation: Option<i32>,
        adjustment: Option<(usize,f32)>, reverse: Option<(u32,u32)>,
    ) -> Result<()> {
        if self.timeline.mode == Mode::Controls {
            return self.remap_controls(remap, false, translation.is_some());
        }
        let prior_id = self.changed;
        let original_span = self.sheet_limits();
        let events = self.plan_sheet_events(&remap, false, None, translation.is_some())?;
        let prior = (self.timeline.mode == Mode::Overview).then(|| self.sheet_pick());
        let single;
        let group = match &prior {
            Some(saved) => &*saved.keys,
            None => {
                single = self.current_keys();
                &single
            }
        };
        ensure!(
            !self.mmd_keys || !group.values().any(|v| v.contains(&0)) || remap(0) == Some(0),
            "MMD 操作では 0 F のキーは上書きのみ可能です"
        );
        if events.is_empty() && let Some(delta) = translation && self.translate_motion_pick(group,delta,adjustment)? {
            let shifted: Group = group.iter().map(|(target,frames)| (target.clone(),
                frames.iter().filter_map(|f| f.checked_add_signed(delta)).collect())).collect();
            if self.timeline.mode == Mode::Overview { self.set_group(shifted); }
            else { self.sel = shifted.get(&self.target).cloned().unwrap_or_default(); }
            self.remember_retimed_pick(prior_id,prior);
            return Ok(());
        }
        let mut changed = Vec::with_capacity(group.len());
        let mut selection = Group::new();
        let mut flags = Vec::new();
        for (target, frames) in group {
            let mut next = target.read(&self.scene);
            if let Some((axis,offset))=adjustment && *target==self.target{
                next.transform_values(frames,axis,|n|n+offset).context("値の範囲を確認してください")?;
            }
            // An individual clip key may not overwrite original animation
            // outside that clip, or vice versa. A whole clip moved above
            // already preserves and restores its covered keys.
            if translation!=Some(0) {
                for band in self.clip_bands(target).into_iter().filter(|b|!b.editing_base) {
                    let inside=|n:u32|n>=band.lo&&n<=band.hi;
                    ensure!(frames.iter().all(|&f|remap(f).is_some_and(|dst|inside(f)==inside(dst))),
                        if self.english_ui{"Keep individual keys in the same source. Move the clip to change its range."}
                        else{"キーだけをクリップの境界を越えて移動することはできません。範囲を変えるにはクリップを移動してください"});
                }
            }
            let replaced = next.overwritten(frames, translation.unwrap_or(0));
            if !replaced.is_empty() { next.remove(&replaced); }
            if let Some((from, to)) = reverse {
                next.reverse_selected_curves(frames, from, to);
            }
            let shifted = next.retime_checked(frames, &remap).map_err(|err| {
                use crate::track::RetimeError::*;
                let track = self.sheet_track_title(target);
                let msg = match (err, self.english_ui) {
                    (Overlap(f), _) => self.shift_overlap(&track, f),
                    (MissingKey(f), false) => format!("「{track}」の {f} F にキーがありません。選択し直してください"),
                    (MissingKey(f), true) => format!("No key on {track} at {f} F. Select the keys again."),
                    (OutOfRange, false) => format!("「{track}」のキーが 0 ～ {LIMIT} F の範囲を超えます"),
                    (OutOfRange, true) => format!("Keep keys on {track} between 0 and {LIMIT} F."),
                };
                anyhow::anyhow!(msg)
            })?;
            let values = self.bone_flags(target);
            if !values.is_empty() {
                flags.push((
                    target.clone(),
                    values
                        .iter()
                        .filter_map(|f| {
                            if replaced.contains(f) { None } else if frames.contains(f) {
                                remap(*f)
                            } else {
                                Some(*f)
                            }
                        })
                        .collect(),
                ));
            }
            selection.insert(target.clone(), shifted);
            changed.push((target.clone(), next));
        }
        ensure!(!changed.is_empty() || !events.is_empty(), "キーを選択してください");
        if !self.clips.is_empty() && !changed.is_empty() {
            self.map_clip_times(|t, f| {
                if group.get(t).is_some_and(|set| set.contains(&f)) {
                    remap(f)
                } else if selection.get(t).is_some_and(|set| set.contains(&f)) {
                    None
                } else {
                    Some(f)
                }
            });
        }
        self.apply_sheet_batch(changed, selection, events)?;
        for (t, next) in flags {
            self.record_flags(&t, next)
        }
        self.describe_retime(prior_id, original_span);
        self.remember_retimed_pick(prior_id, prior);
        Ok(())
    }
    // WPF's Copy and Delete accept an unselected key exactly under the
    // playhead in a single-channel view. Never infer a row in the sheet.
    pub(crate) fn using_playhead_key(&self) -> bool {
        matches!(self.timeline.mode, Mode::Graph | Mode::Axes)
            && self.sel.is_empty()
            && self.target.has_key(&self.scene, self.frame)
    }
    fn copy_delete_keys(&self) -> Group {
        if self.using_playhead_key() {
            return Group::from([(self.target.clone(), Selection::from([self.frame]))]);
        }
        self.current_keys()
    }
    pub(crate) fn delete_keys(&mut self) -> Result<String> {
        let mode = self.timeline.mode;
        let en = self.english_ui;
        let prior_id = self.changed;
        let previous = matches!(mode, Mode::Controls | Mode::Overview).then(|| self.sheet_pick());
        let mut total = self.time_field_count();
        if mode == Mode::Controls {
            self.control_cmd(&Cmd::Delete)?;
        } else {
            let group = self.copy_delete_keys();
            ensure!(!group.is_empty() || self.sheet_limits().is_some(), if en {
                "Select keys to delete"
            } else {
                "削除するキーを選択してください"
            });
            if mode != Mode::Overview {
                total = group.values().map(Selection::len).sum();
            }
            let events = self.plan_sheet_events(Some, true, None, false)?;
            let mut changed = Vec::new();
            let mut flags = Vec::new();
            let mut kept = Group::new();
            for (target, mut frames) in group {
                if self.mmd_keys && frames.remove(&0) {
                    kept.insert(target.clone(), Selection::from([0]));
                }
                if frames.is_empty() {
                    continue;
                }
                let mut keys = target.read(&self.scene);
                keys.remove(&frames);
                let prev = self.bone_flags(&target);
                if !prev.is_empty() {
                    flags.push((
                        target.clone(),
                        prev.iter().copied().filter(|f| !frames.contains(f)).collect(),
                    ));
                }
                changed.push((target, keys));
            }
            ensure!(!changed.is_empty() || !events.is_empty(), if en {
                "Frame 0 can be overwritten but not deleted in MMD mode."
            } else {
                "MMD 操作では 0 F のキーは上書きのみ可能です"
            });
            self.apply_sheet_batch(changed, kept, events)?;
            for (target, next) in flags {
                self.record_flags(&target, next);
            }
        }
        // The delete plans keep only MMD's locked frame-zero keys selected.
        // Report those separately, then clear the selection as in WPF.
        let locked = self.time_field_count();
        let removed = total.saturating_sub(locked);
        self.set_group(Group::new());
        if matches!(mode, Mode::Controls | Mode::Overview) {
            self.timeline.controls.pick.clear();
        }
        self.remember_retimed_pick(prior_id, previous);
        Ok(match (en, locked) {
            (false, 0) => format!("{removed} キーを削除しました"),
            (false, _) => format!("{removed} キーを削除し、0 F の {locked} キーを残しました"),
            (true, _) => {
                let unit = if removed == 1 { "key" } else { "keys" };
                if locked == 0 {
                    format!("Deleted {removed} {unit}")
                } else {
                    format!("Deleted {removed} {unit}. Kept {locked} at frame 0.")
                }
            }
        })
    }
    pub(crate) fn copy_group(&mut self) -> Result<usize> {
        let group = self.copy_delete_keys();
        let controls = if self.timeline.mode == Mode::Overview {
            self.timeline
                .controls
                .pick
                .values()
                .map(Selection::len)
                .sum::<usize>()
        } else {
            0
        };
        ensure!(!group.is_empty() || controls > 0, "キーを選択してください");
        if controls > 0 {
            self.control_cmd(&Cmd::Copy)?;
        } else {
            self.clear_copied_events();
        }
        self.timeline.copied_flags = group
            .iter()
            .filter_map(|(t, set)| {
                let frames: Selection = self
                    .bone_flags(t)
                    .iter()
                    .copied()
                    .filter(|f| set.contains(f))
                    .collect();
                (!frames.is_empty()).then(|| (t.clone(), frames))
            })
            .collect();
        let count = group.values().map(Selection::len).sum::<usize>() + controls;
        self.timeline.copied = group
            .into_iter()
            .map(|(target, frames)| {
                let keys = target.read_selected(&self.scene, &frames);
                (target, keys, frames)
            })
            .collect();
        Ok(count)
    }
    pub(crate) fn paste_group(&mut self, at: u32) -> Result<()> {
        self.paste_named(at, false)
    }
    fn paste_summary(&self, at: u32) -> Result<(u32, usize, usize)> {
        self.paste_summary_for(at, &self.timeline.copied, &self.timeline.controls.copied)
    }
    fn paste_summary_for(&self, at: u32, copied: &[(Target, Keys, Selection)], events: &control::Events)
        -> Result<(u32, usize, usize)>
    {
        let first = copied
            .iter()
            .filter_map(|(_, _, frames)| frames.first().copied())
            .chain(events.values().filter_map(|row| row.keys().next().copied()))
            .min()
            .context("キーをコピーしてください")?;
        let (mut last, mut count, mut overlaps) = self.event_summary(events, at, first)?;
        for (t, _, frames) in copied {
            let end = at + frames.last().copied().unwrap_or(first) - first;
            ensure!(end <= LIMIT, "貼り付け後の時刻が上限を超えます");
            last = last.max(end);
            count += frames.len();
            overlaps += t.count_selected_at(&self.scene, frames, first, at);
        }
        Ok((last, count, overlaps))
    }
    fn paste_named(&mut self, at: u32, overwrite: bool) -> Result<()> {
        ensure!(
            !self.has_drafts(),
            "編集中のポーズや表情を登録または破棄してください"
        );
        let first = self
            .timeline
            .copied
            .iter()
            .filter_map(|(_, _, frames)| frames.first().copied())
            .chain(self.first_copied_event())
            .min()
            .context("コピーしたキーがありません")?;
        let events = self.plan_paste_events(at, first, overwrite)?;
        let sources = &self.timeline.copied;
        let mut changed = Vec::new();
        let mut selection = Group::new();
        let mut flags = Vec::new();
        for (t, source, frames) in sources {
            let target = t.clone();
            ensure!(
                !selection.contains_key(&target),
                "貼り付け先が重複しています"
            );
            let mut next = target.read(&self.scene);
            let offset = frames.first().unwrap() - first;
            if overwrite {
                let to = frames
                    .iter()
                    .map(|f| at + *f - first)
                    .collect::<Selection>();
                next.remove(&to);
            }
            let inserted = next.paste(source, frames, at + offset);
            ensure!(
                !inserted.is_empty(),
                "空いているフレームを指定してください   {}",
                self.display_target(&target)
            );
            if matches!(target, Target::Bone(..)) {
                let mut next = self.bone_flags(&target).to_vec();
                if overwrite {
                    next.retain(|f| !inserted.contains(f));
                }
                if let Some(source_flags) = self.timeline.copied_flags.get(t) {
                    next.extend(source_flags.iter().map(|f| at + *f - first));
                }
                flags.push((target.clone(), next));
            }
            selection.insert(target.clone(), inserted);
            changed.push((target, next))
        }
        // Resolve every destination and conflict before changing the visible
        // editor. A cancelled paste must leave its original selection intact.
        let only_events = changed.is_empty() && !events.is_empty();
        let event_lane = self.copied_event_lanes().next();
        let prior_id = self.changed;
        let previous = matches!(self.timeline.mode, Mode::Overview | Mode::Controls)
            .then(|| self.sheet_pick());
        if only_events && self.timeline.mode != Mode::Overview {
            self.timeline.mode = Mode::Controls;
        } else if changed.len() > 1 || !events.is_empty()
            || !matches!(self.timeline.mode, Mode::Graph | Mode::Axes | Mode::Overview)
        {
            self.timeline.mode = Mode::Overview;
        }
        self.apply_sheet_batch(changed, selection, events)?;
        self.timeline.controls.focus = None;
        if let Some(lane) = event_lane.filter(|_| only_events) {
            self.timeline.controls.active = lane;
            if self.timeline.mode == Mode::Overview {
                self.sheet_focus(lane);
            }
        }
        if self.timeline.mode == Mode::Overview {
            self.timeline.rows = None;
            let mut rows = self.row_targets();
            let mut lanes = self.sheet_lanes();
            if rows.iter().filter(|row| self.timeline.group.contains_key(*row)).count() < self.timeline.group.len()
                || self.timeline.controls.pick.keys().any(|lane| !lanes.contains(lane))
            {
                self.timeline.filter = if only_events { Filter::Events } else { Filter::Keys };
                rows = self.row_targets();
                lanes = self.sheet_lanes();
            }
            if let Some(index) = (0..rows.len() + lanes.len()).find(|&i| {
                let (target, lane) = split_row(&rows, &lanes, i);
                if only_events { lane == event_lane } else { target == Some(&self.target) }
            }) {
                self.timeline.scroll = index.saturating_sub(2);
            }
        }
        self.remember_retimed_pick(prior_id, previous);
        for (t, next) in flags {
            self.record_flags(&t, next)
        }
        self.reveal_pasted_keys();
        Ok(())
    }
    fn transport_lane(&self) -> Option<control::Lane> {
        match self.timeline.mode {
            Mode::Overview => self.timeline.controls.focus,
            Mode::Controls => Some(self.timeline.controls.active),
            _ => None,
        }
    }
    pub(crate) fn control_row_active(&self) -> bool {
        self.transport_lane().is_some()
    }
    // A row scrolled out of view can be revealed. A row excluded by a filter
    // cannot, even when it is still the target in the inspector or viewport.
    pub(crate) fn transport_row_filtered(&self) -> bool {
        self.sheet_row_filtered(self.timeline.controls.focus)
    }
    fn sheet_row_filtered(&self, lane: Option<control::Lane>) -> bool {
        let t = &self.timeline;
        if t.mode != Mode::Overview || t.filter == Filter::All { return false; }
        if let Some(rows) = t.rows.as_ref().filter(|rows| rows.matches(self)) {
            return rows.track_row(&self.target, lane).is_none();
        }
        // Commands can arrive between a change of filter or target and paint.
        if let Some(lane) = lane { return !self.sheet_lanes().contains(&lane); }
        !self.row_targets().contains(&self.target)
    }
    pub(crate) fn next_transport_key(&self, next: bool) -> Option<u32> {
        self.adjacent_key_at(self.frame, next)
    }
    fn adjacent_key_at(&self, at: u32, next: bool) -> Option<u32> {
        if let Some(lane) = self.transport_lane() {
            lane.key_at(self, at, Some(next))
        } else {
            self.target.adjacent(&self.scene, at, next)
        }
    }
    // The time field and the actual jump must look at the same track.
    // A key on another row at this frame does not count as a hit.
    fn transport_pick_at(&self, frame: u32) -> TransportPick {
        if matches!(self.timeline.mode, Mode::Expressions | Mode::Clips) || self.transport_row_filtered() {
            return TransportPick::Keep;
        }
        match self.transport_lane() {
            Some(lane) if lane.key_at(self, frame, None).is_some() => TransportPick::Control(lane),
            None if self.target.has_key(&self.scene, frame) => TransportPick::Track,
            _ => TransportPick::Clear,
        }
    }
    pub(crate) fn select_transport_key(&mut self) {
        let pick = self.transport_pick_at(self.frame);
        if matches!(pick, TransportPick::Keep) { return; }
        self.timeline.controls.pick.clear();
        self.timeline.group.clear();
        self.sel.clear();
        if let TransportPick::Control(lane) = pick {
            self.timeline.controls.pick.insert(lane, [self.frame].into());
        } else if matches!(pick, TransportPick::Track) {
            self.sel.insert(self.frame);
            if self.timeline.mode == Mode::Overview {
                self.timeline.group.insert(self.target.clone(), self.sel.clone());
            }
        }
        if self.timeline.mode == Mode::Overview && self.time_field_count() != 0 {
            self.timeline.reveal_row = Some(RevealRow::Step);
        }
    }
}

pub(crate) fn opposite(name: &str) -> String {
    if let Some(base) = name.strip_prefix('左') {
        return format!("右{base}");
    }
    if let Some(base) = name.strip_prefix('右') {
        return format!("左{base}");
    }
    for (left, right) in [(".L", ".R"), ("_L", "_R"), (".l", ".r"), ("_l", "_r")] {
        if let Some(base) = name.strip_suffix(left) {
            return format!("{base}{right}");
        }
        if let Some(base) = name.strip_suffix(right) {
            return format!("{base}{left}");
        }
    }
    name.to_string()
}

/// One-shot playback may include context around a single column. Setting
/// the project work area still requires two distinct, explicit times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyAudition {
    pub span: (u32, u32),
    pub around: bool,
}

impl Document {
    pub(crate) fn key_audition(&self) -> Option<KeyAudition> {
        self.shifted_key_audition(0)
    }
    // Apply the pending offset before clipping the handles. Shifting a
    // previously clipped preview would lose frames near the end or zero.
    pub(crate) fn shifted_key_audition(&self, delta: i32) -> Option<KeyAudition> {
        if matches!(self.timeline.mode, Mode::Expressions | Mode::Clips) { return None; }
        let (first, last) = self.sheet_limits()?;
        if last > self.scene.end || self.scene.end == 0 { return None; }
        let (first, last) = (first.checked_add_signed(delta)?, last.checked_add_signed(delta)?);
        let around = first == last;
        let span = if around {
            (first.saturating_sub(15), last.saturating_add(15).min(self.scene.end))
        } else {
            (first, last)
        };
        Some(KeyAudition { span, around })
    }
    // Shared by the idle playback preparation and the actual command. A
    // draft expression needs live sampling and is handled by the command.
    pub(crate) fn selected_timeline_span(&self, tab: usize) -> Option<(u32, u32)> {
        match self.timeline.mode {
            Mode::Expressions => None,
            Mode::Clips => self.selected_performance_span(),
            _ => self.sheet_limits().or_else(|| {
                if tab == 2 && self.face_controls.lyrics {
                    self.current_lyrics().map(|(_, r)| (r.start, r.end))
                } else {
                    None
                }
            }),
        }
    }
    // A single key gets up to 15 frames of context on either side only
    // for one-shot playback. Setting the work area still needs two times.
    pub(crate) fn selection_audition_span(&self, tab: usize, lyrics: &str) -> Result<(u32, u32)> {
        if let Some(keys) = self.key_audition() { return Ok(keys.span); }
        self.selected_playback_span(tab, lyrics)
    }
    /// The transport menu, the Frame menu and Play Selection must agree even
    /// when the focused row is only one part of a multi-row selection.
    pub(crate) fn selected_playback_span(&self, tab: usize, lyrics: &str) -> Result<(u32, u32)> {
        let (lo, hi) = if self.timeline.mode == Mode::Expressions {
            // A graph selection remains available after switching back to the
            // graph. It must not become a fallback for an empty expression.
            if self.lyrics.mixing {
                self.clip_state
                    .draft
                    .as_ref()
                    .filter(|c| c.actor == self.actor && c.envelope && !c.lanes.is_empty())
                    .map(|c| (c.start, c.end()))
                    .context(if self.english_ui { "Add an expression or select one you have saved." }
                        else { "表情を追加するか、登録した表情を選択してください" })?
            } else {
                self.timing_draft(lyrics)
                    .filter(|r| r.actor == self.actor && !r.notes.is_empty())
                    .map(|r| (r.start, r.end))
                    .context(if self.english_ui { "Enter a reading and choose Show sounds." }
                        else { "読みを入力して「確定」を押してください" })?
            }
        } else {
            self.selected_timeline_span(tab).context(match (self.timeline.mode, self.english_ui) {
                (Mode::Clips, false) => "クリップを選ぶか、再生する範囲を指定してください。",
                (Mode::Clips, true) => "Select a clip or mark a range to play.",
                (_, false) => "タイムラインでキーを選択してください。",
                (_, true) => "Select a key on the timeline.",
            })?
        };
        if hi > self.scene.end && matches!(self.timeline.mode, Mode::Clips | Mode::Expressions) {
            anyhow::bail!(if self.english_ui {
                format!("Selection ends at {hi} F. Place the clip first or select within 0 – {} F.", self.scene.end)
            } else {
                format!("区間の終了は {hi} F です。先に配置するか、0 ～ {} F の範囲を指定してください", self.scene.end)
            });
        }
        ensure!(
            lo < hi && hi <= self.scene.end,
            "{}", if self.english_ui { "Select two different times within the scene." }
                else { "シーン内で異なる時刻のキーを選択してください" }
        );
        Ok((lo, hi))
    }
}

const CONTROL_CURVE_NOTICE: (&str, &str) =
    ("制御キーには補間曲線がありません", "Control keys have no interpolation curves.");

const FIXED_ACCESSORY_NOTICE: (&str, &str) = (
    "倍率と不透明度はリニア固定です。補間の対象に移動か回転を選んでください。",
    "Scale and opacity are always linear. Select a position or rotation channel for easing.",
);

const FIRST_CURVE_NOTICE: (&str, &str) = (
    "先頭キーには手前の区間がありません。次のキーを選ぶと、最初の区間を編集できます。",
    "The first key has no incoming interval. Select the next key to edit the first interval.",
);

const SINGLE_CURVE_NOTICE: (&str, &str) = (
    "補間には同じ行にもう1つキーが必要です。",
    "Add a second key on this track to edit easing.",
);

const CAMERA_NOT_SELECTED: (&str, &str) = (
    "距離・画角はカメラ専用です。カメラのキーを選ぶか、「補間」で全軸・移動・回転のいずれかを選んでください。",
    "Distance and FOV need a camera key. Select one or choose All channels, Move or Rotation in Easing.",
);

const CAMERA_FIRST_ONLY: (&str, &str) = (
    "カメラの先頭キーには手前の区間がありません。カメラの次のキーを選ぶか、「補間」で対象の軸を変更してください。",
    "The first camera key has no incoming interval. Select a later camera key or change channels in Easing.",
);

fn camera_only_lanes(lanes: Option<u8>) -> Option<u8> {
    lanes.filter(|&mask| mask != 0 && mask & !0b11_0000 == 0)
}

impl Document {
    // A control row has no curve. Its selection deliberately leaves the last
    // bone/camera in self.target so the viewport can keep its edit context.
    pub(crate) fn curve_axis_blocker(&self) -> Option<(&'static str, &'static str)> {
        self.curve_axis_blocker_at(0)
    }
    pub(crate) fn curve_axis_blocker_at(&self, shift: i32) -> Option<(&'static str, &'static str)> {
        let t = &self.timeline;
        if t.mode == Mode::Controls || (t.mode == Mode::Overview && t.group.is_empty()
            && (t.controls.focus.is_some() || !t.controls.pick.is_empty()))
        {
            return Some(CONTROL_CURVE_NOTICE);
        }
        if t.mode == Mode::Overview && !t.group.is_empty() {
            let Some(picked) = t.group.get(&self.target) else {
                return Some(("補間を編集する行のキーを選択してください", "Select a key on the track to edit."));
            };
            if self.target.curve_mask() != 0 && picked.len() == 1
                && self.target.first_is_picked(&self.scene, picked, shift)
            {
                return Some(("先頭のキーには手前の区間がありません", "The first key has no incoming interval."));
            }
        }
        None
    }
    pub(crate) fn check_curve_axis(&self) -> Result<()> {
        if let Some((ja, en)) = self.curve_axis_blocker() {
            anyhow::bail!(if self.english_ui { en } else { ja });
        }
        Ok(())
    }
    // Inspector edits stay on one track type. A selection preset (F9) can
    // affect several types, limited only by an explicit channel choice.
    fn curve_track_filter(&self, inspector: bool) -> impl Fn(&Target) -> bool {
        let mask = if inspector { lane_mask(self) } else { explicit_lanes(self).unwrap_or(u8::MAX) };
        let kind = std::mem::discriminant(&self.target);
        move |target| target.curve_mask() & mask != 0
            && (!inspector || std::mem::discriminant(target) == kind)
    }
    pub(crate) fn inspector_playback_span(&self) -> Option<(u32, u32)> {
        if self.curve_axis_blocker().is_some() || self.target.curve_lane(self.axis).is_none()
            || matches!(self.timeline.mode, Mode::Expressions | Mode::Clips)
        {
            return None;
        }
        self.curve_playback_span(true)
    }
    pub(crate) fn selected_curve_span(&self) -> Option<(u32, u32)> {
        if self.selected_curve_blocker().is_some() { return None; }
        self.curve_playback_span(false)
    }
    // A curve belongs to the key at its end. Start at the preceding key on
    // each edited track, not at the first selected diamond. Only visit the
    // endpoints, without cloning the selections or motion data for the UI.
    fn curve_playback_span(&self, inspector: bool) -> Option<(u32, u32)> {
        let per_track = |target: &Target, picked: &Selection| {
            let last = *picked.last()?;
            let (lo, first_end) = target.curve_segment(&self.scene, 0, picked)?;
            Some((lo, last.max(first_end)))
        };
        let (lo, hi) = if self.timeline.mode == Mode::Overview && !self.timeline.group.is_empty() {
            let applies = self.curve_track_filter(inspector);
            self.timeline.group.iter().filter_map(|(target, picked)| {
                if !applies(target)
                    || (picked.len() == 1 && target.first_is_picked(&self.scene, picked, 0))
                {
                    return None;
                }
                per_track(target, picked)
            }).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))?
        } else if inspector && self.sel.is_empty() {
            self.target.curve_segment(&self.scene, self.frame, &self.sel)?
        } else {
            per_track(&self.target, &self.sel)?
        };
        (lo < hi && hi <= self.scene.end).then_some((lo, hi))
    }
    pub(crate) fn commit_curve_edit(&mut self, edit: crate::edit::Edit) {
        let prior_id = self.changed;
        let pick = (self.timeline.mode == Mode::Overview).then(|| self.sheet_pick());
        self.commit_keys(edit);
        self.describe_edit(prior_id, crate::edit::HistoryAction::Interpolation);
        self.remember_retimed_pick(prior_id, pick);
    }
    // The sheet applies presets across tracks. A face can be the active row
    // while another selected track still has an editable incoming interval.
    pub(crate) fn curve_preset_blocker(&self) -> Option<(&'static str, &'static str)> {
        self.curve_preset_blocker_at(0)
    }
    // Toolbar and inspector buttons can intentionally edit the interval at
    // the playhead. Keyboard presets must only write to actual selected keys.
    pub(crate) fn selected_curve_blocker(&self) -> Option<(&'static str, &'static str)> {
        match self.timeline.mode {
            Mode::Controls => return Some(CONTROL_CURVE_NOTICE),
            Mode::Overview if self.timeline.group.is_empty() && !self.timeline.controls.pick.is_empty() =>
                return Some(CONTROL_CURVE_NOTICE),
            Mode::Expressions | Mode::Clips => return Some((
                "補間の編集は「キー一覧」か「グラフ」で行えます。",
                "Switch to Keys or Graph to edit interpolation.",
            )),
            _ if self.time_field_count() == 0 => return Some((
                "補間を変更するキーを選択してください。",
                "Select keys to change their interpolation.",
            )),
            Mode::Graph | Mode::Axes if self.sel.len() == 1 && self.target.curve_mask() != 0
                && self.target.first_is_picked(&self.scene, &self.sel, 0) => return Some((
                    "先頭キーには手前の区間がありません。2つ目以降のキーを選択してください。",
                    "The first key has no incoming interval. Select a later key.",
                )),
            _ => {}
        }
        self.curve_preset_blocker()
    }
    // Removing a camera key must not silently widen a distance/FOV edit to
    // every bone channel. Point to the channel picker, even if a bone key
    // would otherwise qualify. A camera alone has its own first-key shortcut.
    fn camera_preset_blocker(&self, lanes: Option<u8>, shift: i32) -> Option<(&'static str, &'static str)> {
        camera_only_lanes(lanes)?;
        let group = &self.timeline.group;
        let reason = match group.get(&Target::Camera) {
            None => CAMERA_NOT_SELECTED,
            Some(keys) if keys.len() == 1 && Target::Camera.first_is_picked(&self.scene, keys, shift) =>
                CAMERA_FIRST_ONLY,
            _ => return None,
        };
        group.keys().any(|t| matches!(t, Target::Bone(..) | Target::Accessory(_))).then_some(reason)
    }
    fn curve_preset_blocker_at(&self, shift: i32) -> Option<(&'static str, &'static str)> {
        let sheet = self.timeline.mode == Mode::Overview && !self.timeline.group.is_empty();
        if matches!(self.target, Target::Accessory(_)) && self.axis >= 6
            && (!sheet || explicit_lanes(self) == Some(0))
        {
            return Some(FIXED_ACCESSORY_NOTICE);
        }
        let face_only = if sheet {
            if let Some(reason) = self.camera_preset_blocker(explicit_lanes(self), shift) {
                return Some(reason);
            }
            let applies = self.curve_track_filter(false);
            let mut faces = true;
            for (target, frames) in &self.timeline.group {
                faces &= matches!(target, Target::Face(..));
                if applies(target) && frames.last().is_some_and(|&f| target.has_key(&self.scene, f)) {
                    if frames.len() > 1 || !target.first_is_picked(&self.scene, frames, shift) {
                        return None;
                    }
                    if self.timeline.group.len() == 1 && self.timeline.controls.pick.is_empty() {
                        return Some(if target.frame_count(&self.scene) == 1 {
                            SINGLE_CURVE_NOTICE
                        } else {
                            FIRST_CURVE_NOTICE
                        });
                    }
                }
            }
            faces
        } else {
            if let Some(reason) = self.curve_axis_blocker() {
                return Some(reason);
            }
            if self.has_axis_interval() {
                return None;
            }
            matches!(self.target, Target::Face(..))
        };
        Some(if face_only {
            ("表情はリニア補間です。値グラフの点を上下に動かして強さを調整できます。",
             "Face keys use linear interpolation. Drag a key up or down in the value graph to adjust its weight.")
        } else if sheet {
            ("ボーン、カメラ、アクセサリのいずれかで、2つ目以降のキーを選択してください。",
             "Select a key after the first on a bone, camera or accessory track.")
        } else if lane_mask(self) == 0 {
            ("ボーンかカメラの軸、またはアクセサリの移動か回転を選択してください。",
             "Select a bone or camera channel, or accessory position or rotation.")
        } else {
            ("補間には同じトラックに2つ以上のキーが必要です。",
             "Interpolation requires at least two keys on the same track.")
        })
    }
}

fn limits(keys: &Group) -> Option<(u32, u32)> {
    Some((
        *keys.values().filter_map(|s| s.first()).min()?,
        *keys.values().filter_map(|s| s.last()).max()?,
    ))
}

pub(crate) fn frame_window(graph: &mut Graph, first: u32, last: u32) {
    let span = (last - first).max(8) as f32;
    graph.left = first as f32 - span * 0.038;
    graph.span = span * 1.076;
}

// Keep the timeline scale and as much of the current context as possible.
// Only a selection wider than the viewport needs a new scale.
fn reveal_time_window(graph: &mut Graph, first: u32, last: u32) {
    let width = (last - first) as f32;
    let span = graph.span;
    if span <= 0. || span < width {
        frame_window(graph, first, last);
    } else {
        let margin = (span * 0.05).min((span - width) * 0.45);
        if (first as f32) < graph.left {
            graph.left = first as f32 - margin;
        } else if last as f32 > graph.left + span {
            graph.left = last as f32 + margin - span;
        }
    }
}

pub(crate) fn frame_selection(graph: &mut Graph, first: u32, last: u32) {
    // Keep short selections centred. A single key gets ten frames of
    // context on each side, plus the same framing margin as a longer span.
    let (start, span) = if first == last {
        (first as f32 - 10., 20.)
    } else {
        (first as f32, (last - first) as f32)
    };
    let pad = (span * 0.038).max(1.);
    graph.left = start - pad;
    graph.span = span + 2. * pad;
}

impl Document {
    pub(crate) fn fit_selected_graph(&mut self) {
        if let (Some(&first), Some(&last)) = (self.sel.first(), self.sel.last()) {
            frame_selection(&mut self.graph, first, last);
            self.fit_visible_graph_values();
        } else {
            frame_window(&mut self.graph, 0, self.scene.end);
            self.fit_graph_axes();
        }
    }
}

enum TransportPick { Keep, Clear, Track, Control(control::Lane) }

impl Document {
    pub(crate) fn show_selected_bone_keys(&mut self) -> Result<()> {
        let names = self.pose_selection();
        ensure!(!names.is_empty(), "ボーンを選択してください");
        self.timeline.mode = Mode::Overview;
        self.timeline.filter = Filter::Selected;
        self.timeline.selected_rows = names
            .into_iter()
            .map(|n| Target::Bone(self.actor, n))
            .collect();
        self.timeline.controls.focus = None;
        self.timeline.rows = None;
        self.timeline.scroll = 0;
        self.timeline.last_target = Some(self.target.clone());
        self.timeline.last_actor = Some(self.actor);
        self.select_frames(0, self.scene.end, true);
        if let Some((lo, hi)) = self.sheet_limits() {
            frame_selection(&mut self.graph, lo, hi);
        }
        Ok(())
    }
    fn select_frames(&mut self, lo: u32, hi: u32, rows: bool) {
        if self.timeline.mode == Mode::Controls {
            self.select_controls(lo, hi);
            return;
        }
        if self.timeline.mode != Mode::Overview {
            self.sel = self.target.select_frames(&self.scene, lo, hi, None);
            return;
        }
        let keys = self
            .row_targets()
            .into_iter()
            .filter(|t| !rows || self.timeline.selected_rows.contains(t))
            .filter_map(|t| {
                let frames = t.select_frames(&self.scene, lo, hi, None);
                (!frames.is_empty()).then_some((t, frames))
            })
            .collect();
        self.assign(keys);
        self.timeline.controls.pick.clear();
        if !rows {
            for lane in self.sheet_lanes() {
                let times = lane.select_frames(self, lo, hi, None);
                if !times.is_empty() {
                    self.timeline.controls.pick.insert(lane, times);
                }
            }
        }
    }
}

fn event_start(rows: &[Target]) -> usize {
    rows.iter().take(2).take_while(|v| matches!(v, Target::Camera | Target::Light)).count()
}

fn split_row<'a>(
    rows: &'a [Target],
    events: &[control::Lane],
    index: usize,
) -> (Option<&'a Target>, Option<control::Lane>) {
    let at = event_start(rows);
    if index < at {
        (rows.get(index), None)
    } else if let Some(&event) = events.get(index - at) {
        (None, Some(event))
    } else {
        (rows.get(index - events.len()), None)
    }
}

fn scroll_geom(h: f32, count: usize, scroll: usize) -> (f32, f32) {
    let cap = (h / ROW).floor().max(1.) as usize;
    let thumb = (h * cap as f32 / count.max(1) as f32).max(20.).min(h);
    let y = RULER + (h - thumb) * (scroll as f32 / count.saturating_sub(cap).max(1) as f32);
    (y, thumb)
}

fn scroll_from_pointer(h: f32, max: usize, start: usize, y: f32, grab: f32) -> usize {
    let total = max + (h / ROW).floor().max(1.) as usize;
    let (_, thumb) = scroll_geom(h, total, start);
    let position = if thumb < h {
        (y - grab) / (h - thumb) * max as f32
    } else {
        // The minimum thumb fills the entire rail. Its grab offset is the
        // initial pointer position, so keep the current row until it moves.
        start as f32 + (y - grab) / h * max as f32
    };
    position.clamp(0., max as f32).round() as usize
}

impl Document {
    fn sheet_max(&self, h: f32) -> usize {
        if self.timeline.mode == Mode::Clips {
            return self.performance_max(h);
        }
        let count = if let Some(cache) = self.timeline.rows.as_ref().filter(|cache| cache.matches(self)) {
            cache.count(self)
        } else if self.timeline.mode == Mode::Overview {
            self.row_targets().len() + self.sheet_lanes().len()
        } else {
            self.axes().len() + 1
        };
        let step = sheet_row_height(self.timeline.mode, count, h - RULER);
        let cap = ((h - RULER) / step).floor().max(1.) as usize;
        count.saturating_sub(cap)
    }
    pub fn axes(&self) -> Range<usize> {
        let start = self.axis / 3 * 3;
        start..(start + 3).min(self.target.labels().len())
    }
    pub(crate) fn graph_axis_is_angle(&self, axis: usize) -> bool {
        match self.target {
            Target::Light | Target::Wind | Target::Face(..) => false,
            Target::Camera if axis == 7 => true,
            _ => (3..=5).contains(&axis),
        }
    }
    pub fn graph_unit(&self, axis: usize) -> &'static str {
        let speed = self.timeline.graph_visible() && self.timeline.speed;
        if matches!((&self.target, axis), (Target::Wind, 3) | (Target::Accessory(_), 7)) {
            return if speed { "%/s" } else { "%" };
        }
        match (
            self.graph_axis_is_angle(axis),
            speed,
        ) {
            (true, true) => "°/s",
            (false, true) => "/s",
            (true, false) => "°",
            (false, false) => "",
        }
    }
    fn shift_overlap(&self, track: &str, frame: u32) -> String {
        if self.english_ui {
            format!("Keys overlap on {track} at {frame} F. No keys moved.")
        } else {
            format!("「{track}」の {frame} F でキーが重なります。全行を元の位置に保ちました")
        }
    }
    fn sheet_shift_conflict(&self, delta: i32) -> Option<(String, u32)> {
        if delta == 0 { return None; }
        if self.timeline.mode == Mode::Controls {
            return self.control_shift_conflict(delta)
                .map(|(lane, f)| (lane.label(self.english_ui).to_owned(), f));
        }
        let conflict = |target: &Target, selected: &Selection| {
            target.shift_conflict(&self.scene, selected, delta)
                .map(|frame| (self.sheet_track_title(target), frame))
        };
        if self.timeline.mode != Mode::Overview {
            return conflict(&self.target, &self.sel);
        }
        if let Some((lane, frame)) = self.control_shift_conflict(delta) {
            return Some((lane.label(self.english_ui).to_owned(), frame));
        }
        self.timeline.group.iter().find_map(|(target, set)| conflict(target, set))
    }
}

impl Timeline {
    pub fn dismiss(&mut self) {
        self.context_time = None;
        self.popup = None;
        self.form = None;
    }
}

const MARKER_NAME_MAX: usize = 80;

impl Document {
    fn has_axis_interval(&self) -> bool {
        self.curve_axis_blocker().is_none() && lane_mask(self) != 0
            && self.target.curve_segment(&self.scene, self.frame, &self.sel).is_some()
    }
    pub(crate) fn check_marker(&self, source: u32, at: u32, name: Option<&str>) -> Result<()> {
        if at > self.scene.end {
            anyhow::bail!(if self.english_ui {
                format!("Use a frame from 0 to {} F", self.scene.end)
            } else {
                format!("マーカーの時刻は 0 – {} F にしてください", self.scene.end)
            });
        }
        if at != source && let Some(other) = self.markers.get(&at) {
            anyhow::bail!(if self.english_ui {
                format!("Marker already at {at} F: {other}")
            } else {
                format!("{at} F には「{other}」があります")
            });
        }
        if let Some(name) = name {
            ensure!(
                !name.trim().is_empty()
                    && name.trim().encode_utf16().count() <= MARKER_NAME_MAX
                    && !name.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
                if self.english_ui { "Enter a name of 1 to 80 characters" } else { "マーカー名は 1 ～ 80 文字で入力してください" }
            )
        }
        Ok(())
    }
    pub(crate) fn set_marker(&mut self, source: u32, at: u32, name: Option<String>) -> Result<()> {
        self.check_marker(source, at, name.as_deref())?;
        let from = self.markers.get(&source).map(|s| (source, s.clone()));
        let to = name.map(|n| (at, n.trim().to_owned()));
        if from != to {
            self.edit_markers(vec![crate::edit::MarkerChange { from, to }]);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ColumnImpact {
    pub tracks: usize,
    pub removed: usize,
}

struct ColumnPlan {
    at: u32,
    count: u32,
    last_key: u32,
    end: u32,
    preview: bool,
    impact: ColumnImpact,
    targets: Vec<Target>,
}

impl ColumnPlan {
    fn impact_for(&self, insert: bool) -> Result<ColumnImpact> {
        if insert {
            ensure!(
                self.last_key <= LIMIT - self.count,
                "挿入後のキーが上限の 1,000,000 F を超えます"
            );
            Ok(ColumnImpact { tracks: self.impact.tracks, removed: 0 })
        } else {
            ensure!(
                self.at + self.count - 1 <= self.end,
                "削除範囲が最終フレームの {} F を超えます", self.end
            );
            Ok(self.impact)
        }
    }
    // The dialog calls this on every edit. Inspect sorted key slices in
    // place, without copying key payloads or building lists of frame times.
    fn include<T>(&mut self, keys: &[T], time: impl Fn(&T) -> u32) -> bool {
        let Some(last) = keys.last().map(&time).filter(|&f| f >= self.at) else {
            return false;
        };
        self.last_key = self.last_key.max(last);
        if self.preview {
            let first = keys.partition_point(|k| time(k) < self.at);
            self.impact.removed += keys[first..].partition_point(|k| time(k) < self.at + self.count);
        }
        self.impact.tracks += 1;
        true
    }
}

impl Document {
    pub(crate) fn column_scope_name(&self) -> String {
        let t = &self.timeline;
        let en = self.english_ui;
        match t.mode {
            Mode::Overview if t.selected_rows.is_empty() => t.filter.label(en).to_owned(),
            Mode::Overview => {
                let count = t.selected_rows.len();
                if count == 1 {
                    self.sheet_track_title(t.selected_rows.first().unwrap())
                } else if en { format!("{count} selected rows") } else { format!("選択した {count} 行") }
            }
            Mode::Controls => if en { "Control tracks" } else { "制御キー" }.to_owned(),
            _ => self.sheet_track_title(&self.target),
        }
    }
    // None keeps the sheet's current scope. The two explicit alternatives
    // follow column_target_labels, including camera and light in scene mode.
    fn column_targets(&self, kind: Option<bool>) -> Result<Vec<Target>> {
        let Some(primary) = kind else {
            if let Some((ja, en)) = self.column_row_blocker() {
                anyhow::bail!(if self.english_ui { en } else { ja });
            }
            return Ok(match self.timeline.mode {
                Mode::Controls => Vec::new(),
                Mode::Overview if self.timeline.selected_rows.is_empty() => self.row_targets(),
                Mode::Overview => self.timeline.selected_rows.iter().cloned().collect(),
                _ => vec![self.target.clone()],
            });
        };
        if self.column_environment() {
            return Ok(vec![if primary {
                Target::Camera
            } else {
                Target::Light
            }]);
        }
        let owner = self
            .scene
            .actors
            .get(self.actor)
            .context("モデルを選択してください")?;
        // A row with a pending first key needs protection even though the
        // model has no registered keys for that row yet.
        Ok(if primary {
            owner
                .model
                .bones
                .iter()
                .map(|b| Target::Bone(self.actor, b.name.clone()))
                .collect()
        } else {
            owner
                .model
                .morphs
                .iter()
                .map(|m| Target::Face(self.actor, m.name.clone()))
                .collect()
        })
    }
    fn plan_columns(
        &self,
        at: u32,
        n: u32,
        kind: Option<bool>,
        preview: bool,
    ) -> Result<ColumnPlan> {
        ensure!(
            (1..=LIMIT).contains(&n),
            "列数は 1 ～ 1,000,000 の整数で指定してください"
        );
        let end = self.scene.end.min(LIMIT);
        ensure!(at <= end, "開始フレームが範囲外です");
        ensure!(
            !self.mmd_keys || at > 0,
            "MMD 操作では 1 F 以降で列を挿入・削除してください"
        );
        let mut plan = ColumnPlan {
            at,
            count: n,
            last_key: 0,
            end,
            preview,
            impact: ColumnImpact::default(),
            targets: Vec::new(),
        };
        let targets = self.column_targets(kind)?;
        let mut seen = BTreeSet::new();
        for target in &targets {
            if !seen.insert(target) {
                continue;
            }
            if self.has_drafts() {
                let pending = match target {
                    Target::Bone(i, name) => self.draft.changes.contains_key(&(*i, name.clone())),
                    Target::Face(i, name) => self.draft.faces.contains_key(&(*i, name.clone())),
                    Target::Accessory(i) => self.pending_accessory(*i).is_some(),
                    _ => false,
                };
                ensure!(
                    !pending,
                    "対象の未登録のポーズや表情を登録または破棄してください"
                );
            }
            let affected = match target {
                Target::Camera => plan.include(&self.scene.camera, |k| k.frame),
                Target::Light => plan.include(&self.scene.lights, |k| k.frame),
                Target::Wind => plan.include(&self.scene.wind, |k| k.frame),
                Target::Accessory(i) => {
                    let owner = self
                        .scene
                        .actors
                        .get(*i)
                        .context("アクセサリを選択してください")?;
                    plan.include(&owner.accessory, |k| k.frame)
                }
                Target::Bone(i, name) => {
                    let owner = self.scene.actors.get(*i).context("モデルを選択してください")?;
                    let keys = owner.motion.bones.get(name).map_or(&[][..], Vec::as_slice);
                    plan.include(keys, |k| k.frame)
                }
                Target::Face(i, name) => {
                    let owner = self.scene.actors.get(*i).context("モデルを選択してください")?;
                    let keys = owner.motion.faces.get(name).map_or(&[][..], Vec::as_slice);
                    plan.include(keys, |k| k.frame)
                }
            };
            if affected && !preview {
                plan.targets.push(target.clone());
            }
        }
        if kind.is_none() {
            let lanes = match self.timeline.mode {
                Mode::Controls => self.lanes(),
                Mode::Overview if self.timeline.selected_rows.is_empty() => self.sheet_lanes(),
                _ => Vec::new(),
            };
            for lane in lanes {
                match lane {
                    control::Lane::Shadow => plan.include(&self.scene.shadows, |k| k.frame),
                    control::Lane::Gravity => plan.include(&self.physics.gravity, |k| k.frame),
                    control::Lane::Switch(i) => {
                        let owner = self
                            .scene
                            .actors
                            .get(i)
                            .context("表示・IK の対象モデルを選択してください")?;
                        plan.include(&owner.motion.switches, |k| k.frame)
                    }
                };
            }
        }
        ensure!(
            plan.impact.tracks > 0,
            "この位置以降に移動できるキーがありません"
        );
        Ok(plan)
    }
    pub(crate) fn column_impact(
        &self,
        at: u32,
        n: u32,
        insert: bool,
        kind: Option<bool>,
    ) -> Result<ColumnImpact> {
        self.plan_columns(at, n, kind, true)?.impact_for(insert)
    }
    pub(crate) fn edit_columns_for(
        &mut self,
        at: u32,
        n: u32,
        insert: bool,
        kind: Option<bool>,
    ) -> Result<()> {
        let plan = self.plan_columns(at, n, kind, false)?;
        plan.impact_for(insert)?;
        let prior_id = self.changed;
        let prior = matches!(self.timeline.mode, Mode::Overview | Mode::Controls)
            .then(|| self.sheet_pick());
        if kind.is_none() && self.timeline.mode == Mode::Controls {
            self.control_columns(at, n, insert)?;
            self.set_group(Group::new());
            self.timeline.controls.pick.clear();
            self.remember_retimed_pick(prior_id, prior);
            return Ok(());
        }
        let targets = plan.targets;
        let events = if plan.impact.tracks > targets.len() {
            self.plan_sheet_events(Some, false, Some((at, n, insert)), false)?
        } else {
            Default::default()
        };
        let mut changes = Vec::new();
        let mut chosen = Group::new();
        let mut flags = Vec::new();
        for target in targets {
            let mut keys = target.read(&self.scene);
            let shifted = keys
                .shift_columns(at, n, insert)
                .context("フレームの上限を超えます")?;
            let prev = self.bone_flags(&target);
            if !prev.is_empty() {
                let next = prev
                    .iter()
                    .filter_map(|&f| {
                        if f < at {
                            Some(f)
                        } else if insert {
                            f.checked_add(n)
                        } else if f >= at + n {
                            Some(f - n)
                        } else {
                            None
                        }
                    })
                    .collect();
                flags.push((target.clone(), next));
            }
            chosen.insert(target.clone(), shifted);
            changes.push((target, keys));
        }
        if !self.clips.is_empty() && !changes.is_empty() {
            let rows = changes.iter().map(|(t, _)| t).collect::<BTreeSet<_>>();
            self.map_clip_times(|target, f| {
                if !rows.contains(target) || f < at {
                    Some(f)
                } else if insert {
                    f.checked_add(n)
                } else if f >= at + n {
                    f.checked_sub(n)
                } else {
                    None
                }
            });
        }
        // Use the moved frames to extend the scene. Once committed, clear the
        // key selection across lanes so Delete cannot remove unrelated keys.
        let active = (self.target.clone(), self.axis);
        self.apply_sheet_batch(changes, chosen, events)?;
        if self.target != active.0 {
            self.pick_sheet(active.0);
        }
        self.axis = active.1;
        self.set_group(Group::new());
        self.timeline.controls.pick.clear();
        self.remember_retimed_pick(prior_id, prior);
        for (target, next) in flags {
            self.record_flags(&target, next);
        }
        Ok(())
    }
}

#[path = "marquee.rs"]
mod marquee;
use marquee::Marquee;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShiftBoundary { Locked, Start, End }

impl ShiftBoundary {
    pub(crate) fn notice(self, d: &Document) -> &'static str {
        match (self, d.english_ui) {
            (ShiftBoundary::Locked, en) if d.sheet_limits().is_none_or(|(_, last)| last == 0) => self.label(en),
            (ShiftBoundary::Locked, false) => "0 F は固定です。選択から 0 F を外すと、ほかのキーを移動できます。",
            (ShiftBoundary::Locked, true) => "Frame 0 is locked. Deselect it to move the other keys.",
            (ShiftBoundary::Start, false) => "選択中の先頭キーが 0 F にあります。これ以上前には移動できません。",
            (ShiftBoundary::Start, true) => "The first selected key is at frame 0. You cannot move it earlier.",
            (ShiftBoundary::End, false) => "選択中の最後のキーが作品の終端にあります。これ以上後ろには移動できません。",
            (ShiftBoundary::End, true) => "The last selected key is at the end of the scene. You cannot move it later.",
        }
    }

    pub(crate) fn at(d: &Document, span: (u32, u32), dx: f32, delta: i32, marker: Option<u32>) -> Option<Self> {
        if dx.abs() < 2. || marker.is_some() {
            None
        } else if d.mmd_keys && span.0 == 0 {
            Some(Self::Locked)
        } else if dx < 0. && span.0.checked_add_signed(delta) == Some(0) {
            Some(Self::Start)
        } else if dx > 0. && span.1.checked_add_signed(delta) == Some(d.scene.end) {
            Some(Self::End)
        } else {
            None
        }
    }

    pub(crate) fn label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Locked, false) => "0 F は固定です",
            (Self::Locked, true) => "Frame 0 is locked",
            (Self::Start, false) => "先頭",
            (Self::Start, true) => "Start",
            (Self::End, false) => "終端",
            (Self::End, true) => "End",
        }
    }
}

// Hold Ctrl-click until mouse-up: a key that is already selected can be
// the handle for dragging the entire selection to a marker.
pub struct KeyGrip {
    frame: u32,
    deselect: bool,
    moved: bool,
    snapped: Option<u32>,
    pub(crate) boundary: Option<ShiftBoundary>,
}

impl KeyGrip {
    fn new(frame: u32, deselect: bool) -> Self {
        Self { frame, deselect, moved: false, snapped: None, boundary: None }
    }

    fn update(&mut self, d: &Document, bounds: Option<(u32, u32)>, dx: f32, width: f32) -> i32 {
        let Some(span) = bounds else { return 0 };
        self.moved |= dx.abs() >= 3.;
        if !self.moved { return 0; }
        self.deselect = false;
        let (delta, marker) = crate::graph::key_shift(d, span, self.frame, dx, width.max(1.));
        self.snapped = marker.filter(|_| delta != 0);
        self.boundary = ShiftBoundary::at(d, span, dx, delta, marker);
        delta
    }

}

#[derive(Default)]
struct CurveTargets<'a> {
    intervals: usize,
    tracks: usize,
    examples: [Option<&'a Target>; 3],
    first: usize,
    faces: usize,
    lights: usize,
    controls: usize,
    other: usize,
}
impl Document {
    pub(crate) fn show_display_group(&mut self, group: usize) -> Result<()> {
        let actor = self
            .scene
            .actors
            .get(self.actor)
            .context("モデルを選択してください")?;
        ensure!(group <= actor.model.display_group_count(), "表示枠が見つかりません");
        let tracks = self.display_tracks(group);
        self.group = group;
        self.folded.remove(&self.actor);
        self.query.clear();
        self.sel.clear();
        self.timeline.use_display_group(group != 0);
        if self.timeline.mode == Mode::Controls && group != 0 {
            self.timeline.mode = Mode::Overview;
        }
        if let Some(first) = tracks.first()
            && !tracks.contains(&self.target)
        {
            self.pick_sheet(first.clone());
        }
        Ok(())
    }

    pub(crate) fn pick_display_bones(&mut self) -> Result<usize> {
        let tracks = self
            .display_tracks(self.group)
            .into_iter()
            .filter(|t| matches!(t, Target::Bone(..)))
            .collect::<Vec<_>>();
        let first = tracks.first().context("表示枠にボーンがありません")?;
        self.timeline.controls.focus = None;
        self.timeline.controls.pick.clear();
        self.timeline.group.clear();
        self.sel.clear();
        if !tracks.contains(&self.target) {
            self.pick_sheet(first.clone());
        }
        self.timeline.selected_rows = tracks.into_iter().collect();
        self.timeline.range_scopes.remove(&Some(self.actor));
        Ok(self.timeline.selected_rows.len())
    }
    fn filter_sheet_rows(&mut self, filter: Filter) -> usize {
        let t = &self.timeline;
        if t.mode != Mode::Overview || filter == t.filter { return 0; }
        let before = t.group_count();
        let focus = t.controls.focus;
        let offset = t.rows.as_ref().filter(|rows| rows.matches(self))
            .and_then(|rows| rows.track_row(&self.target, focus))
            .and_then(|row| row.checked_sub(t.scroll));
        if filter == Filter::Display {
            self.timeline.before_display = t.filter;
        }
        self.timeline.filter = filter;
        self.cache_rows();

        // Keep the actual selections in place. Only rows removed by the
        // filter stop participating in editing, including control events.
        let t = &mut self.timeline;
        let rows = t.rows.as_ref().expect("overview rows just cached");
        t.controls.pick.retain(|lane, _| rows.events.contains(lane));
        t.controls.focus = focus.filter(|lane| rows.events.contains(lane));
        if !t.group.is_empty() {
            let visible: std::collections::HashSet<_> = rows.targets.iter().collect();
            t.group.retain(|target, _| visible.contains(target));
        }
        if !t.group.contains_key(&self.target) {
            self.sel.clear();
        }
        // Keep the focused row at the same height. If the filter excludes
        // it, reveal a remaining selection without changing the edit target.
        let active = rows.track_row(&self.target, focus);
        t.scroll = active.zip(offset).map_or(0, |(row, delta)| row.saturating_sub(delta));
        t.reveal_row = Some(if active.is_some() && offset.is_some() {
            RevealRow::Focus
        } else {
            RevealRow::Open
        });
        before.saturating_sub(t.group_count())
    }
    /// A track chosen through MCP must be visible even from the clip or lyrics view.
    pub(crate) fn show_track_axis(&mut self, axis: usize) {
        if self.timeline.mode != Mode::Graph {
            self.timeline.controls.focus = None;
            self.timeline.controls.pick.clear();
            self.timeline.scroll = 0;
            self.timeline.mode = Mode::Graph;
        }
        self.timeline.curve_lanes = None;
        self.axis = axis;
        self.fit();
        self.reveal_selected_axis(self.frame);
    }
    fn paste_active_channel(&mut self, single: bool) -> Result<()> {
        let (_, _, overlap) = self.paste_summary(self.frame)?;
        clipboard::check_merge_overlap(!single, overlap, self.english_ui)?;
        self.paste_named(self.frame, overlap > 0)
    }
    // Keep the preview and the post-apply message on the same set of incoming intervals.
    fn curve_targets(&self, inspector: bool, shift: i32) -> CurveTargets<'_> {
        let mut summary = CurveTargets::default();
        let t = &self.timeline;
        if t.mode != Mode::Overview || t.group.is_empty() {
            // A lone first key in the graph edits the first real interval.
            let dropped = usize::from(self.target.first_is_picked(&self.scene, &self.sel, shift));
            summary.intervals = (self.sel.len() - dropped).max(1);
            summary.first = self.sel.len().saturating_sub(summary.intervals);
            return summary;
        }
        summary.controls = t.controls.pick.values().map(Selection::len).sum();
        let applies = self.curve_track_filter(inspector);
        for (target, frames) in &t.group {
            if target.curve_mask() == 0 {
                if matches!(target, Target::Face(..)) {
                    summary.faces += frames.len();
                } else {
                    summary.lights += frames.len();
                }
                continue;
            }
            if !applies(target) {
                summary.other += frames.len();
                continue;
            }
            if target.keyed_span(&self.scene).is_none() {
                summary.other += frames.len();
                continue;
            }
            let skip = usize::from(target.first_is_picked(&self.scene, frames, shift));
            summary.first += skip;
            if frames.len() > skip {
                summary.intervals += frames.len() - skip;
                if let Some(slot) = summary.examples.get_mut(summary.tracks) {
                    *slot = Some(target);
                }
                summary.tracks += 1;
            }
        }
        summary
    }

    pub(crate) fn inspector_interval(&self, start: u32, end: u32, shift: i32) -> (usize, String) {
        let n = self.curve_targets(true, shift).intervals;
        let label = if n <= 1 {
            format!("{start} → {end} F")
        } else if self.english_ui {
            format!("{n} intervals")
        } else {
            format!("{n} 区間")
        };
        (n, label)
    }
}

#[cfg(test)]
mod display_group_tests {
    use super::{Filter, Mode};
    use crate::{edit::Document, test_scene, track::Target};

    #[test]
    fn switching_model_or_selecting_an_outside_bone_leaves_the_display_filter() -> anyhow::Result<()> {
        let mut scene = test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let mut d = Document::new(scene, None);
        d.timeline.mode = Mode::Overview;
        d.timeline.filter = Filter::Bones;
        d.show_display_group(3)?;
        let inside = d.row_targets()[1].clone();
        d.choose(inside.clone());
        assert_eq!(d.group, 3);
        let Target::Bone(_, name) = inside else { panic!("expected a bone") };
        d.choose(Target::Bone(1, name));
        assert_eq!(d.group, 0);
        assert!(d.timeline.filter == Filter::Bones);
        assert!(!d.row_targets().is_empty());
        d.show_display_group(3)?;
        let outside = d.scene.actors[1].model.bones[0].name.clone();
        d.choose(Target::Bone(1, outside));
        assert_eq!(d.group, 0);
        assert!(d.timeline.filter == Filter::Bones);
        Ok(())
    }

    #[test]
    fn display_groups_select_bones_and_restore_the_previous_scope() -> anyhow::Result<()> {
        let mut d = Document::new(test_scene::scene(), None);
        d.timeline.mode = Mode::Overview;
        d.timeline.filter = Filter::Bones;
        d.query = "sample".into();
        d.folded.insert(0);
        d.show_display_group(3)?;
        assert!(d.query.is_empty() && !d.folded.contains(&0));
        assert_eq!(d.row_targets().len(), 10);
        assert_eq!(d.pick_display_bones()?, 10);
        assert!(d.timeline.selected_rows.contains(&d.target));
        let faces = d.scene.actors[0].model.groups.len();
        d.show_display_group(faces)?;
        assert!(d.timeline.selected_rows.is_empty());
        assert!(matches!(d.target, Target::Face(0, _)));
        assert!(d.pick_display_bones().is_err());
        d.show_display_group(0)?;
        assert!(d.timeline.filter == Filter::Bones);
        assert_eq!(d.row_targets().len(), d.scene.actors[0].model.bones.len());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Document, Group, Mode, Selection, Target};
    use crate::motion::{CameraKey, LightKey};

    fn selected() -> Document {
        let mut scene = crate::scene::blank();
        scene.camera = vec![CameraKey {
            frame: 10,
            fov: 30.,
            distance: -40.,
            curves: [crate::scene::LINE; 6],
            ..Default::default()
        }];
        scene.lights = [5, 10]
            .map(|frame| LightKey {
                frame,
                ..Default::default()
            })
            .into();
        let mut d = Document::new(scene, None);
        d.timeline.mode = Mode::Overview;
        d.set_group(Group::from([
            (Target::Camera, Selection::from([10])),
            (Target::Light, Selection::from([5])),
        ]));
        d
    }

    #[test]
    fn reverse_time_keeps_boundary_curves_and_skips_sparse_rows() -> anyhow::Result<()> {
        let mut scene = crate::scene::blank();
        scene.camera = [(15, [1, 2, 3, 4]), (30, [5, 6, 7, 8]), (48, [10, 20, 80, 90]),
            (90, [30, 40, 100, 110]), (120, [2, 3, 4, 5])]
            .map(|(frame, curve)| CameraKey {
                frame, curves: [curve; 6], fov: 30., distance: -40., ..Default::default()
            }).into();
        let mut d = Document::new(scene, None);
        d.timeline.mode = Mode::Overview;
        let original = d.scene.camera.clone();
        let all = Group::from([(Target::Camera, Selection::from([30, 48, 90]))]);
        d.set_group(all.clone());
        d.reverse_group()?;
        let new = &d.scene.camera;
        assert_eq!(new[0], original[0]);
        assert_eq!(new[1].curves, original[1].curves);
        assert_eq!(new[2].frame, 72);
        assert_eq!(new[2].curves, [[27, 17, 97, 87]; 6]);
        assert_eq!(new[3].curves, [[47, 37, 117, 107]; 6]);
        for (i, j) in [(2,3), (3,2)] {
            for t in [0.25,0.5,0.75] {
                let forward=crate::scene::ease(original[j].curves[0], 1.-t);
                let backward=crate::scene::ease(new[i].curves[0], t);
                assert!((forward+backward-1.).abs()<0.00001);
            }
        }
        assert_eq!(new[4], original[4]);
        d.history(false);
        assert_eq!(d.scene.camera, original);

        d.set_group(Group::from([(Target::Camera, Selection::from([30, 90]))]));
        d.reverse_group()?;
        assert_eq!(d.scene.camera[1].curves, original[3].curves);
        assert_eq!(d.scene.camera[2], original[2]);
        assert_eq!(d.scene.camera[3].curves, original[1].curves);
        d.history(false);

        // A plain remap can cross the same keys without requesting reversal.
        d.set_group(all);
        d.remap_group(|f| Some(120 - f))?;
        assert_eq!(d.scene.camera[1].curves, original[3].curves);
        assert_eq!(d.scene.camera[2].curves, original[2].curves);
        assert_eq!(d.scene.camera[3].curves, original[1].curves);
        Ok(())
    }

    #[test]
    fn motion_clip_from_sheet_moves_without_destroying_destination_keys() -> anyhow::Result<()> {
        let mut d = Document::new(crate::test_scene::scene(),None);
        let t = Target::Bone(0,"左ひじ".into());
        d.choose(t.clone());
        d.timeline.mode = Mode::Overview;
        d.scene.actors[0].motion.physics_off.insert("左ひじ".into(),vec![30]);
        let original = d.scene.actors[0].motion.clone();
        d.set_group(Group::from([(t.clone(),[30,90].into())]));
        d.clip_action_inner(crate::clips::Action::MakeMotion)?;
        assert_eq!(d.clip_bands(&t)[0].base,vec![30,60,90]);
        d.remap_tracks(|f| f.checked_add(30), Some(30))?;
        assert_eq!(d.clips[0].start,60);
        assert_eq!(d.clip_bands(&t)[0].front,vec![60,120]);
        assert_eq!(d.bone_flags(&t),[30,60]);
        d.history(false);
        assert_eq!(d.clips[0].start,30);
        d.history(true);
        d.clip_action_inner(crate::clips::Action::RemoveClip)?;
        assert_eq!(d.scene.actors[0].motion.bones,original.bones);
        assert_eq!(d.scene.actors[0].motion.physics_off,original.physics_off);
        Ok(())
    }

    #[test]
    fn control_return_keeps_graph_selection_out_of_restored_control_rows() {
        use super::{Filter, control::Lane};
        let mut d = selected();
        d.timeline.filter = Filter::Bones;
        d.switch_timeline_view(Mode::Controls);
        d.scene.shadows = vec![crate::motion::ShadowKey { frame: 8, ..Default::default() }];
        d.timeline.controls.pick.insert(Lane::Shadow, [8].into());
        let active = d.sel.clone();
        let graph = Group::from([(d.target.clone(), active.clone())]);
        for mode in [Mode::Graph, Mode::Axes] {
            d.switch_timeline_view(mode);
            assert_eq!(d.copy_delete_keys(), graph);
            assert!(d.timeline.controls.pick.is_empty());
            d.seek(6);
            assert_eq!(d.switch_timeline_view(Mode::Controls), Some(1));
            assert_eq!(d.sheet_limits(), Some((8, 8)));
            assert_eq!(d.sel, active);
        }
        d.switch_timeline_view(Mode::Graph);
        d.switch_timeline_view(Mode::Overview);
        assert!(d.timeline.group.is_empty() && d.sel.is_empty());
        assert_eq!(d.time_field_count(), 1);
        assert_eq!(d.timeline.controls.focus, Some(Lane::Shadow));
        assert!(d.sheet_lanes().contains(&Lane::Shadow));
        assert!(d.undo.is_empty());
    }

    #[test]
    fn control_return_drops_cleared_changed_or_unrelated_keys() {
        use super::control::Lane;
        for change in 0..5 {
            let mut d = selected();
            d.switch_timeline_view(Mode::Controls);
            d.timeline.controls.pick.insert(Lane::Shadow, [8].into());
            d.switch_timeline_view(Mode::Graph);
            match change {
                0 => d.mark(),
                1 => d.sel = [4].into(),
                2 => d.actor += 1,
                3 => d.timeline.filter = super::Filter::Events,
                _ => {
                    d.switch_timeline_view(Mode::Controls);
                    d.timeline.controls.pick.clear();
                    d.switch_timeline_view(Mode::Graph);
                }
            }
            d.switch_timeline_view(Mode::Controls);
            assert!(d.timeline.controls.pick.is_empty(), "change {change}");
        }
    }

    #[test]
    fn overview_return_keeps_only_the_editable_rows_live() {
        use super::control::Lane;
        let mut d = selected();
        let group = d.timeline.group.clone();
        d.timeline.controls.pick.insert(Lane::Shadow, [7].into());
        d.sheet_focus(Lane::Shadow);
        d.timeline.scroll = 3;
        let target = d.target.clone();
        let single = Group::from([(target, d.sel.clone())]);
        assert_eq!(d.switch_timeline_view(Mode::Graph), None);
        assert_eq!(d.current_keys(), single);
        assert_eq!(d.copy_delete_keys(), single);
        assert!(d.timeline.group.is_empty() && d.timeline.controls.pick.is_empty());
        d.seek(9);
        d.switch_timeline_view(Mode::Axes);
        assert_eq!(d.time_field_count(), 1);
        d.switch_timeline_view(Mode::Controls);
        assert_eq!(d.timeline.controls.pick[&Lane::Shadow], Selection::from([7]));
        assert_eq!(d.switch_timeline_view(Mode::Overview), Some(3));
        assert_eq!(d.timeline.group, group);
        assert_eq!(d.timeline.scroll, 3);
        assert_eq!(d.frame, 9);
        assert_eq!(d.timeline.controls.focus, Some(Lane::Shadow));
        assert!(d.undo.is_empty());
    }

    #[test]
    fn overview_return_drops_old_rows_on_changes_and_reveals_new_selection() {
        use super::{Filter, control::Lane};
        let mut d = selected();
        d.switch_timeline_view(Mode::Graph);
        d.mark();
        assert_eq!(d.switch_timeline_view(Mode::Overview), None);
        assert_eq!(d.time_field_count(), 1);
        d.timeline.filter = Filter::Scene;
        d.switch_timeline_view(Mode::Controls);
        d.scene.shadows = vec![crate::motion::ShadowKey { frame: 8, ..Default::default() }];
        d.timeline.controls.pick.insert(Lane::Shadow, [8].into());
        assert_eq!(d.switch_timeline_view(Mode::Overview), None);
        assert!(d.timeline.group.is_empty() && d.sel.is_empty());
        assert_eq!(d.timeline.filter, Filter::Scene);
        assert_eq!(d.sheet_limits(), Some((8, 8)));
        d.switch_timeline_view(Mode::Graph);
        d.timeline.filter = Filter::Events;
        d.choose(Target::Light);
        d.sel = [5].into();
        assert_eq!(d.switch_timeline_view(Mode::Overview), None);
        assert_eq!(d.timeline.filter, Filter::Keys);
        assert_eq!(d.current_keys(), Group::from([(Target::Light, [5].into())]));
        assert!(d.timeline.controls.pick.is_empty());
    }

    #[test]
    fn overview_return_never_revives_cleared_events_or_hidden_bones() {
        use super::{Filter, control::Lane};
        let mut d = selected();
        d.timeline.controls.pick.insert(Lane::Shadow, [7].into());
        d.switch_timeline_view(Mode::Controls);
        d.timeline.controls.pick.clear();
        assert_eq!(d.switch_timeline_view(Mode::Overview), None);
        assert_eq!(d.time_field_count(), 0);
        d.timeline.filter = Filter::Face;
        d.switch_timeline_view(Mode::Controls);
        d.scene.shadows = vec![crate::motion::ShadowKey { frame: 7, ..Default::default() }];
        d.timeline.controls.pick.insert(Lane::Shadow, [7].into());
        d.switch_timeline_view(Mode::Overview);
        assert!(d.sheet_lanes().contains(&Lane::Shadow));
        assert_eq!(d.time_field_count(), 1);
    }

    #[test]
    fn graph_framing_centres_short_key_selections() {
        let mut graph = crate::edit::Graph::default();
        super::frame_selection(&mut graph, 110, 110);
        assert_eq!((graph.left, graph.span), (99., 22.));
        super::frame_selection(&mut graph, 25, 26);
        assert_eq!((graph.left, graph.span), (24., 3.));
        assert_eq!(graph.x(25., 600.), 200.);
        assert_eq!(graph.x(26., 600.), 400.);
        super::frame_selection(&mut graph, 0, 1000);
        assert_eq!((graph.left, graph.span), (-38., 1076.));
    }

    #[test]
    fn control_sheet_only_collects_keys_inside_the_requested_plot_region() {
        use super::control::Lane;
        let mut d = selected();
        d.graph.left = 100.;
        d.graph.span = 100.;
        d.scene.shadows = (0..=1_000).map(|frame| crate::motion::ShadowKey {
            frame, ..Default::default()
        }).collect();
        assert_eq!(Lane::Shadow.in_plot(&d, 400., 0., 8.), [100, 101, 102]);
        assert_eq!(Lane::Shadow.times_in(&d, 100, 102), (1001, vec![100, 101, 102]));
        assert_eq!(Lane::Shadow.times_in(&d, 105, 102), (1001, vec![]));
        assert_eq!(Lane::Switch(99).times_in(&d, 0, 10), (0, vec![]));
    }

    #[test]
    fn sheet_reuses_visible_times_until_pan_scroll_or_edit() {
        let mut d = selected();
        d.timeline.filter = super::Filter::Scene;
        d.scene.shadows = [0, 6, 12].map(|frame| crate::motion::ShadowKey {
            frame,
            ..Default::default()
        }).into();
        d.graph.left = 5.;
        d.graph.span = 5.;
        d.cache_rows();
        let page = |d: &Document, rows| d.timeline.rows.as_ref().unwrap().page(d, rows);
        let first = page(&d, 0..3);
        assert_eq!(first.tracks, [(1, vec![10]), (2, vec![5, 10]), (3, vec![6])]);
        d.frame = 7;
        d.sel.clear();
        d.cache_rows();
        assert!(std::sync::Arc::ptr_eq(&first, &page(&d, 0..3)));
        d.target = if d.target == Target::Light { Target::Camera } else { Target::Light };
        d.cache_rows();
        assert!(std::sync::Arc::ptr_eq(&first, &page(&d, 0..3)));
        assert_eq!(page(&d, 1..3).tracks, [(2, vec![5, 10]), (3, vec![6])]);
        d.graph.left = 7.;
        assert_eq!(page(&d, 1..3).tracks, [(2, vec![10]), (3, vec![12])]);
        d.scene.shadows.clear();
        d.mark();
        d.cache_rows();
        assert_eq!(page(&d, 1..3).tracks, [(2, vec![10]), (0, vec![])]);
    }

    #[test]
    fn sheet_axis_rows_share_one_track_across_scroll() {
        let mut d = selected();
        d.timeline.mode = Mode::Axes;
        d.choose(Target::Camera);
        d.graph.left = 0.;
        d.graph.span = 20.;
        d.cache_rows();
        let rows = d.timeline.rows.as_ref().unwrap();
        let first = rows.page(&d, 0..3);
        assert_eq!(first.tracks, [(1, vec![10])]);
        assert!(std::sync::Arc::ptr_eq(&first, &rows.page(&d, 1..4)));
    }

    #[test]
    fn expressions_hide_the_graph_key_count_and_keep_the_selection() {
        let mut d = selected();
        d.sel = Selection::from([10]);
        d.timeline.mode = Mode::Expressions;
        assert_eq!(d.time_field_count(), 0);
        d.timeline.mode = Mode::Graph;
        assert_eq!(d.time_field_count(), 1);
    }

    #[test]
    fn sheet_shift_agrees_with_graph_at_half_frames() {
        let mut d = selected();
        d.graph.span = 324.;
        d.scene.end = 300;
        for (pixels, frames) in [(16., 4), (-16., -4), (48., 14), (-48., -14)] {
            assert_eq!(crate::graph::key_shift(&d, (140, 160), 150, pixels, 1152.).0, frames);
        }
        assert_eq!(crate::graph::key_shift(&d, (140, 298), 140, 16., 1152.).0, 2);
        assert_eq!(crate::graph::key_shift(&d, (1, 160), 1, -16., 1152.).0, -1);
    }

    #[test]
    fn sheet_batch_undo_distinguishes_new_and_empty_rows() -> anyhow::Result<()> {
        use crate::{motion::FaceKey, track::Keys};
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.timeline.mode = Mode::Overview;
        let faces = &mut d.scene.actors[0].motion.faces;
        faces.remove("まばたき");
        faces.insert("笑い".into(), vec![]);
        let original = faces.clone();
        let output = ["まばたき", "笑い"].map(|name| (
            Target::Face(0, name.into()), Keys::Face(vec![FaceKey { frame: 15, value: 0.7 }])
        ));
        d.apply_batch(output.into(), Group::new())?;
        let edited = d.scene.actors[0].motion.faces.clone();
        assert_eq!(edited["まばたき"][0].frame, 15);
        assert_eq!(edited["笑い"][0].value, 0.7);
        d.history(false);
        assert_eq!(original, d.scene.actors[0].motion.faces);
        d.history(true);
        assert_eq!(edited, d.scene.actors[0].motion.faces);
        Ok(())
    }

    #[test]
    fn sheet_shift_marks_stationary_collisions_and_ignores_moving_keys() {
        use super::control::Lane;
        let mut d = selected();
        let light = d.display_target(&Target::Light);
        assert_eq!(d.sheet_shift_conflict(5), Some((light, 10)));
        assert_eq!(d.sheet_shift_conflict(4), None);
        d.timeline.group.get_mut(&Target::Light).unwrap().insert(10);
        assert_eq!(d.sheet_shift_conflict(5), None);
        d.scene.shadows = [1, 6].map(|frame| crate::motion::ShadowKey { frame, ..Default::default() }).into();
        d.timeline.controls.pick.insert(Lane::Shadow, Selection::from([1]));
        assert_eq!(d.sheet_shift_conflict(5), Some(("セルフ影".into(), 6)));
        let before = d.sheet_pick();
        assert!(d.remap_group(|f| f.checked_add(5)).is_err());
        assert_eq!(before.keys, d.current_keys());
        assert_eq!(d.timeline.controls.pick, before.controls);
        assert_eq!(Lane::Shadow.times(&d), [1, 6]);
        assert!(d.undo.is_empty());
    }

    #[test]
    fn column_impact_matches_model_scope_and_protects_pending_rows() -> anyhow::Result<()> {
        use crate::model::{Bone, Morph};
        use crate::motion::{Actor, BoneKey, FaceKey};
        let mut scene = crate::scene::blank();
        scene.end = 60;
        let mut actor = Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: Vec::new(),
        };
        actor.model.bones.push(Bone {
            name: "腕".into(),
            ..Default::default()
        });
        actor.model.hierarchy = vec![0];
        actor.motion.bones.insert(
            "腕".into(),
            vec![BoneKey {
                frame: 6,
                ..Default::default()
            }],
        );
        for name in ["あ", "笑い", "眉", "未登録"] {
            actor.model.morphs.push(Morph {
                name: name.into(),
                ..Default::default()
            });
        }
        for (name, frames) in [
            ("あ", vec![2, 6, 8, 9, 15]),
            ("笑い", vec![7, 17]),
            ("眉", vec![1]),
        ] {
            actor.motion.faces.insert(
                name.into(),
                frames
                    .into_iter()
                    .map(|frame| FaceKey { frame, value: 0.4 })
                    .collect(),
            );
        }
        scene.actors = vec![actor; 2];
        let mut d = Document::new(scene, None);
        d.choose(Target::Bone(0, "腕".into()));
        d.frame = 20;
        d.markers.insert(8, "カット".into());
        let faces = d.scene.actors[0].motion.faces.clone();
        let bones = d.scene.actors[0].motion.bones.clone();
        let impact = d.column_impact(6, 3, false, Some(false))?;
        assert_eq!((impact.tracks, impact.removed), (2, 3));
        assert_eq!(d.column_impact(6, 3, true, Some(true))?.tracks, 1);
        d.draft.frame = d.frame;
        d.draft.faces.insert((0, "未登録".into()), 0.8);
        // Check again at commit: a first, unregistered key can appear
        // after the count was shown. Even the other rows must stay intact.
        assert!(d.edit_columns_for(6, 3, false, Some(false)).is_err());
        assert!(d.column_impact(6, 3, false, Some(false)).is_err());
        assert_eq!(d.scene.actors[0].motion.faces, faces);
        assert!(d.undo.is_empty());
        d.edit_columns_for(6, 3, true, Some(true))?;
        assert_eq!(d.scene.actors[0].motion.bones["腕"][0].frame, 9);
        assert_eq!(d.scene.actors[0].motion.faces, faces);
        assert_eq!(d.scene.actors[1].motion.bones, bones);
        d.draft.faces.clear();
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.bones, bones);
        d.edit_columns_for(6, 3, false, Some(false))?;
        let times = |name: &str| {
            d.scene.actors[0].motion.faces[name]
                .iter()
                .map(|k| k.frame)
                .collect::<Vec<_>>()
        };
        assert_eq!(times("あ"), [2, 6, 12]);
        assert_eq!(times("笑い"), [14]);
        assert_eq!(times("眉"), [1]);
        assert_eq!(d.scene.actors[0].motion.bones, bones);
        assert_eq!(d.scene.actors[1].motion.faces, faces);
        assert_eq!(d.markers[&8], "カット");
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces, faces);
        Ok(())
    }

    #[test]
    fn column_impact_includes_control_rows_and_rejects_cross_track_overflow() -> anyhow::Result<()> {
        let mut d = selected();
        d.scene.end = 20;
        d.timeline.filter = super::Filter::Scene;
        d.timeline.selected_rows.clear();
        d.physics.gravity.clear();
        d.scene.shadows = vec![crate::motion::ShadowKey {
            frame: 8,
            mode: 1,
            distance: 0.01,
        }];
        let impact = d.column_impact(5, 4, false, None)?;
        assert_eq!((impact.tracks, impact.removed), (3, 2));
        d.timeline.selected_rows.insert(Target::Light);
        let selected = d.column_impact(5, 4, false, None)?;
        assert_eq!((selected.tracks, selected.removed), (1, 1));
        d.timeline.selected_rows.clear();
        assert!(d.column_impact(11, 1, true, None).is_err());
        assert!(d.column_impact(5, 17, false, None).is_err());
        assert!(d.edit_columns_for(5, 17, false, None).is_err());
        assert!(d.undo.is_empty());
        d.edit_columns_for(5, 4, false, None)?;
        assert_eq!(d.scene.camera[0].frame, 6);
        assert_eq!(d.scene.lights.len(), 1);
        assert_eq!(d.scene.lights[0].frame, 6);
        assert!(d.scene.shadows.is_empty());
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        assert_eq!(d.scene.shadows[0].frame, 8);
        d.scene.end = super::LIMIT;
        d.scene.shadows[0].frame = super::LIMIT;
        assert!(d.column_impact(4, 2, true, None).is_err());
        assert!(d.edit_columns_for(4, 2, true, None).is_err());
        assert_eq!(d.scene.camera[0].frame, 10);
        assert_eq!(d.scene.lights[0].frame, 5);
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn column_preview_shares_rows_but_checks_each_direction_separately() -> anyhow::Result<()> {
        let mut d = selected();
        d.timeline.mode = Mode::Graph;
        d.choose(Target::Camera);
        d.scene.end = 10;
        let over_end = d.plan_columns(10, 2, None, true)?;
        assert!(over_end.targets.is_empty());
        assert_eq!(over_end.impact_for(true)?.tracks, 1);
        assert!(over_end.impact_for(false).is_err());
        d.scene.end = super::LIMIT;
        d.scene.camera[0].frame = super::LIMIT;
        let at_limit = d.plan_columns(super::LIMIT, 1, None, true)?;
        assert!(at_limit.impact_for(true).is_err());
        assert_eq!(at_limit.impact_for(false)?.removed, 1);
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn playback_span_follows_the_expression_editor_even_with_graph_keys_selected() -> anyhow::Result<()> {
        let mut d = selected();
        d.timeline.mode = Mode::Expressions;
        d.sel = Selection::from([5, 10]);
        d.start = 12;
        d.set_lyric_spacing("きみ", 6)?;
        assert_eq!(d.selected_playback_span(0, "きみ")?, (12, 24));
        assert!(d.selected_playback_span(2, "きみと").is_err());

        d.lyrics.mixing = true;
        assert!(d.selected_playback_span(0, "きみ").is_err());
        d.clip_state.draft = Some(crate::clips::StudioClip {
            layer: None,
            actor: d.actor,
            id: "mix".into(),
            name: "笑顔".into(),
            link: None,
            start: 28,
            duration: 12,
            anchor: 4,
            gain: 1.,
            envelope: true,
            text: String::new(),
            lanes: vec![crate::clips::Lane::Face {
                name: "笑い".into(),
                keys: vec![crate::motion::FaceKey { frame: 4, value: 0.8 }],
            }],
            lyrics: None,
        });
        assert_eq!(d.selected_playback_span(2, "きみ")?, (28, 40));
        d.clip_state.draft.as_mut().unwrap().actor += 1;
        assert!(d.selected_playback_span(2, "きみ").is_err());
        assert_eq!(d.sel, Selection::from([5, 10]));
        Ok(())
    }

    #[test]
    fn key_audition_limits_context_to_the_scene_and_never_extends_a_work_area() {
        let mut d = selected();
        d.scene.end = 120;
        assert_eq!(d.key_audition().unwrap().span, (5, 10));
        d.set_group(Group::from([(Target::Camera, [10].into()), (Target::Light, [10].into())]));
        let p = d.key_audition().unwrap();
        assert!(p.around);
        assert_eq!(p.span, (0, 25));
        assert_eq!(d.selection_audition_span(0, "").unwrap(), (0, 25));
        assert_eq!(d.shifted_key_audition(35).unwrap().span, (30, 60));
        assert_eq!(d.shifted_key_audition(105).unwrap().span, (100, 120));
        assert!(d.selected_playback_span(0, "").is_err());
        d.timeline.mode = Mode::Controls;
        d.timeline.controls.pick.insert(super::control::Lane::Shadow, [120].into());
        assert_eq!(d.key_audition().unwrap().span, (105, 120));
        assert_eq!(d.selection_audition_span(0, "").unwrap(), (105, 120));
        d.timeline.mode = Mode::Axes;
        d.sel = [0].into();
        assert_eq!(d.key_audition().unwrap().span, (0, 15));
        d.sel = [0, 30].into();
        assert_eq!(d.key_audition().unwrap().span, (0, 30));
        assert_eq!(d.selection_audition_span(0, "").unwrap(), (0, 30));
        for mode in [Mode::Expressions, Mode::Clips] {
            d.timeline.mode = mode;
            assert!(d.key_audition().is_none());
            assert!(d.selection_audition_span(0, "").is_err());
        }
    }

    #[test]
    fn playback_range_uses_every_row_and_the_active_lyric() -> anyhow::Result<()> {
        let mut d = selected();
        d.timeline
            .controls
            .pick
            .insert(super::control::Lane::Gravity, Selection::from([2, 21]));
        assert_eq!(d.selected_playback_span(0, "")?, (2, 21));
        d.timeline.controls.pick.clear();
        assert_eq!(d.selected_playback_span(0, "")?, (5, 10));
        d.face_controls.lyrics = true;
        d.lyrics.regions.push(crate::lip::Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: d.actor,
            start: 15,
            end: 36,
            text: "あ".into(),
            gain: 1.,
            notes: vec![],
            mapping: Default::default(),
        });
        d.lyrics.active = Some(0);
        assert_eq!(d.selected_playback_span(2, "")?, (5, 10));
        d.timeline.mode = Mode::Graph;
        d.sel = Selection::from([6, 9]);
        assert_eq!(d.selected_playback_span(2, "")?, (6, 9));
        d.sel = Selection::from([10]);
        assert!(d.selected_playback_span(0, "").is_err());
        assert!(d.selected_playback_span(2, "").is_err());
        d.sel.clear();
        assert_eq!(d.selected_playback_span(2, "")?, (15, 36));
        d.timeline.mode = Mode::Clips;
        d.sel = Selection::from([6, 9]);
        assert_eq!(d.selected_playback_span(2, "")?, (15, 36));
        Ok(())
    }

    #[test]
    fn history_selection_matches_the_current_list_before_paint() -> anyhow::Result<()> {
        use super::{Filter, control::Lane};
        let mut d = selected();
        d.switch_timeline_view(Mode::Graph);
        d.nudge_selection(1)?;
        d.switch_timeline_view(Mode::Overview);
        d.filter_sheet_rows(Filter::Scene);
        d.timeline.clear_key_pick();
        d.sel.clear();
        assert_eq!(d.history(false), 0);
        assert_eq!(d.current_keys(), Group::from([(Target::Camera, [10].into())]));
        d.filter_sheet_rows(Filter::Events);
        assert_eq!(d.history(true), 1);
        assert!(d.sel.is_empty() && d.current_keys().is_empty());
        d.filter_sheet_rows(Filter::Scene);
        assert_eq!(d.history(false), 0);
        assert_eq!(d.current_keys(), Group::from([(Target::Camera, [10].into())]));

        d.scene.shadows = vec![crate::motion::ShadowKey { frame: 6, ..Default::default() }];
        d.switch_timeline_view(Mode::Controls);
        d.timeline.controls.active = Lane::Shadow;
        d.timeline.controls.pick.insert(Lane::Shadow, [6].into());
        d.nudge_selection(1)?;
        d.switch_timeline_view(Mode::Overview);
        d.timeline.clear_key_pick();
        assert_eq!(d.history(false), 0);
        assert_eq!(d.timeline.controls.focus, Some(Lane::Shadow));
        assert_eq!(d.timeline.controls.pick[&Lane::Shadow], [6].into());
        d.filter_sheet_rows(Filter::Selected);
        assert_eq!(d.history(true), 1);
        assert_eq!(d.scene.shadows[0].frame, 7);
        assert_eq!(d.time_field_count(), 0);
        d.filter_sheet_rows(Filter::All);
        assert_eq!(d.time_field_count(), 0);
        Ok(())
    }

    #[test]
    fn inline_history_preserves_other_rows_and_uses_the_original_drag_frames() {
        use super::control::Lane;
        let mut d = selected();
        d.scene.shadows = vec![crate::motion::ShadowKey { frame: 6, ..Default::default() }];
        d.timeline.controls.pick.insert(Lane::Shadow, [6].into());
        let original = d.current_keys();
        let before = d.snapshot();
        d.scene.camera[0].frame = 15;
        d.sel = [15].into();
        d.sync_graph_pick(); // A live drag was drawn before mouse-up.
        d.commit_graph_key(before);
        let moved = d.current_keys();
        assert_eq!(moved[&Target::Camera], Selection::from([15]));

        d.pick_sheet(Target::Light);
        d.timeline.clear_key_pick();
        d.history(false);
        assert_eq!(d.scene.camera[0].frame, 10);
        assert_eq!(d.current_keys(), original);
        assert_eq!(d.time_field_count(), 3);
        assert_eq!(d.timeline.controls.pick[&Lane::Shadow], Selection::from([6]));

        d.switch_timeline_view(Mode::Graph);
        d.choose(Target::Light);
        d.sel = [10].into();
        d.history(true);
        assert_eq!(d.scene.camera[0].frame, 15);
        assert_eq!(d.copy_delete_keys(), Group::from([(Target::Camera, [15].into())]));
        assert!(d.timeline.group.is_empty() && d.timeline.controls.pick.is_empty());
        assert_eq!(d.switch_timeline_view(Mode::Overview), Some(3));
        assert_eq!(d.current_keys(), moved);
        assert_eq!(d.timeline.controls.pick[&Lane::Shadow], Selection::from([6]));

        // Changing the active graph key before F4 invalidates the old list.
        d.switch_timeline_view(Mode::Graph);
        d.history(false);
        d.sel.clear();
        assert_eq!(d.switch_timeline_view(Mode::Overview), None);
        assert_eq!(d.time_field_count(), 0);
        // A narrower filter must also keep excluded rows out of the selection.
        d.timeline.filter = super::Filter::Events;
        d.history(true);
        assert!(d.sel.is_empty() && d.current_keys().is_empty());
        assert_eq!(d.time_field_count(), 1);
    }

    #[test]
    fn history_keeps_picked_rows_and_control_focus_after_browsing() -> anyhow::Result<()> {
        use super::control::Lane;
        let mut d = selected();
        d.timeline.filter = super::Filter::Scene;
        d.scene.shadows = vec![crate::motion::ShadowKey {
            frame: 6,
            ..Default::default()
        }];
        d.sheet_focus(Lane::Shadow);
        d.timeline.controls.pick.insert(Lane::Shadow, Selection::from([6]));
        d.nudge_selection(2)?;
        let moved = d.current_keys();
        let focus = d.timeline.controls.focus;
        for redo in [false, true] {
            d.pick_sheet(Target::Light);
            d.set_group(Group::new());
            d.sheet_focus(Lane::Gravity);
            d.timeline.controls.pick.clear();
            d.history(redo);
            assert_eq!(d.timeline.last_target.as_ref(), Some(&d.target));
            assert_eq!(d.timeline.controls.focus, if redo { focus } else { Some(Lane::Shadow) });
            assert_eq!(d.timeline.controls.pick[&Lane::Shadow], Selection::from([if redo { 8 } else { 6 }]));
            assert_eq!(d.time_field_count(), 3);
            if redo {
                assert_eq!(d.current_keys(), moved);
            }
        }
        Ok(())
    }

    #[test]
    fn duplicate_keeps_previous_copy_and_focuses_first_new_key_only_on_success() -> anyhow::Result<()> {
        let mut d = selected();
        d.set_group(Group::from([(Target::Camera, Selection::from([10]))]));
        d.copy_group()?;
        d.set_group(Group::from([
            (Target::Camera, Selection::from([10])),
            (Target::Light, Selection::from([5])),
        ]));
        d.seek(3);
        d.graph.left = 48.;
        d.graph.span = 24.;
        d.scene.camera.push(CameraKey { frame: 16, ..Default::default() });
        let conflict = d.duplicate_range().unwrap_err().to_string();
        assert!(conflict.contains("16 F") && conflict.contains("カメラ"), "{conflict}");
        assert!(d.duplicate_selection().is_err());
        assert_eq!(d.frame, 3);
        assert_eq!(d.scene.lights.len(), 2);
        assert!(d.undo.is_empty());
        assert_eq!(d.paste_summary(42)?, (42, 1, 0));
        d.scene.camera.pop();
        assert_eq!(d.duplicate_range()?, (11, 16));
        d.duplicate_selection()?;
        assert_eq!(d.paste_summary(42)?, (42, 1, 0));
        assert_eq!((d.frame, d.sheet_limits()), (11, Some((11, 16))));
        assert!(d.graph.left <= 11. && d.graph.left + d.graph.span >= 11.);
        assert_eq!((d.scene.lights[2].frame, d.scene.camera[1].frame), (11, 16));
        d.history(false);
        assert_eq!((d.frame, d.sheet_limits()), (3, Some((5, 10))));
        d.history(true);
        assert_eq!((d.frame, d.sheet_limits()), (11, Some((11, 16))));
        Ok(())
    }

    #[test]
    fn control_duplicate_preserves_offsets_and_rejects_overlap_atomically() -> anyhow::Result<()> {
        let mut d = selected();
        d.timeline.mode = Mode::Controls;
        d.scene.shadows = vec![crate::motion::ShadowKey {
            frame: 8,
            mode: 1,
            distance: 0.01,
        }];
        let gravity = |frame| crate::physics::GravityKey {
            frame,
            ..d.physics.sample(12.)
        };
        d.physics.gravity = vec![gravity(12), gravity(17)];
        d.select_controls(8, 12);
        let conflict = d.duplicate_range().unwrap_err().to_string();
        assert!(conflict.contains("17 F") && conflict.contains("重力"), "{conflict}");
        assert!(d.duplicate_selection().is_err());
        assert_eq!(d.scene.shadows.len(), 1);
        assert!(d.undo.is_empty());
        d.physics.gravity.pop();
        d.duplicate_selection()?;
        assert_eq!(d.frame, 13);
        assert_eq!(d.scene.shadows[1].frame, 13);
        assert_eq!(d.physics.gravity[1].frame, 17);
        assert_eq!(d.sheet_limits(), Some((13, 17)));
        d.history(false);
        assert_eq!(d.scene.shadows.len(), 1);
        assert_eq!(d.physics.gravity.len(), 1);
        Ok(())
    }

    #[test]
    fn fit_playback_matches_wpf_rounding_reveals_start_and_preserves_undo() -> anyhow::Result<()> {
        let mut d = selected();
        d.timeline.mode = Mode::Graph;
        d.choose(Target::Camera);
        d.scene.camera = [18, 36, 56].map(|frame| CameraKey {
            frame,
            distance: -(frame as f32),
            curves: [[frame as u8, 0, 74, 127]; 6],
            ..Default::default()
        }).into();
        let original = d.scene.camera.clone();
        d.frame = 36;
        d.sel = Selection::from([18, 36, 56]);
        d.set_range(23, 42);
        // Changing the playback range is itself an undoable edit.
        let depth_before = d.undo.len();
        d.graph.left = 180.;
        d.graph.span = 40.;
        d.fit_keys_to_playback()?;
        assert_eq!((d.graph.left, d.graph.span), (5., 40.));
        assert_eq!(d.sel, Selection::from([23, 32, 42]));
        assert_eq!((d.frame, d.start, d.last), (23, 23, 42));
        assert!((d.graph.left..=d.graph.left + d.graph.span).contains(&23.));
        assert_eq!(d.scene.camera[1], CameraKey { frame: 32, ..original[1].clone() });
        assert!(d.fit_keys_to_playback().is_err());
        assert_eq!(d.undo.len(), depth_before + 1);
        d.history(false);
        assert_eq!(d.undo.len(), depth_before);
        assert_eq!(d.scene.camera, original);
        assert_eq!(d.sel, Selection::from([18, 36, 56]));
        assert_eq!((d.start, d.last), (23, 42));
        Ok(())
    }

    #[test]
    fn nudge_follows_the_first_moved_key_without_losing_other_rows() -> anyhow::Result<()> {
        let mut d = selected();
        d.seek(22);
        d.graph.left = 60.;
        d.graph.span = 30.;
        let before = d.frame;
        assert_eq!(d.nudge_range(1)?, (6, 11));
        assert_eq!(d.nudge_range(5)?, (10, 15));
        assert!(d.nudge_selection(-6).is_err());
        assert_eq!((d.frame, d.graph.left), (before, 60.));
        assert!(d.undo.is_empty());
        d.nudge_selection(1)?;
        assert_eq!((d.frame, d.sheet_limits()), (6, Some((6, 11))));
        assert_eq!(d.time_field_count(), 2);
        assert_eq!(d.graph.span, 30.);
        assert!((d.graph.left..=d.graph.left + d.graph.span).contains(&6.));
        let left = d.graph.left;
        d.nudge_selection(10)?;
        assert_eq!((d.frame, d.sheet_limits()), (16, Some((16, 21))));
        assert_eq!(d.graph.left, left);
        d.history(false);
        assert_eq!((d.frame, d.sheet_limits()), (6, Some((6, 11))));
        d.history(false);
        assert_eq!((d.frame, d.sheet_limits()), (before, Some((5, 10))));
        d.history(true);
        assert_eq!((d.frame, d.sheet_limits()), (6, Some((6, 11))));
        Ok(())
    }

    #[test]
    fn multitrack_paste_keeps_offsets() {
        let mut d = selected();
        assert_eq!(d.copy_group().unwrap(), 2);
        d.paste_group(50).unwrap();
        assert_eq!(d.scene.camera[1].frame, 55);
        assert_eq!(d.scene.lights[2].frame, 50);
        assert_eq!(super::limits(&d.current_keys()), Some((50, 55)));
        assert!(d.paste_group(50).is_err());
        assert_eq!(d.undo.len(), 1);
    }
}
