//! Work-view tools. Projection and guide tracking belong to the document,
//! while camera animation and lighting are always evaluated from scene keys.
use crate::{
    edit::Document,
    scene::{Camera, Pose},
    track::Target,
};
use anyhow::{Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf, time::Instant};

#[path = "camera_vmd.rs"]
pub(crate) mod vmd;

#[derive(Debug, Clone, Copy)]
pub(crate) enum NavButton {
    Orbit,
    Pan,
    Dolly,
}

#[derive(Debug, Clone, Copy)]
enum NavLayer {
    Image,
    Video,
    Secondary,
}

#[derive(Debug, Clone, Copy)]
enum NavSource {
    Work {
        before: Option<Camera>,
        start: Camera,
    },
    Plate {
        layer: NavLayer,
        before: f32,
        scale: f32,
    },
}

#[derive(Debug, Clone, Copy)]
struct Navigation {
    source: NavSource,
    mode: NavButton,
    origin: glam::Vec2,
    gain: f32,
    version: u64,
}

// One definition for the menu directions and the work view readout.
const WORK_DIRECTIONS: [(f32, f32, &str, &str); 6] = [
    (0., 0., "正面", "Front"),
    (0., 180., "背面", "Back"),
    (0., 90., "左面", "Left"),
    (0., -90., "右面", "Right"),
    (-90., 0., "上面", "Top"),
    (90., 0., "下面", "Bottom"),
];

pub(crate) fn work_rotation(i: usize) -> glam::Vec3 {
    let (x, y, _, _) = WORK_DIRECTIONS[i];
    glam::Vec3::new(x, y, 0.) * std::f32::consts::PI / 180.
}

/// World directions in the work camera's frame. Screen Y points down,
/// and positive depth is the end closest to the viewer. No translation,
/// focal length or projection scale belongs in the corner indicator.
pub(crate) fn work_axes(work: &Camera) -> [[f32; 3]; 3] {
    let view = crate::scene::rotate(-work.rotation).conjugate();
    [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| {
        let v = view * axis;
        [v.x, -v.y, -v.z]
    })
}

pub(crate) fn work_projection_label(work: &Camera, en: bool) -> String {
    let projection = match (work.perspective, en) {
        (true, true) => "Perspective",
        (false, true) => "Orthographic",
        (true, false) => "透視",
        (false, false) => "平行",
    };
    for (i, &(_, _, jp, english)) in WORK_DIRECTIONS.iter().enumerate() {
        if work.rotation.distance_squared(work_rotation(i)) < 1e-10 {
            let direction = if en { english } else { jp };
            return format!("{direction}  {projection}");
        }
    }
    projection.to_owned()
}

// MMD 9.32, measured in the viewport: only a middle drag uses the
// translation multipliers. Keep the same mapping in both camera modes.
pub(crate) fn view_drag(middle: bool, shift: bool, control: bool) -> (NavButton, f32) {
    if middle {
        let gain = match (shift, control) {
            (true, false) => 10.,
            (false, true) => 0.1,
            _ => 1.,
        };
        (NavButton::Pan, gain)
    } else if control {
        (NavButton::Dolly, 1.)
    } else {
        (NavButton::Orbit, 1.)
    }
}

// The VMD camera stores pitch and distance with the opposite signs to
// MMD's on-screen readout. Pan is expressed in camera space, at a fixed
// rate independent of distance, FOV and viewport size.
fn camera_pan(rotation: Vec3, delta: glam::Vec2) -> Vec3 {
    crate::scene::rotate(-rotation) * Vec3::new(-delta.x, delta.y, 0.) * 0.05
}

pub(crate) fn drag_work_view(c: &mut Camera, mode: NavButton, delta: glam::Vec2) {
    match mode {
        NavButton::Orbit => {
            c.rotation.x -= delta.y * 0.01;
            c.rotation.y -= delta.x * 0.01;
        }
        NavButton::Pan => c.target += camera_pan(c.rotation, delta),
        NavButton::Dolly => c.distance = distance(c.distance, -delta.y * 0.1),
    }
}

fn distance(value: f32, change: f32) -> f32 {
    (value + change).clamp(value.min(-100_000.), value.max(100_000.))
}

#[cfg(not(windows))]
fn wheel_units(_: bool) -> f32 { 3. }

pub(crate) fn magnify_work_view(c:&mut Camera, ratio:f32) {
    if !ratio.is_finite() || ratio<=0. || ratio==1. { return; }
    let sign=if c.distance>0. {1.} else {-1.};
    c.distance=sign*(c.distance.abs().max(0.01)/ratio.clamp(0.1,10.)).clamp(0.01,100_000.);
}

