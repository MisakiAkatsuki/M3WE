//! Explicit offline entry point for locally trusted effects. No effect is
//! discovered or compiled when a project is opened by the editor.
use crate::mme_portable::TargetNote;
use crate::{
    export,
    model::Model,
    project,
    render::{Renderer, ToonSource},
    scene::Pose,
};
use anyhow::{Context, Result, bail, ensure};
use glam::{EulerRot, Mat4, Quat, Vec3};
use std::{
    ffi::{CString, c_void},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};

#[repr(C)]
struct Options {
    root: *const u16,
    effect: *const u16,
    material: *const u16,
    overrides: *const i8,
    w: u32,
    h: u32,
    accessory: u32,
    scale: f32,
    opacity: f32,
    stop: *const c_void,
    stopped: unsafe extern "C" fn(*const c_void) -> i32,
}

// The synchronous D3D9 host never dereferences the opaque Rust pointer.
unsafe extern "C" fn stopped(flag: *const c_void) -> i32 {
    use std::sync::atomic::{AtomicBool, Ordering};
    if flag.is_null() {
        return 0;
    }
    // The render call keeps the owning Arc alive until after Session::drop.
    i32::from(unsafe { &*flag.cast::<AtomicBool>() }.load(Ordering::Relaxed))
}
#[repr(C)]
struct Part {
    diffuse: [f32; 4],
    ambient: [f32; 4],
    specular: [f32; 4],
    toon: [f32; 4],
    edge: [f32; 4],
    tint: [[f32; 4]; 6],
    count: u32,
    texture: u32,
    sphere: u32,
    ramp: u32,
    flags: u32,
}
#[repr(C)]
struct Control {
    name: *const u16,
    matrix: [f32; 16],
    value: f32,
    morph: u32,
}
#[repr(C)]
struct Mesh {
    world: [f32; 16],
    name: *const u16,
    vertices: *const [f32; 25],
    indices: *const u32,
    parts: *const Part,
    nv: u32,
    ni: u32,
    nm: u32,
    controls: *const Control,
    control_count: u32,
    opacity: f32,
}
#[repr(C)]
struct Bitmap {
    pixels: *const u8,
    width: u32,
    height: u32,
}
#[repr(C)]
struct Frame {
    view: [f32; 16],
    projection: [f32; 16],
    shadow_matrix: [f32; 16],
    eye: [f32; 4],
    light: [f32; 4],
    color: [f32; 4],
    meshes: *const Mesh,
    maps: *const Bitmap,
    count: u32,
    images: u32,
    number: u32,
    shadow: u32,
    shadow_size: u32,
    screen_owner: u32,
    monitor: Bitmap,
}
unsafe extern "C" {
    fn fx_open(
        options: &Options,
        need_source: *mut u32,
        message: *mut u8,
        capacity: usize,
    ) -> *mut c_void;
    fn fx_render(
        engine: *mut c_void,
        frame: &Frame,
        bgra: *mut u8,
        message: *mut u8,
        capacity: usize,
    ) -> i32;
    fn fx_description(
        engine: *mut c_void,
        index: usize,
        name: &mut *const std::ffi::c_char,
        note: &mut *const std::ffi::c_char,
    ) -> i32;
    fn fx_texture_side(engine: *mut c_void) -> u32;
    fn fx_close(engine: *mut c_void);
}

struct Session(*mut c_void);
impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            fx_close(self.0);
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}
fn diagnostic(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.split(|c| *c == 0).next().unwrap_or_default()).into_owned()
}

fn is_monitor(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|v| v.eq_ignore_ascii_case("screen.bmp"))
}

#[derive(Default)]
struct Images {
    has_feed: bool,
    data: Vec<(PathBuf, image::RgbaImage)>,
    side: u32,
}
impl Images {
    fn material(&mut self, path: Option<&Path>) -> Result<u32> {
        if let Some(p) = path
            && is_monitor(p)
            && (self.has_feed || !p.is_file())
        {
            // Keep UseTexture true when a stage supplies a virtual monitor.
            // The native side binds the current capture or the default white.
            return Ok(u32::MAX);
        }
        self.get(path)
    }

