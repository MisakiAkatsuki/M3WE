//! Extra camera and light tracks. The selected tracks stay in Scene.camera and
//! Scene.lights so the graph, dope sheet and property editor share one source.
use crate::{
    edit::Document,
    motion::{CameraKey, LightKey, Scene},
    scene,
    track::Target,
};
use anyhow::{Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const LIGHTS: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Directional,
    Point,
    Ambient,
}

impl Kind {
    pub(crate) fn initial(self, frame: u32) -> LightKey {
        let (direction, strength) = match self {
            Kind::Point => (Vec3::new(4., 13., -5.), 0.6),
            Kind::Directional => (Vec3::new(0.6, -0.5, 0.3), 0.3),
            Kind::Ambient => (Vec3::ZERO, 0.12),
        };
        LightKey {
            frame,
            direction,
            color: Vec3::splat(strength),
        }
    }
    pub fn label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Directional, false) => "ディレクショナルライト",
            (Self::Point, false) => "ポイントライト",
            (Self::Ambient, false) => "環境光",
            (Self::Directional, true) => "Directional light",
            (Self::Point, true) => "Point light",
            (Self::Ambient, true) => "Ambient light",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lamp {
    pub kind: Kind,
    pub off: bool,
    pub keys: Vec<LightKey>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) framing: Option<crate::viewport::Framing>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) gaze: BTreeMap<usize, crate::gaze::Gaze>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) targets: BTreeMap<usize, crate::target_camera::TargetCamera>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) motion: BTreeMap<usize, crate::camera_rig::CameraRig>,
    pub cameras: Vec<Vec<CameraKey>>,
    pub lights: Vec<Lamp>,
    pub camera: usize,
    pub light: usize,
    pub output: usize,
    pub cuts: BTreeMap<u32, usize>,
    /// Full duration, centred on the cut. Camera keyframes remain independent.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dissolves: BTreeMap<u32, u32>,
}

impl Default for Rig {
    fn default() -> Self {
        Self {
            framing: None,
            gaze: BTreeMap::new(),
            targets: BTreeMap::new(),
            motion: BTreeMap::new(),
            cameras: vec![vec![]],
            lights: vec![Lamp::default()],
            camera: 0,
            light: 0,
            output: 0,
            cuts: BTreeMap::new(),
            dissolves: BTreeMap::new(),
        }
    }
}

impl Rig {
    pub(crate) fn can_omit(&self) -> bool {
        self.framing.is_none() && self.standard()
    }

