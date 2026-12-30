use crate::{motion::*, project, scene, track::*};
// A zero rate delegates presentation to the display instead of a fixed clock.
pub(crate) const MONITOR_SYNC: u32 = 0;
pub(crate) fn valid_preview_rate(hz: u32) -> bool {
    matches!(hz, 24 | 30 | 60 | 120 | MONITOR_SYNC)
}
pub(crate) fn fixed_preview_rate(hz: u32) -> Option<u32> {
    (hz != MONITOR_SYNC).then_some(hz)
}
use anyhow::{Result, ensure};
use std::{
    collections::BTreeSet as Set,
    path::{Path, PathBuf},
};

pub type Selection = Set<u32>;
#[path = "history_label.rs"]
mod history_label;
pub(crate) use history_label::HistoryAction;
/// FrameWeave keeps the latest 100 scene edits. All associated history
/// tables must retain their data while an edit is still undoable.
pub(crate) const HISTORY_LIMIT: usize = 100;

#[derive(Clone)]
struct EditCursor {
    actor: usize,
    frame: u32,
    bones: Set<Target>,
}

#[derive(Clone)]
pub struct Edit {
    pub channels: Vec<(Target, Keys)>,
    // A filtered sheet edit can leave the focused row untouched. Its view
    // and selection still belong to this edit without copying its key data.
    pub(crate) view_target: Option<Target>,
    // Placing a preset can change the active track without editing the
    // original one. Redo follows the placed keys, undo the original track.
    pub(crate) placed_track: Option<Box<(Target, usize)>>,
    pub(crate) voice_media: Option<Box<crate::lip::voicevox::Media>>,
    // A model can expose an unkeyed morph without a corresponding entry
    // in the motion. Keep that distinct from a saved, explicitly empty row.
    absent: Set<Target>,
    original_rows: Set<Target>,
    pub selection: Selection,
    // For a committed graph move, both selections belong to the edit.
    // Later navigation must not replace the opposite side of this pair.
    pub(crate) graph_selection: Option<Selection>,
    // Some commands take a track snapshot only to restore the selection
    // while changing model or project data outside the track itself.
    keys_only: bool,
    pub(crate) traced: bool,
    cursor: EditCursor,
    pub end: u32,
    pub axis: usize,
    pub id: u64,
    pub range: (u32, u32),
}
impl Edit {
    fn view_only(&self, d: &Document) -> bool {
        !self.channels.is_empty() && self.channels.iter().all(|(t, _)| match t {
            Target::Camera | Target::Light | Target::Bone(..) => true,
            Target::Face(i, name) => d.visual_morph(*i, name),
            _ => false,
        }) && crate::physics::visual_bones(&d.scene, self.channels.iter().filter_map(|(t, _)| {
            if let Target::Bone(i, name) = t { Some((*i, name.as_str())) } else { None }
        }))
    }

    pub(crate) fn remember(&mut self, scene: &Scene, target: Target, keys: Keys) {
        let missing = match (&target, &keys) {
            (Target::Face(i, n), Keys::Face(v)) if v.is_empty() => {
                scene.actors.get(*i).is_some_and(|a| !a.motion.faces.contains_key(n))
            }
            (Target::Bone(i, n), Keys::Bone(v)) if v.is_empty() => {
                scene.actors.get(*i).is_some_and(|a| !a.motion.bones.contains_key(n))
            }
            _ => false,
        };
        if missing {
            self.absent.insert(target.clone());
        }
        self.channels.push((target, keys));
    }
    fn focus(&self) -> &Target {
        self.view_target.as_ref().unwrap_or_else(|| &self.channels[0].0)
    }
    fn exchange_channels(&mut self, scene: &mut Scene, redo: bool) {
        let missing = std::mem::take(&mut self.absent);
        let exchange = |(target, keys): &mut (Target, Keys)| {
            if target.swap_history_keys(scene, keys, missing.contains(target)) {
                self.absent.insert(target.clone());
            }
        };
        if redo {
            self.channels.iter_mut().rev().for_each(exchange);
        } else {
            self.channels.iter_mut().for_each(exchange);
        }
    }
}
pub(crate) struct HistoryEntry {
    // Stable identifier for track-side changes, independent of save revisions.
    pub(crate) change_id: u64,
    pub(crate) mcp_grant: Option<u64>,
    before: u64,
    after: u64,
    change: HistoryChange,
    // Camera and Light are shared target names. Keep the actual slots
    // even when the user browses other tracks between Undo and Redo.
    rig_tracks: (usize, usize),
    action: Option<HistoryAction>,
    // Output, order and physics changes own no key arrays. Remember the
    // editor position without snapshotting an unrelated animation channel.
    settings_view: Option<(Target, usize, EditCursor)>,
}
pub(crate) struct MarkerChange {
    pub from: Option<(u32, String)>,
    pub to: Option<(u32, String)>,
}
// An addition always appends. Undo moves the asset out of the scene and
// redo moves it back, so neither operation copies or reopens a model.
struct Addition {
    stored: Option<crate::motion::Actor>,
    framing: Option<crate::viewport::Framing>,
    orbit: Option<scene::Camera>,
    follow: crate::camera_follow::State,
    fit: bool,
    solo: bool,
    previous_view: Option<ModelView>,
    opacity: f32,
    selection: (Target, usize, EditCursor),
}

#[derive(Clone, Copy)]
struct ModelView {
    orbit: Option<scene::Camera>,
    fit: bool,
    edit: bool,
    output: bool,
}

struct CutCopy {
    id: u32,
    previous: u32,
    parked: Option<(String, Box<Document>)>,
}

struct SequenceChange {
    edit: crate::assembly::EditList,
    range: (u32, u32),
    copy: Option<CutCopy>,
}

enum HistoryChange {
    Source(u32,u32,Option<(String,Box<Document>)>),
    Sequence(Box<SequenceChange>),
    Addition(Box<Addition>),
    Rig(Box<crate::rig::Snapshot>),
    CameraCut(Option<(u32, usize, u32)>, Option<(u32, usize, u32)>),
    Tracks(Edit),
    // Ranges, mattes and credits use the track selection and cursor for
    // undo, but do not replace any motion or simulation inputs.
    Property(Edit),
    Order(Vec<(bool, Vec<usize>)>),
    Output(Box<crate::ui::output_tools::OutputChange>),
    Physics(Box<crate::physics::Options>, Option<Vec<crate::physics::WindKey>>),
    Corrections(usize, Vec<crate::corrections::Layer>),
    Markers(Vec<MarkerChange>),
    WorkRange(usize, Option<project::WorkRange>),
    LoopRange(u32, u32, bool),
}
impl HistoryEntry {
    pub(crate) fn tracks(&self) -> Option<&Edit> {
        match &self.change {
            HistoryChange::Tracks(edit) | HistoryChange::Property(edit) => Some(edit),
            _ => None,
        }
    }
}
// Only the active speculative simulation needs an edit history. A gap in
// revisions means some other input changed and no prefix can be trusted.
struct PlaybackPrefix {
    source: u64,
    through: u64,
    before: u32,
}

pub struct Document {
    pub(crate) book: Option<Box<crate::assembly::Book>>,
    pub(crate) cover: Option<project::thumbnail::Cover>,
    pub output_state: crate::ui::output_tools::State,
    pub transfer: crate::transfer::State,
    pub mcp_id: u64,
    pub(crate) recovery_id: u64,
    pub english_ui: bool,
    pub mmd_keys: bool,
    pub preview_opacity: f32,
    pub english_names: bool,
    pub warnings: Vec<String>,
    pub credits: std::collections::BTreeMap<usize, String>,
    pub credit_sheet: [String; 3],
    pub clip_state: crate::clips::State,
    pub clips: Vec<crate::clips::StudioClip>,
    pub credit_edits: std::collections::BTreeMap<u64, (usize, String, String)>,
    pub sets: crate::ui::bone_sets::Bank,
    pub assignment: crate::ui::assign::State,
    pub draft: crate::pose_edit::Draft,
    pub(crate) undone_pose: Option<Box<crate::pose_edit::UndonePose>>,
    pub(crate) order_draft: Option<crate::ui::surface_panel::OrderDraft>,
    pub actor_tools: crate::ui::actor_tools::State,
    pub surface_edits: std::collections::BTreeMap<u64, Vec<crate::ui::surface_panel::SurfaceEdit>>,
    pub lyrics: crate::lip::Store,
    pub parenting: crate::parenting::EditorState,
    pub name: String,
    pub path: Option<PathBuf>,
    pub imported_project: Option<PathBuf>,
    pub scene: Scene,
    pub actor: usize,
    pub target: Target,
    pub axis: usize,
    pub frame: u32,
    // Transport gestures can revisit the same frame between paints. This
    // counter is transient and must not enter undo or project data.
    pub(crate) audition_serial: u64,
    // One redraw may follow several edits. Only the last committed
    // animation revision can request an immediate playback warm-up.
    playback_edit_version: Option<u64>,
    // Inclusive run of revisions differing only in visual properties.
    // Any other increment of version automatically ends the run.
    view_edit_versions: Option<(u64, u64)>,
    playback_prefix: Option<PlaybackPrefix>,
    pub sel: Selection,
    pub graph: Graph,
    pub changed: u64,
    pub saved: u64,
    pub serial: u64,
    pub version: u64,
    pub start: u32,
    pub last: u32,
    pub looped: bool,
    pub(crate) undo: Vec<HistoryEntry>,
    pub(crate) redo: Vec<HistoryEntry>,
    pub orbit: Option<scene::Camera>,
    pub wireframe: crate::render::WireMode,
    pub follow: crate::camera_follow::State,
    pub pmm_view: crate::pmm_out::View,
    /// Consume on the first evaluated frame, once the actual viewport and
    /// the positions of the visible models are available.
    pub(crate) fit_work_pending: bool,
    pub timeline: crate::sheet::Timeline,
    pub physics: crate::physics::Options,
    pub cache: crate::physics::Cache,
    // Per-tab edit fields only. A completed bake carries its own range.
    pub(crate) freeze_range: Option<(u32, u32)>,
    pub output: crate::export::Job,
    pub hidden: Set<usize>,
    pub(crate) isolate_selected: bool,
    before_model_preview: Option<ModelView>,
    pub matte_edits: std::collections::BTreeMap<
        u64,
        (usize, crate::export::MatteMode, crate::export::MatteMode),
    >,
    pub markers: std::collections::BTreeMap<u32, String>,
    pub work_ranges: Vec<project::WorkRange>,
    pub speed: f64,
    pub preview_hz: u32,
    pub folded: Set<usize>,
    pub group: usize,
    pub face_controls: crate::ui::faces::State,
    pub expression_batch: crate::ui::batch::State,
    pub query: String,
}
#[derive(Clone, Copy, Default)]
pub struct Graph {
    pub left: f32,
    pub span: f32,
    pub min: f32,
    pub max: f32,
}
impl Graph {
    pub fn x(&self, t: f32, w: f32) -> f32 {
        (t - self.left) / self.span * w
    }
    pub fn y(&self, v: f32, h: f32) -> f32 {
        (self.max - v) / (self.max - self.min) * h
    }
    pub fn time(&self, x: f32, w: f32) -> f32 {
        (self.left + x / w * self.span).clamp(0., 1_000_000.)
    }
    // A translation must land on the same frame on the graph and the
    // dope sheet. Round the distance once, before applying track bounds.
    pub(crate) fn drag_frames(&self, pixels: f32, width: f32) -> i32 {
        (f64::from(pixels) * f64::from(self.span) / f64::from(width.max(1.)))
            .round_ties_even() as i32
    }
    pub fn value(&self, y: f32, h: f32) -> f32 {
        self.max - y / h * (self.max - self.min)
    }
}
const UNTITLED_PROJECT: &str = "新規プロジェクト";

impl Document {
    /// Display-only title. Keep the original name in the project and autosave metadata.
    pub(crate) fn project_label(name: &str, has_source: bool, english: bool) -> &str {
        if english && !has_source && name == UNTITLED_PROJECT { "New project" } else { name }
    }

    pub(crate) fn ui_title(&self) -> &str {
        Self::project_label(&self.name, self.path.is_some() || self.imported_project.is_some(), self.english_ui)
    }

    pub(crate) fn new_blank() -> Self {
        let mut doc = Self::new(scene::new_project(), None);
        doc.restore_work_camera(None);
        doc
    }

