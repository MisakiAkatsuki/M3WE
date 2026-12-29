//! AE receives the exact sampled camera and post-IK / post-physics joints.
//! Camera orbit is opposite to the scene rotations stored by MMD.
use super::{Job, MatteMode};
use crate::{motion::Scene, scene::Camera};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::Serialize;
use std::{fs::File, io::Write, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NullAnchor {
    #[default]
    Center,
    Root,
    Head,
}
#[derive(Clone, Debug, serde::Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub script_only: bool,
    pub camera: bool,
    pub lights: bool,
    pub models: bool,
    pub anchor: NullAnchor,
    pub selected: Option<(usize, String)>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            script_only: false,
            camera: true,
            lights: true,
            models: true,
            anchor: NullAnchor::Center,
            selected: None,
        }
    }
}

fn tracks(s: &Scene, j: &Job) -> Vec<Track> {
    if !j.ae_scene {
        return vec![];
    }
    let mut tracks = vec![];
    for (actor, a) in s.actors.iter().enumerate() {
        if !a.accessory.is_empty() || a.model.bones.is_empty() {
            continue;
        }
        let bones = &a.model.bones;
        let find = |name: &str| bones.iter().position(|b| b.name == name);
        let mut add = |bone: usize| {
            tracks.push(Track {
                name: format!("{:03}  {} / {}", actor + 1, a.model.name, bones[bone].name),
                actor,
                bone,
                points: vec![],
            })
        };
        let selected = j
            .ae_data
            .selected
            .as_ref()
            .and_then(|(i, n)| if actor == *i { find(n) } else { None });
        let base = if j.ae_data.models && !a.model.vertices.is_empty() {
            let root = a
                .model
                .root_bone()
                .and_then(|b| bones.iter().position(|x| std::ptr::eq(b, x)))
                .unwrap_or(0);
            let center = find("センター").or_else(|| find("Center")).unwrap_or(root);
            let index = match j.ae_data.anchor {
                NullAnchor::Root => root,
                NullAnchor::Center => center,
                NullAnchor::Head => find("頭").or_else(|| find("Head")).unwrap_or(center),
            };
            add(index);
            Some(index)
        } else {
            None
        };
        if let Some(index) = selected.filter(|i| Some(*i) != base) {
            add(index);
        }
    }
    tracks
}
#[derive(Serialize)]
struct LightKeys {
    name: String,
    kind: crate::rig::Kind,
    enabled: bool,
    positions: Vec<[f32; 3]>,
    targets: Vec<[f32; 3]>,
    colors: Vec<[f32; 3]>,
    intensity: Vec<f32>,
}

#[derive(Serialize, Default)]
struct CameraKeys {
    #[serde(skip)]
    previous: Option<usize>,
    cuts: Vec<usize>,
    positions: Vec<[f32; 3]>,
    targets: Vec<[f32; 3]>,
    zoom: Vec<f32>,
    roll: Vec<f32>,
}
#[derive(Serialize)]
struct Track {
    #[serde(skip)]
    actor: usize,
    #[serde(skip)]
    bone: usize,
    name: String,
    points: Vec<[f32; 3]>,
}
#[derive(Serialize)]
struct Mask {
    file: String,
    name: String,
}
// File() accepts URI notation. Escape file names in Rust so names with
// multibyte characters, spaces, '%' or '#' stay local to this export.
fn media_uri(name: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut path = String::with_capacity(name.len());
    for v in name.bytes() {
        if v.is_ascii_alphanumeric() || b"-._~/".contains(&v) {
            path.push(v as char)
        } else {
            path.push('%');
            path.push(HEX[(v >> 4) as usize] as char);
            path.push(HEX[(v & 15) as usize] as char);
        }
    }
    path
}
#[derive(Serialize)]
struct Region {
    label: String,
    offset: f64,
    seconds: f64,
    lane: usize,
}

fn regions(job: &Job) -> Vec<Region> {
    // M3WE scene time stays at 30 fps, independent of the rendered sample rate.
    // Different ranges can acquire the same in-point after trimming.
    let mut lanes = std::collections::BTreeMap::<u32, usize>::new();
    job.ae_ranges
        .iter()
        .filter_map(|r| {
            let first = r.start.max(job.start);
            let last = r.end.min(job.end);
            if first > last {
                return None;
            }
            let next = lanes.entry(first).or_default();
            let lane = *next;
            *next += 1;
            Some(Region {
                label: r.name.clone(),
                lane,
                offset: f64::from(first - job.start) / 30.,
                seconds: (f64::from(last - first) + 1.) / 30.,
            })
        })
        .collect()
}