    pub fn standard(&self) -> bool {
        self.cameras.len() == 1
            && self.lights.len() == 1
            && self.cuts.is_empty()
            && self.gaze.is_empty()
            && self.targets.is_empty()
            && self.motion.is_empty()
            && !self.lights[0].off
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.framing.is_none_or(|c| c.target.is_finite() && c.rotation.is_finite()
            && (-10000.0..=-1.).contains(&c.distance)),
            "カメラの初期位置が不正です");
        ensure!(self.dissolves.iter().all(|(f, n)| self.cuts.contains_key(f) && *n <= 1_000_000),
            "カメラのディゾルブに対応する切り替え位置がありません");
        ensure!(
            self.cameras.get(self.camera).is_some_and(Vec::is_empty)
                && self.output < self.cameras.len()
                && self
                    .cuts
                    .iter()
                    .all(|(&f, &i)| f <= 1_000_000 && i < self.cameras.len()),
            "カメラトラックまたは切り替え位置が不正です"
        );
        ensure!(
            self.lights.len() <= LIGHTS
                && self
                    .lights
                    .get(self.light)
                    .is_some_and(|l| l.keys.is_empty())
                && self.lights[0].kind == Kind::Directional,
            "ライトの設定が不正です"
        );
        Ok(())
    }

    pub fn output_at(&self, frame: u32) -> usize {
        self.cuts
            .range(..=frame)
            .next_back()
            .map_or(self.output, |(_, &n)| n)
    }

    // Keep adjacent dissolves disjoint when a cut is moved. The authored
    // length is restored if a shortened shot is lengthened again.
    pub(crate) fn dissolve_span(&self, cut:u32, end:u32) -> u32 {
        let Some(&length)=self.dissolves.get(&cut) else { return 0 };
        if cut==0 || cut>end || self.output_at(cut-1)==self.output_at(cut) { return 0 }
        let prev=self.cuts.range(..cut).next_back().map_or(0,|(&f,_)| f);
        let last=end.saturating_add(1);
        let next=self.cuts.range(cut+1..).next().map_or(last,|(&f,_)| f.min(last));
        length.min(cut-prev).min(next-cut)
    }

    /// The primary shot always stays the one used for editing and data passes.
    /// Only render the other shot for non-zero contributions.
    pub(crate) fn other_shot(&self, frame:f32, end:u32) -> Option<(usize,f32)> {
        if self.dissolves.is_empty() { return None }
        let t=frame as u32;
        let before=self.cuts.range(..=t).next_back().map(|(&f,_)|f);
        let after=self.cuts.range(t.saturating_add(1)..).next().map(|(&f,_)|f);
        for cut in [before,after].into_iter().flatten() {
            let span=self.dissolve_span(cut,end);
            if span==0 { continue }
            let contribution=0.5-(frame-cut as f32).abs()/span as f32;
            if contribution>0. {
                let other=self.output_at(if t<cut {cut} else {cut-1});
                return Some((other,contribution));
            }
        }
        None
    }

    pub(crate) fn shot_bounds(&self, frame: u32, end: u32) -> (u32, u32) {
        let from = self.cuts.range(..=frame).next_back().map_or(0, |(&f, _)| f);
        let to = self.cuts.range(frame.saturating_add(1)..).next()
            .map_or(end, |(&f, _)| f.saturating_sub(1).min(end));
        (from, to)
    }

    pub(crate) fn tint(index: usize, dark: bool) -> u32 {
        let colors = if dark {
            [0x89b8e4, 0x63c9b1, 0xc7a5ef, 0xe6ae71, 0xe796a9, 0x8acada]
        } else {
            [0x316eaa, 0x107861, 0x7951ab, 0xa6601a, 0xa94764, 0x15758c]
        };
        colors[index % colors.len()]
    }

    pub fn kind(&self) -> Kind {
        self.lights[self.light].kind
    }

    pub fn last_key(&self) -> u32 {
        self.cameras
            .iter()
            .filter_map(|v| v.last().map(|k| k.frame))
            .chain(
                self.lights
                    .iter()
                    .filter_map(|l| l.keys.last().map(|k| k.frame)),
            )
            .chain(self.cuts.keys().next_back().copied())
            .max()
            .unwrap_or(0)
    }
}

impl Scene {
    pub(crate) fn require_vmd_light(&self) -> Result<()> {
        ensure!(
            self.rig.kind() == Kind::Directional,
            "VMDのライトは方向と色のみです。ディレクショナルライトを選択してください"
        );
        Ok(())
    }

    pub fn camera_track(&self, n: usize) -> &[CameraKey] {
        if n == self.rig.camera {
            &self.camera
        } else {
            &self.rig.cameras[n]
        }
    }


    pub fn light_at(&self, n: usize, f: f32) -> LightKey {
        use crate::track::Channel;
        let keys = if n == self.rig.light {
            &self.lights
        } else {
            &self.rig.lights[n].keys
        };
        LightKey::sample(keys, f)
    }

    pub fn illumination(&self, f: f32, c: &mut scene::Camera) {
        let primary = self.light_at(0, f);
        c.light = primary.direction;
        c.color = if self.rig.lights[0].off {
            Vec3::ZERO
        } else {
            primary.color
        };
        c.extra = Default::default();
        for (i, lamp) in self.rig.lights.iter().enumerate().skip(1) {
            if lamp.off {
                continue;
            }
            let v = self.light_at(i, f);
            let kind = match lamp.kind {
                Kind::Directional => 1.,
                Kind::Point => 2.,
                Kind::Ambient => 3.,
            };
            let index = c.extra.count as usize;
            c.extra.source[index] = v.direction.extend(kind).to_array();
            c.extra.color[index] = v.color.extend(0.).to_array();
            c.extra.count += 1;
        }
    }

