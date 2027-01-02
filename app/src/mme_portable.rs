//! Offline FX execution via Slang and the editor's own wgpu device.
//! No shader discovery, project association or automatic compiler download.
use crate::{project, render::Renderer, scene};
use anyhow::{Context, Result, bail, ensure};
use glam::{EulerRot, Mat4, Quat, Vec3};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
mod animation;
mod asset;
mod assignment;
mod attachments;
mod binary;
mod channels;
pub(crate) mod check;
#[cfg(test)]
mod command_tests;
mod commands;
pub(crate) use commands::PassEncoder;
mod compiler;
#[cfg(test)]
mod control_tests;
mod coverage;
mod effect;
mod geometry;
mod helpers;
#[cfg(test)]
mod integration_tests;
mod iteration;
mod mips;
pub(crate) mod output;
mod pages;
mod playback;
mod transient;
mod viewer;

// A running operation owns the flag. Cached pipelines must never keep the
// editor busy, share a stop request with a later operation or save it to disk.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cancellation(std::sync::Weak<std::sync::atomic::AtomicBool>);

impl Cancellation {
    pub(crate) fn new(stop: &Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self(Arc::downgrade(stop))
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.0.upgrade().is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed)) {
            bail!("中止しました / Stopped");
        }
        Ok(())
    }

    #[cfg(windows)]
    pub(crate) fn flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.0.upgrade()
    }
}

pub(super) const USAGE: &str = "--mme-render PROJECT FX NEW_DIR FIRST LAST [--root DIR] [--material FILE] [--accessory FILE.x] [--scale N] [--opacity N] [--set NAME=VALUE] [--assign TARGET[SUBSETS]:MODEL:FX]... [--controller REFERENCE:SCENE_FILE]...";

// A failed device validation invalidates a technique, not every material
// in the file. Scope exclusions to one attempt and one occurrence of an FX.
#[derive(Debug, Clone, Eq, PartialEq)]
struct Candidate {
    layer: usize,
    file: PathBuf,
    offscreen: bool,
    ordinal: usize,
    name: String,
}
#[derive(Debug, Clone)]
struct InvalidTechnique {
    candidate: std::sync::Arc<Candidate>,
    stage: &'static str,
    // Keep the original pass diagnostic across candidate selection retries.
    detail: Arc<str>,
}
impl std::fmt::Display for InvalidTechnique {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Technique {} ({})", self.candidate.name, self.stage)
    }
}
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
pub(crate) struct Diagnostic {
    layer: usize,
    file: String,
    name: String,
    stage: &'static str,
    reason: String,
}
type Skipped = Arc<std::sync::Mutex<std::collections::BTreeSet<Diagnostic>>>;
// Share self-contained values and semantic annotations. A consumer always
// binds its own uniform slots; generated code never crosses layer boundaries.
#[derive(Clone)]
enum Parameter {
    Literal(String),
    Semantic(Vec<String>, usize, Arc<assignment::Controllers>),
}
type EffectValues = std::sync::Arc<std::sync::Mutex<HashMap<(String, String, String), Parameter>>>;
#[derive(Clone)]
#[cfg_attr(test, derive(Default))]
struct Options {
    translucent: bool,
    binding_layer: Option<usize>,
    layer: usize,
    rejected: std::sync::Arc<[InvalidTechnique]>,
    skipped: Skipped,
    values: EffectValues,
    file: PathBuf,
    owner: String,
    // Only models already in this scene can own a neighbouring material FX.
    model_owners: Vec<usize>,
    main_groups: Option<Arc<geometry::Groups>>,
    offscreen_owner: Option<usize>,
    offscreen: bool,
    // Main and child effects share a single frame buffer on this device.
    controls: std::sync::Arc<std::sync::Mutex<Vec<Control>>>,
    inputs: std::sync::Arc<std::sync::atomic::AtomicU8>,
    companion: Option<PathBuf>,
    assignments: Vec<crate::export::FxAssignment>,
    controllers: Arc<assignment::Controllers>,
    screen_material: Option<Arc<crate::model::Material>>,
    root: PathBuf,
    scale: f32,
    opacity: f32,
    params: HashMap<String, f32>,
    w: u32,
    h: u32,
}
impl Options {
    fn owner_index(&self, scene: &crate::motion::Scene) -> Option<usize> {
        self.model_owners.last().copied().or_else(|| control_target(scene, &self.owner, None))
    }

    fn skip(&self, name: &str, stage: &'static str, reason: &str) {
        let file = self
            .file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.skipped
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(Diagnostic {
                layer: self.layer + 1,
                file,
                name: name.to_owned(),
                stage,
                reason: reason.to_owned(),
            });
    }
}
// The MME controller block may span all morph controls of a material set.
// The GPU binding is sized at compile time, after registering those controls.
const RASTER: usize = 66;
const LIGHT_VIEW: usize = RASTER + 1;
const LIGHT_PROJECTION: usize = LIGHT_VIEW + 4;
const LIGHT_VIEW_INVERSE: usize = LIGHT_PROJECTION + 4;
const LIGHT_PROJECTION_INVERSE: usize = LIGHT_VIEW_INVERSE + 4;
const LIGHT_VP_INVERSE: usize = LIGHT_PROJECTION_INVERSE + 4;
const CAMERA_PROJECTION_INVERSE: usize = LIGHT_VP_INVERSE + 4;
const STROKE: usize = CAMERA_PROJECTION_INVERSE + 4;
const GROUND: usize = STROKE + 1;
const FLAGS: usize = GROUND + 1;
const INPUT: usize = FLAGS + 1;
const LAMP_DIFFUSE: usize = INPUT + 5;
const LAMP_AMBIENT: usize = LAMP_DIFFUSE + 1;
const SURFACE_DIFFUSE: usize = LAMP_AMBIENT + 1;
const SURFACE_SPECULAR: usize = SURFACE_DIFFUSE + 1;
const SURFACE_EMISSION: usize = SURFACE_SPECULAR + 1;
const SURFACE_POWER: usize = SURFACE_EMISSION + 1;
const ROWS: usize = SURFACE_POWER + 1;
// The fixed camera/material data is followed by the controls used by this effect.
type FrameData = [[f32; 4]];

// MMD's toon and fixed-function accessory lighting have different splits.
// A screen pass sees the light of the first drawing group, even when its
// material comes from an accessory registered after the models.
fn bind_light(u: &mut FrameData, model: bool) {
    let rgb = Vec3::from_slice(&u[4]);
    if model {
        u[LAMP_DIFFUSE] = [0., 0., 0., 1.];
        u[LAMP_AMBIENT] = u[4];
    } else {
        u[LAMP_DIFFUSE] = [1.; 4];
        u[LAMP_AMBIENT] = (rgb - Vec3::splat(0.3)).extend(1.).to_array();
    }
}