    fn get(&mut self, path: Option<&Path>) -> Result<u32> {
        let Some(path) = path else { return Ok(0) };
        if let Some(i) = self.data.iter().position(|(p, _)| p == path) {
            return Ok(i as u32 + 1);
        }
        // Zero and UINT_MAX are reserved by the native material interface.
        ensure!(
            self.data.len() < (u32::MAX - 1) as usize,
            "D3D9 の画像番号を表現できません"
        );
        let img = export::read_rgba(path, self.side, isize::MAX as u64)?;
        self.data.push((path.to_owned(), img));
        Ok(self.data.len() as u32)
    }
}

struct Data<'a> {
    world: Mat4,
    name: Vec<u16>,
    vertices: Vec<[f32; 25]>,
    indices: &'a [u32],
    parts: Vec<Part>,
    // The UTF-16 buffers outlive the native draw call, including for controllers
    // that have no triangles of their own.
    names: Vec<Vec<u16>>,
    controls: Vec<Control>,
    opacity: f32,
}
impl<'a> Data<'a> {
    fn new(
        model: &'a Model,
        pose: &Pose,
        ramps: &ToonSource,
        images: &mut Images,
        additive: bool,
    ) -> Result<Self> {
        let placement = pose.x_transform;
        let world = placement.map_or(Mat4::IDENTITY, |(p, q, k)| {
            Mat4::from_scale_rotation_translation(Vec3::splat(k), q, p)
        });
        let nv = model.vertices.len();
        ensure!(
            placement.is_some() || (pose.positions.len() == nv && pose.normals.len() == nv),
            "モデルの頂点数が一致しません"
        );
        ensure!(
            nv <= u32::MAX as usize
                && model.indices.len() <= u32::MAX as usize
                && model.indices.iter().all(|&i| (i as usize) < nv),
            "モデルの面を確認してください"
        );
        let vertices = model
            .vertices
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let (pos, n) = if placement.is_some() {
                    (v.pos, v.normal)
                } else {
                    (pose.positions[i], pose.normals[i])
                };
                let uv = pose.uvs.get(i).copied().unwrap_or(v.uv);
                let mut values = [0.; 25];
                values[..9]
                    .copy_from_slice(&[pos.x, pos.y, pos.z, n.x, n.y, n.z, uv.x, uv.y, i as f32]);
                if let Some(uvs) = pose.uv_channels.get(i).or_else(|| model.extra_uvs.get(i)) {
                    for (dest, channel) in values[9..].chunks_exact_mut(4).zip(uvs) {
                        dest.copy_from_slice(&channel.to_array());
                    }
                }
                values
            })
            .collect();
        let materials = if pose.materials.is_empty() {
            &model.materials
        } else {
            &pose.materials
        };
        let mut parts = Vec::with_capacity(materials.len());
        for m in materials {
            let mut diffuse = m.diffuse;
            diffuse.w *= pose.opacity;
            let (toon, fallback) = ramps.fx_ramp(m);
            let ramp = images.get(toon.as_deref())?;
            let color = if ramp != 0 {
                let image = &images.data[ramp as usize - 1].1;
                image.get_pixel(0, image.height() - 1).0
            } else {
                fallback
            };
            let model_mesh = placement.is_none();
            parts.push(Part {
                diffuse: diffuse.to_array(),
                ambient: m.ambient.extend(1.).to_array(),
                specular: m.specular.extend(m.power).to_array(),
                toon: color.map(|c| c as f32 / 255.),
                edge: m.edge_color.to_array(),
                tint: if model_mesh {
                    [
                        m.tint,
                        m.sphere_tint,
                        m.toon_tint,
                        m.tint_add,
                        m.sphere_tint_add,
                        m.toon_tint_add,
                    ]
                    .map(|v| v.to_array())
                } else {
                    [[1.; 4], [1.; 4], [1.; 4], [0.; 4], [0.; 4], [0.; 4]]
                },
                count: m.count,
                texture: images.material(m.texture.as_deref())?,
                sphere: images.get(m.sphere.as_deref())?,
                ramp,
                flags: u32::from(m.double_sided)
                    | (u32::from(m.sphere.is_some() && m.sphere_add) << 1)
                    | (u32::from(model_mesh) << 2)
                    | (u32::from(m.cast_shadow) << 3)
                    | (u32::from(m.receive_shadow) << 4)
                    | (u32::from(m.sphere.is_some() && m.sphere_mode == 3) << 5)
                    | (u32::from(additive) << 6),
            });
        }
        let name = wide(Path::new(
            model.path.file_name().context("モデル名がありません")?,
        ));
        Ok(Self {
            world,
            name,
            vertices,
            indices: &model.indices,
            parts,
            names: Vec::new(),
            controls: Vec::new(),
            opacity: pose.opacity,
        })
    }
    fn control(&mut self, name: &str, transform: Mat4, weight: Option<f32>) {
        let name: Vec<_> = name.encode_utf16().chain([0]).collect();
        self.controls.push(Control {
            name: name.as_ptr(),
            matrix: transform.to_cols_array(),
            value: weight.unwrap_or_default(),
            morph: u32::from(weight.is_some()),
        });
        self.names.push(name);
    }
    fn raw(&self) -> Mesh {
        Mesh {
            world: self.world.to_cols_array(),
            name: self.name.as_ptr(),
            vertices: self.vertices.as_ptr(),
            indices: self.indices.as_ptr(),
            parts: self.parts.as_ptr(),
            nv: self.vertices.len() as u32,
            ni: self.indices.len() as u32,
            nm: self.parts.len() as u32,
            controls: self.controls.as_ptr(),
            control_count: self.controls.len() as u32,
            opacity: self.opacity,
        }
    }
}