    pub(crate) fn activate_camera(&mut self, n: usize) {
        if self.rig.camera == n {
            return;
        }
        let r = &mut self.rig;
        std::mem::swap(&mut self.camera, &mut r.cameras[r.camera]);
        r.camera = n;
        std::mem::swap(&mut self.camera, &mut r.cameras[n]);
    }

    pub(crate) fn activate_light(&mut self, n: usize) {
        if self.rig.light == n {
            return;
        }
        let r = &mut self.rig;
        std::mem::swap(&mut self.lights, &mut r.lights[r.light].keys);
        r.light = n;
        std::mem::swap(&mut self.lights, &mut r.lights[n].keys);
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Extra {
    pub source: [[f32; 4]; LIGHTS - 1],
    pub color: [[f32; 4]; LIGHTS - 1],
    pub count: u32,
}

pub struct Snapshot(Rig, Vec<CameraKey>, Vec<LightKey>);

impl Snapshot {
    pub(crate) fn capture(s: &Scene) -> Self {
        Self(s.rig.clone(), s.camera.clone(), s.lights.clone())
    }

    pub fn swap(&mut self, d: &mut Document) {
        d.follow.finder = None;
        d.follow.stage_picker = false;
        let s = &mut d.scene;
        std::mem::swap(&mut self.0, &mut s.rig);
        std::mem::swap(&mut self.1, &mut s.camera);
        std::mem::swap(&mut self.2, &mut s.lights);
        d.timeline.clear_key_pick();
        d.sel.clear();
        d.fit_graph_axes();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Action {
    Camera(usize),
    SelectCamera(usize),
    Look(usize),
    Assign(usize),
    Stage,
    Picker,
    Light(usize),
    AddCamera,
    AddTargetCamera,
    AddLight(Kind),
    Base,
    Cut,
    RemoveCut,
    ToggleLight,
    RemoveCamera,
    RemoveLight,
    EditCamera,
    EditLight,
}

impl Document {
    pub(crate) fn comparison_camera(&self) -> Option<(usize, &'static str, &'static str)> {
        let r = &self.scene.rig;
        if self.target != Target::Camera || r.cameras.len() < 2 || self.orbit.is_some() {
            return None;
        }
        let output = r.output_at(self.frame);
        if self.finder_camera().is_some_and(|i| i != output) {
            return Some((output, "出力", "Output"));
        }
        if r.camera != output {
            return Some((r.camera, "選択中", "Selected"));
        }
        if let Some((_, &next)) = r.cuts.range(self.frame.saturating_add(1)..).next()
            && next != output {
            return Some((next, "次のカメラ", "Next camera"));
        }
        let (&f, _) = r.cuts.range(..=self.frame).next_back()?;
        let prev = if f == 0 { r.output } else { r.output_at(f - 1) };
        (prev != output).then_some((prev, "前のカメラ", "Previous camera"))
    }

    // Track navigation changes which buffers the editors see, not the
    // project revision. Invalidate cached rows, curves and pending transfers.
    fn focus_rig(&mut self, target: Target, changed_track: bool) {
        if !changed_track && self.target == target {
            return;
        }
        let window = (self.graph.left, self.graph.span);
        self.timeline.clear_key_pick();
        self.choose_scene_row(target);
        if window.1 > 0. {
            (self.graph.left, self.graph.span) = window;
            self.fit_graph_axes();
        }
    }

    pub(crate) fn focus_camera(&mut self, i: usize) {
        let changed = self.scene.rig.camera != i;
        if changed {
            self.scene.activate_camera(i);
            self.preview_changed(true);
        }
        self.focus_rig(Target::Camera, changed);
    }

    pub(crate) fn focus_output(&mut self) {
        self.focus_camera(self.scene.rig.output_at(self.frame));
    }

    pub(crate) fn rig_action(&mut self, action: Action) -> Result<()> {
        use Action::*;
        self.follow.stage_picker = action == Picker && !self.follow.stage_picker;
        self.follow.stage_selected = matches!(action, Stage | Picker | Assign(_))
            || (self.follow.stage_selected && matches!(action, Cut | RemoveCut | Base));
        let camera = !matches!(
            action,
            Light(_) | AddLight(_) | ToggleLight | RemoveLight | EditLight
        );
        let s = &mut self.scene;
        let (cam, light) = (s.rig.camera, s.rig.light);
        let target = if camera {
            Target::Camera
        } else {
            Target::Light
        };
        let f = self.frame;
        // Selecting or framing a track must never clone every key, consume
        // an undo step or discard redo after an unrelated edit.
        match action {
            Camera(i) | SelectCamera(i) | Look(i) | Assign(i) => {
                ensure!(i < s.rig.cameras.len(), "カメラがありません");
                self.focus_camera(i);
                if matches!(action, Look(_) | Assign(_)) {
                    self.leave_work_orbit();
                    self.follow.explicit_output = true;
                    self.follow.finder = Some(i);
                }
                return Ok(());
            }
            Stage | Picker => {
                if action == Stage {
                    self.focus_camera(self.finder_camera().unwrap_or_else(|| self.scene.rig.output_at(f)));
                }
                return Ok(());
            }
            Light(i) => {
                ensure!(i < s.rig.lights.len(), "ライトがありません");
                if i != light {
                    s.activate_light(i);
                    self.preview_changed(true);
                }
                self.focus_rig(target, i != light);
                return Ok(());
            }
            EditCamera | EditLight => {
                self.focus_rig(target, false);
                return Ok(());
            }
            Base if s.rig.output == cam => return Ok(()),
            Cut | RemoveCut => {
                let old = s.rig.cuts.get(&f).map(|&i| (f, i));
                self.edit_camera_cut(old, (action == Cut).then_some((f, cam)));
                self.focus_rig(target, false);
                return Ok(());
            }
            _ => {}
        }
        let before = Snapshot::capture(s);
        match action {
            AddCamera | AddTargetCamera => {
                // Start independent of any character attachment. Keep the
                // world view at this frame without copying the animation.
                let index = self.follow.finder.filter(|&i| i < s.rig.cameras.len())
                    .unwrap_or_else(|| s.rig.output_at(f));
                let c = self.orbit.filter(|_| !self.follow.edit)
                    .unwrap_or_else(|| scene::view_of_track(s, f as f32, index));
                let n = s.rig.cameras.len();
                s.rig.cameras.push(vec![CameraKey {
                    frame: 0,
                    target: c.target,
                    rotation: c.rotation,
                    distance: c.distance,
                    fov: c.fov,
                    perspective: c.perspective,
                    mmd_ortho: c.mmd_ortho,
                    curves: [scene::LINE; 6],
                    ..Default::default()
                }]);
                if action==AddTargetCamera {
                    s.rig.targets.insert(n, crate::target_camera::TargetCamera::from_view(c));
                }
                s.activate_camera(n);
            }
            AddLight(kind) => {
                let n = s.rig.lights.len();
                ensure!(n < LIGHTS, "ライトは合計 {LIGHTS} 個までです");
                s.rig.lights.push(Lamp {
                    kind,
                    off: false,
                    keys: vec![kind.initial(0)],
                });
                s.activate_light(n);
            }
            Base => s.rig.output = cam,
            ToggleLight => s.rig.lights[light].off ^= true,
            RemoveCamera => {
                ensure!(cam != 0, "最初のカメラは残してください");
                ensure!(
                    cam != s.rig.output && !s.rig.cuts.values().any(|&i| i == cam),
                    "出力に使っているカメラです。基本カメラと切り替え位置を確認してください"
                );
                s.activate_camera(0);
                s.rig.cameras.remove(cam);
                crate::target_camera::detach_camera(&mut s.rig.targets,cam);
                crate::target_camera::detach_camera(&mut s.rig.motion,cam);
                for id in std::iter::once(&mut s.rig.output).chain(s.rig.cuts.values_mut()) {
                    if *id > cam {
                        *id -= 1;
                    }
                }
            }
            RemoveLight => {
                ensure!(light != 0, "メインライトはオフにできます");
                s.activate_light(0);
                s.rig.lights.remove(light);
            }
            Camera(_) | SelectCamera(_) | Look(_) | Assign(_) | Stage | Picker
            | Light(_) | EditCamera | EditLight | Cut | RemoveCut => unreachable!(),
        }
        let changed_track = (cam, light) != (s.rig.camera, s.rig.light);
        self.commit_rig(before, action);
        self.focus_rig(target, changed_track);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Action::*;
    use super::*;

    #[test]
    fn browsing_tracks_preserves_saved_revision_view_and_redo() -> Result<()> {
        let mut d = Document::new(scene::blank(), None);
        d.rig_action(AddCamera)?;
        d.rig_action(AddLight(Kind::Ambient))?;
        d.rig_action(Camera(1))?;
        d.timeline.mode = crate::sheet::Mode::Graph;
        (d.graph.left, d.graph.span) = (16., 40.);
        d.saved = d.changed;
        let count = d.undo.len();
        d.rig_action(Camera(0))?;
        d.rig_action(Light(0))?;
        d.rig_action(Camera(1))?;
        assert_eq!((d.graph.left, d.graph.span), (16., 40.));
        assert!(!d.dirty());
        assert_eq!(d.undo.len(), count);

        d.seek(30);
        d.key(4.);
        d.rig_action(EditCamera)?;
        assert_eq!(d.sel, [30].into());
        d.rig_action(Camera(0))?;
        d.key(9.);
        d.rig_action(Camera(1))?;
        d.history(false);
        assert_eq!(d.scene.rig.camera, 0);
        assert!(d.scene.camera.is_empty());
        assert_eq!(d.scene.camera_track(1).last().unwrap().target.x, 4.);
        d.history(false);
        assert_eq!(d.scene.rig.camera, 1);
        assert_eq!(d.scene.camera.len(), 1);
        assert!(!d.dirty());
        d.rig_action(Camera(0))?;
        d.history(true);
        assert_eq!(d.scene.rig.camera, 1);
        assert_eq!(d.scene.camera.last().unwrap().target.x, 4.);
        d.rig_action(Light(1))?;
        d.history(true);
        assert_eq!(d.scene.rig.camera, 0);
        assert_eq!(d.scene.camera[0].target.x, 9.);
        assert_eq!(d.scene.rig.light, 1);
        assert_eq!(d.scene.camera_track(1).last().unwrap().target.x, 4.);
        Ok(())
    }

    #[test]
    fn light_keys_and_track_removal_restore_the_correct_slots() -> Result<()> {
        let mut d = Document::new(scene::blank(), None);
        d.rig_action(AddLight(Kind::Point))?;
        d.rig_action(AddLight(Kind::Ambient))?;
        d.seek(25);
        d.key(0.4);
        d.rig_action(Light(1))?;
        let point = d.scene.lights.clone();
        d.history(false);
        assert_eq!((d.scene.rig.light, d.axis, d.scene.lights.len()), (2, 3, 1));
        d.rig_action(Light(0))?;
        d.history(true);
        assert_eq!(d.scene.lights[1].color.x, 0.4);
        d.rig_action(Light(1))?;
        assert_eq!(d.scene.lights, point);
        d.rig_action(RemoveLight)?;
        d.rig_action(Light(1))?;
        d.history(false);
        assert_eq!(d.scene.lights, point);
        d.rig_action(Light(2))?;
        d.history(true);
        assert_eq!(d.scene.rig.light, 0);
        assert_eq!(d.scene.rig.lights.len(), 2);
        d.history(false);
        assert_eq!(d.scene.lights, point);
        Ok(())
    }

    #[test]
    fn dissolve_follows_the_camera_cut_through_history() -> Result<()> {
        let mut d = Document::new(scene::blank(), None);
        d.rig_action(AddCamera)?;
        d.edit_shot(None, Some((20,1)), Some(12));
        assert_eq!(d.scene.rig.other_shot(14.,60),None);
        assert_eq!(d.scene.rig.other_shot(17.,60),Some((1,0.25)));
        assert_eq!(d.scene.rig.other_shot(20.,60),Some((0,0.5)));
        assert_eq!(d.scene.rig.other_shot(26.,60),None);
        d.edit_shot(Some((20,1)),Some((30,1)),None);
        assert_eq!(d.scene.rig.other_shot(20.,60),None);
        assert_eq!(d.scene.rig.other_shot(30.,60),Some((0,0.5)));
        d.history(false);
        assert_eq!(d.scene.rig.dissolves.get(&20),Some(&12));
        d.history(true);
        assert_eq!(d.scene.rig.dissolves.get(&30),Some(&12));
        d.edit_shot(None,Some((36,0)),Some(15));
        assert_eq!(d.scene.rig.dissolve_span(30,60),6);
        assert_eq!(d.scene.rig.dissolve_span(36,60),6);
        d.edit_shot(Some((36,0)),None,None);
        assert_eq!(d.scene.rig.dissolve_span(30,60),12);
        assert!(!d.scene.rig.dissolves.contains_key(&36));
        d.edit_shot(Some((30,1)),Some((30,1)),Some(0));
        assert!(d.scene.rig.other_shot(30.,60).is_none());
        Ok(())
    }

    #[test]
    fn camera_cuts_light_selection_history_and_roundtrip() -> Result<()> {
        let mut d = Document::new(scene::blank(), None);
        let base = scene::view(&d.scene, 0.);
        d.rig_action(AddCamera)?;
        d.scene.camera[0].target.x = 7.;
        d.seek(24);
        d.rig_action(Cut)?;
        d.rig_action(Camera(0))?;
        assert_eq!(scene::view(&d.scene, 23.9).target, base.target);
        assert_eq!(scene::view(&d.scene, 24.).target.x, 7.);
        d.rig_action(AddLight(Kind::Point))?;
        d.rig_action(AddLight(Kind::Directional))?;
        d.rig_action(AddLight(Kind::Ambient))?;
        assert_eq!(d.axes(), 3..6);
        assert!(crate::parenting::camera_motion(&d).is_err());
        d.rig_action(Light(1))?;
        let lit = scene::view(&d.scene, 24.);
        assert_eq!(lit.light, base.light);
        assert_eq!(lit.extra.count, 3);
        assert_eq!(lit.extra.source[0], [4., 13., -5., 2.]);
        d.rig_action(ToggleLight)?;
        assert_eq!(scene::view(&d.scene, 24.).extra.count, 2);
        d.history(false);
        assert_eq!(scene::view(&d.scene, 24.).extra.count, 3);
        let path = std::env::temp_dir().join(format!("m3we-rig-{}.m3we", crate::clips::id()));
        crate::project::write(&path, &d.scene)?;
        let s = crate::project::read(&path)?;
        std::fs::remove_file(path)?;
        assert_eq!(s.rig, d.scene.rig);
        assert_eq!(s.lights, d.scene.lights);
        assert_eq!(scene::view(&s, 24.).target, lit.target);
        d.rig_action(Camera(1))?;
        assert!(d.rig_action(RemoveCamera).is_err());
        d.rig_action(RemoveCut)?;
        d.rig_action(RemoveCamera)?;
        d.history(false);
        assert_eq!(d.scene.rig.camera, 1);
        assert_eq!(d.scene.camera[0].target.x, 7.);
        Ok(())
    }
}