    pub fn new(mut scene: Scene, source: Option<PathBuf>) -> Self {
        if let Ok(ids) = project::scene_guids(&scene) {
            for (actor, id) in scene.actors.iter_mut().zip(ids) {
                actor.model.actor_guid = Some(id);
            }
        }
        let actor = scene
            .actors
            .iter()
            .position(|a| !a.model.vertices.is_empty() && !a.model.bones.is_empty())
            .unwrap_or(0);
        let target = if !scene.camera.is_empty() {
            Target::Camera
        } else {
            Self::actor_target(&scene, actor)
        };
        let name = source
            .as_deref()
            .and_then(Path::file_name)
            .map_or(UNTITLED_PROJECT.into(), |n| {
                n.to_string_lossy().to_string()
            });
        let imported_project = source
            .as_ref()
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pmm")))
            .cloned();
        let path = source.filter(|p| {
            p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("m3we"))
        });
        let last = scene.end;
        let mcp_id = crate::mcp::new_id();
        let mut d = Self {
            book: None,
            cover: None,
            output_state: Default::default(),
            transfer: Default::default(),
            mcp_id,
            recovery_id: mcp_id,
            english_ui: false,
            mmd_keys: false,
            preview_opacity: 1.,
            english_names: false,
            warnings: vec![],
            credits: Default::default(),
            credit_edits: Default::default(),
            credit_sheet: Default::default(),
            clips: Default::default(),
            clip_state: Default::default(),
            sets: Default::default(),
            assignment: Default::default(),
            draft: Default::default(),
            undone_pose: None,
            parenting: Default::default(),
            actor_tools: Default::default(),
            surface_edits: Default::default(),
            order_draft: None,
            lyrics: Default::default(),
            name,
            path,
            imported_project,
            actor,
            target: target.clone(),
            scene,
            axis: 0,
            frame: 0,
            audition_serial: 0,
            playback_edit_version: None,
            view_edit_versions: None,
            playback_prefix: None,
            sel: Set::new(),
            graph: Graph::default(),
            changed: 0,
            saved: 0,
            serial: 0,
            version: 1,
            start: 0,
            last,
            looped: true,
            undo: vec![],
            redo: vec![],
            orbit: None,
            wireframe: Default::default(),
            follow: Default::default(),
            pmm_view: Default::default(),
            fit_work_pending: false,
            timeline: Default::default(),
            physics: Default::default(),
            cache: Default::default(),
            freeze_range: None,
            output: Default::default(),
            hidden: Set::new(),
            isolate_selected: false,
            before_model_preview: None,
            matte_edits: Default::default(),
            markers: Default::default(),
            work_ranges: Vec::new(),
            speed: 1.,
            preview_hz: MONITOR_SYNC,
            folded: Set::new(),
            group: 0,
            face_controls: Default::default(),
            expression_batch: Default::default(),
            query: String::new(),
        };
        d.choose(target);
        d
    }
    pub fn open(p: &Path) -> Result<Self> {
        let (scene, settings) = project::open(p)?;
        Self::from_open(p, scene, settings)
    }
    pub(crate) fn import_notices(&self) -> Vec<String> {
        self.scene
            .actors
            .iter()
            .filter_map(|a| a.model.import_notice(self.english_ui))
            .chain(self.warnings.iter().cloned())
            .collect()
    }
    pub fn from_open(p: &Path, scene: Scene, mut settings: project::Settings) -> Result<Self> {
        let book = settings.book.take();
        let cover = settings.cover.take();
        let mut d = Self::from_scene_settings(p, scene, settings)?;
        if let Some(book) = book {
            let mut parked = std::collections::BTreeMap::new();
            for (id, scene, settings) in book.parked {
                parked.insert(id, Box::new(Self::from_scene_settings(p, scene, settings)?));
            }
            let next_id=book.meta.names.keys().next_back().copied().unwrap_or(0)+1;
            d.book = Some(Box::new(crate::assembly::Book {next_id,meta:book.meta, parked, modified:false}));
            d.refresh_sequence()?;
        }
        d.cover = cover;
        d.cover = d.project_cover();
        Ok(d)
    }
    fn from_scene_settings(p: &Path, scene: Scene, settings: project::Settings) -> Result<Self> {
        let mut d = Self::new(scene, Some(p.to_owned()));
        d.warnings = settings.warnings;
        let skipped = d.sets.restore(&d.scene, settings.bone_sets);
        if skipped > 0 {
            d.warnings.push(format!("ボーンが見つからないか名前が重複しているため、選択セット {skipped} 件を読み込めませんでした。"));
        }
        d.credits = settings.credits;
        d.credit_sheet = settings.credit_sheet;
        d.clips = settings.clips;
        d.markers = settings.markers;
        d.work_ranges = settings.work_ranges;
        d.lyrics.regions = settings.lyrics;
        d.lyrics.mouths = settings.mouths;
        crate::lip::validate(&d)?;
        d.cache = settings.cache;
        d.cache.validate(&d.scene)?;
        d.physics = settings.job.physics.clone();
        d.output = settings.job;
        d.looped = settings.looped.unwrap_or(true);
        d.speed = settings.playback_speed.filter(|v|(0.125..=4.).contains(v)).unwrap_or(1.);
        d.preview_hz = settings
            .preview_hz
            .filter(|n| valid_preview_rate(*n))
            .unwrap_or(MONITOR_SYNC);
        if let Some((lo, hi)) = settings.range.filter(|(a, b)| a <= b && *b <= d.scene.end) {
            d.start = lo;
            d.last = hi;
        }
        d.seek(settings.frame);
        d.follow = settings.follow;
        d.pmm_view = settings.pmm_view;
        if d.follow.start_in_camera_view.is_none() {
            d.follow.start_in_camera_view = d
                .pmm_view
                .camera
                .or_else(|| d.scene.camera.is_empty().then_some(false));
        }
        d.restore_follow();
        if !d.scene.actors.is_empty()
            && !d.follow.edit
            && d.follow.anchor.is_none()
            && d.follow.start_in_camera_view == Some(false)
        {
            d.fit_work_pending = true;
        }
        if let Some(view) = settings.editor_view {
            let selected=view.focus.clone();
            d.restore_editor_view(view);
            if d.target==selected && !settings.selected_frames.is_empty(){
                let frames=d.keys().frames();
                d.sel=settings.selected_frames.into_iter().filter(|f|frames.binary_search(f).is_ok()).collect();
            }
        }
        d.start_key_workspace();
        Ok(d)
    }
    pub fn save(&mut self, p: PathBuf) -> Result<()> {
        self.save_snapshot()?.write(&p, true)?;
        self.did_save(p, self.changed);
        Ok(())
    }
    pub(crate) fn starts_in_camera_view(&self) -> bool {
        self.orbit.is_none() && matches!(self.target, Target::Camera | Target::Light | Target::Wind)
    }
    pub(crate) fn save_snapshot(&self) -> Result<project::SaveSnapshot> {
        self.save_snapshot_for_range((self.start, self.last))
    }
    pub(crate) fn save_snapshot_for_range(&self, playback: (u32, u32)) -> Result<project::SaveSnapshot> {
        self.save_snapshot_at(playback, self.frame)
    }
    pub(crate) fn save_snapshot_at(&self, playback: (u32, u32), frame: u32) -> Result<project::SaveSnapshot> {
        let data=project::snapshot(&self.scene,self.scene_settings(playback,frame))?;
        self.with_parked_scenes(data)
    }
    pub(crate) fn recovery_snapshot(&self) -> Result<project::SaveSnapshot> {
        if !self.has_drafts() { return self.save_snapshot() }
        // Record pending pose edits in a disposable scene only. Preserve the
        // editor's keys, undo stack and pending edits until a manual save.
        let mut copy=self.duplicate_scene()?;
        copy.draft=self.draft.clone();
        copy.frame=self.frame;
        copy.validate_recording_drafts()?;
        copy.record_pose();
        anyhow::ensure!(copy.draft_count()==0,"未登録の変更を復旧用に保存できません");
        self.with_parked_scenes(copy.save_snapshot()?)
    }
    fn with_parked_scenes(&self,mut data:project::SaveSnapshot)->Result<project::SaveSnapshot> {
        if let Some(book)=&self.book{
            let mut others=std::collections::BTreeMap::new();
            for (&id,d) in &book.parked {
                others.insert(id,project::snapshot(&d.scene,d.scene_settings((d.start,d.last),d.frame))?);
            }
            data.attach(book.meta.clone(),others);
        }
        data.set_cover(self.project_cover());
        Ok(data)
    }
    // Keep the original pin in memory for undo. Only display and save a frame
    // that still belongs to this project, even after trimming a parked shot.
    pub(crate) fn project_cover(&self) -> Option<project::thumbnail::Cover> {
        let mut pin = self.cover?;
        let slot = self.scene_slot(pin.scene)?;
        let last = if pin.scene == 0 {
            let cuts = &self.book.as_ref()?.meta.edit.cuts;
            self.spans(cuts).ok()?.last()?.end()
        } else {
            slot.scene.end
        };
        pin.frame = pin.frame.min(last);
        Some(pin)
    }
    pub(crate) fn duplicate_scene(&self) -> Result<Self> {
        let settings=self.scene_settings((self.start,self.last),self.frame);
        let mut d=Self::from_scene_settings(Path::new("scene.m3we"),self.scene.clone(),settings)?;
        d.path=None;
        Ok(d)
    }
    fn scene_settings(&self, playback:(u32,u32), frame:u32)->project::Settings {
        let mut job = self.committed_output().clone();
        job.reel=None;
        job.physics = self.physics.clone();
            project::Settings {
                book:None,
                thumbnail:None,
                cover:None,
                cut_thumbnails:Default::default(),
                source_folder: None,
                actor_guids: Vec::new(),
                vac_sources: Default::default(),
                editor_view: Some(self.editor_view()),
                follow: {
                    let mut follow = self.follow.clone();
                    follow.playback = self.committed_playback();
                    follow.start_in_camera_view = Some(self.starts_in_camera_view());
                    follow
                },
                pmm_view: self.pmm_view.clone(),
                draw_order: Vec::new(),
                calculation_order: Vec::new(),
                warnings: vec![],
                credits: self.credits.clone(),
                credit_sheet: self.credit_sheet.clone(),
                clips: self.clips.clone(),
                job,
                lyrics: self.lyrics.regions.clone(),
                mouths: self.lyrics.mouths.clone(),
                cache: self.cache.clone(),
                markers: self.markers.clone(),
                work_ranges: self.work_ranges.clone(),
                range: Some(playback),
                frame,
                preview_hz: Some(self.preview_hz),
                looped: Some(self.looped),
                playback_speed:Some(self.speed),
                bone_sets: self.sets.snapshot(&self.scene),
                selected_frames:self.sel.clone(),
            }
    }
    pub(crate) fn did_save(&mut self, p: PathBuf, revision: u64) {
        self.name = p.file_name().unwrap().to_string_lossy().into();
        self.path = Some(p);
        self.imported_project = None;
        self.saved = revision;
        if let Some(book)=&mut self.book{
            book.modified=false;
            for d in book.parked.values_mut(){d.saved=d.changed;}
        }
    }
    pub(crate) fn has_unsaved_changes(&self)->bool {
        self.changed!=self.saved || self.book.as_ref().is_some_and(|b|
            b.modified || b.parked.values().any(|d|d.changed!=d.saved))
    }
    pub fn dirty(&self) -> bool {
        self.has_unsaved_changes() || self.has_drafts()
    }
    // A display-rate change only changes presentation sampling. Leave the
    // clock, queued audio and physics cache on their original time base.
    pub(crate) fn set_preview_hz(&mut self, hz: u32) {
        if self.preview_hz != hz {
            self.preview_hz = hz;
            self.mark_project_change();
        }
    }
    pub fn actor_target(s: &Scene, i: usize) -> Target {
        let Some(a) = s.actors.get(i) else {
            return Target::Camera;
        };
        if !a.accessory.is_empty() {
            return Target::Accessory(i);
        }
        a.model.root_bone()
            .map_or(Target::Camera, |b| Target::Bone(i, b.name.clone()))
    }
    pub(crate) fn choose_scene_row(&mut self, t: Target) {
        let preserve = self.keeps_pose_selection(&t);
        self.choose(t);
        if preserve {
            self.timeline.selected_rows.retain(|row| matches!(row, Target::Bone(i, _) if *i == self.actor));
        } else {
            self.timeline.selected_rows.clear();
        }
        self.follow_scene_track();
    }
    fn keeps_pose_selection(&self, t: &Target) -> bool {
        matches!(t, Target::Face(i, _) if *i == self.actor)
            && (matches!(&self.target, Target::Bone(i, _) if *i == self.actor)
                || self.timeline.selected_rows.iter().any(|r| matches!(r, Target::Bone(i, _) if *i == self.actor)))
    }
    pub fn choose(&mut self, t: Target) {
        if t != Target::Camera {
            self.follow.finder = None;
            self.follow.stage_selected = false;
            self.follow.stage_picker = false;
        }
        self.sets.resume_draft_navigation = false;
        if matches!(t, Target::Camera | Target::Light | Target::Wind) {
            self.remember_work_selection();
        }
        self.track_face_choice(&t);
        if !self.keeps_pose_selection(&t) {
            self.sync_display_target(&t);
        }
        self.reveal_finger(&t);
        self.timeline.curve_lanes = None;
        // Match the property group shown on first selection in FrameWeave:
        // bone rotation Z, camera target X, otherwise the first channel.
        self.axis = if t == Target::Light && self.scene.rig.kind() == crate::rig::Kind::Ambient {
            3 // Ambient light only has color channels.
        } else { Self::default_axis(&t) };
        if let Target::Bone(i, _) | Target::Face(i, _) | Target::Accessory(i) = &t {
            self.actor = *i;
        }
        self.target = t;
        self.sel.clear();
        // The key list shares one time window across tracks. Fit the value
        // axis when the graph is opened, not on every change of bone here.
        if self.timeline.mode != crate::sheet::Mode::Overview || self.graph.span <= 0. {
            self.fit();
        }
    }
    pub(crate) fn default_axis(t: &Target) -> usize {
        match t { Target::Bone(..) => 5, Target::Wind => 3, _ => 0 }
    }
    pub fn title(&self) -> String {
        self.display_target(&self.target)
    }
    pub fn display_target(&self, t: &Target) -> String {
        let english = self.english_names;
        let actor = |i: usize| self.scene.actors.get(i).map(|a| &a.model);
        match t {
            Target::Accessory(i) => actor(*i).map_or("", |m| m.label(english)).into(),
            Target::Bone(i, n) => actor(*i)
                .map_or(n.as_str(), |m| m.bone_label(n, english))
                .into(),
            Target::Face(i, n) => actor(*i)
                .map_or(n.as_str(), |m| m.face_label(n, english))
                .into(),
            Target::Camera if self.scene.rig.cameras.len() > 1 =>
                format!("{} {}", if self.english_ui { "Camera" } else { "カメラ" }, self.scene.rig.camera + 1),
            Target::Light if self.scene.rig.lights.len() > 1 =>
                format!("{} {}", if self.english_ui { "Light" } else { "ライト" }, self.scene.rig.light + 1),
            Target::Camera if self.english_ui => "Camera".into(),
            Target::Light if self.english_ui => "Light".into(),
            Target::Wind if self.english_ui => "Wind".into(),
            _ => t.caption(&self.scene),
        }
    }
    pub fn display_axis(&self, t: &Target, i: usize) -> &'static str {
        // Keep the wire labels in Target::labels stable for MCP clients.
        if !self.english_ui && i == 0 && matches!(t, Target::Face(..)) {
            return "強さ";
        }
        let s = if *t == Target::Light && self.scene.rig.kind() == crate::rig::Kind::Point && i < 3 {
            ["位置 X", "位置 Y", "位置 Z"][i]
        } else { t.labels().get(i).copied().unwrap_or("") };
        if self.english_ui {
            crate::language::translate(s)
        } else {
            s
        }
    }
    pub fn keys(&self) -> Keys {
        self.target.read(&self.scene)
    }
    pub fn fit(&mut self) {
        let (a, b) = if self.sel.len() > 1 {
            (*self.sel.first().unwrap(), *self.sel.last().unwrap())
        } else {
            (0, self.scene.end)
        };
        let span = b.saturating_sub(a).max(8) as f32;
        self.graph.left = a as f32 - span * 0.047;
        self.graph.span = span * 1.08;
        // fit_graph_axes sets both bounds for the visible channels in one pass.
        self.fit_graph_axes();
    }
    pub(crate) fn playback_start_at(&self, cursor: u32) -> u32 {
        self.playback_start_in(cursor, (self.start, self.last))
    }

    pub(crate) fn playback_start_in(&self, cursor: u32, (lo, hi): (u32, u32)) -> u32 {
        if self.pmm_view.play_from_cursor && (lo..hi).contains(&cursor) {
            cursor
        } else {
            lo
        }
    }

    pub(crate) fn playback_positions(&self, audition: Option<u32>) -> (u32, Option<u32>) {
        (
            audition.unwrap_or_else(|| self.playback_start_at(self.frame)),
            (audition.is_some() || !self.pmm_view.move_cursor).then_some(self.frame),
        )
    }
    pub fn seek(&mut self, f: u32) {
        if f.min(self.scene.end) != self.frame {
            self.follow.finder = None;
            self.follow.stage_picker = false;
            self.undone_pose = None;
        }
        self.frame = f.min(self.scene.end)
    }
    pub(crate) fn ruler_seek(&mut self, frame: u32) {
        let previous = self.frame;
        self.seek(frame);
        if previous != self.frame {
            self.audition_serial = self.audition_serial.wrapping_add(1);
        }
    }
    pub fn jump(&mut self, next: bool) {
        if self.is_sequence() && let Some(reel)=&self.output.reel {
            let spans=&reel.spans;
            let target=if next {spans.iter().find(|s|s.start>self.frame)}
                else {spans.iter().rev().find(|s|s.start<self.frame)};
            let frame=target.map(|s|s.start).unwrap_or(if next {self.scene.end}else{0});
            if let Some(span)=target.or_else(||if next{spans.last()}else{spans.first()}) {
                self.book.as_mut().unwrap().meta.edit.selected=Some(span.cut.id);
            }
            self.seek_in_view(frame);
            return
        }
        let frame = self.next_transport_key(next)
            .unwrap_or(if next { self.scene.end } else { 0 });
        self.scrub(frame);
    }
    // Explicit transport commands select the key they land on. Ruler drags,
    // playback, and programmatic seeks keep the current selection intact.
    pub(crate) fn scrub(&mut self, frame: u32) {
        self.seek_in_view(frame);
        self.select_transport_key();
    }
    pub(crate) fn seek_in_view(&mut self, frame: u32) {
        self.seek(frame);
        self.audition_serial = self.audition_serial.wrapping_add(1);
        let f = self.frame as f32;
        if f < self.graph.left || f > self.graph.left + self.graph.span {
            self.graph.left = f - self.graph.span * 0.45;
        }
        self.reveal_transport_value();
    }
    pub fn snapshot(&self) -> Edit {
        self.snapshot_tracks(std::iter::once(&self.target))
    }
    fn edit_cursor(&self) -> EditCursor {
        let bones = self.timeline.selected_rows.iter()
            .filter(|t| matches!(t, Target::Bone(i, _) if *i == self.actor))
            .cloned()
            .collect();
        EditCursor { actor: self.actor, frame: self.frame, bones }
    }
    fn restore_cursor(&mut self, cursor: &EditCursor) {
        self.actor = match &self.target {
            Target::Face(i, _) | Target::Bone(i, _) | Target::Accessory(i) => *i,
            _ => cursor.actor.min(self.scene.actors.len().saturating_sub(1)),
        };
        // Drop the previous model's rows before restoring this model's picks,
        // so a deferred repaint cannot discard the newly restored selection.
        self.sync_timeline_actor();
        self.timeline.selected_rows.retain(|row| !matches!(row, Target::Bone(..)));
        if matches!(self.target, Target::Bone(..) | Target::Face(..)) && self.actor == cursor.actor {
            self.timeline.selected_rows.extend(cursor.bones.iter().cloned());
        }
        self.seek(cursor.frame);
    }
    pub(crate) fn snapshot_tracks<'a>(&self, targets: impl IntoIterator<Item = &'a Target>) -> Edit {
        let mut edit = Edit {
            channels: Vec::new(),
            view_target: None,
            placed_track: None,
            voice_media: None,
            absent: Set::new(),
            original_rows: self.original_rows(),
            selection: self.sel.clone(),
            graph_selection: None,
            keys_only: false,
            traced: false,
            cursor: self.edit_cursor(),
            end: self.scene.end,
            range: (self.start, self.last),
            axis: self.axis,
            id: self.changed,
        };
        for target in targets {
            edit.remember(&self.scene, target.clone(), target.read(&self.scene));
        }
        edit
    }
    /// Install one validated result per track. Use the same exchange as
    /// undo so previously absent rows and explicitly empty rows stay distinct.
    pub(crate) fn replace_tracks(&mut self, channels: Vec<(Target, Keys)>) -> Edit {
        let mut before = self.snapshot_tracks(std::iter::empty());
        before.channels = channels;
        before.exchange_channels(&mut self.scene, false);
        before
    }
    pub fn mark(&mut self) {
        self.mark_project_change();
        self.version += 1;
    }

    // Range playback options are saved with the project but cannot affect
    // evaluated poses. Bumping the solver version would restart live physics.
    pub(crate) fn mark_project_change(&mut self) {
        self.serial += 1;
        self.changed = self.serial;
        self.redo.clear()
    }
    fn swap_orders(&mut self, changes: &mut [(bool, Vec<usize>)]) {
        for (models, order) in changes {
            if *models {
                std::mem::swap(&mut self.scene.calculation_order, order);
                self.cache.reset();
            } else {
                std::mem::swap(&mut self.scene.draw_order, order);
            }
        }
    }
    pub(crate) fn edit_orders(&mut self, mut changes: Vec<(bool, Vec<usize>)>) {
        if !changes.is_empty() {
            self.swap_orders(&mut changes);
            self.push_history(HistoryChange::Order(changes));
        }
    }
    pub(crate) fn commit_rig(&mut self, before: crate::rig::Snapshot, action: crate::rig::Action) {
        self.commit_constraint(before, HistoryAction::Rig(action));
    }
    pub(crate) fn commit_constraint(&mut self, before: crate::rig::Snapshot, action: HistoryAction) {
        let previous = self.changed;
        self.push_history(HistoryChange::Rig(Box::new(before)));
        self.describe_edit(previous, action);
    }
    // Only the two affected entries change. A trim never owns the camera
    // motion, light keys or other switches, even on a multi-track scene.
    pub(crate) fn edit_camera_cut(&mut self, from: Option<(u32, usize)>, to: Option<(u32, usize)>) {
        self.edit_shot(from,to,None);
    }
    pub(crate) fn edit_shot(&mut self, from: Option<(u32, usize)>, to: Option<(u32, usize)>, frames:Option<u32>) {
        let length=from.and_then(|(at,_)| self.scene.rig.dissolves.get(&at)).copied().unwrap_or(0);
        let from=from.map(|(at,cam)|(at,cam,length));
        let to=to.map(|(at,cam)|(at,cam,frames.unwrap_or(length)));
        if from == to { return; }
        self.apply_camera_cut(from, to);
        self.push_history(HistoryChange::CameraCut(from, to));
    }
    fn apply_camera_cut(&mut self, from: Option<(u32, usize, u32)>, to: Option<(u32, usize, u32)>) {
        self.follow.finder = None;
        self.follow.stage_picker = false;
        if let Some((at, ..)) = from {
            self.scene.rig.cuts.remove(&at);
            self.scene.rig.dissolves.remove(&at);
        }
        if let Some((at, camera, length)) = to {
            self.scene.rig.cuts.insert(at, camera);
            if length>0 { self.scene.rig.dissolves.insert(at,length); }
        }
    }
    pub(crate) fn remove_source(&mut self,id:u32)->Result<()>{
        anyhow::ensure!(self.is_sequence() && id!=0,"シーケンスから元シーンを選択してください");
        let book=self.book.as_mut().unwrap();
        anyhow::ensure!(book.meta.names.len()>1,"シーンを1つ以上残してください");
        anyhow::ensure!(!book.meta.edit.cuts.iter().any(|c|c.scene==id),"シーケンスで使用中です。先にカットを取り除いてください");
        let name=book.meta.names.remove(&id).ok_or_else(||anyhow::anyhow!("シーンが見つかりません"))?;
        let source=book.parked.remove(&id).unwrap();
        let last=book.meta.last_scene;
        if last==id {book.meta.last_scene=*book.meta.names.keys().next().unwrap();}
        self.push_history(HistoryChange::Source(id,last,Some((name,source))));
        Ok(())
    }
    pub(crate) fn apply_sequence_edit(&mut self,next:crate::assembly::EditList)->Result<()>{
        self.commit_cuts(next,None)
    }
    pub(crate) fn commit_cuts(&mut self,next:crate::assembly::EditList,copy:Option<u32>)->Result<()>{
        anyhow::ensure!(self.is_sequence(),"シーケンスを開いてください");
        let book=self.book.as_ref().unwrap();
        if book.meta.edit==next{return Ok(())}
        let mut check=book.meta.clone();
        check.edit=next;
        check.validate(&book.parked.keys().copied().chain([0]).collect())?;
        self.spans(&check.edit.cuts)?;
        let copy=copy.map(|id|CutCopy{id,previous:book.meta.last_scene,parked:None});
        let old=std::mem::replace(&mut self.book.as_mut().unwrap().meta.edit,check.edit);
        self.push_history(HistoryChange::Sequence(Box::new(SequenceChange{
            edit:old,range:(self.start,self.last),copy,
        })));
        self.refresh_sequence()
    }
    fn push_history(&mut self, change: HistoryChange) {
        if self.undo.len() >= HISTORY_LIMIT {
            self.undo.remove(0);
        }
        let (before, settings_view) = match &change {
            HistoryChange::Tracks(edit) | HistoryChange::Property(edit) => (edit.id, None),
            _ => (self.changed, Some((self.target.clone(), self.axis, self.edit_cursor()))),
        };
        self.mark();
        self.history_change_finished(&change);
        self.undo.push(HistoryEntry {
            change_id: self.changed,
            mcp_grant: None,
            rig_tracks: (self.scene.rig.camera, self.scene.rig.light),
            before,
            after: self.changed,
            change,
            action: None,
            settings_view,
        });
    }
    // The automatic close-up is temporary. Do not change the camera track,
    // the current frame, or the model being edited when returning to the scene.
    pub(crate) fn leave_model_preview(&mut self) -> bool {
        let Some(view) = self.before_model_preview.take() else { return false };
        if !self.isolate_selected { return false; }
        self.isolate_selected = false;
        self.orbit = view.orbit;
        self.fit_work_pending = view.fit;
        self.follow.edit = view.edit;
        self.follow.explicit_output = view.output;
        true
    }

    pub(crate) fn refresh_toon(&mut self) {
        let source = self.path.as_deref().or(self.imported_project.as_deref());
        self.output.resolve_toon(source, &self.scene.actors);
    }

    pub(crate) fn append_actor(&mut self, actor: crate::motion::Actor, focus: bool, solo: bool) {
        let index = self.scene.actors.len();
        let mut change = Box::new(Addition {
            framing: self.scene.rig.framing,
            stored: None, orbit: self.orbit, follow: self.follow.clone(),
            fit: self.fit_work_pending, solo: self.isolate_selected, opacity: self.preview_opacity,
            previous_view: self.before_model_preview,
            selection: (self.target.clone(), self.axis, self.edit_cursor()),
        });
        self.scene.actors.push(actor);
        if index == 0 && !self.follow.explicit_output && self.imported_project.is_none() {
            self.scene.frame_first_model();
        }
        self.refresh_toon();
        let previous = change.selection.clone();
        if focus {
            self.leave_model_preview();
            self.query.clear();
            self.choose_scene_row(Self::actor_target(&self.scene, index));
            if solo || (index == 0 && self.scene.camera.is_empty() && !self.follow.explicit_output) {
                self.isolate_selected = solo && index > 0;
                self.before_model_preview = self.isolate_selected.then_some(ModelView {
                    orbit: self.orbit, fit: self.fit_work_pending,
                    edit: self.follow.edit, output: self.follow.explicit_output,
                });
                self.follow.edit = false;
                self.follow.explicit_output = false;
                self.orbit = Some(scene::Camera::default());
                self.fit_work_pending = true;
            }
            change.selection = (self.target.clone(), self.axis, self.edit_cursor());
        }
        self.push_history(HistoryChange::Addition(change));
        self.undo.last_mut().unwrap().settings_view = Some(previous);
    }

    pub(crate) fn commit_output_setting(&mut self, change: crate::ui::output_tools::OutputChange) {
        self.push_history(HistoryChange::Output(Box::new(change)));
    }
    pub(crate) fn commit_corrections(&mut self, actor: usize, previous: Vec<crate::corrections::Layer>) {
        self.cache.reset();
        self.push_history(HistoryChange::Corrections(actor, previous));
    }
    // Marker edits neither change animation data nor detach studio clips.
    // Keep just the changed marker, even for a large scene or dense track.
    pub(crate) fn edit_markers(&mut self, changes: Vec<MarkerChange>) {
        if changes.is_empty() {
            return;
        }
        for change in &changes {
            self.apply_marker(change.from.as_ref(), change.to.as_ref());
        }
        self.push_history(HistoryChange::Markers(changes));
    }
    fn apply_marker(&mut self, from: Option<&(u32, String)>, to: Option<&(u32, String)>) {
        if let Some((frame, _)) = from {
            self.markers.remove(frame);
            if self.timeline.selected_marker == Some(*frame) {
                self.timeline.selected_marker = to.map(|(f, _)| *f);
            }
        }
        if let Some((frame, name)) = to {
            self.markers.insert(*frame, name.clone());
        }
    }
    pub(crate) fn edit_physics(&mut self, apply: impl FnOnce(&mut crate::physics::Options)) {
        let previous = self.physics.clone();
        apply(&mut self.physics);
        if self.physics != previous {
            self.cache.reset();
            self.push_history(HistoryChange::Physics(Box::new(previous), None));
        }
    }
    pub(crate) fn reset_physics(&mut self) {
        if self.physics == Default::default() && self.scene.wind.is_empty() { return; }
        let before = Box::new(std::mem::take(&mut self.physics));
        let wind = std::mem::take(&mut self.scene.wind);
        self.timeline.group.remove(&Target::Wind);
        if self.target == Target::Wind { self.sel.clear(); }
        self.cache.reset();
        self.push_history(HistoryChange::Physics(before, Some(wind)));
    }
    pub(crate) fn take_playback_edit(&mut self) -> bool {
        self.playback_edit_version.take() == Some(self.version)
    }
    pub(crate) fn playback_revision(&self) -> u64 {
        self.physics_revision_at(self.version)
    }
    fn physics_revision_at(&self, version: u64) -> u64 {
        match self.view_edit_versions {
            Some((first, last)) if last == version => first,
            _ => version,
        }
    }
    pub(crate) fn watch_playback_prefix(&mut self, source: u64) {
        self.playback_prefix = Some(PlaybackPrefix { source, through: source, before: u32::MAX });
    }
    pub(crate) fn playback_limit(&self, source: u64) -> Option<u32> {
        let p = self.playback_prefix.as_ref()?;
        (p.source == source && p.through == self.playback_revision()).then_some(p.before)
    }
    fn retain_bone_prefix(&mut self, boundary: u32, graph: bool) {
        if graph {
            self.cache.retain_before_key(self.version, &self.physics, self.frame, boundary);
        }
        let previous = self.physics_revision_at(self.version - 1);
        if let Some(p) = &mut self.playback_prefix && p.through == previous {
            p.before = p.before.min(boundary);
            p.through = self.version;
        }
    }
    // The UI and save history still need a fresh revision on every edit.
    // Apply the same physics rules when recording, undoing and redoing.
    fn history_change_finished(&mut self, change: &HistoryChange) {
        match change {
            HistoryChange::Tracks(edit) => self.track_edit_finished(edit),
            HistoryChange::Rig(_) | HistoryChange::CameraCut(..) | HistoryChange::Property(_)
            | HistoryChange::Markers(_) | HistoryChange::WorkRange(..)
            | HistoryChange::LoopRange(..) | HistoryChange::Output(_) | HistoryChange::Sequence(_) | HistoryChange::Source(..) => self.retain_view_physics(),
            HistoryChange::Addition(_) | HistoryChange::Order(_) | HistoryChange::Physics(..) | HistoryChange::Corrections(..) => {}
        }
    }
    fn track_edit_finished(&mut self, edit: &Edit) {
        if !edit.channels.is_empty() {
            self.playback_edit_version = Some(self.version);
        }
        if !edit.keys_only {
            return;
        }
        if edit.view_only(self) {
            self.retain_view_physics();
        } else if (edit.graph_selection.is_some() || (self.physics.mode == crate::physics::Mode::Playback
            && self.playback_prefix.is_some()))
            && let Some(boundary) = self.graph_bone_boundary(edit, None)
        {
            self.retain_bone_prefix(boundary, edit.graph_selection.is_some());
        } else if let Some((Target::Bone(actor, _), _)) = edit.channels.first()
            && edit.channels.iter().all(|(t, _)| matches!(t, Target::Bone(i, _) if i == actor))
        {
            self.note_bone_edit(*actor);
        }
    }
    pub(crate) fn note_bone_edit(&mut self, actor: usize) {
        if self.physics.mode == crate::physics::Mode::Always && self.clip_state.preview.is_none()
            && self.draft.faces.is_empty() && self.draft.accessories.is_empty()
            && self.draft.changes.keys().all(|(i, _)| *i == actor)
            && self.visual_mouth_preview()
        {
            self.cache.note_actor_edit(self.version, actor);
        }
    }
    pub(crate) fn bone_preview_changed(&mut self, actor: usize, visual: bool) {
        self.preview_changed(visual);
        self.note_bone_edit(actor);
    }
    // The live lane may already contain a previous preview. While dragging,
    // include its old and new positions as well as the original selection.
    // On commit, cancel and history navigation the two lanes can be compared
    // directly. A pending pose replaces the whole lane, so has no safe prefix.
    fn graph_bone_boundary(&self, edit: &Edit, first: Option<u32>) -> Option<u32> {
        if self.draft_count() != 0 || self.clip_state.preview.is_some()
            || !self.visual_mouth_preview() || self.frame > crate::physics::MAX_VIEW_GAP + 1
        {
            return None;
        }
        let mut boundary = None;
        for (target, keys) in &edit.channels {
            if matches!(target, Target::Light | Target::Camera) {
                continue;
            }
            let (Target::Bone(i, name), Keys::Bone(keys)) = (target, keys) else { return None };
            let count = if let Some(first) = first {
                keys.partition_point(|k| k.frame < first)
            } else {
                let live = self.scene.actors.get(*i)?.motion.bones.get(name)?;
                // At most one key per frame. A longer common prefix need
                // not be scanned to cover an ordinary viewport replay.
                keys.iter().zip(live).take((crate::physics::MAX_VIEW_GAP + 2) as usize)
                    .take_while(|(a, b)| a == b).count()
            };
            let at = keys.get(count.checked_sub(1)?)?.frame;
            boundary = Some(at.min(boundary.unwrap_or(at)));
        }
        boundary
    }
    pub(crate) fn graph_preview_changed(&mut self, edit: &Edit, first: u32) {
        self.refresh_motion_preview();
        let visual = edit.view_only(self);
        self.preview_changed(visual);
        if !visual && let Some(boundary) = self.graph_bone_boundary(edit, Some(first)) {
            self.retain_bone_prefix(boundary, true);
        }
    }
    pub(crate) fn visual_morph(&self, actor: usize, name: &str) -> bool {
        self.scene.actors.get(actor).is_some_and(|a| a.model.visual_morph(name))
    }
    pub(crate) fn visual_drafts_only(&self) -> bool {
        self.draft.accessories.is_empty()
            && self.draft.faces.keys().all(|(i, name)| self.visual_morph(*i, name))
            && crate::physics::visual_bones(
                &self.scene, self.draft.changes.keys().map(|(i, name)| (*i, name.as_str())),
            )
    }
    fn retain_view_physics(&mut self) {
        if self.clip_state.preview.is_none() && self.visual_drafts_only() && self.visual_mouth_preview() {
            let previous = self.version - 1;
            self.cache.retain_view_edit(previous, self.version, &self.physics);
            if self.physics.mode == crate::physics::Mode::Playback {
                let first = self.physics_revision_at(previous);
                self.view_edit_versions = Some((first, self.version));
            }
        }
    }
    pub(crate) fn key_preview_changed(&mut self, edit: &Edit) {
        self.refresh_motion_preview();
        self.preview_changed(edit.view_only(self));
    }
    pub(crate) fn preview_changed(&mut self, view_only: bool) {
        self.undone_pose = None;
        self.version += 1;
        if view_only {
            self.retain_view_physics();
        }
    }
    pub(crate) fn cancel_key_preview(&mut self, edit: Edit) {
        let view_only = edit.view_only(self);
        let boundary = if view_only { None } else { self.graph_bone_boundary(&edit, None) };
        self.apply(edit);
        if view_only {
            self.retain_view_physics();
        } else if let Some(boundary) = boundary {
            self.retain_bone_prefix(boundary, true);
        }
    }
    pub(crate) fn commit_keys(&mut self, mut before: Edit) {
        before.keys_only = true;
        self.commit(before);
    }
    pub fn commit(&mut self, mut before: Edit) {
        before.original_rows = self.original_rows();
        self.push_history(HistoryChange::Tracks(before));
        self.sync_clip_edit();
        if !self.clip_state.editing_clip {
            crate::clips::layers::refresh(&mut self.scene, &self.clips);
        }
        if let Some(&f) = self.sel.last() {
            self.extend(f);
        }
    }
    pub(crate) fn retain_trace(&mut self, previous_version: u64) {
        self.cache.retain_trace(
            &self.scene, self.frame, previous_version, self.version, &self.physics,
        );
    }
    pub(crate) fn range_with_edge(&self, start: bool, frame: u32) -> (u32, u32) {
        if start { (frame, self.last.max(frame)) } else { (self.start.min(frame), frame) }
    }
    pub(crate) fn range_caption(&self, lo: u32, hi: u32) -> String {
        let count = hi - lo + 1;
        if self.english_ui {
            let unit = if count == 1 { "frame" } else { "frames" };
            format!("Playback range   {lo} – {hi} F   /   {count} {unit}")
        } else {
            format!("再生範囲   {lo} – {hi} F   /   {count} フレーム")
        }
    }
    pub(crate) fn edit_playback_range(&mut self, lo: u32, hi: u32) -> String {
        self.set_range(lo, hi);
        self.range_caption(self.start, self.last)
    }
    pub(crate) fn save_work_range(&mut self, name: &str) -> Result<usize> {
        let range = project::WorkRange {
            name: name.trim().to_owned(),
            start: self.start,
            end: self.last,
        };
        range.validate()?;
        let index = self.work_ranges.len();
        self.work_ranges.push(range);
        self.push_history(HistoryChange::WorkRange(index, None));
        Ok(index)
    }
    pub(crate) fn remove_work_range(&mut self, index: usize) -> Result<()> {
        ensure!(index < self.work_ranges.len(), "作業区間を選択してください");
        let range = self.work_ranges.remove(index);
        self.push_history(HistoryChange::WorkRange(index, Some(range)));
        Ok(())
    }
    pub(crate) fn recall_work_range(&mut self, index: usize, repeat: bool) -> Result<()> {
        ensure!(index < self.work_ranges.len(), "作業区間を選択してください");
        let range = &self.work_ranges[index];
        let (start, end) = (range.start, range.end);
        ensure!(end <= self.scene.end, "区間が作品の長さを超えています。最終 F を {end} 以上にしてください");
        ensure!(!self.has_drafts() || (!repeat && self.frame == start),
            "未登録の変更を登録するか破棄してください");
        if repeat && !self.looped {
            self.push_history(HistoryChange::LoopRange(self.start, self.last, self.looped));
            (self.start, self.last, self.looped) = (start, end, true);
        } else {
            self.set_range(start, end);
        }
        self.seek(start);
        Ok(())
    }
    pub(crate) fn apply_wave_range(&mut self, range: crate::sound::WaveRange) -> String {
        // The audio range may extend the scene. Both changes belong to one
        // undo step, and neither needs a copy of the active motion track.
        let previous_end = self.scene.end;
        self.update_range(range.first, range.last, previous_end.max(range.last));
        let mut caption = format!("音声   {}", self.range_caption(self.start, self.last));
        if self.scene.end != previous_end {
            let label = if self.english_ui { "Extended scene" } else { "最終Fを延長" };
            caption.push_str(&format!("    {label}   {previous_end} → {} F", self.scene.end));
        }
        caption
    }
    pub fn set_range(&mut self, lo: u32, hi: u32) {
        let hi = hi.min(self.scene.end);
        self.update_range(lo.min(hi), hi, self.scene.end);
    }
    // In the editor each searchable lane is ordered by frame. Leave
    // Motion::last_frame exhaustive for raw, potentially unsorted imports.
    pub(crate) fn last_scene_key(&self) -> u32 {
        self.scene.actors.iter().map(|actor| {
            let m = &actor.motion;
            m.bones.values().filter_map(|lane| lane.last().map(|k| k.frame))
                .chain(m.faces.values().filter_map(|lane| lane.last().map(|k| k.frame)))
                .chain(m.switches.last().map(|k| k.frame))
                .chain(actor.accessory.last().map(|k| k.frame))
                .chain(m.camera.iter().map(|k| k.frame))
                .chain(m.lights.iter().map(|k| k.frame))
                .chain(m.shadows.iter().map(|k| k.frame))
                .max().unwrap_or(0)
        })
        .chain(Some(self.scene.rig.last_key()))
        .chain(self.scene.camera.last().map(|k| k.frame))
        .chain(self.scene.lights.last().map(|k| k.frame))
        .chain(self.scene.shadows.last().map(|k| k.frame))
        .max().unwrap_or(0)
    }

    pub(crate) fn validate_scene_end(&self, end: u32) -> Result<()> {
        let min = self.last_scene_key();
        ensure!(end >= min, "{}", if self.english_ui {
            format!("The last key is at {min} F. Enter {min} or later.")
        } else {
            format!("最後のキーは {min} F です。最終フレームには {min} 以上を指定してください")
        });
        Ok(())
    }

    pub(crate) fn range_for_scene_end(&self, end: u32) -> (u32, u32) {
        let last = if self.last == self.scene.end { end } else { self.last.min(end) };
        (self.start.min(last), last)
    }
    pub(crate) fn resize_scene(&mut self, end: u32) -> Result<()> {
        self.validate_scene_end(end)?;
        if end == self.scene.end { return Ok(()); }
        let (start, last) = self.range_for_scene_end(end);
        // The edit only changes scene bounds and cursor. Avoid copying the
        // selected track or touching clip bindings on history navigation.
        self.update_range(start, last, end);
        self.frame = self.frame.min(end);
        self.fit();
        Ok(())
    }
    // The changed property has its own history. Retain the focus, selection
    // and playhead without copying a track or resynchronizing linked clips.
    pub(crate) fn remember_property_edit(&mut self) {
        let mut before = self.snapshot_tracks(std::iter::empty());
        before.view_target = Some(self.target.clone());
        self.push_history(HistoryChange::Property(before));
    }
    fn update_range(&mut self, lo: u32, hi: u32, end: u32) {
        if (lo, hi, end) == (self.start, self.last, self.scene.end) {
            return;
        }
        self.remember_property_edit();
        self.scene.end = end;
        self.start = lo;
        self.last = hi;
    }
    pub fn extend(&mut self, f: u32) {
        if f > self.scene.end {
            if self.last == self.scene.end {
                self.last = f
            }
            self.scene.end = f;
        }
    }
    pub fn apply(&mut self, mut edit: Edit) {
        let t = edit.focus().clone();
        for (dest, k) in edit.channels.drain(..) {
            dest.write(&mut self.scene, k);
        }
        for dest in std::mem::take(&mut edit.absent) {
            match dest {
                Target::Face(i, n) => {
                    if let Some(a) = self.scene.actors.get_mut(i) {
                        a.motion.faces.remove(&n);
                    }
                }
                Target::Bone(i, n) => {
                    if let Some(a) = self.scene.actors.get_mut(i) {
                        a.motion.bones.remove(&n);
                    }
                }
                _ => {}
            }
        }
        crate::clips::layers::refresh(&mut self.scene, &self.clips);
        let revision = edit.id;
        self.exchange_view(t, &mut edit, revision);
    }
    fn exchange_view(&mut self, t: Target, edit: &mut Edit, revision: u64) {
        let reverse_selection = if let Some(other) = edit.graph_selection.take() {
            edit.graph_selection = Some(edit.selection.clone());
            other
        } else if self.target == t {
            std::mem::take(&mut self.sel)
        } else {
            Selection::new()
        };
        std::mem::swap(&mut self.scene.end, &mut edit.end);
        let (start, last) = std::mem::replace(&mut edit.range, (self.start, self.last));
        self.last = last.min(self.scene.end);
        self.start = start.min(self.last);
        self.frame = self.frame.min(self.scene.end);
        if self.target != t {
            self.choose(t);
        }
        // A multi-track snapshot may originate on a bone rotation while its
        // first edited track is a one-dimensional expression.
        self.axis = edit.axis.min(self.target.labels().len().saturating_sub(1));
        self.sel = std::mem::replace(&mut edit.selection, reverse_selection);
        edit.id = std::mem::replace(&mut self.changed, revision);
        self.version += 1;
    }
    fn update_matte(&mut self, i: usize, mode: crate::export::MatteMode) {
        self.output.mattes.retain(|(id, _)| *id != i);
        if mode != crate::export::MatteMode::None {
            self.output.mattes.push((i, mode));
        }
    }
    pub fn set_matte(&mut self, i: usize, mode: crate::export::MatteMode) {
        let prior = self
            .output
            .mattes
            .iter()
            .find(|(id, _)| *id == i)
            .map_or(crate::export::MatteMode::None, |v| v.1);
        if mode == prior || i >= self.scene.actors.len() {
            return;
        }
        self.remember_property_edit();
        self.update_matte(i, mode);
        self.matte_edits.insert(self.changed, (i, prior, mode));
        while self.matte_edits.len() > HISTORY_LIMIT {
            self.matte_edits.pop_first();
        }
    }
    /// Returns the number of keys omitted from the restored selection by the
    /// current key-list filter. The edit itself always covers all its tracks.
    pub fn history(&mut self, redo: bool) -> usize {
        let Some(mut entry) = (if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        }) else {
            return 0;
        };
        self.undone_pose = None;
        // A change that doesn't add an undo step (for example the playback
        // cursor preference) still dirties the project. Do not reuse the old
        // saved revision for a scene that now contains that change.
        if !redo && self.changed != entry.after {
            entry.after = self.changed;
            self.serial += 1;
            entry.before = self.serial;
        }
        let revision = if redo { entry.after } else { entry.before };
        let mut filtered = 0;
        let (camera, light) = entry.rig_tracks;
        let needs = |target: Target| match &entry.change {
            HistoryChange::Rig(_) => true,
            HistoryChange::Tracks(edit) | HistoryChange::Property(edit) => {
                edit.focus() == &target || edit.channels.iter().any(|(t, _)| *t == target)
                    || edit.placed_track.as_ref().is_some_and(|placed| placed.0 == target)
            }
            _ => entry.settings_view.as_ref().is_some_and(|(t, _, _)| *t == target),
        };
        let switch_camera = self.scene.rig.camera != camera && needs(Target::Camera);
        let switch_light = self.scene.rig.light != light && needs(Target::Light);
        if switch_camera { self.scene.activate_camera(camera); }
        if switch_light { self.scene.activate_light(light); }
        if switch_camera || switch_light {
            self.timeline.clear_key_pick();
            self.sel.clear();
        }
        // Refreshing a shorter sequence can clamp the playhead. Remember its
        // position before the refresh and restore it only in settings_view.
        let sequence_frame = matches!(entry.change, HistoryChange::Sequence(_)).then_some(self.frame);
        match &mut entry.change {
            HistoryChange::Tracks(edit) | HistoryChange::Property(edit) => {
                let same_graph = self.timeline.graph_visible() && !self.timeline.speed
                    && edit.placed_track.is_none() && self.axis == edit.axis && &self.target == edit.focus();
                filtered = self.restore_tracks(edit, entry.change_id, revision, redo);
                // Compare the two states at the user's current zoom. A change
                // to easing alone never moves the points framing the interval.
                match (same_graph, entry.action) {
                    (true, Some(HistoryAction::KeyValue | HistoryAction::GraphMove)) => self.reveal_edited_values(None),
                    (true, Some(HistoryAction::Interpolation)) => self.refresh_normalized_levels(),
                    _ => self.fit_graph_axes(),
                }
            }
            HistoryChange::Addition(change) => {
                let framing = self.scene.rig.framing;
                let opacity = self.preview_opacity;
                let solo = self.isolate_selected;
                let previous_view = self.before_model_preview;
                let follow = self.follow.clone();
                let orbit = self.orbit;
                let fit = self.fit_work_pending;
                if let Some(actor) = change.stored.take() {
                    self.scene.actors.push(actor);
                    self.refresh_toon();
                } else {
                    // Any non-undoable structural removal clears the history.
                    let last = self.scene.actors.len() - 1;
                    change.stored = Some(self.remove_actor_at(last, false).expect("last actor exists"));
                }
                self.scene.rig.framing = std::mem::replace(&mut change.framing, framing);
                self.preview_opacity = std::mem::replace(&mut change.opacity, opacity);
                self.isolate_selected = std::mem::replace(&mut change.solo, solo);
                self.before_model_preview = std::mem::replace(&mut change.previous_view, previous_view);
                self.follow = std::mem::replace(&mut change.follow, follow);
                self.orbit = std::mem::replace(&mut change.orbit, orbit);
                self.fit_work_pending = std::mem::replace(&mut change.fit, fit);
                self.sel.clear();
                self.cache.reset();
            }
            HistoryChange::Rig(change) => {
                change.swap(self);
                // Adding/removing a track can change both the valid index
                // range and the selected slot. Use the opposite side next.
                entry.rig_tracks = (self.scene.rig.camera, self.scene.rig.light);
            }
            HistoryChange::Output(change) => change.apply(self, redo),
            HistoryChange::Source(id,last,slot)=>{
                if let Some(book)=&mut self.book {
                    if let Some((name,d))=slot.take(){
                        book.meta.names.insert(*id,name);
                        book.parked.insert(*id,d);
                        book.meta.last_scene=*last;
                    }else if let Some(d)=book.parked.remove(id){
                        *last=book.meta.last_scene;
                        *slot=Some((book.meta.names.remove(id).unwrap(),d));
                        if *last==*id{book.meta.last_scene=*book.meta.names.keys().next().unwrap();}
                    }
                }
            }
            HistoryChange::Sequence(other) => {
                if let Some(book)=&mut self.book {
                    // A detached scene and the cut that uses it share one undo entry.
                    // Keep its full document, including later edits, available to redo.
                    if let Some(copy)=other.copy.as_mut(){
                        if let Some((name,source))=copy.parked.take(){
                            book.meta.names.insert(copy.id,name);
                            book.parked.insert(copy.id,source);
                            book.meta.last_scene=copy.previous;
                        }else if let Some(source)=book.parked.remove(&copy.id){
                            let name=book.meta.names.remove(&copy.id).expect("scene name");
                            copy.parked=Some((name,source));
                            let fallback=copy.previous;
                            copy.previous=book.meta.last_scene;
                            if book.meta.last_scene==copy.id {book.meta.last_scene=fallback;}
                        }
                    }
                    std::mem::swap(&mut book.meta.edit,&mut other.edit);
                    let range=(self.start,self.last);
                    if self.refresh_sequence().is_ok(){
                        self.last=other.range.1.min(self.scene.end);
                        self.start=other.range.0.min(self.last);
                        other.range=range;
                    }
                }
            }
            HistoryChange::Corrections(i, other) => {
                std::mem::swap(&mut self.scene.actors[*i].motion.corrections, other);
                self.cache.reset();
            }
            HistoryChange::WorkRange(index, stored) => {
                if let Some(range) = stored.take() {
                    self.work_ranges.insert(*index, range);
                } else {
                    *stored = Some(self.work_ranges.remove(*index));
                }
            }
            HistoryChange::LoopRange(start, last, looped) => {
                std::mem::swap(start, &mut self.start);
                std::mem::swap(last, &mut self.last);
                std::mem::swap(looped, &mut self.looped);
            }
            HistoryChange::CameraCut(from, to) => {
                if redo { self.apply_camera_cut(*from, *to); }
                else { self.apply_camera_cut(*to, *from); }
            }
            HistoryChange::Markers(changes) => {
                if redo {
                    for change in changes {
                        self.apply_marker(change.from.as_ref(), change.to.as_ref());
                    }
                } else {
                    for change in changes.iter().rev() {
                        self.apply_marker(change.to.as_ref(), change.from.as_ref());
                    }
                }
            }
            HistoryChange::Order(changes) => self.swap_orders(changes),
            HistoryChange::Physics(settings, wind) => {
                if let Some(wind) = wind {
                    std::mem::swap(&mut self.scene.wind, wind);
                    self.timeline.group.remove(&Target::Wind);
                    if self.target == Target::Wind { self.sel.clear(); }
                }
                if self.physics.gravity != settings.gravity {
                    self.clear_gravity_selection();
                }
                std::mem::swap(&mut self.physics, settings);
                self.cache.reset();
            }
        }
        if let Some((target, axis, cursor)) = &mut entry.settings_view {
            self.changed = revision;
            self.version += 1;
            let (left, span) = (self.graph.left, self.graph.span);
            if self.target != *target {
                self.choose(target.clone());
            }
            self.axis = if self.target == Target::Light && *axis < 3
                && self.scene.rig.kind() == crate::rig::Kind::Ambient { 3 } else { *axis };
            let reverse_frame = sequence_frame.unwrap_or(self.frame);
            self.restore_cursor(cursor);
            cursor.frame = reverse_frame;
            self.graph.left = left;
            self.graph.span = span;
            self.fit_graph_axes();
        }
        if let (HistoryChange::Addition(change), Some(view)) = (&mut entry.change, &mut entry.settings_view) {
            std::mem::swap(view, &mut change.selection);
        }
        self.history_change_finished(&entry.change);
        if redo {
            self.undo.push(entry);
        } else {
            self.redo.push(entry);
        }
        filtered
    }
    fn restore_tracks(&mut self, e: &mut Edit, change_id: u64, revision: u64, redo: bool) -> usize {
        let previous_version = self.version;
        self.restore_motion_rows(&e.original_rows);
        if let Some((i, from, to)) = self.matte_edits.get(&change_id).copied() {
            self.update_matte(i, if redo { to } else { from })
        }
        crate::parenting::restore(self, change_id, redo);
        if let Some((i, from, to)) = self.credit_edits.get(&change_id).cloned() {
            self.put_credit(i, if redo { to } else { from });
        }
        self.visibility_history(change_id, redo);
        self.surface_history(change_id, redo);
        self.lyrics.restore(change_id, redo);
        if let Some(media) = &mut e.voice_media {
            media.exchange(self);
        }
        self.clip_history(change_id, redo);
        e.original_rows = self.original_rows();
        self.timeline_history(change_id, redo);
        if !self.lyrics.regions.is_empty() || self.scene.actors.iter().any(|a| !a.motion.phrases.is_empty()) {
            crate::lip::refresh_layers(&mut self.scene, &self.lyrics.regions);
        }
        // History changes the tracks, not the span the user is comparing.
        // choose() may also fit a different track, so retain the time axis
        // even when the edit originated on another model or in another mode.
        let (left, span) = (self.graph.left, self.graph.span);
        // The edited rig remains the same on redo. Capture only the reverse
        // playhead from the view that the user navigated to after the edit.
        let reverse_frame = self.frame;
        e.exchange_channels(&mut self.scene, redo);
        if redo && let Some(placed) = &e.placed_track {
            let (target, axis) = (placed.0.clone(), placed.1);
            self.exchange_view(target, e, revision);
            self.axis = axis;
        } else {
            self.exchange_view(e.focus().clone(), e, revision);
        }
        // apply() also rolls back individual drag previews; only actual
        // history navigation should restore the edit cursor.
        self.restore_cursor(&e.cursor);
        if e.traced && self.frame == reverse_frame {
            self.retain_trace(previous_version);
        }
        e.cursor.frame = reverse_frame;
        let filtered = self.restore_retimed_pick(change_id, redo);
        crate::clips::layers::refresh(&mut self.scene, &self.clips);
        self.graph.left = left;
        self.graph.span = span;
        filtered
    }
    pub fn key(&mut self, value: f32) {
        self.key_at(self.frame, value);
    }
    pub(crate) fn key_at(&mut self, frame: u32, value: f32) {
        if !value.is_finite() {
            return;
        }
        if self.target.same_key_value(&self.scene, frame, self.axis, value) {
            self.sel = Set::from([frame]);
            return;
        }
        let old = self.snapshot();
        let mode = self.insertion();
        if self.target == Target::Wind && self.scene.wind.is_empty() {
            if frame > 1_000_000 || self.axis >= self.target.labels().len() { return; }
            let mut key = self.wind_at(frame);
            crate::track::Channel::set(&mut key, self.axis, value);
            if frame > 0 { self.scene.wind.push(self.wind_at(0)); }
            self.scene.wind.push(key);
        } else if self
            .target
            .insert_key(&mut self.scene, frame, self.axis, value, mode)
            .is_none()
        {
            return;
        }
        self.sel = Set::from([frame]);
        self.commit_keys(old)
    }
    pub fn delete(&mut self) {
        if self.sel.is_empty() {
            return;
        }
        let old = self.snapshot();
        let mut k = self.keys();
        k.remove(&self.sel);
        self.target.write(&mut self.scene, k);
        self.sel.clear();
        self.commit_keys(old)
    }
    /// Keep the visible selection independent of the incoming curves being
    /// edited. A cursor between keys edits the segment, never the cursor frame.
    pub(crate) fn curve_edit(&self, at: u32) -> Option<(Edit, Vec<Selection>)> {
        if self.curve_axis_blocker().is_some() {
            return None;
        }
        let (_, end) = self.target.curve_segment(&self.scene, at, &self.sel)?;
        let mut picks = self.current_keys();
        if picks.is_empty() {
            picks.insert(self.target.clone(), self.sel.clone());
        }
        let multiple = picks.values().map(Selection::len).sum::<usize>() > 1;
        let mut edit = self.snapshot();
        let mut lanes = vec![Selection::new()];
        for (target, mut frames) in picks {
            if std::mem::discriminant(&target) != std::mem::discriminant(&self.target) {
                continue;
            }
            if frames.is_empty() && target == self.target {
                frames.insert(end);
            } else {
                let Some((first, second)) = target.curve_segment(&self.scene, 0, &Selection::new()) else {
                    continue;
                };
                if frames.remove(&first) && !multiple {
                    frames.insert(second);
                }
            }
            if frames.is_empty() {
                continue;
            }
            if target == self.target {
                lanes[0] = frames;
            } else {
                let keys = target.read(&self.scene);
                edit.channels.push((target, keys));
                lanes.push(frames);
            }
        }
        lanes.iter().any(|s| !s.is_empty()).then_some((edit, lanes))
    }

    /// MMD stores one curve per position axis, one shared rotation curve,
    /// then distance and field of view for the camera only.
    pub(crate) fn interpolate_curves(&mut self, shapes: [Option<[u8; 4]>; 6]) {
        let mut mask = 0u8;
        for (lane, shape) in shapes.iter().enumerate() {
            if shape.is_some() {
                mask |= 1 << lane;
            }
        }
        self.transform_curves(mask, |lane, current| shapes[lane].unwrap_or(current));
    }
    pub(crate) fn transform_curves(
        &mut self,
        mask: u8,
        transform: impl Fn(usize, [u8; 4]) -> [u8; 4],
    ) {
        self.transform_curves_at(self.frame, mask, transform);
    }
    pub(crate) fn transform_curves_at(
        &mut self,
        at: u32,
        mask: u8,
        transform: impl Fn(usize, [u8; 4]) -> [u8; 4],
    ) {
        let lanes = self.target.curve_mask();
        if mask & lanes == 0 {
            return;
        }
        let Some((old, picks)) = self.curve_edit(at) else { return };
        let mut changed = false;
        for ((target, _), frames) in old.channels.iter().zip(&picks) {
            if frames.is_empty() {
                continue;
            }
            changed |= target.transform_curves(&mut self.scene, frames, mask & lanes, &transform);
        }
        if changed {
            self.commit_curve_edit(old);
        }
    }
    pub fn expressions(
        &mut self,
        parts: Vec<(String, Vec<FaceKey>)>,
        lo: u32,
        hi: u32,
    ) -> Result<()> {
        self.write_expressions(parts, lo, hi, false)
    }

    pub(crate) fn write_expressions(
        &mut self,
        parts: Vec<(String, Vec<FaceKey>)>,
        lo: u32,
        hi: u32,
        per_channel_range: bool,
    ) -> Result<()> {
        let a = self
            .scene
            .actors
            .get(self.actor)
            .ok_or_else(|| anyhow::anyhow!("モデルを選択してください"))?;
        let mut changes = vec![];
        for (name, new) in parts {
            if !a.model.morphs.iter().any(|m| m.name == name) {
                continue;
            }
            let t = Target::Face(self.actor, name);
            let Keys::Face(mut keys) = t.read(&self.scene) else {
                continue;
            };
            let (from, to) = if per_channel_range {
                let (Some(first), Some(last)) = (new.first(), new.last()) else { continue };
                (first.frame, last.frame)
            } else {
                (lo, hi)
            };
            let first = keys.partition_point(|k| k.frame < from);
            let past = keys.partition_point(|k| k.frame <= to);
            if from <= to && new.first().is_none_or(|k| k.frame >= from)
                && new.last().is_none_or(|k| k.frame <= to)
                && new.is_sorted_by_key(|k| k.frame)
            {
                keys.splice(first..past, new);
            } else {
                keys.retain(|k| k.frame < from || k.frame > to);
                keys.extend(new);
                keys.sort_by_key(|k| k.frame);
            }
            changes.push((t, Keys::Face(keys)));
        }
        ensure!(!changes.is_empty(), "このモデルには対象の表情がありません");
        self.choose(changes[0].0.clone());
        let old = self.snapshot_tracks(changes.iter().map(|(t, _)| t));
        for (t, k) in changes {
            t.write(&mut self.scene, k)
        }
        self.sel = self
            .keys()
            .frames()
            .into_iter()
            .filter(|f| *f >= lo && *f <= hi)
            .collect();
        self.extend(hi);
        self.commit_keys(old);
        self.fit();
        Ok(())
    }
}
impl Keys {
    pub fn write_to(self, d: &mut Document, before: &Edit) {
        d.target.write(&mut d.scene, self);
        d.key_preview_changed(before);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untitled_label_follows_ui_language_without_renaming_projects() {
        let mut doc = Document::new_blank();
        assert_eq!(doc.ui_title(), "新規プロジェクト");
        doc.english_ui = true;
        assert_eq!(doc.ui_title(), "New project");
        assert_eq!(doc.name, "新規プロジェクト");
        assert!(!doc.dirty());
        assert_eq!(Document::project_label("新規プロジェクト", true, true), "新規プロジェクト");
        assert_eq!(Document::project_label("新規プロジェクト.m3we", true, true), "新規プロジェクト.m3we");
        assert_eq!(Document::project_label("夏の散歩", false, true), "夏の散歩");
    }

    #[test]
    fn initial_model_target_uses_the_skeleton_not_a_bone_name() {
        use crate::model::{Bone, Model};
        let bone = |name: &str, parent| Bone { name: name.into(), parent, ..Bone::default() };
        let mut model = Model {
            bones: vec![
                bone("右腕", Some(3)), bone("全ての親", None), bone("センター", Some(4)),
                bone("A", Some(2)), bone("BodyControl", None), bone("B", Some(1)),
            ],
            hierarchy: vec![4, 2, 3, 0, 1, 5],
            ..Model::default()
        };
        // The largest tree wins even when a helper is named "全ての親".
        assert_eq!(model.root_bone().unwrap().name, "BodyControl");
        model.bones[1].parent = Some(3);
        assert_eq!(model.root_bone().unwrap().name, "BodyControl");
        assert!(Model::default().root_bone().is_none());

        let mut scene = crate::test_scene::scene();
        scene.camera.clear();
        let d = Document::new(scene, None);
        assert_eq!(d.target, Target::Bone(0, "全ての親".into()));
        assert!(d.undo.is_empty() && !d.dirty());
    }
    #[test]
    fn playback_revision_stops_at_any_non_view_edit() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.physics.mode = crate::physics::Mode::Playback;
        let initial = d.version;
        d.choose(Target::Camera);
        let before = d.snapshot();
        d.key_preview_changed(&before);
        d.key_preview_changed(&before);
        d.cancel_key_preview(before);
        assert_eq!(d.playback_revision(), initial);
        d.choose(Target::Bone(0, "右腕".into()));
        d.key_at(15, 1.23);
        let moved = d.version;
        assert_ne!(initial, moved);
        d.choose(Target::Light);
        d.key_at(30, 0.375);
        assert_eq!(d.playback_revision(), moved);
        d.history(false);
        assert_eq!(d.playback_revision(), moved);
        d.edit_physics(|o| o.seed ^= 1);
        let changed = d.version;
        d.key_at(30, 0.625);
        assert_ne!(changed, moved);
        assert_eq!(d.playback_revision(), changed);
        let before = d.snapshot();
        d.commit(before);
        assert_eq!(d.playback_revision(), d.version);
    }