// Resolve the user's explicit inputs before passing local paths to the compiler.
// Referenced files are restricted independently to the same root in C++.
fn local(p: &Path) -> Result<PathBuf> {
    use std::path::{Component, Prefix};
    ensure!(
        matches!(p.components().next(),Some(Component::Prefix(a)) if matches!(a.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
            || !p.has_root(),
        "ローカルのパスを指定してください"
    );
    let path = p
        .canonicalize()
        .with_context(|| format!("参照先を確認してください {}", p.display()))?;
    ensure!(
        matches!(path.components().next(), Some(Component::Prefix(a)) if matches!(a.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))),
        "ローカルのファイルを指定してください"
    );
    Ok(path)
}
pub(super) const USAGE: &str = "--mme-d3d9-compare PROJECT EFFECT.fx|EFFECT.x NEW_DIR FIRST LAST [--root DIR] [--material FILE] [--accessory FILE.x] [--scale N] [--opacity N] [--set NAME=VALUE]";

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
        |n, img, w, h| {
            if n == first {
                std::fs::create_dir(output)?;
            }
            crate::save_png(&output.join(format!("{n:04}.png")), img, w, h)
        },
    )
    .map(|_| ())
}

pub(crate) fn render(
    (scene, mut cfg): (crate::motion::Scene, project::Settings),
    effect: &str,
    first: u32,
    last: u32,
    opts: &[String],
    mut frame_ready: impl FnMut(u32, Vec<u8>, u32, u32) -> Result<()>,
) -> Result<Vec<TargetNote>> {
    let mut fx = local(Path::new(effect))?;
    let mut accessory = None;
    if project::extension(&fx) == "x" {
        accessory = Some(fx.clone());
        fx = local(&fx.with_extension("fx"))?;
    }
    ensure!(
        project::extension(&fx) == "fx",
        "FX または同名の FX がある X ファイルを選択してください"
    );
    let mut root = fx
        .parent()
        .context("FX の親フォルダーがありません")?
        .to_owned();
    let mut companion = None;
    let mut overrides = String::new();
    let mut scale = 1f32;
    let mut opacity = 1f32;
    for pair in opts.chunks(2) {
        let [key, v] = pair else {
            bail!("オプションの値がありません")
        };
        match key.as_str() {
            "--root" => root = local(Path::new(v))?,
            "--accessory" => accessory = Some(local(Path::new(v))?),
            "--material" => companion = Some(local(Path::new(v))?),
            "--scale" => scale = v.parse()?,
            "--opacity" => opacity = v.parse()?,
            "--set" => {
                let (name, num) = v.split_once('=').context("--set NAME=VALUE")?;
                ensure!(
                    !name.is_empty()
                        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        && num.parse::<f32>()?.is_finite(),
                    "パラメーターを確認してください"
                );
                overrides.push_str(v);
                overrides.push(';');
            }
            _ => bail!("未対応のオプション {key}"),
        }
    }
    ensure!(
        root.is_dir()
            && root.parent().is_some()
            && fx.starts_with(&root)
            && companion
                .as_ref()
                .is_none_or(|f| f.starts_with(&root) && project::extension(f) == "fx"),
        "FXの参照範囲を確認してください"
    );
    ensure!(
        (10.0_f32 * scale).is_finite() && opacity.is_finite(),
        "倍率または不透明度が範囲外です"
    );
    let (w, h) = (scene.width, scene.height);
    ensure!(
        w > 0 && h > 0 && first <= last && last <= scene.end,
        "フレームまたは解像度を確認してください"
    );
    cfg.cache.validate(&scene)?;
    let (folder, path, mat) = (
        wide(&root),
        wide(&fx),
        companion.as_deref().map(wide).unwrap_or_else(|| vec![0]),
    );
    let vars = CString::new(overrides)?;
    let stop = cfg.job.fx_cancel.flag();
    let name = crate::mme_portable::owner_name(&fx)?;
    let placed = crate::mme_portable::placed_accessory(&scene, &fx, accessory.as_deref(), &name);
    let accessory = accessory.or_else(|| placed.as_ref().map(|(_, x)| x.clone()));
    let options = Options {
        root: folder.as_ptr(),
        effect: path.as_ptr(),
        material: mat.as_ptr(),
        overrides: vars.as_ptr(),
        w,
        h,
        accessory: u32::from(accessory.is_some()),
        scale,
        opacity,
        stop: stop
            .as_deref()
            .map_or(std::ptr::null(), |s| std::ptr::from_ref(s).cast()),
        stopped,
    };
    let mut message = [0u8; 8192];
    let mut need_source = 0;
    // The session copies its options and retains no pointers to frame buffers.
    let ptr = unsafe {
        fx_open(
            &options,
            &mut need_source,
            message.as_mut_ptr(),
            message.len(),
        )
    };
    ensure!(!ptr.is_null(), "{}", diagnostic(&message));
    let session = Session(ptr);
    println!("{}", diagnostic(&message));
    let placed = placed.map(|(index, _)| index).filter(|_| need_source & 2 != 0);
    let object = if need_source & 2 != 0 {
        let p = accessory.context("アクセサリの X ファイルが必要です")?;
        ensure!(
            project::extension(&p) == "x" && p.starts_with(&root),
            "同じ配布フォルダーの X ファイルを選んでください"
        );
        if placed.is_none() { Some(crate::model::load(&p)?) } else { None }
    } else {
        None
    };
    let capture = matches!(cfg.job.style.screen_mode, 1 | 2)
        && scene.actors.iter().any(|actor| {
            actor
                .model
                .materials
                .iter()
                .any(|mat| mat.texture.as_deref().is_some_and(is_monitor))
        });
    let mut renderer = if need_source & 1 != 0 || capture {
        let mut gpu = Renderer::new()?;
        gpu.style = cfg.job.style.clone();
        gpu.style.transparent = true;
        gpu.shared_toon = cfg.job.toon_source();
        gpu.surfaces = cfg.job.surfaces.clone();
        gpu.draw_order.clone_from(&scene.draw_order);
        gpu.upload(&scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>())?;
        Some(gpu)
    } else {
        None
    };
    let mut images = Images {
        side: unsafe { fx_texture_side(session.0) },
        ..Default::default()
    };
    let ramps = cfg.job.toon_source();
    let owner = crate::mme_portable::control_target(&scene, &name, None);
    let effect_pose = Pose {
        opacity,
        x_transform: Some((Vec3::ZERO, Quat::IDENTITY, 10. * scale)),
        ..Default::default()
    };
    for n in first..=last {
        let mut poses = cfg
            .cache
            .pose(&scene, n as f32, 0, &cfg.job.physics, true, true);
        let cam = crate::scene::view_with_pose(&scene, n as f32, &poses);
        // Draw an owned X exactly once, with its evaluated pose. It must
        // not appear in either the input color or the scene depth prepass.
        let overlay = placed.map(|i| {
            let pose = std::mem::take(&mut poses[i]);
            poses[i].opacity = 0.;
            (i, pose)
        });
        let mut pixels = match &mut renderer {
            Some(gpu) => gpu.draw(&poses, &cam, w, h)?,
            None => vec![0; w as usize * h as usize * 4],
        };
        let feed = match &renderer {
            Some(gpu) if capture => gpu.fx_monitor_bgra()?,
            _ => None,
        };
        images.has_feed = feed.is_some();
        let mut meshes = Vec::new();
        let mut screen_owner = u32::MAX;
        let mut seen = vec![false; scene.actors.len()];
        for i in scene
            .draw_order
            .iter()
            .copied()
            .chain(0..scene.actors.len())
        {
            if Some(i) == placed || i >= seen.len() || std::mem::replace(&mut seen[i], true) {
                continue;
            }
            let actor = &scene.actors[i];
            let pose = &poses[i];
            // The native array is in drawing order, not scene index order.
            if Some(i) == owner && pose.x_transform.is_some() {
                screen_owner = meshes.len().try_into()?;
            }
            let additive = cfg
                .job
                .surfaces
                .iter()
                .find(|(index, _)| *index == i)
                .is_some_and(|(_, s)| s.additive);
            let mut data = Data::new(&actor.model, pose, &ramps, &mut images, additive)?;
            for ((bone, &joint), &rotation) in actor
                .model
                .bones
                .iter()
                .zip(&pose.joints)
                .zip(&pose.orientations)
            {
                data.control(
                    &bone.name,
                    Mat4::from_rotation_translation(rotation, joint),
                    None,
                );
            }
            for (morph, weight) in actor
                .model
                .morphs
                .iter()
                .zip(crate::scene::morph_weights(actor, n as f32))
            {
                data.control(&morph.name, Mat4::IDENTITY, Some(weight));
            }
            meshes.push(data);
        }
        if let Some((i, pose)) = overlay {
            let additive = cfg.job.surfaces.iter().any(|(j, s)| *j == i && s.additive);
            meshes.push(Data::new(&scene.actors[i].model, &pose, &ramps, &mut images, additive)?);
        } else if let Some(model) = &object {
            meshes.push(Data::new(model, &effect_pose, &ramps, &mut images, false)?);
        }
        let raw: Vec<_> = meshes.iter().map(Data::raw).collect();
        let maps: Vec<_> = images
            .data
            .iter()
            .map(|(_, v)| Bitmap {
                pixels: v.as_ptr(),
                width: v.width(),
                height: v.height(),
            })
            .collect();
        let r = -cam.rotation;
        let rot = Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z);
        let forward = rot * Vec3::Z;
        let eye = cam.target + forward * cam.distance;
        let view = Mat4::look_to_lh(eye, forward, rot * Vec3::Y);
        let vp = crate::render::fx_camera_matrix(&cam, w as f32 / h as f32);
        let (shadow_matrix, shadow_size) =
            crate::render::fx_shadow_matrix(&cam, w as f32 / h as f32);
        let frame = Frame {
            monitor: match &feed {
                Some((w, h, v)) => Bitmap {
                    pixels: v.as_ptr(),
                    width: *w,
                    height: *h,
                },
                None => Bitmap {
                    pixels: std::ptr::null(),
                    width: 0,
                    height: 0,
                },
            },
            shadow_matrix,
            shadow_size,
            screen_owner,
            view: view.to_cols_array(),
            projection: (vp * view.inverse()).to_cols_array(),
            eye: eye.extend(1.).to_array(),
            light: cam.light.normalize_or(Vec3::NEG_Y).extend(0.).to_array(),
            color: cam.color.extend(1.).to_array(),
            meshes: raw.as_ptr(),
            maps: maps.as_ptr(),
            count: raw.len() as u32,
            images: maps.len() as u32,
            number: n,
            shadow: cam.shadow_mode as u32,
        };
        // Draw synchronously while the meshes, maps and output buffer are live.
        let ok = unsafe {
            fx_render(
                session.0,
                &frame,
                pixels.as_mut_ptr(),
                message.as_mut_ptr(),
                message.len(),
            )
        };
        ensure!(ok == 0, "{n}F {}", diagnostic(&message));
        if n == first || n == last {
            println!("{n}F {}", diagnostic(&message));
        }
        frame_ready(n, pixels, w, h)?;
    }
    let mut targets = Vec::new();
    loop {
        let (mut name, mut note) = (std::ptr::null(), std::ptr::null());
        // Both C strings are owned by this session. No further frame is submitted.
        if unsafe { fx_description(session.0, targets.len(), &mut name, &mut note) } == 0 {
            break;
        }
        let read = |ptr| {
            let bytes = unsafe { std::ffi::CStr::from_ptr(ptr) }.to_bytes();
            match std::str::from_utf8(bytes) {
                Ok(text) => text.to_owned(),
                Err(_) => encoding_rs::SHIFT_JIS.decode(bytes).0.into_owned(),
            }
        };
        targets.push(TargetNote {
            layer: 0,
            name: read(name),
            description: read(note),
        });
    }
    Ok(targets)
}