// Leave the raw material rows intact for the built-in shading paths. These
// rows carry the D3D material values exposed to effect semantics in MME 0.37.
fn bind_material(u: &mut FrameData, model: bool, implicit_x: bool) {
    let spec = Vec3::from_slice(&u[23]);
    let emission = Vec3::from_slice(&u[22]);
    u[SURFACE_DIFFUSE] = u[21];
    if model {
        u[SURFACE_SPECULAR] = spec.extend(0.).to_array();
        u[SURFACE_EMISSION] = emission.extend(0.).to_array();
        u[SURFACE_POWER][0] = u[23][3];
    } else if implicit_x {
        u[SURFACE_DIFFUSE] = [0.5, 0.5, 0.5, 0.];
        u[SURFACE_SPECULAR] = [0.05, 0.05, 0.05, 0.];
        u[SURFACE_EMISSION] = [0.; 4];
        u[SURFACE_POWER][0] = 0.1;
    } else {
        u[SURFACE_SPECULAR] = (spec * 0.1).extend(1.).to_array();
        u[SURFACE_EMISSION] = emission.extend(1.).to_array();
        u[SURFACE_POWER][0] = 0.;
    }
}

#[derive(Clone, PartialEq)]
struct Control {
    origin: Option<usize>,
    offscreen_owner: Option<usize>,
    file: String,
    item: String,
    scalar: bool,
    visible: bool,
    owner: bool,
    current: bool,
}
// REFERENCE 2.6. Earlier entries win in reverse drawing order.
// With no earlier match the last object wins, including later objects.
pub(super) fn control_target(scene: &crate::motion::Scene, file: &str, owner: Option<usize>) -> Option<usize> {
    let mut found = None;
    let mut visit = |i: usize| {
        if Some(i) == owner && found.is_some() {
            return true;
        }
        if scene.actors.get(i).is_some_and(|a| {
            a.model
                .path
                .file_name()
                .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(file))
        }) {
            found = Some(i);
        }
        false
    };
    for &i in &scene.draw_order {
        if visit(i) {
            return found;
        }
    }
    if scene.draw_order.len() < scene.actors.len() {
        for i in 0..scene.actors.len() {
            if !scene.draw_order.contains(&i) && visit(i) {
                break;
            }
        }
    }
    found
}

pub(super) fn owner_name(fx: &Path) -> Result<String> {
    Ok(fx.with_extension("x")
        .file_name()
        .context("エフェクト名がありません")?
        .to_string_lossy()
        .into_owned())
}

// A material FX next to a loaded X belongs to that accessory. Do not
// probe for an unreferenced X just because the FX has the same stem.
pub(super) fn placed_accessory(
    scene: &crate::motion::Scene,
    fx: &Path,
    explicit: Option<&Path>,
    filename: &str,
) -> Option<(usize, PathBuf)> {
    scene.actors.iter().enumerate().find_map(|(index, actor)| {
        let path = &actor.model.path;
        if project::extension(path) != "x"
            || !path.file_name()?.to_string_lossy().eq_ignore_ascii_case(filename)
        {
            return None;
        }
        let x = local(path).ok()?;
        let matches = match explicit {
            Some(file) => file == x,
            None => x.parent() == fx.parent() && x.file_stem() == fx.file_stem(),
        };
        matches.then_some((index, x))
    })
}

