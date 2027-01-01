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
mod channels;
pub(crate) mod check;
#[cfg(test)]
mod command_tests;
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

    fn check(&self) -> Result<()> {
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

#[cfg(windows)]
pub(super) const USAGE: &str = "--mme-portable PROJECT FX NEW_DIR FIRST LAST [--root DIR] [--material FILE] [--scale N] [--opacity N] [--set NAME=VALUE]";
#[cfg(target_os = "macos")]
pub(super) const USAGE: &str = "--mme-render PROJECT FX NEW_DIR FIRST LAST [--root DIR] [--material FILE] [--scale N] [--opacity N] [--set NAME=VALUE]";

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
}
impl std::fmt::Display for InvalidTechnique {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Technique {} ({})", self.candidate.name, self.stage)
    }
}
type Skipped =
    std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<(String, String, &'static str)>>>;
// Share self-contained values and semantic annotations. A consumer always
// binds its own uniform slots; generated code never crosses layer boundaries.
#[derive(Clone)]
enum Parameter {
    Literal(String),
    Semantic(Vec<String>, usize),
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
    offscreen: bool,
    // Main and child effects share a single frame buffer on this device.
    controls: std::sync::Arc<std::sync::Mutex<Vec<Control>>>,
    inputs: std::sync::Arc<std::sync::atomic::AtomicU8>,
    companion: Option<PathBuf>,
    root: PathBuf,
    scale: f32,
    opacity: f32,
    params: HashMap<String, f32>,
    w: u32,
    h: u32,
}
impl Options {
    fn skip(&self, name: &str, stage: &'static str) {
        let file = self
            .file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.skipped
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert((file, name.to_owned(), stage));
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
const ROWS: usize = INPUT + 5;
// The fixed camera/material data is followed by the controls used by this effect.
type FrameData = [[f32; 4]];

#[derive(Clone, PartialEq)]
struct Control {
    origin: Option<usize>,
    file: String,
    item: String,
    scalar: bool,
    visible: bool,
    owner: bool,
    current: bool,
}
// REFERENCE 2.6. Earlier entries win in reverse drawing order.
// With no earlier match the last object wins, including later objects.
fn control_target(scene: &crate::motion::Scene, file: &str, owner: Option<usize>) -> Option<usize> {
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
        let owner = control_target(scene, &options.owner, None);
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
        |n, img, w, h| {
            if n == first {
                std::fs::create_dir(output)?;
            }
            crate::save_png(&output.join(format!("{n:04}.png")), img, w, h)
        },
    )
    .map(|_| ())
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
    mut frame_ready: impl FnMut(u32, Vec<u8>, u32, u32) -> Result<()>,
) -> Result<Vec<TargetNote>> {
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
        queue,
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
    for n in first..=last {
        let poses = cfg
            .cache
            .pose(&scene, n as f32, 0, &cfg.job.physics, true, true);
        let mut cam = scene::view_with_pose(&scene, n as f32, &poses);
        cam.aspect = w as f32 / h as f32;
        renderer.scene_clear = Some(live.opaque_clear(&scene, &poses, &cam, n as f32));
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
        live.encode(
            &mut renderer,
            &mut encoder,
            float_scene.as_ref(),
            &scene,
            &poses,
            &cam,
            &cam,
            (w, h),
            n as f32,
        )?;
        let img = live.last().render.read_pixels(encoder, pixels)?;
        frame_ready(n, img, w, h)?;
    }
    Ok(live
        .programs()
        .flat_map(|p| {
            p.effect
                .scenes
                .iter()
                .filter(|target| !target.description.is_empty())
                .map(move |target| TargetNote {
                    layer: p.layer,
                    name: target.target.clone(),
                    description: target.description.clone(),
                })
        })
        .collect())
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
    let accessory = (project::extension(&fx) == "x").then(|| fx.clone());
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
        owner: fx
            .with_extension("x")
            .file_name()
            .context("エフェクト名がありません")?
            .to_string_lossy()
            .into_owned(),
        file: fx.clone(),
        companion: None,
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
    let mut compiler = compiler::Slang::new(expected)?;
    compiler.cancel = cancel.clone();
    let text = compiler.preprocess(&fx, &opt.root)?;
    let mut effect = effect::Effect::parse(&text, &opt)?;
    // A material FX next to its loaded X belongs to that accessory. A
    // bare FX without a scene owner still targets the scene. Never probe
    // or open an unreferenced X just because the FX has the same stem.
    let owner = effect.material.then(|| {
        scene.actors.iter().find_map(|actor| {
            let path = &actor.model.path;
            if project::extension(path) != "x" || !path.file_name()?.to_string_lossy()
                .eq_ignore_ascii_case(&opt.owner)
            {
                return None;
            }
            let x = local(path).ok()?;
            let matches = match &accessory {
                Some(explicit) => explicit == &x,
                None => x.parent() == fx.parent() && x.file_stem() == fx.file_stem(),
            };
            matches.then(|| (path.clone(), x))
        })
    }).flatten();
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
            owner: owner.map(|(path, _)| path),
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
        effect,
        opt,
        compiler,
        external,
        layer,
        plan,
        ..
    } = def;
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
pub(crate) struct MonitorDraw {
    program: Arc<Program>,
    pub owner: Option<usize>,
    pub supported: bool,
    data: Vec<[f32; 4]>,
}
impl MonitorDraw {
    pub fn floating(&self) -> bool {
        self.program.plan.float_output
    }
    pub fn draw(
        &self, gpu: &Renderer, encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture, depth: &wgpu::TextureView, poses: &[scene::Pose],
        camera: &scene::Camera, aspect: f32,
    ) -> Result<()> {
        let p = &self.program;
        let Some(x) = p.external.as_ref() else { return Ok(()) };
        let pose = self.owner.and_then(|i| poses.get(i)).map(std::slice::from_ref)
            .unwrap_or(x.fallback.as_slice());
        let mut data = constants(camera, &p.opt, 0, aspect);
        data[0][2..].copy_from_slice(&self.data[0][2..]);
        data.resize(self.data.len(), [0.; 4]);
        data[INPUT..].copy_from_slice(&self.data[INPUT..]);
        p.render.capture(gpu, encoder, target, depth, &x.geometry, pose, &data)
    }
}

impl Live {
    fn layers(&self) -> impl Iterator<Item = &Arc<Program>> {
        std::iter::once(&self.0).chain(&self.1)
    }
    fn programs(&self) -> impl Iterator<Item = &Program> {
        self.layers().map(AsRef::as_ref)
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
    ) -> Result<Self> {
        validate_size(&device, w, h)?;
        let mut shared = playback::Shared::default();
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
        });
        let mut first = programs.next().unwrap()?;
        let mut rest = Vec::new();
        for program in programs {
            let p = program?;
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
            let transform = control_target(scene, &opt.owner, None)
                .and_then(|i| poses.get(i)?.x_transform)
                .unwrap_or((Vec3::ZERO, Quat::IDENTITY, 10. * opt.scale));
            set_world(&mut data, Some(transform));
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
        scene: &crate::motion::Scene,
        poses: &[scene::Pose],
        cam: &scene::Camera,
        time: f32,
    ) -> crate::render::SceneInput {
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
        crate::render::SceneInput {
            clear: wgpu::Color { r, g, b, a: 1. },
            overlays: self.layers().filter_map(|p| {
                let x = p.external.as_ref()?;
                let owner = scene.actors.iter().zip(poses).position(|(actor, pose)| {
                    pose.x_transform.is_some() && x.owner.as_ref() == Some(&actor.model.path)
                });
                let data = self.frame_data(p, scene, poses, cam, time);
                let pose = owner.map_or(&x.fallback[0], |i| &poses[i]);
                let supported = p.render.can_capture(geometry::self_shadow(pose, &data));
                Some(MonitorDraw { program: p.clone(), owner, supported, data })
            }).collect(),
            display_msaa: fmt == F::Bgra8Unorm,
            floating: !self.0.redraws_scene() && self.0.render.accepts_float() &&
                self.0.effect.textures.get(&self.0.effect.scene)
                    .map_or(self.0.plan.float_output, |t| t.color.floating()),
        }
    }
    pub fn source(&self, float: bool) -> Result<Option<&wgpu::TextureView>> {
        (!self.0.redraws_scene()).then(|| self.0.render.viewport(&self.0.effect.scene, float)).transpose()
    }
    pub fn uses_mesh(&self) -> bool {
        self.programs().any(|p| p.render.uses_mesh())
    }
    pub fn encode(
        &self,
        gpu: &mut Renderer,
        encoder: &mut wgpu::CommandEncoder,
        float_scene: Option<&wgpu::TextureView>,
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
        for p in self.programs() {
            p.render.begin_frame(encoder);
        }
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
                    encoder.copy_texture_to_texture(
                        color.as_image_copy(),
                        dst.as_image_copy(),
                        dst.size(),
                    );
                }
            }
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
                prefix,
                *plan,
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