    #[test]
    fn playback_edit_hint_only_follows_confirmed_track_changes() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.choose(Target::Camera);
        assert!(!d.take_playback_edit());
        d.key_at(30, 12.5);
        assert!(d.take_playback_edit());
        assert!(!d.take_playback_edit());
        d.history(false);
        assert!(d.take_playback_edit());
        d.history(true);
        assert!(d.take_playback_edit());
        d.key_at(30, 15.);
        let before = d.snapshot();
        d.apply(before);
        assert!(!d.take_playback_edit());
        d.remember_property_edit();
        assert!(!d.take_playback_edit());
        d.history(false);
        assert!(!d.take_playback_edit());
    }

    #[test]
    fn transport_steps_replace_picks_without_changing_ruler_semantics() {
        let mut scene = crate::test_scene::scene();
        scene.end = 120;
        scene.camera = [12, 34, 75].into_iter().map(|frame| crate::motion::CameraKey {
            frame, target: glam::Vec3::new(95., 0., 0.), ..Default::default()
        }).collect();
        let mut d = Document::new(scene, None);
        d.timeline.mode = crate::sheet::Mode::Graph;
        d.choose(crate::track::Target::Camera);
        d.sel = [12, 34].into();
        d.seek(50);
        assert_eq!(d.sel, [12, 34].into());
        d.graph.left = 10.;
        d.graph.span = 20.;
        d.graph.min = -1.;
        d.graph.max = 1.;
        d.scrub(51);
        assert!(d.sel.is_empty());
        assert_eq!(d.graph.left, 42.);
        assert_eq!(d.graph.span, 20.);
        assert!(d.graph.max >= 95.);
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.scrub(34);
        assert_eq!(d.sel, [34].into());
        assert_eq!(d.timeline.group[&d.target], d.sel);
        d.scrub(35);
        assert!(d.sel.is_empty() && d.timeline.group.is_empty());
    }
    #[test]
    fn key_jump_follows_interpolation_endpoints_and_scene_edges() {
        let mut scene = crate::test_scene::scene();
        scene.end = 120;
        scene.camera = [10, 20, 80].into_iter().map(|frame| crate::motion::CameraKey {
            frame, ..Default::default()
        }).collect();
        let mut d = crate::edit::Document::new(scene, None);
        d.choose(crate::track::Target::Camera);
        d.start = 15;
        d.last = 60;
        d.frame = 20;
        d.sel = [10, 20].into();
        d.graph.left = 10.;
        d.graph.span = 15.;
        d.jump(true);
        assert_eq!(d.frame, 80);
        assert_eq!(d.sel, [80].into());
        assert_eq!(d.target.curve_segment(&d.scene, d.frame, &d.sel), Some((20, 80)));
        assert!((d.graph.left..=d.graph.left + d.graph.span).contains(&80.));
        d.jump(true);
        assert_eq!(d.frame, 120);
        assert!(d.sel.is_empty());
        d.frame = 10;
        d.jump(false);
        assert_eq!(d.frame, 0);
        assert!(d.sel.is_empty());
    }
    #[test]
    fn playback_physics_and_seed_roundtrip_without_moving_the_playhead() {
        let mut doc = Document::new(crate::scene::blank(), None);
        let original = doc.physics.clone();
        doc.frame = 23;
        doc.edit_physics(|o| o.play_with_physics_keys = true);
        doc.edit_physics(|o| o.play_with_physics_keys = true);
        doc.edit_physics(|o| o.seed = i32::MIN);
        assert_eq!(doc.undo.len(), 2);
        doc.history(false);
        assert!(doc.physics.play_with_physics_keys);
        assert_eq!(doc.physics.seed, original.seed);
        doc.history(false);
        assert_eq!(doc.physics, original);
        assert!(!doc.dirty());
        doc.history(true);
        doc.history(true);
        assert_eq!(doc.physics.seed, i32::MIN);
        assert!(doc.physics.play_with_physics_keys);
        assert_eq!(doc.frame, 23);
    }
    use crate::{express, presets};

    #[test]
    fn interval_editor_changes_the_incoming_curve_without_seeking_or_inserting() {
        let mut scene = crate::test_scene::scene();
        let keys = [0, 30, 60].map(|frame| CameraKey {
            frame,
            curves: [[20, 20, 107, 107]; 6],
            ..Default::default()
        });
        scene.camera = keys.to_vec();
        let mut d = Document::new(scene, None);
        d.choose(Target::Camera);
        d.frame = 15;
        let segment = |d: &Document| d.target.curve_segment(&d.scene, d.frame, &d.sel);
        assert_eq!(segment(&d), Some((0, 30)));
        assert_eq!(d.inspector_playback_span(), Some((0, 30)));
        let shape = [32, 5, 75, 91];
        d.transform_curves(1, |_, _| shape);
        assert_eq!(d.frame, 15);
        assert!(d.sel.is_empty());
        assert_eq!(d.scene.camera.len(), 3);
        assert_eq!(d.scene.camera[1].curves[0], shape);
        assert_eq!(d.scene.camera[2], keys[2]);
        d.history(false);
        assert_eq!(d.scene.camera, keys);
        d.sel.insert(0);
        d.transform_curves(1, |_, _| shape);
        assert_eq!(d.scene.camera[0], keys[0]);
        assert_eq!(d.scene.camera[1].curves[0], shape);
        d.history(false);
        d.sel = [0, 60].into();
        assert_eq!(segment(&d), Some((30, 60)));
        assert_eq!(d.inspector_playback_span(), Some((30, 60)));
        d.transform_curves(1, |_, _| shape);
        assert_eq!(d.scene.camera[0], keys[0]);
        assert_eq!(d.scene.camera[1], keys[1]);
        assert_eq!(d.scene.camera[2].curves[0], shape);
        d.sel.insert(30);
        d.frame = 60;
        assert_eq!(segment(&d), Some((30, 60)));
        d.frame = 15;
        assert_eq!(segment(&d), Some((0, 30)));
        d.sel.clear();
        d.frame = 100;
        assert_eq!(segment(&d), Some((30, 60)));
        d.scene.camera.truncate(1);
        assert!(segment(&d).is_none());
    }

    #[test]
    fn repeat_key_keeps_redo_but_a_matching_value_at_a_new_time_is_an_edit() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.choose(Target::Face(0, "あ".into()));
        d.key_at(15, 0.);
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        d.key_at(0, 0.);
        d.key_at(0, -1.);
        assert_eq!(d.sel, [0].into());
        assert!(!d.dirty() && d.undo.is_empty() && d.redo.len() == 1);
        d.history(true);
        assert!(d.target.has_key(&d.scene, 15));
    }
    #[test]
    fn scene_length_keeps_motion_and_restores_cursor_and_range() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.choose(Target::Bone(0, "頭".into()));
        d.sel.insert(60);
        let key_buffer = d.scene.actors[0].motion.bones["頭"].as_ptr();
        assert_eq!(d.last_scene_key(), 120);
        assert!(d.resize_scene(119).is_err());
        d.resize_scene(120)?;
        assert!(d.undo.is_empty());
        d.resize_scene(180)?;
        assert_eq!((d.scene.end, d.last), (180, 180));
        assert!(matches!(&d.undo[0].change, HistoryChange::Property(edit) if edit.channels.is_empty()));
        d.set_range(90, 170);
        d.seek(160);
        d.resize_scene(130)?;
        assert_eq!((d.start, d.last, d.frame), (90, 130, 130));
        d.history(false);
        assert_eq!((d.start, d.last, d.frame, d.scene.end), (90, 170, 160, 180));
        d.history(true);
        assert_eq!((d.start, d.last, d.frame, d.scene.end), (90, 130, 130, 130));
        assert!(d.sel.contains(&60));
        assert_eq!(d.scene.actors[0].motion.bones["頭"].as_ptr(), key_buffer);
        Ok(())
    }

    #[test]
    fn matte_history_keeps_focused_key_selection_and_live_track() {
        use crate::export::MatteMode;
        let mut d = Document::new(crate::test_scene::scene(), None);
        let arm = Target::Bone(0, "右腕".into());
        d.choose(arm.clone());
        d.sel = [0, 30].into();
        let original = d.scene.actors[0].motion.bones["右腕"].as_ptr();
        d.set_matte(0, MatteMode::Visible);
        d.choose(Target::Camera);
        d.history(false);
        assert_eq!(d.target, arm);
        assert_eq!(d.sel, [0, 30].into());
        assert_eq!(d.scene.actors[0].motion.bones["右腕"].as_ptr(), original);
        d.history(true);
        assert_eq!(d.output.mattes, [(0, MatteMode::Visible)]);
        assert_eq!(d.scene.actors[0].motion.bones["右腕"].as_ptr(), original);
    }

    #[test]
    fn last_hundred_scene_edits_include_their_auxiliary_data() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let original = d.output.mattes.clone();
        d.set_range(1, 120);
        use crate::export::MatteMode;
        for i in 0..100 {
            d.set_matte(0, if i % 2 == 0 { MatteMode::Visible } else { MatteMode::Isolated });
        }
        assert_eq!(d.undo.len(), 100);
        assert!(d.undo.iter().all(|e| e.tracks().unwrap().channels.is_empty()));
        for _ in 0..99 {
            d.history(false);
        }
        assert_eq!(d.output.mattes, [(0, MatteMode::Visible)]);
        d.history(false);
        assert_eq!(d.output.mattes, original);
        assert_eq!(d.start, 1);
        assert!(d.undo.is_empty());
    }
    #[test]
    fn history_restores_rig_selection_and_view_across_scene_settings() {
        let mut scene = crate::test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let mut d = Document::new(scene, None);
        let right = Target::Bone(0, "右腕".into());
        let left = Target::Bone(0, "左腕".into());
        d.choose(right.clone());
        d.timeline.selected_rows = [right.clone(), left.clone()].into();
        d.axis = 3;
        d.seek(15);
        d.key_at(15, 12.);
        d.choose_scene_row(Target::Bone(1, "左腕".into()));
        d.seek(45);
        d.history(false);
        assert_eq!((d.actor, d.axis, d.frame), (0, 3, 15));
        assert_eq!(d.timeline.selected_rows, [right.clone(), left.clone()].into());
        d.history(true);
        assert_eq!((d.actor, d.axis, d.frame), (0, 3, 45));
        assert_eq!(d.timeline.selected_rows, [right, left].into());

        let brow = Target::Face(0, "怒り".into());
        d.choose_scene_row(brow.clone());
        d.seek(15);
        d.edit_physics(|p| p.seed = 1234);
        assert!(d.undo.last().unwrap().tracks().is_none());
        d.choose_scene_row(Target::Face(1, "笑い".into()));
        d.seek(45);
        (d.graph.left, d.graph.span) = (4., 75.);
        d.history(false);
        assert_eq!(d.target, brow);
        assert_eq!((d.actor, d.frame, d.timeline.selected_rows.len()), (0, 15, 2));
        assert_eq!((d.graph.left, d.graph.span), (4., 75.));
        d.history(true);
        assert_eq!(d.frame, 45);
        assert_eq!(d.physics.seed, 1234);
    }
    #[test]
    fn undo_and_redo_keep_the_current_time_window_across_track_changes() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.choose(Target::Bone(0, "右腕".into()));
        d.sel = [0, 30].into();
        d.seek(15);
        d.key_at(15, 20.);
        d.choose(Target::Bone(0, "左腕".into()));
        for mode in [
            crate::sheet::Mode::Controls,
            crate::sheet::Mode::Overview,
            crate::sheet::Mode::Graph,
        ] {
            d.timeline.mode = mode;
            (d.graph.left, d.graph.span) = (4.5, 89.25);
            d.seek(55);
            d.history(false);
            assert_eq!(d.frame, 15);
            assert_eq!((d.graph.left, d.graph.span), (4.5, 89.25));
            assert_eq!(d.target, Target::Bone(0, "右腕".into()));
            (d.graph.left, d.graph.span) = (8., 65.5);
            d.history(true);
            assert_eq!(d.frame, 55);
            assert_eq!((d.graph.left, d.graph.span), (8., 65.5));
        }
    }

    #[test]
    fn inspector_playback_only_uses_the_incoming_intervals_of_edited_tracks() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let head = Target::Bone(0, "頭".into());
        let arm = Target::Bone(0, "左腕".into());
        d.choose(head.clone());
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.sel = [60].into();
        d.timeline.group = [
            (head.clone(), d.sel.clone()),
            (arm.clone(), [90].into()),
            (Target::Camera, [0, 120].into()),
            (Target::Face(0, "まばたき".into()), [0, 120].into()),
        ].into();
        assert_eq!(d.inspector_playback_span(), Some((30, 90)));
        d.timeline.group.insert(arm, [0].into());
        assert_eq!(d.inspector_playback_span(), Some((30, 60)));
        d.sel = [0].into();
        d.timeline.group.insert(head, d.sel.clone());
        assert_eq!(d.inspector_playback_span(), None);
    }

    #[test]
    fn interval_edits_follow_sheet_selection_and_undo_together() {
        let mut scene = crate::test_scene::scene();
        let bones = [0, 30, 60].map(|frame| BoneKey {
            frame,
            curves: [[20, 20, 107, 107]; 4],
            ..Default::default()
        });
        for name in ["左腕", "右腕"] {
            scene.actors[0].motion.bones.insert(name.into(), bones.to_vec());
        }
        let mut d = Document::new(scene, None);
        let left = Target::Bone(0, "左腕".into());
        let right = Target::Bone(0, "右腕".into());
        d.choose(left.clone());
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.sel = [0, 30].into();
        let mut end = d.scene.camera[0].clone();
        end.frame = 60;
        d.scene.camera.push(end);
        d.timeline.group = [
            (left.clone(), d.sel.clone()),
            (right.clone(), [60].into()),
            (Target::Camera, [60].into()),
        ].into();
        assert_eq!(d.inspector_interval(0, 30, 0), (2, "2 区間".into()));
        assert_eq!(d.inspector_playback_span(), Some((0, 60)));
        let camera = d.scene.camera.clone();
        let shape = [11, 48, 78, 125];
        d.transform_curves(8, |_, _| shape);
        assert_eq!(left.curve_at(&d.scene, 30, 5), Some(shape));
        assert_eq!(right.curve_at(&d.scene, 60, 3), Some(shape));
        assert_eq!(right.curve_at(&d.scene, 30, 5), Some(bones[1].curves[3]));
        assert_eq!(d.scene.camera, camera);
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        for name in ["左腕", "右腕"] {
            assert_eq!(d.scene.actors[0].motion.bones[name], bones);
        }
        d.history(true);
        assert_eq!(left.curve_at(&d.scene, 30, 5), Some(shape));
        assert_eq!(right.curve_at(&d.scene, 60, 3), Some(shape));
    }

    #[test]
    fn multi_lane_curves_restore_selected_camera_and_bone_keys_in_one_undo() {
        let mut scene = crate::test_scene::scene();
        let frames = [0, 10, 20];
        let cameras = frames.map(|frame| CameraKey {
            frame,
            distance: -30.,
            fov: 45.,
            curves: [[frame as u8, 32, 99, 112]; 6],
            ..Default::default()
        });
        let bones = frames.map(|frame| BoneKey {
            frame,
            curves: [[frame as u8, 16, 88, 96]; 4],
            ..Default::default()
        });
        scene.camera = cameras.to_vec();
        scene.actors[0].motion.bones.insert("右腕".into(), bones.to_vec());
        let mut d = Document::new(scene, None);
        d.timeline.mode = crate::sheet::Mode::Graph;
        let x = [4, 42, 81, 113];
        let rotation = [25, 5, 70, 90];
        let distance = [7, 1, 108, 116];
        let fov = [12, 56, 115, 124];
        let shapes = [Some(x), None, None, Some(rotation), Some(distance), Some(fov)];
        for target in [Target::Camera, Target::Bone(0, "右腕".into())] {
            d.target = target;
            d.sel = Selection::from([10, 20]);
            d.interpolate_curves(shapes);
            assert_eq!(d.undo.len(), 1);
            let keys = d.keys();
            for f in [10, 20] {
                assert_eq!(keys.curve(f, 0), Some(x));
                assert_eq!(keys.curve(f, 1).unwrap()[0], f as u8);
                for axis in 3..=5 {
                    assert_eq!(keys.curve(f, axis), Some(rotation));
                }
                if d.target == Target::Camera {
                    assert_eq!(keys.curve(f, 6), Some(distance));
                    assert_eq!(keys.curve(f, 7), Some(fov));
                }
            }
            assert_eq!(keys.curve(0, 0).unwrap()[0], 0);
            d.history(false);
            assert_eq!(d.scene.camera, cameras);
            assert_eq!(d.scene.actors[0].motion.bones["右腕"], bones);

            d.transform_curves(0b1001, |lane, mut curve| {
                curve[1] = curve[0] + lane as u8;
                curve[3] = 255;
                curve
            });
            assert_eq!(d.undo.len(), 1);
            let keys = d.keys();
            for f in [10, 20] {
                assert_eq!(keys.curve(f, 0).unwrap()[1], f as u8);
                assert_eq!(keys.curve(f, 5).unwrap()[1], f as u8 + 3);
                assert_eq!(keys.curve(f, 5).unwrap()[3], 127);
            }
            d.history(false);
            assert_eq!(d.scene.camera, cameras);
            assert_eq!(d.scene.actors[0].motion.bones["右腕"], bones);
        }
        d.target = Target::Face(0, "まばたき".into());
        d.interpolate_curves(shapes);
        assert!(d.undo.is_empty());
    }

    #[test]
    fn history_swaps_multiple_key_buffers_without_copying() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let arm = Target::Bone(0, "右腕".into());
        let face = Target::Face(0, "あ".into());
        d.scene.actors[0].motion.faces.insert(
            "あ".into(),
            (0..20_000).map(|frame| FaceKey { frame, value: 0.0 }).collect(),
        );
        d.extend(19_999);
        d.choose(arm.clone());
        d.sel = [0, 30].into();
        d.seek(15);
        let before = d.snapshot_tracks([&arm, &face, &Target::Camera]);
        let Keys::Face(saved) = &before.channels[1].1 else { panic!() };
        let original = saved.as_ptr();
        let keys = d.scene.actors[0].motion.faces.get_mut("あ").unwrap();
        keys[12_345].value = 0.42;
        let edited = keys.as_ptr();
        let camera = d.scene.camera.as_ptr();
        d.sel = [30].into();
        d.seek(45);
        d.commit(before);
        d.history(false);
        let restored = &d.scene.actors[0].motion.faces["あ"];
        assert_eq!(restored.as_ptr(), original);
        assert_eq!(restored[12_345].value, 0.0);
        assert_eq!((d.frame, &d.sel), (15, &[0, 30].into()));
        let reverse = d.redo.last().unwrap().tracks().unwrap();
        let Keys::Face(keys) = &reverse.channels[1].1 else { panic!() };
        assert_eq!(keys.as_ptr(), edited);
        d.history(true);
        let restored = &d.scene.actors[0].motion.faces["あ"];
        assert_eq!(restored.as_ptr(), edited);
        assert_eq!(restored[12_345].value, 0.42);
        assert_eq!(d.scene.camera.as_ptr(), camera);
        assert_eq!((d.frame, d.sel), (45, [30].into()));
    }

    #[test]
    fn undo_preserves_absent_and_explicitly_empty_morph_tracks() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let faces = &mut d.scene.actors[0].motion.faces;
        faces.remove("まばたき");
        faces.insert("笑い".into(), vec![]);
        let original = faces.clone();
        d.expressions(vec![
            ("まばたき".into(), express::blink(10, 7, 1.)),
            ("笑い".into(), vec![FaceKey { frame: 10, value: 0.6 }]),
        ], 7, 14)?;
        let edited = d.scene.actors[0].motion.faces.clone();
        assert_eq!(edited["笑い"][0].value, 0.6);
        assert!(!edited["まばたき"].is_empty());
        d.history(false);
        assert_eq!(original, d.scene.actors[0].motion.faces);
        d.history(true);
        assert_eq!(edited, d.scene.actors[0].motion.faces);
        Ok(())
    }

    // Point this optional test at a local scene containing a Japanese rig.
    // All changes live in the document only, including the reusable blink.
    #[test]
    #[ignore = "requires M3WE_TEST_SCENE with あ and まばたき"]
    fn expressions_survive_eye_preset_and_undo() -> Result<()> {
        let path = PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").unwrap());
        let mut d = Document::open(&path)?;
        let actor = d.actor;
        let before = scene::pose(&d.scene, 10.)[actor].positions.clone();
        let original = serde_json::to_vec(&d.scene.actors[actor].motion.faces)?;
        let mut lyrics = express::lyrics("あい", 0, 40, 0.85)?;
        for (name, _) in &mut lyrics {
            if name == "え"
                && d.scene.actors[actor]
                    .model
                    .morphs
                    .iter()
                    .any(|m| m.name == "えー")
            {
                *name = "えー".into()
            }
        }
        d.expressions(lyrics, 0, 40)?;
        let lips = scene::pose(&d.scene, 10.)[actor].positions.clone();
        assert_ne!(before, lips);
        let a = Target::Face(actor, "あ".into());
        let eye = Target::Face(actor, "まばたき".into());
        assert!((a.read(&d.scene).value(10., 0) - 0.85).abs() < 1e-5);
        let mouth = serde_json::to_vec(&d.scene.actors[actor].motion.faces["あ"])?;
        d.expressions(vec![("まばたき".into(), express::blink(10, 7, 1.))], 7, 14)?;
        assert_ne!(scene::pose(&d.scene, 10.)[actor].positions, lips);
        assert_eq!(eye.read(&d.scene).value(10., 0), 1.);
        d.frame = 10;
        d.start = 7;
        d.last = 14;
        let preset = presets::preview(&d, presets::Kind::Eyes)?;
        d.frame = 30;
        assert!(presets::apply(&mut d, &preset)? > 0);
        assert_eq!(eye.read(&d.scene).value(30., 0), 1.);
        assert_eq!(
            serde_json::to_vec(&d.scene.actors[actor].motion.faces["あ"])?,
            mouth
        );
        d.history(false);
        d.history(false);
        assert_eq!(scene::pose(&d.scene, 10.)[actor].positions, lips);
        d.history(false);
        assert_eq!(
            original,
            serde_json::to_vec(&d.scene.actors[actor].motion.faces)?
        );
        Ok(())
    }
}