impl Control {
    fn register(self, o: &Options) -> Result<usize> {
        let mut list = o
            .controls
            .lock()
            .map_err(|_| anyhow::anyhow!("FX control data"))?;
        if let Some(i) = list.iter().position(|c| *c == self) {
            return Ok(ROWS + i * 4);
        }
        let index = list.len();
        list.push(self);
        Ok(ROWS + index * 4)
    }
    fn sample(
        &self,
        stack: &Live,
        options: &Options,
        scene: &crate::motion::Scene,
        poses: &[scene::Pose],
        time: f32,
        dest: &mut [[f32; 4]],
    ) {
        let options = self
            .origin
            .and_then(|i| stack.programs().find(|p| p.layer == i))
            .map(|p| &p.opt)
            .unwrap_or(options);
        let owner = self.offscreen_owner.or_else(|| options.owner_index(scene));
        let index = if self.owner {
            owner
        } else {
            control_target(scene, &self.file, owner)
        };
        let Some((actor, pose)) = index.and_then(|i| scene.actors.get(i).zip(poses.get(i))) else {
            // A screen effect can have a logical owner with no accessory mesh.
            let layer = if self.owner {
                Some(options)
            } else {
                stack
                    .programs()
                    .map(|p| &p.opt)
                    .find(|o| o.owner.eq_ignore_ascii_case(&self.file))
            };
            let is_x = self.owner || self.file.to_ascii_lowercase().ends_with(".x");
            let scale = layer.map_or(if is_x { 10. } else { 1. }, |o| 10. * o.scale);
            let item = self.item.to_ascii_lowercase();
            if self.visible {
                dest[3][3] = f32::from(layer.is_some());
            } else if self.scalar {
                dest[0][0] = match item.as_str() {
                    "" => scale.abs(),
                    "si" if layer.is_some() => scale,
                    "tr" => layer.map_or(0., |o| o.opacity),
                    _ => 0.,
                };
            } else if item != "rxyz" {
                dest[..4].copy_from_slice(&Mat4::from_scale(Vec3::splat(scale)).to_cols_array_2d());
            }
            return;
        };
        self.actor(actor, pose, time, dest);
    }
    fn actor(
        &self,
        actor: &crate::motion::Actor,
        pose: &scene::Pose,
        time: f32,
        dest: &mut [[f32; 4]],
    ) {
        dest.fill([0.; 4]);
        if self.visible {
            // Visibility and Tr are separate accessory controls. A visible
            // controller may have zero opacity and still drive the effect.
            let visible =
                if let Some((key, _, _)) = scene::between(&actor.accessory, time, |k| k.frame) {
                    !actor.motion.hidden_all && !key.hidden
                } else {
                    pose.opacity > 0.
                };
            dest[3][3] = f32::from(visible);
            return;
        }
        if self.scalar
            && let Some(i) = actor.model.morphs.iter().position(|m| m.name == self.item)
        {
            dest[0][0] = crate::scene::morph_weights(actor, time)
                .get(i)
                .copied()
                .unwrap_or(0.);
            return;
        }
        let joint = (!actor.model.vertices.is_empty())
            .then_some(actor)
            .and_then(|actor| {
                actor
                    .model
                    .bones
                    .iter()
                    .position(|b| b.name == self.item)
                    .and_then(|i| pose.joints.get(i).zip(pose.orientations.get(i)))
            });
        let (pos, rot, size) = joint
            .map(|(&pos, &rot)| (pos, rot, 1.))
            .or(pose.x_transform)
            .unwrap_or((Vec3::ZERO, Quat::IDENTITY, 1.));
        let item = self.item.to_ascii_lowercase();
        // X/Y/Z and Rx/Ry/Rz refer to the accessory panel, before parenting.
        // The unqualified position and world matrix refer to the attached mesh.
        let (local, angles, tr) = if pose.x_transform.is_some()
            && let Some((a, b, t)) = scene::between(&actor.accessory, time, |k| k.frame)
        {
            let (p, r, k) = scene::accessory_motion(a, b, t);
            (
                if a.parent.is_some() { p } else { pos },
                scene::accessory_angles(a.rotation, r, k),
                a.opacity + (b.opacity - a.opacity) * t,
            )
        } else {
            let (y, x, z) = rot.to_euler(EulerRot::YXZ);
            (pos, Vec3::new(x, y, z), pose.opacity)
        };
        let Vec3 { x, y, z } = angles;
        if self.scalar {
            dest[0][0] = match item.as_str() {
                "x" => local.x,
                "y" => local.y,
                "z" => local.z,
                "rx" => x,
                "ry" => y,
                "rz" => z,
                "" => size.abs(),
                "si" => size,
                "tr" => tr,
                _ => 0.,
            };
        } else {
            dest[..4].copy_from_slice(
                &Mat4::from_scale_rotation_translation(Vec3::splat(size), rot, pos)
                    .to_cols_array_2d(),
            );
            if item == "xyz" && joint.is_none() {
                dest[3] = local.extend(1.).to_array();
            } else if item == "rxyz" && joint.is_none() {
                dest[3] = [x, y, z, 0.]
            }
        }
    }
}
fn local(path: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(p)) = path.components().next() {
        use std::path::Prefix;
        ensure!(
            matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
            "ローカルのパスを指定してください"
        );
    }
    let p = path
        .canonicalize()
        .with_context(|| format!("参照先を確認してください {}", path.display()))?;
    #[cfg(windows)]
    ensure!(
        matches!(p.components().next(),Some(std::path::Component::Prefix(a)) if matches!(a.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_))),
        "ローカルファイルを指定してください"
    );
    Ok(p)
}
fn constants(cam: &scene::Camera, opt: &Options, n: u32, aspect: f32) -> Vec<[f32; 4]> {
    let r = -cam.rotation;
    let rot = Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z);
    let forward = rot * Vec3::Z;
    let eye = cam.target + forward * cam.distance;
    let view = Mat4::look_to_lh(eye, forward, rot * Vec3::Y);
    let projection = crate::render::fx_camera_projection(cam, aspect);
    let vp = projection * view;
    let mut data = vec![[0.; 4]; ROWS];
    data[FLAGS][3] = f32::from(opt.translucent);
    data[0] = [opt.w as f32, opt.h as f32, n as f32 / 30., 1. / 30.];
    data[1] = eye.extend(1.).to_array();
    data[2] = forward.extend(0.).to_array();
    data[3] = cam.light.normalize_or(Vec3::NEG_Y).extend(0.).to_array();
    data[4] = cam.color.extend(1.).to_array();
    for (buf, m) in data[5..]
        .chunks_exact_mut(4)
        .zip([view, projection, vp, vp.inverse()])
    {
        buf.copy_from_slice(&m.to_cols_array_2d());
    }
    data[27..31].copy_from_slice(&view.inverse().to_cols_array_2d());
    for (chunk, mat) in data[31..].chunks_exact_mut(4).zip([
        Mat4::IDENTITY,
        view,
        vp,
        vp.inverse(),
        view.inverse(),
        Mat4::IDENTITY,
    ]) {
        chunk.copy_from_slice(&mat.to_cols_array_2d());
    }
    let (lv, lp) = crate::render::fx_light_matrices(cam);
    let lvp = lp * lv;
    for (index, matrix) in [
        (62, lvp),
        (LIGHT_VIEW, lv),
        (LIGHT_PROJECTION, lp),
        (LIGHT_VIEW_INVERSE, lv.inverse()),
        (LIGHT_PROJECTION_INVERSE, lp.inverse()),
        (LIGHT_VP_INVERSE, lvp.inverse()),
        (CAMERA_PROJECTION_INVERSE, projection.inverse()),
    ] {
        data[index..index + 4].copy_from_slice(&matrix.to_cols_array_2d());
    }
    data[61][3] = cam.shadow_mode as f32;
    // Model outlines are in world units, fixed-width outlines in output pixels.
    data[STROKE] = [
        crate::render::mmd_edge_unit(cam),
        2. / (opt.h as f32 * projection.y_axis.y.abs().max(0.000001)),
        0.,
        crate::render::mmd_stroke_per_distance(cam),
    ];
    data
}
// Row vectors in the effect source correspond to the columns of glam
// matrices. Always derive a mesh transform from the unmodified camera,
// never from the post-effect owner's already transformed coordinates.
fn set_world(data: &mut FrameData, transform: Option<(Vec3, Quat, f32)>) {
    let world = transform.map_or(Mat4::IDENTITY, |(pos, rotation, scale)| {
        Mat4::from_scale_rotation_translation(Vec3::splat(scale), rotation, pos)
    });
    let read = |i: usize| Mat4::from_cols_array_2d(data[i..i + 4].try_into().unwrap());
    let wv = read(35) * world;
    let wvp = read(39) * world;
    let inv = if world.determinant().abs() > 1e-20 {
        world.inverse()
    } else {
        Mat4::IDENTITY
    };
    for (base, matrix) in [
        (5, wv),
        (13, wvp),
        (17, inv * read(43)),
        (27, inv * read(47)),
        (31, world),
        (51, inv),
    ] {
        data[base..base + 4].copy_from_slice(&matrix.to_cols_array_2d());
    }
}
pub(crate) fn validate_size(device: &wgpu::Device, w: u32, h: u32) -> Result<()> {
    let limit = device.limits().max_texture_dimension_2d;
    ensure!(w != 0 && h != 0 && w.max(h) <= limit,
        "描画サイズは {w}×{h} です。この GPU の 2D 画像は一辺 {limit} までです");
    Ok(())
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let [input, effect, output, first, last, opts @ ..] = args else {
        bail!("{USAGE}")
    };
    let (first, last) = (first.parse::<u32>()?, last.parse::<u32>()?);
    let output = Path::new(output);
    ensure!(!output.exists(), "新しい出力フォルダーを指定してください");
    render(
        project::open(Path::new(input))?,
        effect,
        first,
        last,
        opts,
        &[],
        true,
        |n, img, w, h| {
            if n == first {
                std::fs::create_dir(output)?;
            }
            crate::save_png(&output.join(format!("{n:04}.png")), img, w, h)
        },
    )
    .map(|(_, _, warnings)| {
        for d in warnings {
            eprintln!("MME #{} {} / {} ({}): {}", d.layer, d.file, d.name, d.stage, d.reason);
        }
    })
}

#[derive(serde::Serialize)]
pub(crate) struct TargetNote {
    pub layer: usize,
    pub name: String,
    pub description: String,
}