#[derive(Serialize)]
pub(super) struct Bridge {
    regions: Vec<Region>,
    title: String,
    first: String,
    frames: u32,
    width: u32,
    height: u32,
    fps: u32,
    start: f64,
    audio_time: Option<f64>,
    camera: Option<CameraKeys>,
    parallel: bool,
    tracks: Vec<Track>,
    lights: Vec<LightKeys>,
    mattes: Vec<Mask>,
}
impl Bridge {
    pub fn new(scene: &Scene, job: &Job, dir: &Path, digits: usize) -> Self {
        let tracks = tracks(scene, job);
        let lights = scene
            .rig
            .lights
            .iter()
            .enumerate()
            .filter(|_| job.ae_scene && job.ae_data.lights)
            .map(|(id, lamp)| LightKeys {
                name: format!("{:02}  {}", id + 1, lamp.kind.label(false)),
                kind: lamp.kind,
                enabled: !lamp.off,
                positions: vec![],
                targets: vec![],
                colors: vec![],
                intensity: vec![],
            })
            .collect();
        let mut mattes: Vec<_> = job
            .mattes
            .iter()
            .filter(|m| m.1 != MatteMode::None)
            .map(|&(i, mode)| {
                let path = super::matte_path(scene, job, dir, i, job.start, digits, true);
                let file = path
                    .strip_prefix(dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let name = format!(
                    "Matte {:03}  {} / {}",
                    i + 1,
                    scene.actors[i].model.name,
                    if mode == MatteMode::Visible {
                        "可視"
                    } else {
                        "単独"
                    }
                );
                Mask {
                    file: media_uri(&file),
                    name,
                }
            })
            .collect();
        for shadow in job.shadow_mattes.layers(scene) {
            let path = shadow.path(scene, job, dir, job.start, digits, true);
            let file = path
                .strip_prefix(dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            mattes.push(Mask {
                file: media_uri(&file),
                name: shadow.label(scene),
            });
        }
        for &layer in &job.maps.passes {
            let path = layer.path(job, dir, job.start, digits, true);
            let file = path
                .strip_prefix(dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            mattes.push(Mask {
                file: media_uri(&file),
                name: format!("Map  {}", layer.name()),
            });
        }
        Self {
            regions: regions(job),
            title: if job.script_only() {
                dir.file_stem()
            } else {
                dir.file_name()
            }
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
            first: if job.script_only() {
                String::new()
            } else {
                format!("{:0digits$}.png", job.start)
            },
            frames: job.count(),
            width: job.width,
            height: job.height,
            fps: job.fps,
            start: job.start as f64 / 30.,
            audio_time: job
                .audio
                .as_ref()
                .map(|_| (job.offset as f64 - job.start as f64) / 30.),
            lights,
            camera: (job.ae_scene && job.ae_data.camera).then(CameraKeys::default),
            parallel: false,
            tracks,
            mattes,
        }
    }
    pub(super) fn push(
        &mut self,
        scene: &Scene,
        at: f32,
        cam: &Camera,
        joint: impl Fn(usize, usize) -> Option<Vec3>,
    ) -> Result<()> {
        let pixel = |p: Vec3| {
            [
                self.width as f32 * 0.5 + p.x * 100.,
                self.height as f32 * 0.5 - p.y * 100.,
                100. * p.z,
            ]
        };
        if let Some(keys) = &mut self.camera {
            let number = scene.rig.output_at(at as u32);
            if keys.previous.is_some_and(|n| n != number) {
                keys.cuts.push(keys.positions.len());
            }
            keys.previous = Some(number);
            let dir = crate::scene::rotate(-cam.rotation) * Vec3::Z;
            let aspect = self.width as f32 / self.height as f32;
            let focal = self.height as f32 * 0.5 / cam.half_height_ratio(aspect);
            // A long lens keeps the scale at the target plane for a
            // parallel camera. AE has no orthographic camera layer.
            let (zoom, distance) = if cam.perspective {
                (focal, cam.distance)
            } else {
                self.parallel = true;
                (60000., -cam.distance.abs().max(0.1) * 60000. / focal)
            };
            let eye = cam.target + dir * distance;
            ensure!(
                eye.is_finite() && zoom.is_finite(),
                "AE用カメラの座標または画角が不正です"
            );
            keys.positions.push(pixel(eye));
            keys.targets.push(pixel(eye + dir * distance.abs().max(1.)));
            keys.zoom.push(zoom);
            let mut angle = cam.rotation.z.to_degrees();
            if let Some(&prior) = keys.roll.last() {
                angle = prior + ((angle - prior + 180.).rem_euclid(360.) - 180.)
            }
            keys.roll.push(angle);
        }
        for (index, light) in self.lights.iter_mut().enumerate() {
            let k = scene.light_at(index, at);
            let color = k.color.max(Vec3::ZERO);
            ensure!(
                k.direction.is_finite() && color.is_finite(),
                "AE用ライトの値が不正です"
            );
            let intensity = color.max_element();
            light.intensity.push(100. * intensity);
            light
                .colors
                .push((color / intensity.max(0.000001)).to_array());
            match light.kind {
                crate::rig::Kind::Directional => {
                    let target = Vec3::Y * 10.;
                    light.targets.push(pixel(target));
                    light
                        .positions
                        .push(pixel(target - k.direction.normalize_or(Vec3::NEG_Y) * 20.));
                }
                crate::rig::Kind::Point => light.positions.push(pixel(k.direction)),
                crate::rig::Kind::Ambient => {}
            }
        }
        for t in &mut self.tracks {
            let p = joint(t.actor, t.bone).context("AE用のモデル座標を取得できません")?;
            ensure!(p.is_finite(), "AE用のモデル座標が不正です");
            t.points.push(pixel(p));
        }
        Ok(())
    }
    /// The plug-in receives sampled transforms directly, without any sidecars.
    pub(super) fn select_link_bone(&mut self, scene: &Scene, actor: usize, bone: usize) -> Result<()> {
        let model = &scene.actors.get(actor).context("モデルを選んでください")?.model;
        let joint = model.bones.get(bone).context("ボーンを選んでください")?;
        self.tracks = vec![Track {
            name: format!("{:03}  {} / {}", actor + 1, model.name, joint.name),
            actor,
            bone,
            points: vec![],
        }];
        Ok(())
    }
    pub(super) fn link_data(mut self, frames: u32, changes: &[u32], fixed_camera: bool) -> Result<Vec<u8>> {
        #[derive(Serialize)]
        struct Payload<'a> {
            #[serde(flatten)]
            rig: &'a Bridge,
            changes: &'a [u32],
        }
        self.frames = frames;
        if fixed_camera && let Some(cam) = &mut self.camera {
            cam.cuts.clear();
        }
        Ok(serde_json::to_vec(&Payload { rig: &self, changes })?)
    }
    pub fn finish(&self, path: &Path, job: &Job) -> Result<()> {
        let count = self.frames as usize;
        ensure!(
            self.camera
                .as_ref()
                .is_none_or(|k| k.positions.len() == count
                    && k.targets.len() == count
                    && k.roll.len() == count
                    && k.zoom.len() == count)
                && self
                    .lights
                    .iter()
                    .all(|l| l.colors.len() == count && l.intensity.len() == count)
                && self.tracks.iter().all(|t| t.points.len() == count),
            "AE用の座標と出力枚数が一致しません"
        );
        if let Some(audio) = &job.audio {
            let wav = super::Pending::new(&path.join("audio.wav"), "wav")?;
            super::media_audio::write_wav(audio, &mut File::create_new(&wav.path)?)?;
            wav.publish()?;
        }
        self.save(&path.join("M3WE.jsx"))
    }
    fn save(&self, path: &Path) -> Result<()> {
        let jsx = super::Pending::new(path, "jsx")?;
        let mut file = File::create_new(&jsx.path)?;
        file.write_all(b"\xef\xbb\xbf")?;
        let literal = serde_json::to_string(self)?
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        file.write_all(SCRIPT.replace("/*M3WE_DATA*/", &literal).as_bytes())?;
        file.flush()?;
        drop(file);
        jsx.publish()
    }
}
/// A standalone JSX needs solved joints, but no textures, meshes, or GPU.
pub(super) fn write_script(
    scene: &Scene,
    path: &Path,
    job: &Job,
    cache: &mut crate::physics::Cache,
    mut tick: impl FnMut(u32, u32, super::progress::Event<'_>) -> bool,
) -> Result<()> {
    use super::progress::Event;
    ensure!(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jsx")),
        "After Effects用の拡張子は .jsx を指定してください"
    );
    ensure!(
        !path.try_exists()?,
        "保存先は使用中です。新しい名前を指定してください"
    );
    let count = job.count();
    let mut data = Bridge::new(scene, job, path, 6);
    ensure!(
        data.camera.is_some()
            || !data.tracks.is_empty()
            || !data.lights.is_empty()
            || !data.regions.is_empty(),
        "書き出すカメラ、ライト、モデルまたはボーンを選択してください"
    );
    let rig_needed = data.camera.is_some() || !data.tracks.is_empty();
    let warmup = if rig_needed
        && job.physics.runs(false, true)
        && scene.actors.iter().any(|a| !a.model.bodies.is_empty())
    {
        job.start
    } else {
        0
    };
    ensure!(
        tick(
            0,
            count,
            Event::Preparing {
                warmup,
                limit: u32::MAX
            }
        ),
        "書き出しを中止しました"
    );
    for f in (0..warmup).step_by(30) {
        ensure!(tick(0, count, Event::Physics(f)), "書き出しを中止しました");
        cache.rigs(scene, f as f32, job.version, &job.physics, false, true);
    }
    for n in 0..count {
        ensure!(tick(n, count, Event::Pose), "書き出しを中止しました");
        let at = job.at(scene, n);
        let rigs = if rig_needed {
            crate::scene::evaluate_frame(scene, || {
                cache.rigs(scene, at, job.version, &job.physics, false, true)
            })
        } else {
            Vec::new()
        };
        let cam = if data.camera.is_some() {
            crate::scene::view_with_rigs(scene, at, &rigs)
        } else {
            Camera::default()
        };
        data.push(scene, at, &cam, |i, b| rigs.get(i)?.get(b).map(|j| j.p))?;
    }
    ensure!(
        tick(count, count, Event::Finishing),
        "書き出しを中止しました"
    );
    data.save(path)?;
    tick(count, count, Event::Complete);
    Ok(())
}

const SCRIPT: &str = r#"// M3WE - Run this JSX from File > Scripts in After Effects.
(function (d) {
    var dir = (new File($.fileName)).parent.absoluteURI;
    var duration = d.frames / d.fps, times = [], i, target, tr, cam;
    var comp, folder, lamp, spec;
    function span(layer) {
        layer.startTime = 0;
        layer.inPoint = 0;
        layer.outPoint = duration;
    }
    function source(name) {
        var f = new File(dir + "/" + name);
        if (!f.exists) { throw new Error("M3WE: Missing " + name); }
        return f;
    }
    function put(name, label, audio) {
        var options = new ImportOptions(source(name));
        options.sequence = !audio && d.frames > 1;
        var item = app.project.importFile(options);
        item.parentFolder = folder;
        item.name = label;
        if (options.sequence) {
            item.mainSource.conformFrameRate = d.fps;
            if (Math.abs(item.duration - duration) * d.fps > 0.25) {
                throw new Error("M3WE: Sequence length mismatch " + label);
            }
        }
        var layer = audio ? comp.layers.add(item) : comp.layers.add(item, duration);
        layer.startTime = audio ? d.audio_time : 0;
        if (!audio) { layer.inPoint = 0; layer.outPoint = duration; }
        return layer;
    }
    function animate(layer, group, prop, values) {
        var field=layer.property(group).property(prop);
        if (!field) { throw new Error("M3WE: Missing property " + prop); }
        var n, constant = true;
        for (n = 1; n < values.length; n++) {
            if (String(values[n]) !== String(values[0])) { constant = false; break; }
        }
        if (prop === "ADBE Light Color" && field.value.length === 4) {
            for (n = 0; n < values.length; n++) { values[n].push(1); }
        }
        if (constant) { field.setValue(values[0]); return; }
        field.setValuesAtTimes(times, values);
        if (layer === cam && d.camera) {
            for (n = 0; n < d.camera.cuts.length; n++) {
                field.setInterpolationTypeAtKey(d.camera.cuts[n], KeyframeInterpolationType.LINEAR, KeyframeInterpolationType.HOLD);
            }
        }
    }
    if (!app.project) { throw new Error("M3WE: Open a project before importing."); }
    if (d.first) { source(d.first); }
    for (i = 0; i < d.mattes.length; i++) { source(d.mattes[i].file); }
    if (d.audio_time !== null) { source("audio.wav"); }
    for (i = 0; i < d.frames; i++) { times.push(i / d.fps); }
    app.beginUndoGroup("Import M3WE");
    try {
        folder = app.project.items.addFolder("M3WE " + d.title);
        comp = app.project.items.addComp(d.title, d.width, d.height, 1, duration, d.fps);
        comp.parentFolder = folder;
        comp.displayStartTime = d.start;
        // AE keeps only one marker per time per property. Additional ranges
        // with that in-point share a small number of marker-only nulls.
        var lanes = [], region, mark, host;
        for (i = 0; i < d.regions.length; i++) {
            region = d.regions[i];
            mark = new MarkerValue(region.label);
            mark.duration = Math.min(region.seconds, duration - region.offset);
            if (region.lane === 0) {
                comp.markerProperty.setValueAtTime(region.offset, mark);
            } else {
                host = lanes[region.lane];
                if (!host) {
                    host = comp.layers.addNull(duration);
                    host.startTime = 0;
                    host.name = "M3WE - " + (region.lane + 1);
                    host.enabled = false;
                    lanes[region.lane] = host;
                }
                host.marker.setValueAtTime(region.offset, mark);
            }
        }
        if (d.audio_time !== null) { put("audio.wav", "Audio", true); }
        if (d.first) { put(d.first, "Beauty", false); }
        for (i = d.mattes.length - 1; i >= 0; i--) {
            put(d.mattes[i].file, d.mattes[i].name, false).enabled = false;
        }
        for (i = d.tracks.length - 1; i >= 0; i--) {
            tr = d.tracks[i];
            target = comp.layers.addNull(duration);
            target.threeDLayer = true;
            span(target);
            target.name = tr.name;
            animate(target, "ADBE Transform Group", "ADBE Position", tr.points);
        }
        for (i = d.lights.length - 1; i >= 0; i--) {
            spec = d.lights[i];
            lamp = comp.layers.addLight(spec.name, [d.width/2, d.height/2]);
            lamp.lightType = spec.kind === "Directional" ? LightType.PARALLEL :
                (spec.kind === "Point" ? LightType.POINT : LightType.AMBIENT);
            span(lamp);
            if (spec.positions.length) {
                animate(lamp, "ADBE Transform Group", "ADBE Position", spec.positions);
            }
            if (spec.targets.length) {
                lamp.autoOrient = AutoOrientType.CAMERA_OR_POINT_OF_INTEREST;
                animate(lamp, "ADBE Transform Group", "ADBE Anchor Point", spec.targets);
            }
            animate(lamp, "ADBE Light Options Group", "ADBE Light Color", spec.colors);
            animate(lamp, "ADBE Light Options Group", "ADBE Light Intensity", spec.intensity);
            lamp.enabled = spec.enabled;
        }
        if (d.camera) {
            cam = comp.layers.addCamera("M3WE", [d.width/2, d.height/2]);
            cam.autoOrient = AutoOrientType.CAMERA_OR_POINT_OF_INTEREST;
            span(cam);
            animate(cam, "ADBE Transform Group", "ADBE Position", d.camera.positions);
            animate(cam, "ADBE Transform Group", "ADBE Anchor Point", d.camera.targets);
            animate(cam, "ADBE Transform Group", "ADBE Rotate Z", d.camera.roll);
            animate(cam, "ADBE Camera Options Group", "ADBE Camera Zoom", d.camera.zoom);
        }
        if (d.parallel) { comp.name = d.title + "（平行投影は近似）"; }
        comp.openInViewer();
    } finally { app.endUndoGroup(); }
})(/*M3WE_DATA*/);
"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orthographic_export_matches_target_plane_at_both_aspects() {
        let scene = crate::scene::blank();
        for (width, height) in [(720, 1280), (1280, 720)] {
            let job = Job { width, height, ae_scene: true, ..Default::default() };
            let mut data = Bridge::new(&scene, &job, Path::new("."), 4);
            let cam = Camera {
                distance: -48., perspective: false, mmd_ortho: true, ..Default::default()
            };
            data.push(&scene, 0., &cam, |_, _| None).unwrap();
            let keys = data.camera.unwrap();
            let span = -keys.positions[0][2] / keys.zoom[0] * width as f32 / 100.;
            assert!((span - 48.).abs() < 1e-4);
        }
    }

    #[test]
    fn ae_work_ranges_clip_to_output_without_overwriting_coincident_starts() {
        let mut job = Job {
            start: 90,
            end: 149,
            fps: 60,
            ae: true,
            ..Default::default()
        };
        job.ae_ranges = [
            (50, 89),
            (60, 110),
            (90, 149),
            (120, 160),
            (149, 149),
            (150, 190),
        ]
        .into_iter()
        .map(|(start, end)| crate::project::WorkRange {
            name: format!("場面{start}"),
            start,
            end,
        })
        .collect();
        let spans = regions(&job);
        assert_eq!(spans.len(), 4);
        assert_eq!(spans[0].seconds, 0.7);
        assert_eq!(spans[1].lane, 1);
        assert_eq!(spans[1].seconds, 2.);
        assert_eq!(spans[2].offset, 1.);
        assert_eq!(spans[2].lane, 0);
        assert_eq!(spans[2].seconds, 1.);
        assert_eq!(spans[3].seconds, 1. / 30.);
    }
}