pub(crate) fn wheel_work_view(c: &mut Camera, change: f32) {
    c.distance = distance(c.distance, change);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Action {
    ToggleOutput,
    Navigation,
    CycleAxes,
    CameraAxes(bool),
    AccessoryAxes,
    Edit,
    Playback,
    Bone,
    Center,
    Focus,
    Parallel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Anchor {
    Center,
    Bone,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WorkSelection {
    focus: Target,
    axis: usize,
    // Rebind to the resolved project actor when opening a relocated project.
    #[serde(skip)]
    source: PathBuf,
    bones: BTreeSet<Target>,
}

/// Editor-only settings are saved with each scene, outside its render job.
#[derive(Debug, Default, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WorkBackgroundMode {
    #[default]
    Output,
    Solid,
    Reference,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub(crate) struct WorkBackground {
    pub mode: WorkBackgroundMode,
    pub color: [u8; 3],
    pub layer: Option<crate::export::PlateLayer>,
    pub offset: i32,
}

impl Default for WorkBackground {
    fn default() -> Self {
        Self { mode: WorkBackgroundMode::Output, color: [46, 47, 50], layer: None, offset: 0 }
    }
}

impl WorkBackground {
    pub(crate) fn reference(&self) -> Option<&crate::export::PlateLayer> {
        self.layer.as_ref().filter(|_| self.mode == WorkBackgroundMode::Reference)
    }
    fn is_default(&self) -> bool { self == &Self::default() }
    fn normalized(mut self) -> Self {
        self.offset = self.offset.clamp(-1_000_000, 1_000_000);
        if let Some(layer) = &mut self.layer {
            layer.x = layer.x.clamp(-1_000_000, 1_000_000);
            layer.y = layer.y.clamp(-1_000_000, 1_000_000);
            layer.opacity = layer.opacity.clamp(0., 1.);
            layer.scale = layer.scale.clamp(0.01, 100.);
        } else if self.mode == WorkBackgroundMode::Reference {
            self.mode = WorkBackgroundMode::Output;
        }
        self
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct EditorView {
    pub(crate) focus: Target,
    #[serde(default, skip_serializing_if = "WorkBackground::is_default")]
    pub(crate) background: WorkBackground,
    actor: usize,
    axis: usize,
    orbit: Option<Orbit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    work_selection: Option<WorkSelection>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Orbit {
    target: Vec3,
    rotation: Vec3,
    distance: f32,
    fov: f32,
    perspective: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mmd_ortho: bool,
}

impl Orbit {
    fn from_work(c: Camera) -> Self {
        Self {
            target: c.target,
            rotation: c.rotation,
            distance: c.distance,
            fov: c.fov,
            perspective: c.perspective,
            mmd_ortho: c.mmd_ortho,
        }
    }
    fn valid(&self) -> bool {
        self.target.is_finite() && self.rotation.is_finite()
            && self.distance.is_finite() && (1.0..=179.0).contains(&self.fov)
    }
    fn apply(self, work: &mut Camera) {
        work.target = self.target;
        work.rotation = self.rotation;
        work.distance = self.distance;
        work.fov = self.fov;
        work.output_fov = self.fov;
        work.perspective = self.perspective;
        work.mmd_ortho = self.mmd_ortho;
    }
}

impl Document {
    pub(crate) fn editor_view(&self) -> EditorView {
        EditorView {
            focus: self.target.clone(),
            background: self.committed_background().clone(),
            actor: self.actor,
            axis: self.axis,
            orbit: if self.fit_work_pending {
                None
            } else {
                self.orbit.map(Orbit::from_work).or(self.follow.previous_work)
            },
            work_selection: if matches!(self.target, Target::Camera | Target::Light | Target::Wind) {
                self.follow.selected.clone().filter(|saved| self.valid_work_selection(saved))
            } else {
                self.current_work_selection().filter(|saved| !saved.bones.is_empty())
            },
        }
    }
    pub(crate) fn restore_editor_view(&mut self, view: EditorView) {
        self.output_state.work_background = view.background.normalized();
        // A relinked model can be missing a bone or morph from the saved view.
        // Keep the normal opening selection and fit in that case.
        let actor = self.scene.actors.get(view.actor);
        let valid = match &view.focus {
            Target::Bone(i, n) => {
                *i == view.actor
                    && actor.is_some_and(|a| a.model.bones.iter().any(|b| b.name == *n))
            }
            Target::Face(i, n) => {
                *i == view.actor
                    && actor.is_some_and(|a| a.model.morphs.iter().any(|m| m.name == *n))
            }
            Target::Accessory(i) => {
                *i == view.actor && actor.is_some_and(|a| !a.accessory.is_empty())
            }
            Target::Camera | Target::Light | Target::Wind => true,
        };
        if !valid {
            return;
        }
        if actor.is_some() {
            self.actor = view.actor;
        }
        if self.target != view.focus {
            self.choose(view.focus);
        }
        if self.axis != view.axis && view.axis < self.target.labels().len() {
            self.axis = view.axis;
            self.fit();
        }
        if let Some(saved) = view.orbit.filter(Orbit::valid) {
            if let Some(work) = self.orbit.as_mut() {
                saved.apply(work);
                self.follow.resume_pivot = self.follow.anchor.is_some();
                self.fit_work_pending = false;
            } else {
                self.follow.previous_work = Some(saved);
            }
        }
        if let Some(mut saved) = view.work_selection
            && let Some(a) = self.scene.actors.get(view.actor)
        {
            saved.source = a.model.path.clone();
            if self.valid_work_selection(&saved) {
                self.retain_work_bones(&mut saved);
                if matches!(self.target, Target::Camera | Target::Light | Target::Wind) {
                    self.follow.selected = Some(saved);
                } else if self.target == saved.focus {
                    self.sync_timeline_actor();
                    self.timeline.selected_rows = saved.bones;
                }
            }
        }
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub start_in_camera_view: Option<bool>,
    #[serde(skip)]
    navigation: Option<Navigation>,
    pub hide_navigation: bool,
    pub camera_global: bool,
    /// VMD has no camera mount. Raw export is an explicit, per-tab choice.
    #[serde(skip)]
    pub vmd_local: bool,
    /// The parent picker belongs to a camera edit at one cursor position.
    /// Scrubbing or undoing should offer the mount evaluated at that frame.
    #[serde(skip)]
    pub(crate) mount_edit: Option<(u32, u64)>,
    #[serde(skip)]
    pub(crate) explicit_output: bool,
    // Only the editor can look through a camera without changing a cut.
    #[serde(skip)]
    pub(crate) finder: Option<usize>,
    #[serde(skip)]
    pub(crate) stage_selected: bool,
    #[serde(skip)]
    pub(crate) stage_picker: bool,
    #[serde(skip)]
    gesture: Option<Gesture>,
    pub edit: bool,
    pub playback: bool,
    pub anchor: Option<Anchor>,
    pub tracked: Option<(usize, Option<usize>)>,
    #[serde(skip)]
    last_position: Option<Vec3>,
    #[serde(skip)]
    selected: Option<WorkSelection>,
    #[serde(skip)]
    previous_work: Option<Orbit>,
    #[serde(skip)]
    rendered_output: Option<bool>,
    #[serde(skip)]
    rendered_finder: Option<usize>,
    #[serde(skip)]
    rendered_anchor: Option<(usize, Option<usize>)>,
    #[serde(skip)]
    resume_pivot: bool,
}

impl State {
    pub(crate) fn from_import(edit: bool, tracked: Option<(usize, Option<usize>)>) -> Self {
        Self {
            edit,
            tracked,
            anchor: tracked.map(|(_, bone)| {
                if bone.is_some() {
                    Anchor::Bone
                } else {
                    Anchor::Center
                }
            }),
            ..Default::default()
        }
    }
    pub(crate) fn stop_tracking(&mut self) {
        self.anchor = None;
        self.tracked = None;
        self.last_position = None;
        self.resume_pivot = false;
    }
    pub(crate) fn detach_actor(&mut self, removed: usize) {
        if let Some((i, b)) = self.tracked {
            if i == removed {
                self.stop_tracking()
            } else if i > removed {
                self.tracked = Some((i - 1, b))
            }
        }
        self.selected = None;
        self.rendered_output = None;
        self.rendered_anchor = None;
    }
}

impl Document {
    // The picker snapshots the draft before the review closes. Do not write
    // a one-off export choice back to the camera panel or project.
    pub(crate) fn camera_vmd_local(&self, selection: bool) -> bool {
        let choice = if selection {
            self.timeline.selection_review().and_then(|r| r.camera_choice())
        } else {
            self.timeline.camera_review().map(|(_, local)| local)
        };
        choice.unwrap_or(self.follow.vmd_local)
    }
    fn keep_camera_values(keys: &mut [crate::motion::CameraKey]) {
        for key in keys {
            key.parent = None;
            key.mount = Default::default();
        }
    }
    pub(crate) fn camera_export_motion(&self) -> Result<crate::motion::Motion> {
        if !self.camera_vmd_local(false) {
            return crate::parenting::camera_motion(self);
        }
        let scene = &self.scene;
        ensure!(
            !scene.camera.is_empty() || !scene.lights.is_empty() || !scene.shadows.is_empty(),
            "カメラ、ライトまたはセルフ影のキーを登録してください"
        );
        if !scene.lights.is_empty() { scene.require_vmd_light()?; }
        let mut camera = scene.camera.clone();
        Self::keep_camera_values(&mut camera);
        Ok(crate::motion::Motion {
            name: "カメラ・照明".to_owned(),
            camera,
            lights: scene.lights.clone(),
            shadows: scene.shadows.clone(),
            ..Default::default()
        })
    }
    pub(crate) fn export_camera_selection(
        &self,
        keys: &mut [crate::motion::CameraKey],
    ) -> Result<()> {
        let (Some(first), Some(last)) = (keys.first(), keys.last()) else {
            return Ok(());
        };
        if self.camera_vmd_local(true) {
            Self::keep_camera_values(keys);
            return Ok(());
        }
        if !crate::target_camera::active(&self.scene,self.scene.rig.camera) && !keys.iter().any(crate::parenting::hooked) {
            return Ok(());
        }
        let samples = crate::parenting::sample_camera(
            &self.scene,
            self.cache.clone(),
            self.version,
            &self.physics,
            first.frame..=last.frame,
            crate::parenting::CameraSamples::Edited(Some(keys)),
            |_| true,
        )?;
        keys.clone_from_slice(&samples);
        Ok(())
    }
    pub(crate) fn camera_editable(&self) -> bool {
        self.camera_axes_visible() && self.follow.explicit_output
            && self.scene.rig.camera == self.finder_camera().unwrap_or_else(|| self.scene.rig.output_at(self.frame))
    }
    // An imported scene can already be showing its camera. Switching between
    // camera and accessory axes must not arm free-view gestures for recording.
    pub(crate) fn camera_axes_visible(&self) -> bool {
        self.orbit.is_none() && matches!(self.target, Target::Camera | Target::Accessory(_))
    }
    pub(crate) fn using_output(&self, playing: bool) -> bool {
        self.orbit.is_none() || self.follow.edit || (playing && self.follow.playback)
    }
    pub(crate) fn restore_work_camera(&mut self, previous: Option<Camera>) {
        self.follow.finder = None;
        self.follow.explicit_output = false;
        if self.orbit.is_none() {
            let mut work = previous.unwrap_or_else(|| crate::scene::view(&self.scene, self.frame as f32));
            if let Some(saved) = self.follow.previous_work.take() {
                saved.apply(&mut work);
                self.follow.resume_pivot = self.follow.anchor.is_some();
            }
            self.orbit = Some(work);
        }
    }
    pub(crate) fn leave_work_orbit(&mut self) {
        if let Some(work) = self.orbit.take() {
            self.follow.previous_work = (!self.fit_work_pending).then(|| Orbit::from_work(work));
        }
        self.fit_work_pending = false;
    }
    pub(crate) fn select_output_camera(&mut self) {
        self.follow.finder = None;
        self.follow.stage_picker = false;
        self.leave_work_orbit();
        self.follow.explicit_output = true;
        if self.scene.rig.cameras.len() > 1 {
            self.focus_output();
        } else if self.target != Target::Camera {
            self.choose(Target::Camera);
        }
    }
    // Called before choose() changes the active target or a scene-row click
    // clears the selection. Switching between light and camera keeps the snapshot.
    pub(crate) fn remember_work_selection(&mut self) {
        if let Some(selected) = self.current_work_selection() {
            self.follow.selected = Some(selected);
        }
    }
    fn current_work_selection(&self) -> Option<WorkSelection> {
        let slot = match self.target {
            Target::Bone(i, _) | Target::Face(i, _) | Target::Accessory(i) => i,
            Target::Camera | Target::Light | Target::Wind => return None,
        };
        self.scene.actors.get(slot).map(|a| WorkSelection {
            focus: self.target.clone(),
            axis: self.axis,
            source: a.model.path.clone(),
            bones: self
                .timeline
                .selected_rows
                .iter()
                .filter(|t| matches!(t, Target::Bone(i, _) if *i == slot))
                .cloned()
                .collect(),
        })
    }
    fn valid_work_selection(&self, s: &WorkSelection) -> bool {
        let actor = self.actor;
        let Some(a) = self.scene.actors.get(actor) else { return false };
        s.source == a.model.path && match &s.focus {
            Target::Bone(i, n) => *i == actor && a.model.bones.iter().any(|b| b.name == *n),
            Target::Face(i, n) => *i == actor && a.model.morphs.iter().any(|m| m.name == *n),
            Target::Accessory(i) => *i == actor && !a.accessory.is_empty(),
            _ => false,
        }
    }
    fn retain_work_bones(&self, s: &mut WorkSelection) {
        if s.bones.is_empty() { return; }
        let a = &self.scene.actors[self.actor];
        let names: BTreeSet<_> = a.model.bones.iter().map(|b| b.name.as_str()).collect();
        s.bones.retain(|t| {
            matches!(t, Target::Bone(i, n) if *i == self.actor && names.contains(n.as_str()))
        });
    }
    pub(crate) fn restore_work_selection(&mut self) {
        let saved = self.follow.selected.take();
        if !matches!(self.target, Target::Camera | Target::Light) {
            return;
        }
        // detach_actor discards the snapshot when slots change. Also check
        // the source in case a model was replaced in the same slot.
        if let Some(mut selection) = saved.filter(|s| self.valid_work_selection(s)) {
            self.retain_work_bones(&mut selection);
            self.choose(selection.focus);
            if self.axis != selection.axis && selection.axis < self.target.labels().len() {
                self.axis = selection.axis;
                self.fit();
            }
            self.sync_timeline_actor();
            self.timeline.selected_rows = selection.bones;
        } else if let Some(t) = self.matching_actor_target(self.actor) {
            self.choose(t);
        }
    }
    pub(crate) fn restore_follow(&mut self) {
        // An empty scene can still have a saved work view or output camera.
        if self.scene.actors.is_empty() {
            self.follow.edit = false;
            self.follow.stop_tracking();
        }
        let selected = self.follow.tracked.and_then(|(slot, bone)| {
            let actor = self.scene.actors.get(slot)?;
            if !actor.accessory.is_empty() {
                return None;
            }
            let list = &actor.model.bones;
            let i =
                bone.unwrap_or_else(|| list.iter().position(|b| b.name == "センター").unwrap_or(0));
            Some(Target::Bone(slot, list.get(i)?.name.clone()))
        });
        if let Some(t) = selected {
            self.choose(t);
        } else {
            self.follow.stop_tracking();
        }
        if self.follow.edit || self.follow.anchor.is_some() {
            self.orbit = Some(Camera::default());
        }
        match self.follow.start_in_camera_view {
            Some(true) => {
                if !matches!(self.target, Target::Camera | Target::Light) {
                    self.choose(Target::Camera);
                }
                self.orbit = None;
            }
            Some(false) => {
                if self.target == Target::Camera && !self.scene.actors.is_empty() {
                    self.choose(Self::actor_target(&self.scene, self.actor));
                }
                self.orbit
                    .get_or_insert_with(|| crate::scene::view(&self.scene, self.frame as f32));
            }
            None => {}
        }
    }
    pub(crate) fn selected_anchor(&self, anchor: Anchor) -> Option<(usize, Option<usize>)> {
        let a = self.scene.actors.get(self.actor)?;
        if !a.accessory.is_empty() || a.model.bones.is_empty() {
            return None;
        }
        let index = match anchor {
            Anchor::Center => None,
            Anchor::Bone => {
                let Target::Bone(slot, ref name) = self.target else {
                    return None;
                };
                if slot != self.actor {
                    return None;
                }
                Some(a.model.bones.iter().position(|b| b.name == *name)?)
            }
        };
        Some((self.actor, index))
    }
    fn desired_anchor(&self) -> Option<(usize, Option<usize>)> {
        if self.orbit.is_none() {
            return self.follow.tracked;
        }
        self.selected_anchor(self.follow.anchor?)
    }
    pub(crate) fn work_projection(
        &mut self,
        poses: &[Pose],
        output: Camera,
        playing: bool,
    ) -> Camera {
        let project = self.using_output(playing);
        self.follow.rendered_output = Some(project);
        self.follow.rendered_finder = self.finder_camera();
        let target = self.desired_anchor();
        self.follow.rendered_anchor = target;
        if self.orbit.is_some() && self.follow.anchor.is_some() {
            if target != self.follow.tracked {
                self.follow.tracked = target;
                self.follow.last_position = None;
                self.follow.resume_pivot = false;
            }
            if target.is_none() {
                self.follow.stop_tracking();
            }
        }
        if project {
            return output;
        }
        let target = target.filter(|(i, _)| !self.hidden_in_work_view(*i));
        let Some(work) = self.orbit.as_mut() else {
            return output;
        };
        if let Some((i, bone)) = target
            && let Some(p) = poses.get(i)
            && p.opacity > 0.
        {
            let j = bone.unwrap_or_else(|| {
                self.scene.actors[i]
                    .model
                    .bones
                    .iter()
                    .position(|b| b.name == "センター")
                    .unwrap_or(0)
            });
            if let Some(&pos) = p.joints.get(j).filter(|v| v.is_finite()) {
                // Preserve manual panning and the working pivot while model-
                // camera mode temporarily replaces the view. A visibility
                // key suspends tracking until the actor is visible again.
                if !self.follow.resume_pivot {
                    work.target = self
                        .follow
                        .last_position
                        .map_or(pos, |last| work.target + (pos - last));
                }
                self.follow.last_position = Some(pos);
                self.follow.resume_pivot = false;
            }
        }
        *work
    }
}

impl Document {
    fn gesture(&self) -> Option<&Gesture> {
        self.follow.gesture.as_ref().filter(|g| {
            g.frame == self.frame && g.version == self.version && self.camera_editable()
        })
    }
    fn camera_basis(&self, poses: &[Pose]) -> crate::scene::Joint {
        crate::parenting::mount(&self.scene, self.frame as f32, |i, b| {
            let p = poses.get(i)?;
            Some(crate::scene::Joint {
                p: *p.joints.get(b)?,
                q: *p.orientations.get(b)?,
            })
        })
    }
    pub(crate) fn projected_output(&self, poses: &[Pose], f: f32) -> Camera {
        if let Some(g) = self.gesture() && self.scene.rig.output_at(f as u32) == self.scene.rig.camera {
            let mut pending = g.pending;
            self.scene.illumination(f, &mut pending);
            crate::scene::projected_camera(&self.scene, f, poses, self.scene.rig.camera, pending)
        } else {
            crate::scene::view_with_pose(&self.scene, f, poses)
        }
    }
    pub(crate) fn finder_camera(&self) -> Option<usize> {
        self.follow.finder.filter(|&i| self.orbit.is_none() && self.target == Target::Camera
            && i < self.scene.rig.cameras.len())
    }
    pub(crate) fn camera_projection(&self, poses: &[Pose], f: f32, i: usize) -> Camera {
        if i == self.scene.rig.camera && let Some(g) = self.gesture() {
            return crate::scene::projected_camera(&self.scene, f, poses, i, g.pending);
        }
        crate::scene::track_view_with_pose(&self.scene, f, poses, i)
    }
    pub(crate) fn capture_camera(&mut self) -> Camera {
        let Some(work) = self.orbit else {
            return crate::scene::local_view(&self.scene, self.frame as f32);
        };
        // Work view is world-space. Camera tracks are local to the
        // interpolated camera mount (including its orientation offsets).
        let poses = self.evaluated(self.frame as f32, false);
        crate::parenting::transform(work, self.camera_basis(&poses).inverse())
    }
    // Blank fields are intentionally omitted. Avoid converting untouched
    // rotations through the editor's rounded display in degrees.
    pub(crate) fn apply_camera_fields(&mut self, fields: [Option<f32>; 8], projection: Option<bool>) -> anyhow::Result<()> {
        if let Some(view) = self.camera_fields(fields, projection)? {
            self.commit_camera(view, self.axis.min(7));
        }
        Ok(())
    }
    pub(crate) fn camera_fields(&self, fields: [Option<f32>; 8], projection: Option<bool>) -> anyhow::Result<Option<Camera>> {
        let mut view = crate::scene::local_view(&self.scene, self.frame as f32);
        let previous = (view.target, view.rotation, view.distance, view.fov, view.perspective);
        for (i, field) in fields.into_iter().enumerate() {
            let Some(value) = field else { continue };
            let range = if i == 7 { 1.0..=179.0 } else { -100_000.0..=100_000.0 };
            anyhow::ensure!(range.contains(&value), "{}", if self.english_ui {
                "Out of range. Use 1–179° for field of view and −100,000 to 100,000 for other values."
            } else {
                "画角は1～179°、他の値は−100,000～100,000で指定してください"
            });
            match i {
                0..=2 => view.target[i] = value,
                3..=5 => view.rotation[i - 3] = value.to_radians(),
                6 => view.distance = value,
                _ => view.fov = value,
            }
        }
        if let Some(value) = projection { view.perspective = value; }
        Ok(((view.target, view.rotation, view.distance, view.fov, view.perspective) != previous).then_some(view))
    }
    pub(crate) fn commit_camera(&mut self, camera: Camera, axis: usize) {
        if self.target != Target::Camera {
            self.choose(Target::Camera);
        }
        let Some(keys) = self.camera_field_keys(camera) else { return };
        let before = self.snapshot();
        Target::Camera.write(&mut self.scene, keys);
        self.axis = axis;
        self.sel = [self.frame].into();
        self.commit_keys(before);
        self.fit();
    }
    pub(crate) fn camera_field_keys(&self, camera: Camera) -> Option<crate::track::Keys> {
        let frame = self.frame;
        let mut keys = self.keys();
        keys.put_mode(frame, 6, camera.distance, self.insertion());
        let crate::track::Keys::Camera(ref mut row) = keys else {return None};
        let index = row.binary_search_by_key(&frame, |k| k.frame).ok()?;
        let k = &mut row[index];
        k.target = camera.target;
        k.rotation = camera.rotation;
        k.distance = camera.distance;
        k.fov = camera.fov;
        k.perspective = camera.perspective;
        k.mmd_ortho = camera.mmd_ortho;
        // Camera channel insertion normally carries the active mount forward.
        // Before the first key the sampler holds the first mount instead.
        if let Some((prior, _, _)) =
            crate::scene::between(&self.scene.camera, frame as f32, |k| k.frame)
        {
            k.parent = prior.parent;
            k.mount = prior.mount;
        }
        Some(keys)
    }
}


#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum GestureKind {
    Orbit,
    Pan,
    Roll,
    Dolly,
    Wheel,
}

#[derive(Debug, Clone)]
struct Gesture {
    frame: u32,
    version: u64,
    kind: GestureKind,
    origin: glam::Vec2,
    gain: f32,
    start: Camera,
    pending: Camera,
    wheel: f32,
    updated: Instant,
}

impl Document {
    pub(crate) fn editing_with_camera(&self, playing: bool) -> bool {
        self.orbit.is_some() && self.follow.edit && !(playing && self.follow.playback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Bone, Model},
        motion::{Actor, CameraKey, LightKey},
        scene,
    };

    fn two_views() -> Document {
        let mut s = scene::blank();
        s.actors.push(Actor {
            model: Model {
                bones: vec![
                    Bone {
                        name: "センター".into(),
                        pos: Vec3::Y * 9.,
                        ..Default::default()
                    },
                    Bone {
                        name: "右腕".into(),
                        pos: Vec3::X * 2.,
                        ..Default::default()
                    },
                ],
                hierarchy: vec![0, 1],
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![],
        });
        s.camera.push(CameraKey {
            target: Vec3::Y * 4.,
            rotation: Vec3::Y * 0.8,
            distance: -28.,
            fov: 35.,
            perspective: true,
            curves: [scene::LINE; 6],
            ..Default::default()
        });
        s.lights.push(LightKey {
            color: Vec3::new(0.5, 0.8, 0.7),
            direction: Vec3::new(0.1, -1., 0.5),
            frame: 0,
        });
        Document::new(s, None)
    }

    #[test]
    fn work_projection_label_follows_direction_and_projection() {
        let mut view = Camera::default();
        view.perspective = false;
        for (i, name) in ["正面", "背面", "左面", "右面", "上面", "下面"].iter().enumerate() {
            view.rotation = work_rotation(i);
            assert_eq!(work_projection_label(&view, false), format!("{name}  平行"));
        }
        view.perspective = true;
        assert_eq!(work_projection_label(&view, true), "Bottom  Perspective");
        view.rotation.z = 0.01;
        assert_eq!(work_projection_label(&view, false), "透視");
    }

    #[test]
    fn work_selection_round_trip_through_camera_and_light() {
        let mut d = two_views();
        let focus = Target::Bone(0, "右腕".into());
        let rows = BTreeSet::from([focus.clone(), Target::Bone(0, "センター".into())]);
        d.choose(focus.clone());
        d.timeline.selected_rows = rows.clone();
        d.choose(Target::Camera);
        d.choose_scene_row(Target::Light);
        assert!(d.timeline.selected_rows.is_empty());
        d.restore_work_selection();
        assert_eq!(d.target, focus);
        assert_eq!(d.timeline.selected_rows, rows);
        assert!(!d.dirty());
    }

    #[test]
    fn work_selection_does_not_override_another_model_or_a_new_pick() {
        let mut d = two_views();
        d.scene.actors.push(two_views().scene.actors.pop().unwrap());
        d.choose(Target::Bone(0, "右腕".into()));
        d.timeline
            .selected_rows
            .insert(Target::Bone(0, "センター".into()));
        d.choose_scene_row(Target::Light);
        d.actor = 1;
        d.restore_work_selection();
        let center = Target::Bone(1, "センター".into());
        assert_eq!(d.target, center);
        assert!(d.timeline.selected_rows.is_empty());

        d.choose_scene_row(Target::Camera);
        let new_pick = Target::Bone(1, "右腕".into());
        d.choose_scene_row(new_pick.clone());
        d.restore_work_selection();
        assert_eq!(d.target, new_pick);
        assert!(d.timeline.selected_rows.is_empty());
    }

    #[test]
    fn selected_camera_world_keys_preserve_turns_and_curves_without_touching_source() -> Result<()>
    {
        let mut d = two_views();
        d.scene.end = 30;
        let key = d.scene.camera[0].clone();
        d.scene.camera = [12, 15, 16]
            .into_iter()
            .map(|f| CameraKey {
                frame: f,
                parent: Some((0, 0)),
                rotation: Vec3::Y
                    * match f {
                        15 => 2. * std::f32::consts::TAU,
                        16 => -std::f32::consts::FRAC_PI_2,
                        _ => 0.,
                    },
                perspective: f != 16,
                curves: [
                    [20, 47, 97, 101],
                    scene::LINE,
                    scene::LINE,
                    scene::LINE,
                    scene::LINE,
                    scene::LINE,
                ],
                ..key.clone()
            })
            .collect();
        let original = d.scene.camera.clone();
        let mut selected = original.clone();
        d.export_camera_selection(&mut selected)?;
        for (a, b) in selected.iter().zip(&original) {
            assert_eq!(
                (a.frame, a.parent, a.perspective, a.curves),
                (b.frame, None, b.perspective, b.curves)
            );
            assert!((a.target - b.target - Vec3::Y * 9.).length() < 1e-4);
            assert!((a.rotation - b.rotation).length() < 1e-4);
        }
        let mut baked = scene::blank();
        baked.camera = selected;
        let halfway = scene::local_view(&baked, 13.5);
        let before_cut = scene::local_view(&baked, 15.5);
        assert!((halfway.rotation.y - std::f32::consts::TAU).abs() < 0.001);
        assert!((before_cut.rotation.y - 2. * std::f32::consts::TAU).abs() < 0.001);
        assert!(before_cut.perspective);
        assert!(!scene::local_view(&baked, 16.).perspective);
        d.follow.vmd_local = true;
        let raw = d.camera_export_motion()?;
        assert_eq!(raw.camera[1].target, original[1].target);
        assert!(raw.camera.iter().all(|k| k.parent.is_none()));
        assert_eq!(d.scene.camera, original);
        Ok(())
    }

    #[test]
    fn camera_return_restores_saved_work_lens_rows_and_axis_after_mount() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "M3WE-view-return-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        ));
        std::fs::create_dir(&dir)?;
        let path = dir.join("view.m3we");
        let mut scene = crate::test_scene::scene();
        let _model = crate::test_scene::ModelFile::attach(&mut scene)?;
        let mut d = Document::new(scene, None);
        let focus = Target::Bone(0, "頭".into());
        let rows = BTreeSet::from([focus.clone(), Target::Bone(0, "上半身".into())]);
        d.choose(focus.clone());
        d.timeline.selected_rows = rows.clone();
        d.axis = 2;
        let work = Camera {
            target: Vec3::new(3., 11., -2.),
            rotation: Vec3::new(0.7, -0.8, 0.2),
            distance: -13.,
            fov: 49.,
            perspective: false,
            ..Default::default()
        };
        d.orbit = Some(work);
        d.fit_work_pending = false;
        d.seek(24);
        d.follow.anchor = Some(Anchor::Bone);
        d.follow.tracked = Some((0, Some(5)));
        d.choose_scene_row(Target::Camera);
        crate::parenting::assign_camera(&mut d, Some((0, 1)))?;
        assert!(d.orbit.is_none());
        d.choose_scene_row(Target::Light);
        let camera = d.scene.camera.clone();
        d.save(path.clone())?;
        let mut reopened = Document::open(&path)?;
        std::fs::remove_file(path)?;
        std::fs::remove_dir(dir)?;
        assert_eq!(reopened.target, Target::Light);
        assert!(reopened.orbit.is_none());
        assert!(!reopened.follow.explicit_output);
        reopened.restore_work_camera(None);
        reopened.restore_work_selection();
        reopened.sync_timeline_actor();
        assert_eq!(reopened.frame, 24);
        assert_eq!(reopened.target, focus);
        assert_eq!(reopened.timeline.selected_rows, rows);
        assert_eq!(reopened.axis, 2);
        let poses = reopened.evaluated(24., false);
        let view = reopened.work_projection(&poses, Camera::default(), false);
        assert_eq!(view.target, work.target);
        assert_eq!(view.rotation, work.rotation);
        assert_eq!(view.fov, work.fov);
        assert_eq!(view.distance, work.distance);
        assert!(!view.perspective);
        assert_eq!(reopened.scene.camera, camera);
        assert!(!reopened.dirty());
        Ok(())
    }

    #[test]
    fn work_view_selection_keeps_existing_bones_and_accepts_projects_without_return_data() -> Result<()> {
        let mut d = two_views();
        d.choose(Target::Bone(0, "センター".into()));
        d.timeline.selected_rows = BTreeSet::from([d.target.clone(), Target::Bone(0, "右腕".into())]);
        let mut file = serde_json::to_value(d.editor_view())?;
        let mut next = two_views();
        next.scene.actors[0].model.bones[1].name = "左腕".into();
        next.restore_editor_view(serde_json::from_value(file.clone())?);
        assert_eq!(next.timeline.selected_rows, BTreeSet::from([d.target.clone()]));
        file.as_object_mut().unwrap().remove("work_selection");
        let mut legacy = two_views();
        legacy.restore_editor_view(serde_json::from_value(file)?);
        assert_eq!(legacy.target, d.target);
        assert!(legacy.timeline.selected_rows.is_empty());
        Ok(())
    }

    #[test]
    fn project_view_restores_focus_and_orbit_without_authoring_camera_keys() -> Result<()> {
        let mut d = two_views();
        d.choose(Target::Bone(0, "センター".into()));
        d.axis = 1;
        let lens = Camera {
            target: Vec3::new(4., 8., -2.),
            rotation: Vec3::new(1., 2., 0.),
            distance: -11.,
            fov: 47.,
            perspective: false,
            ..Default::default()
        };
        d.orbit = Some(lens);
        let view = serde_json::to_vec(&d.editor_view())?;
        let mut reopened = two_views();
        let camera_keys = reopened.scene.camera.clone();
        reopened.follow.start_in_camera_view = Some(false);
        reopened.restore_follow();
        reopened.fit_work_pending = true;
        reopened.restore_editor_view(serde_json::from_slice(&view)?);
        assert_eq!(reopened.target, d.target);
        assert_eq!(reopened.axis, d.axis);
        assert!(!reopened.fit_work_pending);
        let restored = reopened.orbit.unwrap();
        assert_eq!(restored.target, lens.target);
        assert_eq!(restored.rotation, lens.rotation);
        assert_eq!(restored.distance, lens.distance);
        assert_eq!(restored.fov, lens.fov);
        assert!(!restored.perspective);
        assert_eq!(reopened.scene.camera, camera_keys);
        assert!(!reopened.dirty());

        let mut invalid = d.editor_view();
        invalid.focus = Target::Bone(0, "missing".into());
        reopened.choose(Target::Light);
        reopened.restore_editor_view(invalid);
        assert_eq!(reopened.target, Target::Light);
        Ok(())
    }

    #[test]
    fn imported_work_view_and_camera_respect_the_saved_tab_mode() {
        let mut d = two_views();
        let keys = d.scene.camera.clone();
        d.follow.start_in_camera_view = Some(false);
        d.restore_follow();
        assert!(d.orbit.is_some());
        assert!(matches!(d.target, Target::Bone(..)));
        d.follow.start_in_camera_view = Some(true);
        d.restore_follow();
        assert!(d.orbit.is_none());
        assert_eq!(d.target, Target::Camera);
        assert_eq!(d.scene.camera, keys);
    }

    #[test]
    fn pinch_scales_only_the_work_distance_without_crossing_the_target() {
        for initial in [-45., 45.] {
            let mut c = Camera { distance:initial, ..Camera::default() };
            let before = c;
            magnify_work_view(&mut c, 1.5);
            assert_eq!(c.distance, initial/1.5);
            magnify_work_view(&mut c, 2./3.);
            assert!((c.distance-initial).abs()<0.0001);
            assert_eq!(c.target,before.target);
            assert_eq!(c.rotation,before.rotation);
            for _ in 0..50 { magnify_work_view(&mut c,10.); }
            assert_eq!(c.distance,0.01*initial.signum());
            for ratio in [f32::NAN,0.,-1.] { magnify_work_view(&mut c,ratio); }
            assert!(c.distance.is_finite());
        }
    }

    #[test]
    fn mmd_viewport_matches_measured_camera_motion() {
        use glam::Vec2;
        let mut c = Camera { distance: -45., ..Camera::default() };
        // MMD 9.32 x64, initial center (0,10,0), 100 px right and 60 down.
        let delta = Vec2::new(100., 60.);
        drag_work_view(&mut c, NavButton::Orbit, delta);
        assert!((-c.rotation.x.to_degrees() - 34.4).abs() < 0.05);
        assert!((c.rotation.y.to_degrees() + 57.3).abs() < 0.05);
        drag_work_view(&mut c, NavButton::Pan, delta);
        let error = c.target - Vec3::new(-1.28, 12.48, 5.12);
        assert!(error.abs().max_element() < 0.005, "{:?}", c.target);
        drag_work_view(&mut c, NavButton::Orbit, Vec2::new(0., 140.));
        assert!((-c.rotation.x.to_degrees() - 114.6).abs() < 0.05);
        drag_work_view(&mut c, NavButton::Dolly, Vec2::new(0., 100.));
        assert_eq!(c.distance, -55.);
        drag_work_view(&mut c, NavButton::Dolly, Vec2::new(0., -100.));
        for i in 1..=8 {
            wheel_work_view(&mut c, 6.);
            assert_eq!(c.distance, -45. + 6. * i as f32);
        }
    }

    #[test]
    fn capture_inverse_mount_preserves_projection_and_curves() {
        let mut d = two_views();
        let key = &mut d.scene.camera[0];
        key.parent = Some((0, 0));
        key.mount.offset = Vec3::new(3., 4., 5.);
        key.mount.basis = glam::Quat::from_rotation_y(0.3);
        key.curves = [[20, 60, 70, 100]; 6];
        let old = key.clone();
        let work = Camera {
            target: Vec3::new(1., 3., 5.),
            rotation: Vec3::new(0.01, 0.1, 0.04),
            distance: -50.,
            perspective: false,
            ..Default::default()
        };
        d.orbit = Some(work);
        let c = d.capture_camera();
        d.commit_camera(c, 4);
        let stored = &d.scene.camera[0];
        assert_eq!(stored.parent, old.parent);
        assert_eq!(stored.mount, old.mount);
        assert_eq!(stored.curves, old.curves);
        let projected = scene::view(&d.scene, 0.);
        assert!(projected.target.distance(work.target) < 1e-4);
        assert!(projected.rotation.distance(work.rotation) < 1e-4);
        assert!(!projected.perspective);
    }
}