pub(crate) fn render(
    (scene, mut cfg): (crate::motion::Scene, project::Settings),
    effect: &str,
    first: u32,
    last: u32,
    opts: &[String],
    after: &[crate::export::FxLayer],
    output_each_frame: bool,
    mut frame_ready: impl FnMut(u32, Vec<u8>, u32, u32) -> Result<()>,
) -> Result<(Vec<TargetNote>, Vec<(usize, String)>, Vec<Diagnostic>)> {
    let (w, h) = (scene.width, scene.height);
    ensure!(
        w > 0 && h > 0 && first <= last && last <= scene.end,
        "出力範囲を確認してください"
    );
    cfg.cache.validate(&scene)?;
    let mut renderer = Renderer::new()?;
    renderer.style = cfg.job.style.clone();
    // The legacy byte upload composites a transparent readback over the
    // requested clear. A floating-point scene can draw on that clear directly.
    renderer.style.transparent = true;
    renderer.shared_toon = cfg.job.toon_source();
    renderer.surfaces = cfg.job.surfaces.clone();
    renderer.draw_order.clone_from(&scene.draw_order);
    renderer.upload(&scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>())?;
    let (device, queue) = renderer.fx_context();
    let live = Live::compile(
        &scene,
        effect,
        opts,
        after,
        w,
        h,
        device.clone(),
        queue.clone(),
        &cfg.job.toon_source(),
        None,
        false,
        &cfg.job.fx_cancel,
    )?;
    let first_program = &live.0;
    println!(
        "{:?} / {} / {w}x{h} / {first}..{last} / {} passes",
        renderer.backend,
        renderer.adapter_name,
        live.programs()
            .map(|p| p.effect.declared_passes)
            .sum::<usize>()
    );
    let mut plate = (cfg.job.use_plate && live.needs_plate()).then(crate::export::Plate::default);
    for n in first..=last {
        cfg.job.fx_cancel.check()?;
        let poses = cfg
            .cache
            .pose(&scene, n as f32, 0, &cfg.job.physics, true, true);
        let mut cam = scene::view_with_pose(&scene, n as f32, &poses);
        cam.aspect = w as f32 / h as f32;
        renderer.scene_clear = Some(live.opaque_clear(&renderer, &scene, &poses, &cam, n as f32)?);
        renderer.style.transparent = !renderer.scene_clear.as_ref().unwrap().floating;
        let needs_color = !first_program.redraws_scene();
        let mut pixels =
            if needs_color || renderer.has_screen() || live.programs().any(|p| p.effect.overlay) {
                renderer.draw(&poses, &cam, w, h)?
            } else {
                vec![0; (w * h * 4) as usize]
            };
        let float_scene = renderer.fx_float_scene().cloned();
        if needs_color && float_scene.is_none() {
            first_program.render.upload(
                &mut pixels,
                &first_program.effect,
                live.scene_clear(&scene, &poses, &cam, n as f32),
            );
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        let background = if let Some(plate) = &mut plate {
            let bgr = plate.background(&cfg.job, n as f32, w, h, [w as f32, h as f32])?;
            Some(live.background(false, Some(bgr))?)
        } else {
            None
        };
        let frame = renderer.scene_clear.take().context("MME scene input")?;
        live.encode(
            &mut renderer,
            &frame.overlays,
            &mut encoder,
            float_scene.as_ref(),
            background,
            false,
            &scene,
            &poses,
            &cam,
            &cam,
            (w, h),
            n as f32,
        )?;
        if output_each_frame || n == last {
            let img = live.last().render.read_pixels(encoder, pixels)?;
            frame_ready(n, img, w, h)?;
        } else {
            // History lives in the session's render targets. Submitting the
            // passes is enough, and the UI still gets progress and can stop.
            queue.submit([encoder.finish()]);
            frame_ready(n, Vec::new(), w, h)?;
        }
    }
    let targets = live
        .programs()
        .flat_map(|p| {
            p.render
                .offscreen
                .iter()
                .map(move |(name, target)| TargetNote {
                    layer: p.layer,
                    name: name.clone(),
                    description: target.description.clone(),
                })
                .chain((p.effect.material && !p.effect.overlay).then(|| TargetNote {
                    layer: p.layer,
                    name: assignment::MAIN.into(),
                    description: String::new(),
                }))
        })
        .collect();
    Ok((targets, live.missing_controllers(&scene).into_iter().collect(), live.warnings()))
}

struct Accessory {
    geometry: crate::motion::Scene,
    // Retain the spelling used in the scene. Windows canonicalization
    // adds a verbatim prefix that authored project paths may not have.
    owner: Option<PathBuf>,
    fallback: [scene::Pose; 1],
}
type Attachment = Option<Accessory>;
struct Program {
    layer: usize,
    plan: Plan,
    effect: effect::Effect,
    opt: Options,
    external: Attachment,
    controls: Vec<Control>,
    render: playback::Session,
    manifest: std::sync::Arc<output::Manifest>,
}

impl Program {
    fn redraws_scene(&self) -> bool {
        self.plan.clear_backdrop.is_some()
            || (!self.effect.overlay && (self.effect.material || self.opt.companion.is_some()))
    }
}

/// A technique can draw a backdrop before the main scene, or leave the
/// primary target alone and generate inputs for later programs.
#[derive(Default, Copy, Clone)]
struct Plan {
    clear_backdrop: Option<[f32; 4]>,
    over_backdrop: bool,
    finish_backdrop: bool,
    float_output: bool,
}

struct Definition {
    layer: usize,
    effect: effect::Effect,
    text: Option<String>,
    opt: Options,
    external: Attachment,
    compiler: compiler::Slang,
    plan: Plan,
}

fn define(
    scene: &crate::motion::Scene,
    layer: usize,
    effect: &str,
    opts: &[String],
    w: u32,
    h: u32,
    expected: Option<std::sync::Arc<output::Manifest>>,
    shared: &playback::Shared,
    rejected: &[InvalidTechnique],
    cancel: &Cancellation,
) -> Result<Definition> {
    cancel.check()?;
    let mut fx = local(Path::new(effect))?;
    let mut accessory = (project::extension(&fx) == "x").then(|| fx.clone());
    if accessory.is_some() {
        fx = local(&fx.with_extension("fx"))?
    }
    ensure!(
        project::extension(&fx) == "fx",
        "FX ファイルを指定してください"
    );
    let mut opt = Options {
        translucent: false,
        binding_layer: None,
        layer,
        rejected: rejected.into(),
        skipped: Default::default(),
        values: shared.values.clone(),
        offscreen: false,
        controls: Default::default(),
        inputs: Default::default(),
        owner: owner_name(&fx)?,
        model_owners: Vec::new(),
        main_groups: None,
        offscreen_owner: None,
        file: fx.clone(),
        companion: None,
        assignments: Vec::new(),
        controllers: Default::default(),
        screen_material: None,
        root: fx
            .parent()
            .context("FX のフォルダーを確認してください")?
            .to_owned(),
        scale: 1.,
        opacity: 1.,
        params: HashMap::new(),
        w: 0,
        h: 0,
    };
    for pair in opts.chunks(2) {
        let [key, v] = pair else { bail!("{USAGE}") };
        match key.as_str() {
            "--root" => opt.root = local(Path::new(v))?,
            "--material" => opt.companion = Some(local(Path::new(v))?),
            "--assign" => opt.assignments.push(assignment::parse_mapping(v)?),
            "--controller" => assignment::map_controller(Arc::make_mut(&mut opt.controllers), v)?,
            "--accessory" => {
                let x = local(Path::new(v))?;
                ensure!(project::extension(&x) == "x" && x.is_file(), "X ファイルを指定してください");
                opt.owner = x.file_name().context("アクセサリ名がありません")?.to_string_lossy().into_owned();
                accessory = Some(x);
            }
            "--scale" => opt.scale = v.parse()?,
            "--opacity" => opt.opacity = v.parse()?,
            "--set" => {
                let (name, x) = v.split_once('=').context("--set NAME=VALUE")?;
                let value = x.parse::<f32>()?;
                ensure!(value.is_finite(), "パラメーターの値を確認してください");
                if name.eq_ignore_ascii_case("transp") {
                    ensure!(
                        value == 0. || value == 1.,
                        "transp は 0 または 1 で指定してください"
                    );
                    opt.translucent = value != 0.;
                } else {
                    opt.params.insert(name.to_owned(), value);
                }
            }
            _ => bail!("未対応のオプション {key}"),
        }
    }
    ensure!(
        fx.starts_with(&opt.root)
            && accessory.as_ref().is_none_or(|x| x.starts_with(&opt.root))
            && opt
                .companion
                .as_ref()
                .is_none_or(|f| f.starts_with(&opt.root) && project::extension(f) == "fx")
            && opt.root.is_dir()
            && opt.root.parent().is_some()
            && (10. * opt.scale).is_finite()
            && opt.opacity.is_finite(),
        "参照範囲、倍率、不透明度を確認してください"
    );
    opt.w = w;
    opt.h = h;
    // Pair by resolved directory AND stem, not just the basename. Never
    // open an unselected PMD/PMX from the directory of a trusted FX.
    let placed = placed_accessory(scene, &fx, accessory.as_deref(), &opt.owner);
    if accessory.is_none() && placed.is_none() {
        for (index, actor) in scene.actors.iter().enumerate() {
            let path = &actor.model.path;
            if matches!(project::extension(path).as_str(), "pmd" | "pmx")
                && path.file_stem().is_some_and(|s| fx.file_stem().is_some_and(|t| s.eq_ignore_ascii_case(t)))
                && let Ok(model) = local(path)
                && model.parent() == fx.parent()
                && model.file_stem().is_some_and(|s| fx.file_stem().is_some_and(|t| s.eq_ignore_ascii_case(t)))
            {
                opt.model_owners.push(index);
            }
        }
        if let Some(&i) = opt.model_owners.last() {
            opt.owner = scene.actors[i].model.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        }
    }
    let mut compiler = compiler::Slang::new(expected)?;
    compiler.modules = shared.modules.clone();
    compiler.cancel = cancel.clone();
    // An explicit material binding owns its render targets even when the
    // model and FX live in different directories or have different names.
    // Resolve once, before child effects capture their (OffscreenOwner).
    if opt.assignments.iter().any(|a| a.target == assignment::MAIN) {
        let groups = geometry::resolve(
            &fx, "", scene, None, &opt.root, &compiler, assignment::MAIN, &opt.assignments,
        )?;
        opt.model_owners.clear();
        for (_, slots) in groups.iter().filter(|(file, _)| file.is_some()) {
            opt.model_owners.extend(geometry::owners(scene, slots));
        }
        if let Some(&i) = opt.model_owners.last() {
            opt.owner = scene.actors[i].model.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        }
        opt.main_groups = Some(Arc::new(groups));
    }
    let text = compiler.preprocess(&fx, &opt.root)?;
    let mut effect = effect::Effect::parse(&text, &opt)?;
    // A screen shader may still read the owning X material. Use the
    // exact bytes covered by its trust record. A bare FX without an
    // accessory uses a white, fully opaque virtual owner.
    if !effect.material && let Some(x) = accessory.as_ref()
        && effect.semantics.iter().any(|s| matches!(s.as_str(),
            "DIFFUSE" | "SPECULAR" | "SPECULARPOWER" | "EMISSIVE" | "AMBIENT" | "EDGECOLOR"))
    {
        let bytes = fs::read(x)?;
        compiler.identify(x, &bytes)?;
        opt.screen_material = Some(Arc::new(crate::model::x_surface(
            &bytes, x.parent().context("X ファイルのフォルダーを確認してください")?,
        ).with_context(|| format!("エフェクトの材質 {}", x.display()))?));
    }
    let owner = if effect.material { placed } else { None };
    let accessory = accessory.or_else(|| owner.as_ref().map(|(_, x)| x.clone()));
    let external = if let Some(x) = accessory.filter(|_| effect.material) {
        ensure!(
            x.starts_with(&opt.root),
            "アクセサリの参照範囲を確認してください"
        );
        ensure!(
            x.is_file(),
            "アクセサリファイルのサイズを確認してください"
        );
        compiler.identify(&x, &fs::read(&x)?)?;
        effect.overlay = true;
        effect.background = [1.; 4];
        Some(Accessory {
            geometry: project::open(&x)?.0,
            owner: owner.map(|(i, _)| scene.actors[i].model.path.clone()),
            fallback: [scene::Pose {
                x_transform: Some((Vec3::ZERO, Quat::IDENTITY, 10. * opt.scale)),
                opacity: opt.opacity,
                ..Default::default()
            }],
        })
    } else {
        None
    };
    let text = effect.deferred_values.then_some(text);
    Ok(Definition {
        layer,
        effect,
        text,
        opt,
        external,
        compiler,
        plan: Plan::default(),
    })
}
fn prepare(
    scene: &crate::motion::Scene,
    def: Definition,
    device: wgpu::Device,
    queue: wgpu::Queue,
    ramps: &crate::render::ToonSource,
    shared: &playback::Shared,
) -> Result<Program> {
    let Definition {
        mut effect,
        opt,
        compiler,
        external,
        layer,
        plan,
        ..
    } = def;
    effect.page_buffers(device.limits().max_texture_dimension_2d);
    let fx = &opt.file;
    let geometry = external.as_ref().map(|v| &v.geometry).unwrap_or(scene);
    // Generated WGSL can contain deeply nested expressions. Give the
    // validation/compiler stack room on both the CLI and the editor worker.
    let render = std::thread::scope(|scope| -> Result<_> {
        let task = std::thread::Builder::new()
            .stack_size(32 * 1024 * 1024)
            .spawn_scoped(scope, || {
                playback::Session::new(
                    device, queue, &effect, &compiler, &opt, geometry, scene, fx, ramps, shared,
                    plan,
                )
            })?;
        task.join()
            .map_err(|_| anyhow::anyhow!("FX のコンパイルに失敗しました"))?
    })?;
    let controls = opt
        .controls
        .lock()
        .map_err(|_| anyhow::anyhow!("FX control data"))?
        .clone();
    Ok(Program {
        layer,
        plan,
        effect,
        opt,
        external,
        controls,
        render,
        manifest: compiler.manifest()?,
    })
}

/// A live effect is a compiled GPU program, never restored from disk.
/// The current editor camera and the evaluated poses are supplied on every draw.
pub(crate) struct Live(Arc<Program>, Vec<Arc<Program>>, viewer::Viewer);

// Screen captures run during the stage pass, before ScriptExternal returns
// to the post-processing chain. Reuse the compiled accessory and its controls,
// but project it through the capture camera, including the monitor's aspect.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    None,
    Direct,
    Prepared,
}
pub(crate) struct MonitorDraw {
    program: Arc<Program>,
    pub owner: Option<usize>,
    capture: Capture,
    data: Vec<[f32; 4]>,
}
struct MonitorView<'a> {
    camera: scene::Camera,
    aspect: f32,
    data: Vec<[f32; 4]>,
    overlays: &'a [MonitorDraw],
}
impl MonitorDraw {
    pub fn supported(&self) -> bool {
        self.capture != Capture::None
    }
    pub fn floating(&self) -> bool {
        self.program.plan.float_output
    }
    pub fn draw(
        &self, gpu: &Renderer, encoder: &mut PassEncoder<'_>,
        target: &wgpu::Texture, depth: &wgpu::TextureView, poses: &[scene::Pose],
        camera: &scene::Camera, aspect: f32, previous: &wgpu::TextureView,
    ) -> Result<()> {
        let p = &self.program;
        let Some(x) = p.external.as_ref() else { return Ok(()) };
        let pose = self.owner.and_then(|i| poses.get(i)).map(std::slice::from_ref)
            .unwrap_or(x.fallback.as_slice());
        let mut data = constants(camera, &p.opt, 0, aspect);
        data[0][2..].copy_from_slice(&self.data[0][2..]);
        data.resize(self.data.len(), [0.; 4]);
        data[INPUT..].copy_from_slice(&self.data[INPUT..]);
        p.render.capture(gpu, encoder, target, depth, previous, &x.geometry, pose, &data)
    }
}