#[cfg(test)]
#[test]
#[ignore = "Requires the Windows D3D9 runtime and a local M3WE_MME_TEST_SCENE"]
fn native_mme_loop_indices() -> Result<()> {
    let input = std::env::var_os("M3WE_MME_TEST_SCENE").context("M3WE_MME_TEST_SCENE")?;
    let dir = tempfile::tempdir()?;
    let effect = dir.path().join("loop.fx");
    // Exercise the D3DX path separately from the cross-platform executor.
    // The final assignment is observed in the shader, without storing frames.
    let script = format!(
        "RenderColorTarget0=sceneRT;ScriptExternal=Color;RenderColorTarget0=;{}LoopByCount=1025;{}LoopEnd=;{}Pass=Show;",
        "LoopByCount=1;".repeat(17),
        "LoopGetIndex=iteration;".repeat(33),
        "LoopEnd=;".repeat(17)
    );
    std::fs::write(
        &effect,
        format!(
            r#"
        float Script : STANDARDSGLOBAL < string ScriptClass="scene"; string ScriptOrder="postprocess"; > = 0.8;
        texture sceneRT : RENDERCOLORTARGET;
        int iteration = -1;
        float4 VS(float4 p:POSITION):POSITION {{ return p; }}
        float4 PS():COLOR0 {{ return iteration==1024 ? float4(0,1,0,1) : float4(1,0,0,1); }}
        technique T < string Script="{script}"; > {{
            pass Show < string Script="Draw=Buffer;"; > {{
                AlphaBlendEnable=false; CullMode=None; ZEnable=false;
                VertexShader=compile vs_3_0 VS();
                PixelShader=compile ps_3_0 PS();
            }}
        }}
    "#
        ),
    )?;
    let mut frames = 0;
    render(
        project::open(Path::new(&input))?,
        effect.to_str().context("FX path")?,
        30,
        30,
        &[
            "--scale".into(),
            "1001".into(),
            "--opacity".into(),
            "1.25".into(),
        ],
        |frame, rgba, w, h| {
            assert_eq!(frame, 30);
            assert_eq!(rgba.len(), w as usize * h as usize * 4);
            assert!(rgba.chunks_exact(4).all(|p| p == [0, 255, 0, 255]));
            frames += 1;
            Ok(())
        },
    )?;
    assert_eq!(frames, 1);
    Ok(())
}