impl Live {
    pub(crate) fn warnings(&self) -> Vec<Diagnostic> {
        let mut warnings = Vec::new();
        for p in self.programs() {
            warnings.extend(p.opt.skipped.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned());
            for input in &p.render.unbound {
                warnings.push(Diagnostic {
                    layer: p.layer + 1,
                    file: p.opt.file.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    name: input.clone(),
                    stage: "shared",
                    reason: "共有テクスチャの参照先がありません / Shared texture not bound".into(),
                });
            }
        }
        warnings
    }
    fn layers(&self) -> impl Iterator<Item = &Arc<Program>> {
        std::iter::once(&self.0).chain(&self.1)
    }
    fn programs(&self) -> impl Iterator<Item = &Program> {
        self.layers().map(AsRef::as_ref)
    }
    fn missing_controllers(&self, scene: &crate::motion::Scene) -> std::collections::BTreeSet<(usize, String)> {
        let mut missing = std::collections::BTreeSet::new();
        for p in self.programs() {
            for c in &p.controls {
                if !c.owner && !c.file.is_empty()
                    && control_target(scene, &c.file, None).is_none()
                    && !self.programs().any(|other| other.opt.owner.eq_ignore_ascii_case(&c.file))
                {
                    missing.insert((c.origin.unwrap_or(p.layer), c.file.clone()));
                }
            }
        }
        missing
    }
    fn last(&self) -> &Program {
        self.1.last().unwrap_or(&self.0)
    }
    pub fn new(
        scene: &crate::motion::Scene,
        stack: &crate::export::SceneFx,
        device: wgpu::Device,
        queue: wgpu::Queue,
        ramps: &crate::render::ToonSource,
        cancel: &Cancellation,
    ) -> Result<Self> {
        ensure!(scene.width > 0 && scene.height > 0, "Invalid scene size");
        let (w, h) = (scene.width, scene.height);
        Self::compile(
            scene,
            &stack.first.file,
            &stack.first.arguments()?,
            &stack.after,
            w,
            h,
            device,
            queue,
            ramps,
            None,
            false,
            cancel,
        )
    }
    // Link the whole stack before allocating any per-pass pipelines. A post
    // effect may produce data consumed by an earlier pre-process layer.
    fn compile(
        scene: &crate::motion::Scene,
        file: &str,
        opts: &[String],
        after: &[crate::export::FxLayer],
        w: u32,
        h: u32,
        device: wgpu::Device,
        queue: wgpu::Queue,
        ramps: &crate::render::ToonSource,
        expected: Option<std::sync::Arc<output::Manifest>>,
        float_output: bool,
        cancel: &Cancellation,
    ) -> Result<Self> {
        let mut excluded = Vec::new();
        let modules = compiler::Modules::default();
        loop {
            cancel.check()?;
            let attempt = Self::compile_candidates(
                scene,
                file,
                opts,
                after,
                w,
                h,
                device.clone(),
                queue.clone(),
                ramps,
                expected.clone(),
                float_output,
                cancel,
                &excluded,
                &modules,
            );
            cancel.check()?;
            let Err(error) = attempt else {
                return attempt;
            };
            let Some(reason) = error.downcast_ref::<InvalidTechnique>() else {
                return Err(error);
            };
            if excluded
                    .iter()
                    .any(|r: &InvalidTechnique| r.candidate == reason.candidate)
            {
                return Err(error);
            }
            excluded.push(reason.clone());
        }
    }
    fn compile_candidates(
        scene: &crate::motion::Scene,
        file: &str,
        opts: &[String],
        after: &[crate::export::FxLayer],
        w: u32,
        h: u32,
        device: wgpu::Device,
        queue: wgpu::Queue,
        ramps: &crate::render::ToonSource,
        expected: Option<std::sync::Arc<output::Manifest>>,
        float_output: bool,
        cancel: &Cancellation,
        excluded: &[InvalidTechnique],
        modules: &compiler::Modules,
    ) -> Result<Self> {
        validate_size(&device, w, h)?;
        let mut shared = playback::Shared::default();
        shared.modules = modules.clone();
        let mut defs = vec![define(
            scene,
            0,
            file,
            opts,
            w,
            h,
            expected.clone(),
            &shared,
            excluded,
            cancel,
        )?];
        for (i, layer) in after.iter().enumerate() {
            defs.push(
                define(
                    scene,
                    i + 1,
                    &layer.file,
                    &layer.arguments()?,
                    w,
                    h,
                    expected.clone(),
                    &shared,
                    excluded,
                    cancel,
                )
                .with_context(|| format!("FX {} · {}", i + 2, layer.file))?,
            );
        }
        // Initializers follow file order, but an uninitialized import can
        // appear before its definition. Rebind only the imports in question.
        for d in &mut defs {
            if let Some(text) = d.text.take() {
                d.opt.controls = Default::default();
                d.opt.skipped = Default::default();
                d.opt.inputs = Default::default();
                let mut rebound = effect::Effect::parse(&text, &d.opt)?;
                rebound.overlay = d.effect.overlay;
                d.effect = rebound;
            }
        }
        defs.sort_by_key(|d| match d.effect.order.as_str() {
            "preprocess" => 0,
            "postprocess" => 2,
            _ => 1,
        });
        shared.link(&device, &mut defs)?;
        let pre = defs
            .iter()
            .take_while(|d| d.effect.order == "preprocess")
            .count();
        if let Some(i) = defs[..pre].iter().position(|d| d.effect.writes_color("")) {
            let background = defs[pre..]
                .iter()
                .find(|d| d.effect.order == "postprocess")
                .map(|d| d.effect.background)
                .unwrap_or([1.; 4]);
            defs[i].plan.clear_backdrop = Some(background);
            if let Some(next) = defs
                .get_mut(pre)
                .filter(|d| (d.effect.material && !d.effect.overlay) || d.opt.companion.is_some())
            {
                next.plan.over_backdrop = true;
            } else {
                defs[pre - 1].plan.finish_backdrop = true;
            }
        }
        // An inner program draws into the screen supplied by the next
        // ScriptExternal. The outermost screen follows the output format.
        // Preserve negative components and highlights until the declared
        // target actually requests normalization.
        let mut wide = float_output;
        for d in defs.iter_mut().rev() {
            d.plan.float_output = wide;
            if d.effect.order == "postprocess"
                && let Some(target) = d.effect.textures.get(&d.effect.scene)
            {
                wide = target.color.floating();
            }
        }
        let mut programs = defs.into_iter().map(|d| {
            let layer = d.layer;
            prepare(scene, d, device.clone(), queue.clone(), ramps, &shared)
                .with_context(|| format!("FX {}", layer + 1))
        }).collect::<Result<Vec<_>>>()?;
        playback::resolve_child_inputs(&mut programs);
        let mut programs = programs.into_iter();
        let mut first = programs.next().unwrap();
        let mut rest = Vec::new();
        for p in programs {
            if p.redraws_scene() {
                ensure!(
                    std::iter::once(&first)
                        .chain(rest.iter())
                        .all(|prev| prev.effect.order == "preprocess"
                            || !prev
                                .render
                                .shared_writes
                                .is_disjoint(&p.render.shared_reads)),
                    "FX {0} はモデルを再描画します。先頭か、参照する共有画像の出力元の直後に置いてください。 / Place material effect {0} first or immediately after its shared image producers.",
                    p.layer + 1
                );
            }
            std::sync::Arc::make_mut(&mut first.manifest).include(&p.manifest)?;
            rest.push(p);
        }
        Ok(Self(Arc::new(first), rest.into_iter().map(Arc::new).collect(), Default::default()))
    }
    pub fn device(&self) -> &wgpu::Device {
        self.0.render.device()
    }
    #[cfg(m3we_ui_check)]
    pub fn verify_live(&self, n: u32) -> Result<()> {
        self.last().render.verify_live(n)
    }
    fn frame_data(
        &self,
        p: &Program,
        scene: &crate::motion::Scene,
        poses: &[scene::Pose],
        cam: &scene::Camera,
        time: f32,
    ) -> Vec<[f32; 4]> {
        let Program {
            opt,
            effect,
            controls,
            ..
        } = p;
        let n = time.max(0.).round() as u32;
        let mut data = constants(cam, opt, n, cam.aspect);
        data[0][2] = time / 30.;
        self.viewer_frame(&mut data);
        if !effect.material {
            let owner = opt.owner_index(scene);
            let pose = owner.and_then(|i| poses.get(i));
            let transform = pose.and_then(|pose| pose.x_transform)
                .unwrap_or((Vec3::ZERO, Quat::IDENTITY, 10. * opt.scale));
            set_world(&mut data, Some(transform));
            let surface = pose.and_then(|p| p.materials.first())
                .or_else(|| owner.and_then(|i| scene.actors.get(i)?.model.materials.first()))
                .or(opt.screen_material.as_deref());
            data[21] = [1.; 4];
            if let Some(m) = surface {
                data[21] = m.diffuse.to_array();
                data[22] = m.ambient.extend(1.).to_array();
                data[23] = m.specular.extend(m.power).to_array();
                data[24] = m.edge_color.to_array();
            }
            data[21][3] *= pose.map_or(opt.opacity, |p| p.opacity);
            let first = scene.draw_order.iter().find_map(|&i| scene.actors.get(i))
                .or_else(|| scene.actors.first());
            bind_light(&mut data, first.is_some_and(|actor| actor.accessory.is_empty()));
            bind_material(
                &mut data,
                owner.is_some_and(|i| scene.actors[i].accessory.is_empty()),
                surface.is_some_and(|m| m.implicit_x),
            );
            for slot in [25, 56, 58] {
                data[slot] = [1.; 4];
            }
        }
        data.resize(ROWS + controls.len() * 4, [0.; 4]);
        for (control, dst) in controls.iter().zip(data[ROWS..].chunks_exact_mut(4)) {
            control.sample(self, opt, scene, poses, time, dst);
        }
        data
    }
    /// Only the first external draw sees the model backdrop. Later passes
    /// always receive the image of the preceding layer, not its clear color.
    pub(crate) fn scene_clear(
        &self,
        scene: &crate::motion::Scene,
        poses: &[scene::Pose],
        cam: &scene::Camera,
        time: f32,
    ) -> Option<[f32; 4]> {
        let p = self.programs().find(|p| p.effect.order != "preprocess" && !p.effect.overlay)?;
        let fx = &p.effect;
        (fx.explicit_clear && !fx.material && p.opt.companion.is_none()).then(|| {
            fx.external_color
                .map_or(fx.background, |c| {
                    c.value(&self.frame_data(p, scene, poses, cam, time))
                })
                .map(|v| if fx.textures.get(&fx.scene).is_some_and(|t| t.color.floating()) {
                    v
                } else {
                    v.clamp(0., 1.)
                })
        })
    }
    pub(crate) fn opaque_clear(
        &self,
        gpu: &Renderer,
        scene: &crate::motion::Scene,
        poses: &[scene::Pose],
        cam: &scene::Camera,
        time: f32,
    ) -> Result<crate::render::SceneInput> {
        let [r, g, b, _] = self
            .scene_clear(scene, poses, cam, time)
            .unwrap_or([1.; 4])
            .map(f64::from);
        // Only an external scene input can use the renderer's float buffer.
        // A material program draws the scene with its own attachments.
        let source = self
            .programs()
            .find(|p| p.effect.order != "preprocess")
            .unwrap_or(&self.0);
        let fmt = source.render.texture(&source.effect.scene).format();
        use wgpu::TextureFormat as F;
        let mut overlays = Vec::new();
        for p in self.layers() {
            let Some(x) = p.external.as_ref() else { continue };
            let owner = scene.actors.iter().zip(poses).position(|(actor, pose)| {
                pose.x_transform.is_some() && x.owner.as_ref() == Some(&actor.model.path)
            });
            let data = self.frame_data(p, scene, poses, cam, time);
            let pose = owner.map_or(&x.fallback[0], |i| &poses[i]);
            let mut capture = p.render.capture_plan(geometry::self_shadow(pose, &data));
            if capture == Capture::Prepared && (gpu.fx_capture_layers().is_none()
                || self.programs().any(|other| !std::ptr::eq(other, p.as_ref())
                    && (!other.render.shared_writes.is_disjoint(&p.render.shared_reads)
                        || !other.render.shared_reads.is_disjoint(&p.render.shared_writes)
                        || !other.render.shared_writes.is_disjoint(&p.render.shared_writes))))
            {
                capture = Capture::None;
            }
            overlays.push(MonitorDraw { program: p.clone(), owner, capture, data });
        }
        // Resolve the scene-dependent inputs before the renderer visits the
        // inner screen. Keep this decision local to this frame, including
        // when a preview is cancelled or the same FX is used by an export.
        if overlays.iter().any(|d| d.capture == Capture::Prepared) {
            let (device, queue) = gpu.fx_context();
            let mut encoder = device.create_command_encoder(&Default::default());
            for p in self.programs() {
                p.render.begin_frame(&mut encoder);
            }
            let mut passes = PassEncoder::new(&mut encoder, &device, &queue);
            for draw in overlays.iter().filter(|d| d.capture == Capture::Prepared) {
                let p = &draw.program;
                let x = p.external.as_ref().context("MME overlay")?;
                let pose = draw.owner.map_or(&x.fallback[0], |i| &poses[i]);
                p.render.encode(&mut passes, gpu, &x.geometry, std::slice::from_ref(pose),
                    scene, poses, &draw.data, &p.effect, None, None, None, None,
                    false, p.plan, geometry::Phase::Inputs)?;
            }
            queue.submit([encoder.finish()]);
        }
        Ok(crate::render::SceneInput {
            clear: wgpu::Color { r, g, b, a: 1. },
            overlays,
            display_msaa: fmt == F::Bgra8Unorm,
            floating: !self.0.redraws_scene() && self.0.render.accepts_float() &&
                self.0.effect.textures.get(&self.0.effect.scene)
                    .map_or(self.0.plan.float_output, |t| t.color.floating()),
        })
    }
    pub fn source(&self, float: bool) -> Result<Option<&wgpu::TextureView>> {
        (!self.0.redraws_scene()).then(|| self.0.render.viewport(&self.0.effect.scene, float)).transpose()
    }
    pub fn uses_mesh(&self) -> bool {
        self.programs().any(|p| p.render.uses_mesh())
    }
    pub(crate) fn needs_plate(&self) -> bool {
        self.programs().any(Program::redraws_scene)
    }
    pub(crate) fn background(
        &self,
        float: bool,
        bgr: Option<&[u8]>,
    ) -> Result<&wgpu::TextureView> {
        self.0.render.background(float, bgr)
    }
    pub fn encode(
        &self,
        gpu: &mut Renderer,
        overlays: &[MonitorDraw],
        encoder: &mut wgpu::CommandEncoder,
        float_scene: Option<&wgpu::TextureView>,
        background: Option<&wgpu::TextureView>,
        transparent: bool,
        scene: &crate::motion::Scene,
        poses: &[scene::Pose],
        cam: &scene::Camera,
        wide: &scene::Camera,
        size: (u32, u32),
        time: f32,
    ) -> Result<wgpu::TextureView> {
        let (w, h) = (self.0.opt.w, self.0.opt.h);
        let depth = if self.programs().any(|p| p.effect.overlay) {
            Some(gpu.fx_framed_depth(poses, w, h, cam, wide, size)?)
        } else {
            None
        };
        if !overlays.iter().any(|d| d.capture == Capture::Prepared) {
            for p in self.programs() {
                p.render.begin_frame(encoder);
            }
        }
        // When ScriptExternal redirects the scene, the outer screen still
        // starts with the host clear. A blend must not read the prior frame
        // or the clear colour of that separate, named render target.
        let outer = self.last();
        if outer.effect.order == "postprocess"
            && !outer.effect.scene.is_empty()
            && outer.effect.passes.iter().any(|p| p.target.is_empty() && p.blend.is_some())
        {
            let clear = if transparent { wgpu::Color::TRANSPARENT } else { wgpu::Color::WHITE };
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("MME back buffer"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: outer.render.target(""),
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        let encoder = &mut self.0.render.batches(encoder);
        let mut frames = Vec::with_capacity(1 + self.1.len());
        for p in self.programs() {
            let external = &p.external;
            let (geo, draw_poses) = external
                .as_ref()
                .map(|x| {
                    let animated = scene.actors.iter().zip(poses).find(|(actor, pose)| {
                        pose.x_transform.is_some() && x.owner.as_ref() == Some(&actor.model.path)
                    });
                    (
                        &x.geometry,
                        animated
                            .map(|(_, pose)| std::slice::from_ref(pose))
                            .unwrap_or(x.fallback.as_slice()),
                    )
                })
                .unwrap_or((scene, poses));
            let data = self.frame_data(p, scene, poses, cam, time);
            frames.push((p, geo, draw_poses, data));
        }
        // ScriptExternal is a call into the inner scene. Enter the outer
        // post scripts first, then execute pre, scene and the post tails.
        let preambles = frames
            .iter()
            .rev()
            .filter(|(p, ..)| p.effect.order == "postprocess")
            .map(|frame| (frame, true));
        let mut previous: Option<&playback::Session> = None;
        for ((p, geo, draw_poses, data), prefix) in
            preambles.chain(frames.iter().map(|frame| (frame, false)))
        {
            let Program {
                opt,
                render,
                effect,
                plan,
                ..
            } = *p;
            let mut source = if previous.is_none() && !prefix { float_scene } else { None };
            if !prefix
                && plan.clear_backdrop.is_none()
                && let Some(prev) = previous
                && (plan.over_backdrop
                    || effect.overlay
                    || (!effect.material && opt.companion.is_none()))
            {
                let dst = &render.input(&effect.scene).tex;
                let color = prev.texture("");
                if color.format() == wgpu::TextureFormat::Rgba16Float && render.accepts_float() {
                    source = Some(prev.target(""));
                } else {
                    ensure!(
                        color.format() == dst.format() && color.size() == dst.size(),
                        "FX の画像形式が異なります / Incompatible effect layers"
                    );
                    encoder.copies().copy_texture_to_texture(
                        color.as_image_copy(),
                        dst.as_image_copy(),
                        dst.size(),
                    );
                }
            }
            let monitor = if !prefix && !effect.overlay && render.captures_materials(draw_poses, data)
                && gpu.fx_capture_layers().is_some()
            {
                let camera = scene::Camera {
                    fov: cam.output_fov,
                    preview_half_height: None,
                    ..*cam
                };
                let aspect = if gpu.style.screen_mode == 2 { 4. / 3. } else { cam.aspect.max(0.001) };
                let mut m = constants(&camera, opt, 0, aspect);
                m[0][2..].copy_from_slice(&data[0][2..]);
                m.resize(data.len(), [0.; 4]);
                m[INPUT..].copy_from_slice(&data[INPUT..]);
                Some(MonitorView { camera, aspect, data: m, overlays })
            } else { None };
            render.encode(
                encoder,
                gpu,
                geo,
                draw_poses,
                scene,
                poses,
                data,
                effect,
                if effect.overlay { depth.as_ref() } else { None },
                source,
                background.filter(|_| p.redraws_scene()),
                monitor.as_ref(),
                prefix,
                *plan,
                if overlays.iter().any(|draw| draw.capture == Capture::Prepared
                    && std::ptr::eq(draw.program.as_ref(), *p))
                {
                    geometry::Phase::Visible
                } else {
                    geometry::Phase::Full
                },
            )?;
            if prefix {
                continue;
            }
            previous = Some(render);
        }
        let render = &self.last().render;
        Ok(render.target("").clone())
    }
}
