//! Offscreen left-handed stage. The model topology and materials live on the
//! GPU. Animation supplies either final vertices or the rig and morph weights.
use crate::{
    model::Model,
    scene::{Camera, Pose},
};
use anyhow::{Context, Result, ensure};
use bytemuck::{Pod, Zeroable};
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    mem::{size_of, size_of_val},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};
use wgpu::{self as gpu, util::DeviceExt};

#[cfg(target_os = "macos")]
#[path = "macos/triangle.rs"]
mod triangle;
#[path = "render_mip.rs"]
mod mip;
#[path = "render_staging.rs"]
mod staging;
pub(crate) use staging::ModelImages;
#[path = "render_toon.rs"]
mod toon;
pub(crate) use toon::ToonSource;
#[path = "render_resolve.rs"]
mod resolve;
#[cfg(feature="mme-runtime")]
pub(crate) use resolve::FxResolve;
#[path = "present.rs"]
pub(crate) mod present;
#[path = "skin.rs"]
pub(crate) mod skin;
#[path = "ray.rs"]
mod ray;
#[path = "ground_fit.rs"]
mod ground_fit;
#[path = "render_graph.rs"]
mod graph;
#[path = "dxr.rs"]
mod dxr;
pub use dxr::DxrStyle;
#[path = "render_link.rs"]
pub(crate) mod link;
#[path = "render_maps.rs"]
mod maps;
#[path = "render_composite.rs"]
pub(crate) mod composite;

// MMD material values and sampled texture colors are in display space.
const COLOR: gpu::TextureFormat = gpu::TextureFormat::Bgra8Unorm;
const DEPTH: gpu::TextureFormat = gpu::TextureFormat::Depth24PlusStencil8;
// The second contour only supplements the rear hull at discontinuities.
// A steep, continuous surface such as an arm must occlude its own contour.
const CONTOUR_BIAS: gpu::DepthBiasState = gpu::DepthBiasState {
    constant: 1,
    slope_scale: 1.6,
    clamp: 0.,
};
const SAMPLES: u32 = 4;
const SHADOW_FORMAT: gpu::TextureFormat = gpu::TextureFormat::Depth32Float;
pub(crate) const SHADOW_SIZE: u32 = 2048;
const FLOOR_MAP_SIZE: u32 = 320;
const FLOOR_FORMAT: gpu::TextureFormat = gpu::TextureFormat::Rg16Float;

/// Session-only preference. Export jobs choose their own adapter independently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PreviewDevice {
    #[default]
    Automatic,
    Software,
}

// Use the matched compiler + validator from a local Windows SDK. Do not
// search PATH or load DLLs from the scene's directory. Nothing is bundled.
#[cfg(all(windows,target_arch="x86_64"))]
fn sdk_compiler()->Option<gpu::Dx12Compiler>{
    if std::env::var("M3WE_DX12_COMPILER").as_deref()==Ok("fxc") {return None}
    let root=PathBuf::from(std::env::var_os("ProgramFiles(x86)")?);
    if !root.is_absolute(){return None}
    let bin=root.join("Windows Kits/10/bin");
    let (_,dir)=std::fs::read_dir(bin).ok()?.flatten().filter_map(|entry|{
        let name=entry.file_name();
        let digits=name.to_str()?.strip_prefix("10.0.")?.strip_suffix(".0")?;
        let version=digits.parse::<u32>().ok()?;
        if version<22000 {return None}
        let dir=entry.path().join("x64");
        (dir.join("dxcompiler.dll").is_file() && dir.join("dxil.dll").is_file()).then_some((version,dir))
    }).max_by_key(|(v,_)|*v)?;
    Some(gpu::Dx12Compiler::DynamicDxc{
        dxc_path:dir.join("dxcompiler.dll").to_str()?.to_owned(),
        dxil_path:dir.join("dxil.dll").to_str()?.to_owned(),
    })
}
fn device_pair(target: PreviewDevice, preferred: Option<gpu::Backends>) -> Option<(gpu::Instance, gpu::Adapter)> {
    let adapter = |backends,compiler| {
        let mut descriptor=gpu::InstanceDescriptor{backends,..Default::default()};
        descriptor.backend_options.dx12.shader_compiler=compiler;
        let instance=gpu::Instance::new(&descriptor);
        pollster::block_on(instance.request_adapter(&gpu::RequestAdapterOptions {
            power_preference: gpu::PowerPreference::HighPerformance,
            force_fallback_adapter: target == PreviewDevice::Software,
            ..Default::default()
        })).map(|a| (instance, a))
    };
    let request=|api:gpu::Backends|{
        #[cfg(all(windows,target_arch="x86_64"))]
        if api.contains(gpu::Backends::DX12) && target==PreviewDevice::Automatic
            && let Some(compiler)=sdk_compiler()
            && let Some(result)=adapter(api,compiler) {
            crate::desktop::startup::mark("compiler-dxc");
            return Some(result)
        }
        adapter(api,Default::default())
    };
    if let Some(api) = preferred { return request(api); }
    // wgpu 24 on Windows enumerates Vulkan first and stably ranks discrete
    // cards first for HighPerformance. No later backend can outrank this
    // choice. Keep the normal selection policy on other devices and WARP.
    #[cfg(windows)]
    if target == PreviewDevice::Automatic {
        match request(gpu::Backends::VULKAN) {
            Some(pair) if pair.1.get_info().device_type == gpu::DeviceType::DiscreteGpu => return Some(pair),
            None => return request(gpu::Backends::all() - gpu::Backends::VULKAN),
            _ => {}
        }
    }
    request(gpu::Backends::all())
}

#[cfg(test)]
#[test]
#[ignore = "requires the system's hardware and software adapters"]
fn automatic_adapter_matches_default_selection() {
    for target in [PreviewDevice::Automatic, PreviewDevice::Software] {
        let start = std::time::Instant::now();
        let new = device_pair(target, None).map(|(_,a)| a.get_info());
        let before_all = std::time::Instant::now();
        let old = pollster::block_on(gpu::Instance::default().request_adapter(
            &gpu::RequestAdapterOptions {
                power_preference: gpu::PowerPreference::HighPerformance,
                force_fallback_adapter: target == PreviewDevice::Software,
                ..Default::default()
            }
        )).map(|a| a.get_info());
        println!("{target:?} selected {new:?} in {:?}, all backends {:?}", before_all - start, before_all.elapsed());
        assert_eq!(new, old);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveFilter {
    BaseLevel,
    #[default]
    Trilinear,
    Anisotropic,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveQuality {
    pub msaa: bool,
    pub filter: LiveFilter,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LiveSupport {
    pub msaa: bool,
    pub anisotropy: bool,
    pub active: LiveQuality,
}

impl LiveSupport {
    pub(crate) fn supports(self, filter: LiveFilter) -> bool {
        filter != LiveFilter::Anisotropic || self.anisotropy
    }

    fn new(msaa: bool, anisotropy: bool, samples: u32, filter: LiveFilter) -> Self {
        let filter = match filter {
            LiveFilter::Anisotropic if !anisotropy => LiveFilter::Trilinear,
            other => other,
        };
        Self {
            msaa,
            anisotropy,
            active: LiveQuality { msaa: samples > 1, filter },
        }
    }
}

#[cfg(test)]
#[test]
fn preview_quality_reports_active_hardware_and_sampler_fallbacks() {
    let limited = LiveSupport::new(false, false, 1, LiveFilter::Anisotropic);
    assert!(!limited.msaa);
    assert!(!limited.supports(LiveFilter::Anisotropic));
    assert!(limited.supports(LiveFilter::Trilinear));
    assert_eq!(limited.active, LiveQuality { msaa: false, filter: LiveFilter::Trilinear });
    let ready = LiveSupport::new(true, true, SAMPLES, LiveFilter::Anisotropic);
    assert!(ready.active.msaa && ready.supports(LiveFilter::Anisotropic));
    assert_eq!(ready.active.filter, LiveFilter::Anisotropic);
    let preparing = LiveSupport::new(true, true, 1, LiveFilter::BaseLevel);
    assert!(preparing.msaa && !preparing.active.msaa);
    assert_eq!(preparing.active.filter, LiveFilter::BaseLevel);
}
impl Default for LiveQuality {
    fn default() -> Self {
        Self {
            msaa: true,
            filter: LiveFilter::Trilinear,
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires a GPU adapter"]
fn mmd_ground_preserves_the_shadow_of_a_translucent_material() -> Result<()> {
    let scene = crate::test_scene::scene();
    let model = &scene.actors[0].model;
    let mut poses = crate::scene::pose(&scene, 0.);
    let camera = Camera { target: Vec3::Y * 6., rotation: Vec3::X * -0.28, ..Default::default() };
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.style.transparent = true;
    gpu.upload(&[model])?;
    let measure = |gpu: &mut Renderer, poses: &[Pose]| -> Result<Vec<u8>> {
        gpu.style.ground = true;
        let on = gpu.draw(poses, &camera, 384, 288)?;
        gpu.style.ground = false;
        let off = gpu.draw(poses, &camera, 384, 288)?;
        // Only measure shadow on empty ground; blending over the body varies.
        Ok(on.chunks_exact(4).zip(off.chunks_exact(4))
            .map(|(a, b)| if b[3] == 0 { a[3] } else { 0 }).collect())
    };
    let reference = measure(&mut gpu, &poses)?;
    assert!(reference.iter().any(|&a| a > 0));
    poses[0].materials = model.materials.clone();
    for opacity in [0.98, 0.5, 0.01, 0.] {
        for part in &mut poses[0].materials { part.diffuse.w = opacity; }
        let actual = measure(&mut gpu, &poses)?;
        assert!(reference.iter().zip(actual).all(|(&a, b)| a == 0 || a == b), "{opacity}");
    }
    poses[0].cast = false;
    assert!(measure(&mut gpu, &poses)?.iter().all(|&a| a == 0));
    poses[0].cast = true;
    for part in &mut poses[0].materials {
        part.diffuse.w = 1.;
        part.edge_color.w = 0.;
    }
    assert!(measure(&mut gpu, &poses)?.iter().all(|&a| a == 0));
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires a GPU adapter"]
fn mmd_ground_uses_the_authored_edge_when_paint_and_outlines_are_hidden() -> Result<()> {
    let scene = crate::test_scene::scene();
    let model = &scene.actors[0].model;
    let mut poses = crate::scene::pose(&scene, 0.);
    poses[0].materials = model.materials.clone();
    for part in &mut poses[0].materials {
        part.diffuse.w = 0.;
        part.edge_size = 6.;
    }
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.style.transparent = true;
    gpu.style.ground = true;
    gpu.style.edges = false;
    gpu.upload(&[model])?;
    let uploader = gpu.uploader();
    let clear = uploader.paint(image::RgbaImage::new(1, 1));
    let mesh = &mut gpu.meshes[0];
    for part in &mut mesh.parts {
        part.material = uploader.bind_material(&part.constants, &mesh.stroke_origin, &clear, &clear, &clear, None).0;
    }
    let camera = Camera { target: Vec3::Y * 6., rotation: Vec3::X * -0.28, ..Default::default() };
    let shadow = |gpu: &mut Renderer, poses: &[Pose], width| -> Result<Vec<u8>> {
        gpu.surfaces = vec![(0, SurfaceOptions {
            width, edges: false, ..SurfaceOptions::for_actor(false)
        })];
        Ok(gpu.draw(poses, &camera, 384, 288)?.chunks_exact(4).map(|p| p[3]).collect())
    };
    let plain = shadow(&mut gpu, &poses, 0.)?;
    let expanded = shadow(&mut gpu, &poses, 3.)?;
    // The test sheet's normals point along -Z, so its shadow moves.
    assert!(plain != expanded);
    let origin = poses[0].joints[1];
    poses[0].joints[1] += Vec3::Z * 30.;
    assert!(shadow(&mut gpu, &poses, 3.)? != expanded);
    poses[0].joints[1] = origin;
    let peak = expanded.into_iter().max().unwrap();
    assert!(peak > 0);
    for part in &mut poses[0].materials { part.edge_color.w = 0.5; }
    let half = shadow(&mut gpu, &poses, 3.)?.into_iter().max().unwrap();
    assert!(u16::from(peak).abs_diff(u16::from(half) * 2) <= 1);
    poses[0].opacity = 0.;
    assert!(shadow(&mut gpu, &poses, 3.)?.iter().all(|&a| a == 0));
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires a GPU adapter"]
fn soft_ground_tracks_material_and_texture_alpha() -> Result<()> {
    let s = crate::test_scene::scene();
    let model = &s.actors[0].model;
    let mut poses = crate::scene::pose(&s, 0.);
    let camera = Camera { target: Vec3::Y * 6., rotation: Vec3::X * -0.28, ..Default::default() };
    let mut renderer = Renderer::for_preview(LiveQuality::default())?;
    renderer.style.shadows = Shadows::Soft;
    renderer.style.transparent = true;
    renderer.upload(&[model])?;
    // Compare the contribution of the shadow alone, keeping the model
    // identical in each pair. A static placement exercises cache invalidation.
    poses[0].x_transform = Some((Vec3::ZERO, Quat::IDENTITY, 1.));
    let contribution = |r: &mut Renderer, poses: &[Pose]| -> Result<u64> {
        r.style.ground = true;
        let on = r.draw(poses, &camera, 384, 288)?;
        r.style.ground = false;
        let off = r.draw(poses, &camera, 384, 288)?;
        Ok(on.chunks_exact(4).zip(off.chunks_exact(4))
            .map(|(a, b)| u64::from(a[3].abs_diff(b[3]))).sum())
    };
    let solid = contribution(&mut renderer, &poses)?;
    poses[0].materials = model.materials.clone();
    for part in &mut poses[0].materials { part.diffuse.w = 0.25; }
    let faded = contribution(&mut renderer, &poses)?;
    assert!(faded > 0 && faded < solid / 2, "solid={solid}, faded={faded}");
    let uploader = renderer.uploader();
    let clear = uploader.paint(image::RgbaImage::new(1, 1));
    let mesh = &mut renderer.meshes[0];
    for part in &mut mesh.parts {
        part.material = uploader.bind_material(&part.constants, &mesh.stroke_origin, &clear, &clear, &clear, None).0;
    }
    poses[0].x_transform = None;
    assert_eq!(contribution(&mut renderer, &poses)?, 0);
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter"]
fn work_fade_after_monitor_only_updates_the_faded_mesh() -> Result<()> {
    let mut scene = crate::test_scene::scene();
    scene.actors.push(scene.actors[0].clone());
    scene.draw_order = vec![0, 1];
    scene.calculation_order = vec![0, 1];
    let doc = crate::edit::Document::new(scene, None);
    let mut poses = crate::scene::pose(&doc.scene, 0.);
    for (i, pose) in poses.iter_mut().enumerate() {
        for position in &mut pose.positions {
            position.x += if i == 0 { -3. } else { 3. };
        }
    }
    let camera = doc.projected_output(&poses, 0.);
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.upload(&doc.scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>())?;
    let monitor = gpu.draw_monitor(&poses, &camera, 320, 240, true)?;
    let authored = poses[0].opacity;
    poses[0].opacity *= 0.45;
    let updated = gpu.update_work_alpha(0, &poses[0])?;
    let total: usize = gpu.meshes.iter().map(|m| std::mem::size_of_val(m.vertices.as_slice())).sum();
    assert!(updated > 0 && updated * 2 == total);
    assert_eq!(gpu.update_work_alpha(1, &poses[1])?, 0);
    let mut coverage = Vec::new();
    let reuse = gpu.draw_work_view(&doc.scene.actors, &poses, &camera, (320, 240), false,
        WireView::default(), Some(&mut coverage))?;
    assert_eq!(coverage.len(), 320 * 240);
    assert!(coverage.contains(&0) && coverage.iter().any(|&a| a > 0 && a < 255));
    let fresh = gpu.draw_work_view(&doc.scene.actors, &poses, &camera, (320, 240), true, WireView::default(), None)?;
    assert!(reuse == fresh, "Faded preview differs from full vertex upload");
    assert!(reuse != monitor, "Fade did not affect any pixels");
    poses[0].opacity = authored;
    assert!(monitor == gpu.draw_monitor(&poses, &camera, 320, 240, true)?, "Fade leaked into the output camera");
    println!("Second vertex upload: {updated} of {total} bytes; work and monitor pixels matched");
    Ok(())
}

/// Lighting and ink travel with the project. Adapter, MSAA and the shadow
/// source remain independent, including a project's explicit "no shadows".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    #[default]
    Mmd,
    Soft,
    Realistic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shadows {
    #[default]
    Scene,
    Off,
    Floor,
    Soft,
    Dxr,
}

/// The wire layers belong to the document's work view, never the output style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WireMode {
    #[default]
    Off,
    Overlay,
    Lines,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WireView {
    mode: WireMode,
    selected: usize,
    pub(crate) light_surface: bool,
}

impl WireMode {
    pub(crate) fn for_view(self, work_view: bool, selected: usize) -> WireView {
        if work_view && self != Self::Off {
            WireView {
                mode: self,
                selected,
                light_surface: false,
            }
        } else {
            WireView::default()
        }
    }
}

impl WireView {
    pub(crate) fn lines_only(self) -> bool {
        self.mode == WireMode::Lines
    }
}

fn wire_indices(triangles: &[u32]) -> Vec<u32> {
    let mut lines = Vec::with_capacity(triangles.len() * 2);
    for t in triangles.chunks_exact(3) {
        lines.extend_from_slice(&[t[0], t[1], t[1], t[2], t[2], t[0]]);
    }
    lines
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub look: Look,
    pub dxr: DxrStyle,
    pub edges: bool,
    pub shadows: Shadows,
    pub high_resolution_shadows: bool,
    pub transparent: bool,
    pub mipmaps: bool,
    pub screen_mode: i32,
    pub ground: bool,
    pub ground_brightness: f32,
    pub ground_opacity: f32,
    pub ground_translucency: f32,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            look: Look::Mmd,
            dxr: DxrStyle::default(),
            edges: true,
            shadows: Shadows::Scene,
            high_resolution_shadows: false,
            transparent: false,
            mipmaps: false,
            screen_mode: 1,
            ground: true,
            ground_brightness: 1.,
            ground_opacity: 0.5,
            ground_translucency: 0.5,
        }
    }
}

impl Style {
    pub fn requires_dxr(&self)->bool{self.shadows==Shadows::Dxr || self.dxr.enabled()}
}

/// Non-destructive overrides for one occurrence of a model in the shot.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SurfaceOptions {
    pub edges: bool,
    pub all_edges: bool,
    pub width: f32,
    pub fixed_width: bool,
    pub width_px: f32,
    pub line_color: Option<u32>,
    pub textures: bool,
    pub highlights: bool,
    pub toon: bool,
    pub sphere_maps: bool,
    pub additive: bool,
}
impl Default for SurfaceOptions {
    fn default() -> Self {
        Self::for_actor(false)
    }
}
impl SurfaceOptions {
    pub fn for_actor(accessory: bool) -> Self {
        Self {
            edges: true,
            all_edges: false,
            width: 1.,
            fixed_width: false,
            width_px: 1.5,
            line_color: None,
            textures: true,
            highlights: true,
            toon: !accessory,
            sphere_maps: true,
            additive: false,
        }
    }
    pub fn is_valid(&self) -> bool {
        (0.0..=100.0).contains(&self.width) && (0.0..=32.0).contains(&self.width_px)
            && self.line_color.is_none_or(|rgb| rgb <= 0xffffff)
    }
    fn adjust(self, constants: &mut MaterialData, part: &Part, edge_unit: f32, mmd: bool) {
        let edge = part.edge;
        // The projected shadow uses the morphed edge settings even when
        // visible outlines are disabled or drawn with a fixed pixel width.
        constants[13][0] = constants[3][2].clamp(0., 100.) * self.width;
        constants[13][1] = constants[7][3].clamp(0., 1.);
        let width = if self.all_edges && (!edge || constants[3][2] <= 0.) {
            1.
        } else {
            constants[3][2].clamp(0., 100.)
        };
        // The GPU material stores positive model widths and negative output pixels.
        // A material with no outline stays off unless explicitly included.
        constants[3][2] = if self.edges && (edge || self.all_edges) && width > 0. {
            if self.fixed_width { -self.width_px } else { width * self.width * edge_unit }
        } else {
            0.
        };
        if self.all_edges && (!edge || constants[7][3] <= 0.) {
            constants[7] = [0., 0., 0., 1.];
        }
        if let Some(rgb) = self.line_color {
            constants[7][0] = ((rgb >> 16) & 255) as f32 / 255.;
            constants[7][1] = ((rgb >> 8) & 255) as f32 / 255.;
            constants[7][2] = (rgb & 255) as f32 / 255.;
        }
        // Keep authored width independent of the model's bounding box. Local
        // face contours retain their close-up guard. User-added strokes on
        // unlined sheets still use the mesh scale, as do the other looks.
        let authored = mmd && edge && !self.fixed_width && constants[3][0] == 0.;
        constants[12] = [
            if part.face_depth > 0. && mmd && !self.fixed_width {
                width * self.width
            } else {
                0.
            },
            part.face_depth,
            if self.line_color.is_some() { 1. } else { 0. },
            if authored && part.face_depth == 0. { width * self.width } else { 0. },
        ];
        if !self.highlights || (!mmd && constants[0][3] < 0.99) {
            constants[2] = [0.; 4];
        } else if mmd {
            // MMD 9.32 attenuates specular colour on X accessories only.
            // Translucent surfaces blend the highlight with the rest of the paint.
            if constants[3][0] > 0.5 && !self.toon {
                for channel in &mut constants[2][..3] {
                    *channel *= 0.1;
                }
            }
            // A zero exponent is a broad reflection. Reserve the GPU's zero for off.
            if constants[2][3] == 0. && constants[2][..3].iter().any(|&x| x > 0.) {
                constants[2][3] = 0.00001;
            }
        }
        if !self.sphere_maps && constants[1][3] > 0. || !self.textures && constants[1][3] < 0. {
            constants[1][3] = 0.;
        }
        if self.additive {
            constants[3][3] = 0.;
        }
        constants[8][1] = if self.textures { 0. } else { 1. };
        // Zero keeps the vertex mask. In All mode a negative value encodes
        // the scale of an unlined sheet, even when stroke width is in pixels.
        constants[8][2] = if !self.all_edges { 0. } else if part.front_outline_only() { -edge_unit } else { 1. };
        constants[8][3] = if self.toon { 1. } else { 0. };
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    opacity: f32,
}

// UVs and edge widths stay resident when only the pose changes. Keep the
// shader locations and precision identical for every stage and shadow pass.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SurfaceVertex {
    uv: [f32; 2],
    extra_uv: [f32; 2],
    edge_scale: f32,
    // Magnitude is the local bend radius, zero outside mouth morphs.
    // Negative marks the lower jaw. Keep the same stride for skinning and ray tracing.
    mouth_detail: f32,
}

// The mouth line often occupies just a few texels on a folded UV island.
// Use the PMD/PMX mouth panel, independent of material names and active weights.
fn mark_mouth_detail(vertices: &mut [SurfaceVertex], model: &Model) -> bool {
    let mut found = false;
    for morph in model.morphs.iter().filter(|m| m.panel == 3) {
        for &(index, delta) in &morph.offsets {
            if delta.length_squared() > 0. && let Some(v) = vertices.get_mut(index) {
                v.mouth_detail = f32::MAX;
                found = true;
            }
        }
    }
    if !found { return false; }
    // The mouth panel often moves parts of the jaw as well as the lip
    // crease. Estimate the local radius from the change in unit normals
    // along an edge. A densely tessellated, smooth cheek can then keep
    // its outline even when adjacent vertices are less than a pixel apart.
    for face in model.indices.chunks_exact(3) {
        for k in 0..3 {
            let i = face[k] as usize;
            if vertices[i].mouth_detail == 0. { continue; }
            let origin = &model.vertices[i];
            let normal = origin.normal.normalize_or_zero();
            for j in [face[(k + 1) % 3], face[(k + 2) % 3]] {
                let next = &model.vertices[j as usize];
                let span = origin.pos.distance(next.pos);
                if span > 0. {
                    let other = next.normal.normalize_or_zero();
                    let bend = if normal == Vec3::ZERO || other == Vec3::ZERO {
                        1.
                    } else {
                        normal.distance(other).max(0.05)
                    };
                    vertices[i].mouth_detail = vertices[i].mouth_detail.min(span / bend);
                }
            }
        }
    }
    true
}

// Limit the close-up treatment to PMX surfaces shared by eye and mouth
// morphs. Teeth, lashes and accessories may move with only one of them.
fn eye_vertices(model: &Model) -> Vec<bool> {
    if !model.pmx { return Vec::new(); }
    let mut eyes = vec![false; model.vertices.len()];
    for morph in model.morphs.iter().filter(|m| m.panel == 2) {
        for &(index, delta) in &morph.offsets {
            if delta.length_squared() > 0. && let Some(v) = eyes.get_mut(index) {
                *v = true;
            }
        }
    }
    eyes
}

// Use the shallowest span of the animated features as a depth allowance.
// Rest geometry keeps it stable through blinks, speech and head rotation.
fn mark_face(model: &Model, indices: &[u32], eyes: &[bool], surface: &mut [SurfaceVertex]) -> f32 {
    if eyes.is_empty() { return 0.; }
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let (mut part_lo, mut part_hi) = (lo, hi);
    let mut eye = false;
    let mut lip_sum = Vec3::ZERO;
    let mut lip_count = 0u32;
    for &i in indices {
        let i = i as usize;
        let p = model.vertices[i].pos;
        part_lo = part_lo.min(p);
        part_hi = part_hi.max(p);
        eye |= eyes[i];
        let moving = surface[i].mouth_detail != 0.;
        if moving {
            lip_sum += p;
            lip_count += 1;
        }
        if eyes[i] || moving {
            lo = lo.min(p);
            hi = hi.max(p);
        }
    }
    // A single material can cover both the head and the entire body.
    // Don't apply the facial stroke to a sheet that extends far beyond it.
    let span = hi - lo;
    if !eye || lip_count == 0 || span.min_element() <= 0.
        || (part_hi - part_lo).max_element() > 2. * span.max_element() {
        return 0.;
    }
    // PMX faces forward along -Z. The part of the moving surface below and
    // behind the mouth follows the jaw, which can sit just in front of a neck.
    let center = lip_sum / lip_count as f32;
    for &i in indices {
        let p = model.vertices[i as usize].pos;
        let radius = &mut surface[i as usize].mouth_detail;
        if *radius > 0. && p.y < center.y && p.z > center.z {
            *radius = -*radius;
        }
    }
    span.min_element()
}

#[test]
fn outline_depth_only_applies_to_a_local_pmx_face() {
    use crate::model::{Morph, Vertex as SourceVertex};
    let mut model = Model {
        pmx: true,
        vertices: [Vec3::new(0., 0., 0.5), Vec3::new(1., 0.5, 0.), Vec3::Y, -Vec3::Y * 8.]
            .map(|pos| SourceVertex { pos, ..Default::default() }).to_vec(),
        indices: vec![0, 1, 2, 1, 3, 2],
        morphs: vec![
            Morph { panel: 2, offsets: vec![(2, Vec3::Y), (3, Vec3::ZERO)], ..Default::default() },
            Morph { panel: 3, offsets: vec![(0, Vec3::X), (1, Vec3::X)], ..Default::default() },
        ],
        ..Default::default()
    };
    let mut surface = [SurfaceVertex::zeroed(); 4];
    assert!(mark_mouth_detail(&mut surface, &model));
    let eyes = eye_vertices(&model);
    assert_eq!(eyes, [false, false, true, false]);
    let before = surface.map(|s| s.mouth_detail);
    assert_eq!(mark_face(&model, &model.indices, &eyes, &mut surface), 0.);
    assert_eq!(mark_face(&model, &[0, 1, 2], &[false; 4], &mut surface), 0.);
    assert_eq!(mark_face(&model, &[0, 1, 2], &eyes, &mut [SurfaceVertex::zeroed(); 4]), 0.);
    assert_eq!(surface.map(|s| s.mouth_detail), before);
    for _ in 0..2 {
        assert_eq!(mark_face(&model, &[0, 1, 2], &eyes, &mut surface), 0.5);
        assert_eq!(surface.map(|s| s.mouth_detail), [-before[0], before[1], 0., 0.]);
    }
    model.pmx = false;
    assert_eq!(mark_face(&model, &[0, 1, 2], &eye_vertices(&model), &mut surface), 0.);
}

#[test]
#[ignore = "requires a GPU adapter"]
fn outline_width_and_explicit_color_follow_the_selected_surface() -> Result<()> {
    let mut scene = crate::test_scene::scene();
    for mat in &mut scene.actors[0].model.materials {
        mat.double_sided = false;
        mat.edge = false;
    }
    let mut poses = crate::scene::pose(&scene, 0.);
    let pose = &mut poses[0];
    for (p, n) in pose.positions.iter().zip(&mut pose.normals) {
        *n = Vec3::new(p.x.signum(), 0., -0.25).normalize();
    }
    let mut r = Renderer::new()?;
    r.upload(&[&scene.actors[0].model])?;
    let camera = Camera { target: Vec3::Y * 7., distance: -20., ..Default::default() };
    for look in [Look::Mmd, Look::Soft, Look::Realistic] {
        r.style.look = look;
        let mut count = |width_px, line_color| -> Result<usize> {
            r.surfaces = vec![(0, SurfaceOptions {
                all_edges: true, fixed_width: true, width_px, line_color, ..Default::default()
            })];
            let image = r.draw(&poses, &camera, 128, 128)?;
            // Renderer::draw returns BGRA, before PNG conversion.
            Ok(image.chunks_exact(4).filter(|p| p[..3] == [211, 197, 40]).count())
        };
        let thin = count(3., Some(0x28c5d3))?;
        let thick = count(6., Some(0x28c5d3))?;
        assert!(thin > 0 && thick > thin, "{look:?}: {thin} vs {thick}");
        assert_eq!(count(6., None)?, 0);
        assert_eq!(count(0., Some(0x28c5d3))?, 0);
    }
    Ok(())
}

#[test]
fn mouth_detail_uses_only_moving_lip_vertices() {
    use crate::model::{Morph, Vertex as SourceVertex};
    let mut vertices = [SurfaceVertex::zeroed(); 3];
    let model = Model {
        vertices: [Vec3::ZERO, Vec3::X, Vec3::Y * 0.125]
            .map(|pos| SourceVertex { pos, ..Default::default() }).to_vec(),
        indices: vec![0, 1, 2],
        morphs: vec![
            Morph { panel: 3, offsets: vec![(0, Vec3::X), (1, Vec3::ZERO)], ..Default::default() },
            Morph { panel: 2, offsets: vec![(2, Vec3::Y)], ..Default::default() },
        ],
        ..Default::default()
    };
    assert!(mark_mouth_detail(&mut vertices, &model));
    assert_eq!(vertices.map(|v| v.mouth_detail), [0.125, 0., 0.]);

    let mut model = model;
    for vertex in &mut model.vertices {
        vertex.normal = Vec3::Z;
    }
    mark_mouth_detail(&mut vertices, &model);
    let smooth = vertices[0].mouth_detail;
    model.vertices[2].normal = -Vec3::Z;
    mark_mouth_detail(&mut vertices, &model);
    assert!(smooth > 0.125);
    assert_eq!(vertices.map(|v| v.mouth_detail), [0.0625, 0., 0.]);
}

impl Vertex {
    const LAYOUT: [gpu::VertexBufferLayout<'static>; 3] = [
        gpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &gpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 3 => Float32],
        },
        gpu::VertexBufferLayout {
            array_stride: size_of::<SurfaceVertex>() as u64,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &gpu::vertex_attr_array![2 => Float32x2, 4 => Float32x2, 5 => Float32, 6 => Float32],
        },
        gpu::VertexBufferLayout {
            array_stride: size_of::<f32>() as u64,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &gpu::vertex_attr_array![7 => Float32],
        },
    ];
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Frame {
    world_to_clip: [[f32; 4]; 4],
    eye: [f32; 4],
    light_ray: [f32; 4],
    light_color: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    world_to_shadow: [[f32; 4]; 4],
    shadow_params: [f32; 4],
    matte_ids: [f32; 4],
    sources: [[f32; 4]; crate::rig::LIGHTS - 1],
    colors: [[f32; 4]; crate::rig::LIGHTS - 1],
    light_count: [u32; 4],
    output_pixels: [f32; 4],
    // xy scale and zw offset from this camera gate to the DXR viewport.
    ray_window: [f32; 4],
    // x: restrict the live paint sampler to mip level zero.
    sampling: [u32; 2],
    // Ground extrusion per unit of viewing distance and receiving plane Y.
    ground_projection: [f32; 2],
}

pub(crate) const VIEW_NEAR: f32 = 0.1;
pub(crate) const VIEW_FAR: f32 = 10000.;

// D3D9 samples at integer pixel centers. Apply this only at rasterization:
// FX projection matrices and coordinates for texture lookup stay unshifted.
fn fx_projection(vp: Mat4, width: u32, height: u32) -> Mat4 {
    Mat4::from_translation(Vec3::new(1. / width as f32, -1. / height as f32, 0.)) * vp
}

/// Use the exact output projection for frame and bone bounds checks.
pub(crate) fn camera_matrix(camera:&Camera, aspect:f32)->Mat4 {
    Mat4::from_cols_array_2d(&Frame::new(camera,aspect,1).world_to_clip)
}
// MMD clips its camera at 1 and 100000. Keep this distinct from the
// editor camera: effects reconstruct view-space distance from z/w.
pub(crate) fn fx_camera_projection(camera: &Camera, aspect: f32) -> Mat4 {
    let (near, far) = (1., 100_000.);
    if camera.perspective {
        Mat4::perspective_lh(camera.fov.clamp(0.1, 179.).to_radians(), aspect, near, far)
    } else {
        let h = camera.distance.abs().max(0.1) * camera.half_height_ratio(aspect);
        let w = h * aspect;
        Mat4::orthographic_lh(-w, w, -h, h, near, far)
    }
}
pub(crate) fn fx_camera_matrix(camera: &Camera, aspect: f32) -> Mat4 {
    let r = -camera.rotation;
    let orbit = Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z);
    let forward = orbit * Vec3::Z;
    let eye = camera.target + forward * camera.distance;
    fx_camera_projection(camera, aspect) * Mat4::look_to_lh(eye, forward, orbit * Vec3::Y)
}

// The MME Light view looks along the raw light vector from a point
// behind the camera. The camera forward axis is "up" in that view.
// Both self-shadow modes use a trapezoid, with w increasing along y.
// The coefficients follow captures of VIEW and PROJECTION in MMD 9.32.
pub(crate) fn fx_light_matrices(camera: &Camera) -> (Mat4, Mat4) {
    let r = -camera.rotation;
    let orbit = Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z);
    let forward = orbit * Vec3::Z;
    let eye = camera.target + forward * camera.distance;
    let raw = if camera.light.length_squared() > 1.0e-12 { camera.light } else { Vec3::NEG_Y };
    let ray = raw.normalize();
    let up = if ray.cross(forward).length_squared() > 1.0e-8 { forward } else { orbit * Vec3::Y };
    let view = Mat4::look_to_lh(eye - 50. * raw, ray, up);
    let d = camera.shadow_distance.clamp(1.0e-6, 0.1);
    let (x, w) = if camera.shadow_mode == 2 { (3. * d, 3. * d) } else { (2. * d, d) };
    let projection = Mat4::from_cols_array(&[
        x, 0., 0., 0.,
        0., x, 0.5 * w, w,
        0., 0., 0.15 * d, 0.,
        0., -1., 0., 1.,
    ]);
    (view, projection)
}
#[cfg(all(feature = "mme-runtime", windows))]
pub(crate) fn fx_shadow_matrix(camera: &Camera, _aspect: f32) -> ([f32; 16], u32) {
    let (view, projection) = fx_light_matrices(camera);
    ((projection * view).to_cols_array(), SHADOW_SIZE)
}
// A fit to the silhouette of a cylindrical mesh in MMD 9.32 across camera
// angles. Use the orbit distance when no model reference joint is available.
pub(crate) fn mmd_edge_unit(camera: &Camera) -> f32 {
    let degrees = camera.fov.clamp(0.1, 179.);
    let per_distance = 0.000046 + degrees * (0.0000265 + degrees * 0.000000008);
    camera.distance.abs().max(VIEW_NEAR) * per_distance
}

pub(crate) fn mmd_stroke_per_distance(camera: &Camera) -> f32 {
    0.000046 + 0.0000269 * camera.fov.clamp(0.1, 179.)
}

#[test]
fn mmd_outline_matches_reference_camera_widths() {
    // Approximate one side of an 18-unit outline at the camera target.
    for (distance, fov, height, expected) in [
        (48., 32., 896., 25.4), (80., 32., 896., 25.4),
        (48., 32., 720., 20.5), (48., 50., 896., 24.1),
        (115., 14., 896., 27.5), (25., 90., 896., 20.1),
    ] {
        let camera = Camera { distance: -distance, fov, perspective: true, ..Default::default() };
        let mut frame = Frame::new(&camera, 1., 1);
        frame.set_raster([896, height as u32], [896., height], 4);
        let pixels = frame.eye[3] * frame.output_pixels[3] * 18. / distance;
        assert!((pixels - expected).abs() < 0.25, "{distance} {fov}: {pixels}");
    }
}

impl Frame {
    fn new(camera: &Camera, aspect: f32, shadow_size: u32) -> Self {
        // PMM and VMD store the scene rotation about the camera target.
        // Move the viewer the opposite way without changing the source keys.
        let r = -camera.rotation;
        let orbit = Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z);
        let forward = orbit * Vec3::Z;
        let eye = camera.target + forward * camera.distance;
        let view = Mat4::look_to_lh(eye, forward, orbit * Vec3::Y);
        let fov = camera.fov.clamp(0.1, 179.0).to_radians();
        let projection = if camera.perspective {
            Mat4::perspective_lh(fov, aspect, VIEW_NEAR, VIEW_FAR)
        } else {
            let h = camera.distance.abs().max(0.1) * camera.half_height_ratio(aspect);
            let w = h * aspect;
            Mat4::orthographic_lh(-w, w, -h, h, VIEW_NEAR, VIEW_FAR)
        };
        // VMD stores (10000 - range) / 100000. Larger UI ranges cover
        // a larger volume, so the stored distance is the denominator.
        let ray = camera.light.normalize_or(Vec3::NEG_Y);
        let up = if ray.y.abs() > 0.98 { Vec3::Z } else { Vec3::Y };
        let radius = if camera.shadow_mode == 2 { 0.13 } else { 0.16 }
            / camera.shadow_distance.clamp(0.0005, 0.1);
        let light = Mat4::look_to_lh(Vec3::ZERO, ray, up);
        let mut center = light.transform_point3(camera.target);
        let depth = radius * 2.;
        // Lock light-space XY to the texel lattice. This keeps a fixed
        // caster's shadow still while the camera target moves between keys.
        if shadow_size > 1 {
            let texel = depth / shadow_size as f32;
            center.x = (center.x / texel).round() * texel;
            center.y = (center.y / texel).round() * texel;
        }
        let shadow = Mat4::orthographic_lh(
            center.x - radius,
            center.x + radius,
            center.y - radius,
            center.y + radius,
            center.z - depth * 0.5,
            center.z + depth * 0.5,
        ) * light;
        Self {
            world_to_clip: (projection * view).to_cols_array_2d(),
            eye: eye.extend(mmd_edge_unit(camera)).to_array(),
            light_ray: ray.extend(camera.target.dot(forward)).to_array(),
            light_color: camera.color.extend(1.0).to_array(),
            right: (orbit * Vec3::X).extend(0.0).to_array(),
            up: (orbit * Vec3::Y).extend(0.0).to_array(),
            world_to_shadow: shadow.to_cols_array_2d(),
            shadow_params: [camera.shadow_mode as f32, depth.recip(), 0., 0.],
            matte_ids: [0.; 4],
            sources: camera.extra.source,
            colors: camera.extra.color,
            light_count: [camera.extra.count, 0, 0, 0],
            output_pixels: [0.; 4],
            ray_window: [1., 1., 0., 0.],
            sampling: [0; 2],
            // Measured independently of the visible strokes in MMD 9.32.
            ground_projection: [mmd_stroke_per_distance(camera), 0.1],
        }
    }

    fn share_rays(&mut self, main: &Self) {
        if main.light_count[1] == 0 {
            return;
        }
        // The feed shares the eye and orientation, but can have a different
        // aspect or field of view. Row lengths recover the two projection
        // scales for both orthographic and perspective cameras.
        let scale = |f: &Self, axis: usize| {
            let m = &f.world_to_clip;
            Vec3::new(m[0][axis], m[1][axis], m[2][axis]).length()
        };
        let x = scale(main, 0) / scale(self, 0).max(1e-8);
        let y = scale(main, 1) / scale(self, 1).max(1e-8);
        self.ray_window = [x, y, (1.-x)*0.5, (1.-y)*0.5];
        self.light_count[1] = main.light_count[1];
    }

    /// Express the sample footprint in the same pixels as the user's stroke.
    /// With four samples a thin stroke needs less widening than at one sample.
    fn set_raster(&mut self, [w, h]: [u32; 2], [x, y]: [f32; 2], samples: u32) {
        self.light_count[2..].copy_from_slice(&[w, h]);
        // For the standard rotated four-sample pattern the largest
        // separation along an arbitrary edge normal is sqrt(5)/4 px.
        // Keep a small guard, avoiding excess spread onto bright backgrounds.
        let min_width = if samples > 1 { 0.5625 } else { 1.25 } * y / h.max(1) as f32;
        let m = &self.world_to_clip;
        let projection_y = Vec3::new(m[0][1], m[1][1], m[2][1]).length().max(1e-7);
        self.output_pixels = [x, y, min_width, 0.5 * projection_y * y];
    }
}

#[test]
fn screen_gate_tracks_the_same_world_points_as_the_main_dxr_view() {
    // A feed can be 4:3 while the main image includes a wider overscan.
    let project = |frame: &Frame, point: Vec3| {
        let clip = Mat4::from_cols_array_2d(&frame.world_to_clip) * point.extend(1.);
        [0.5 + 0.5 * clip.x / clip.w, 0.5 - 0.5 * clip.y / clip.w]
    };
    for perspective in [true, false] {
        let camera = Camera {
            rotation: Vec3::new(-0.28, 0.46, 0.15),
            target: Vec3::Y * 7.,
            distance: -35.,
            fov: 40.,
            perspective,
            ..Default::default()
        };
        let mut main = Frame::new(&camera, 16. / 9., 1);
        let mut feed = Frame::new(&Camera { fov: 30., ..camera }, 4. / 3., 1);
        main.light_count[1] = 3;
        feed.set_raster([512, 512], [1440., 1080.], 4);
        feed.share_rays(&main);
        assert_eq!(&feed.light_count[1..], &[3, 512, 512]);
        for point in [Vec3::ZERO, camera.target, Vec3::new(6., 4., 3.)] {
            let expected = project(&main, point);
            let uv = project(&feed, point);
            for i in 0..2 {
                let mapped = uv[i] * feed.ray_window[i] + feed.ray_window[i + 2];
                assert!((mapped - expected[i]).abs() < 1e-5);
            }
        }
    }
}

type MaterialData = [[f32; 4]; 14];

fn material_data(
    mat: &crate::model::Material,
    mode: f32,
    accessory: f32,
    number: f32,
    toon: f32,
) -> MaterialData {
    [
        mat.diffuse.to_array(),
        mat.ambient.extend(mode).to_array(),
        mat.specular.extend(mat.power).to_array(),
        [
            accessory,
            number,
            mat.edge_size,
            if mat.receive_shadow { 1. } else { 0. },
        ],
        mat.tint.to_array(),
        mat.sphere_tint.to_array(),
        mat.toon_tint.to_array(),
        mat.edge_color.to_array(),
        [toon, 0., 0., 0.],
        mat.tint_add.to_array(),
        mat.sphere_tint_add.to_array(),
        mat.toon_tint_add.to_array(),
        [0.; 4],
        [0.; 4],
    ]
}
struct Part {
    indices: Range<u32>,
    material: gpu::BindGroup,
    paint: Option<PaintImage>,
    // Keep the same texture identities for atlas deduplication after a toon reload.
    ramp_view: gpu::TextureView,
    sphere_view: gpu::TextureView,
    constants: gpu::Buffer,
    original: MaterialData,
    active: MaterialData,
    slot: usize,
    cast_ground: bool,
    ground_vertices: Box<[u32]>,
    has_lip_morph: bool,
    face_depth: f32,
    cast_shadow: bool,
    mmd_cast_shadow: bool,
    edge: bool,
    source_double_sided: bool,
    double_sided: bool,
    inward_winding: bool,
    translucent: bool,
    screen: Option<ScreenBindings>,
}
impl Part {
    // One-sided face details often have a hidden side just above the skin.
    // Adding a line must not turn the entire back of such a sheet into ink.
    fn front_outline_only(&self) -> bool {
        !self.edge && !self.double_sided
    }

    // Instance zero is the expanded stroke. An opaque part with a
    // single-sided surface can also show its original unexpanded back.
    fn rear_instances(&self, opacity: f32, min_width: f32) -> u32 {
        if self.front_outline_only() {
            return 0;
        }
        let width = self.active[3][2];
        if !self.double_sided && width > -min_width && opacity >= 0.999
            && self.active[0][3] >= 0.999 && self.active[7][3] >= 0.999
            && self.paint.as_ref().is_none_or(|p| !p.has_alpha)
        {
            2
        } else {
            1
        }
    }

    fn needs_contour(&self, opacity: f32) -> bool {
        if self.front_outline_only() {
            return true;
        }
        let width = self.active[3][2];
        opacity >= 0.999 && (width < 0. || (width > 0. && self.has_lip_morph))
            && self.active[0][3] >= 0.999 && self.active[7][3] >= 0.999
    }
}

// Each capture reads only the preceding level. The innermost screen uses
// the original (untextured when screen.bmp is virtual) stage material.
struct ScreenBindings {
    dark: gpu::BindGroup,
    inner: gpu::BindGroup,
    source: gpu::BindGroup,
}

/// A two-sided X mesh may have inward-wound triangles. For an additive
/// shell we want the outside surface facing the camera, irrespective of how
/// its normals were authored. Measure signed volume about the local centre.
/// Planes and degenerate parts retain their original winding.
fn inward_shell(m: &Model, indices: &[u32]) -> bool {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for &index in indices {
        let p = m.vertices[index as usize].pos;
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let center = (lo + hi) * 0.5;
    let offset = |index: u32| m.vertices[index as usize].pos - center;
    let (mut volume, mut area) = (0., 0.);
    for tri in indices.chunks_exact(3) {
        let a = offset(tri[0]);
        let normal = (offset(tri[1]) - a).cross(offset(tri[2]) - a);
        volume += a.dot(normal);
        area += normal.length();
    }
    volume < -f32::EPSILON * area * (hi - lo).length() * 8.
}

struct Screens {
    inner: Target,
    feed: Target,
    dark: gpu::TextureView,
    movie: bool,
}

// Binding new materials needs only the views. The active renderer remains
// the sole owner of the render targets and the movie playback state.
#[derive(Clone)]
struct ScreenViews {
    inner: gpu::TextureView,
    feed: gpu::TextureView,
    dark: gpu::TextureView,
}

impl Screens {
    fn views(&self) -> ScreenViews {
        ScreenViews {
            inner: self.inner.resolved_view.clone(),
            feed: self.feed.resolved_view.clone(),
            dark: self.dark.clone(),
        }
    }
}

#[derive(Clone, Copy)]
enum StagePass {
    Inner,
    Feed,
    Main { wire: WireView, coverage: bool, additive: bool },
}

struct Mesh {
    #[cfg(target_os = "macos")]
    triangles: Option<gpu::BindGroup>,
    skin: Option<skin::Resident>,
    rays: Option<ray::Tree>,
    ray_ready: bool,
    occlusion: gpu::Buffer,
    gpu_pose: bool,
    surface: SurfaceOptions,
    edge_unit: f32,
    accessory: bool,
    has_screen: bool,
    material_override: bool,
    mmd_lighting: bool,
    fx_owner: bool,
    accessory_shadow_off: bool,
    x_upload: Option<((Vec3, Quat, f32), f32)>,
    vertices: Vec<Vertex>,
    original_uv: Vec<SurfaceVertex>,
    surface_buffer: gpu::Buffer,
    uv_morphed: bool,
    vertex_buffer: gpu::Buffer,
    indices: gpu::Buffer,
    wire: Option<gpu::Buffer>,
    parts: Vec<Part>,
    ground_shadow: bool,
    stroke_origin: gpu::Buffer,
    last_stroke_origin: [f32; 4],
    ground_patch: Option<GroundPatch>,
}

impl Mesh {
    fn bind_vertices(&self, pass: &mut gpu::RenderPass<'_>) {
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.surface_buffer.slice(..));
        pass.set_vertex_buffer(2, self.occlusion.slice(..));
    }
}

struct MultisampleViews {
    color: gpu::TextureView,
    depth: gpu::TextureView,
    resolve_group: std::sync::OnceLock<gpu::BindGroup>,
}

struct Target {
    float_scene: Option<resolve::FloatScene>,
    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    monitor_depth: std::sync::OnceLock<maps::MonitorDepth>,
    frame_buffer: gpu::Buffer,
    frame_group: gpu::BindGroup,
    msaa: Option<MultisampleViews>,
    depth: gpu::TextureView,
    resolved: gpu::Texture,
    resolved_view: gpu::TextureView,
}

struct Output {
    post: std::sync::OnceLock<composite::Targets>,
    target: Target,
    extent: gpu::Extent3d,
    scale: u32,
    reduction: Option<resolve::Reduction>,
    staging: gpu::Buffer,
    pitch: u32,
}

// GPU exports use final-output camera and post-processing rules, but
// leave the result on the device just like the interactive viewport.
#[derive(Clone, Copy, PartialEq)]
enum Destination { Preview, Readback, Shared }

struct SubmittedFrame {
    rendered: gpu::SubmissionIndex,
    extent: gpu::Extent3d,
    pitch: u32,
    fix_alpha: bool,
}

/// A capture owns its staging buffer, never the interactive renderer.
pub(crate) struct CaptureReadback {
    frame: SubmittedFrame,
    device: gpu::Device,
    staging: gpu::Buffer,
    matte: bool,
}

impl CaptureReadback {
    pub(crate) fn pixels(self) -> Result<Vec<u8>> {
        let mut pixels = self.frame.read(&self.device, &self.staging, None)?;
        if self.matte {
            expand_matte(&mut pixels);
        }
        Ok(pixels)
    }
}

fn expand_matte(pixels: &mut [u8]) {
    for p in pixels.chunks_exact_mut(4) {
        let a = p[2];
        p.fill(a);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct UploadSettings {
    samples: u32,
    mipmaps: bool,
    capture_aspect: Option<f32>,
    screen_mode: i32,
}

const TEXTURE_BUDGET: usize = 512 << 20;
const IMAGE_BUDGET: usize = 256 << 20;

// Identical model images can have different paths. Keep their bindings and
// reload semantics separate, but charge the resident GPU allocation once.
#[derive(Clone)]
struct PaintIndex {
    by_content: HashMap<(image::ImageFormat, [u8; 32]), PaintImage>,
    max_bytes: usize,
    overflow: bool,
}

impl PaintIndex {
    fn new(max_bytes: usize) -> Self {
        Self { by_content: HashMap::new(), max_bytes, overflow: false }
    }
}

// The raster and ray passes must agree about cutouts, including after
// an asynchronous texture reload. Retain only a handle and the alpha test.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PaintImage {
    view: gpu::TextureView,
    has_alpha: bool,
}
fn paint_view<'a>(image: Option<&'a PaintImage>, white: &'a gpu::TextureView) -> &'a gpu::TextureView {
    image.map_or(white, |image| &image.view)
}

// Every accepted upload installs a new Arc. Its identity distinguishes
// scenes even when they have the same actor count and use the same device.
#[derive(Clone)]
struct SceneTextures {
    images: HashMap<PathBuf, Option<PaintImage>>,
    paints: PaintIndex,
    // A toon may also be referenced by a model as a local texture. Only
    // reclaim entries and decoded-byte budgets owned solely by the folder.
    shared_only: HashMap<PathBuf, usize>,
    remaining: usize,
    white: gpu::TextureView,
    ramps: toon::Ramps,
    settings: UploadSettings,
    shared_toon: ToonSource,
}

#[derive(Clone)]
struct AppendTarget {
    count: usize,
    textures: Option<Arc<SceneTextures>>,
    screen: Option<ScreenViews>,
}

/// An owned snapshot of the handles needed to create scene resources.
/// No model buffers, frame targets, pipelines or CPU vertex arrays are copied.
pub(crate) struct Uploader {
    #[cfg(target_os = "macos")]
    triangle_layout: gpu::BindGroupLayout,
    skin: Option<skin::Pipeline>,
    generation: Arc<()>,
    append: Option<AppendTarget>,
    device: gpu::Device,
    queue: gpu::Queue,
    frame_layout: gpu::BindGroupLayout,
    material_layout: gpu::BindGroupLayout,
    sampler: gpu::Sampler,
    settings: UploadSettings,
    staged: Option<Arc<ModelImages>>,
    defer_images: bool,
}

pub(crate) struct Uploaded {
    generation: Arc<()>,
    append: Option<AppendTarget>,
    device: gpu::Device,
    textures: Arc<SceneTextures>,
    texture_counts: (usize, usize),
    meshes: Vec<Mesh>,
    screen: Option<Screens>,
}

pub(crate) struct ToonRequest {
    uploader: Uploader,
    base: Arc<SceneTextures>,
    screen: Option<ScreenViews>,
    parts: Vec<ToonPart>,
}

// A preview opened without mipmaps retains neither CPU pixels nor spare GPU
// levels. Only the first request for filtered sampling needs new image views.
pub(crate) struct MipmapRequest {
    uploader: Uploader,
    base: Arc<SceneTextures>,
    screen: Option<ScreenViews>,
    parts: Vec<PaintPart>,
}

struct PaintPart {
    mesh: usize,
    part: usize,
    constants: gpu::Buffer,
    stroke_origin: gpu::Buffer,
    source: Option<PathBuf>,
    sphere: Option<PathBuf>,
    toon: Option<PathBuf>,
    shared_toon: u8,
    white_toon_fallback: bool,
    sphere_mode: f32,
    monitor: bool,
}

pub(crate) struct MipmapUpdate {
    base: Arc<SceneTextures>,
    result: Result<ToonUpdate>,
}

struct ToonPart {
    mesh: usize,
    part: usize,
    index: u8,
    constants: gpu::Buffer,
    stroke_origin: gpu::Buffer,
    source: Option<PaintImage>,
    sphere: gpu::TextureView,
    monitor: bool,
}

pub(crate) struct ToonUpdate {
    base: Arc<SceneTextures>,
    textures: Arc<SceneTextures>,
    counts: (usize, usize),
    parts: Vec<ToonBinding>,
}

struct ToonBinding {
    mesh: usize,
    part: usize,
    material: gpu::BindGroup,
    paint: Option<PaintImage>,
    ramp_view: gpu::TextureView,
    sphere_view: gpu::TextureView,
    screen: Option<ScreenBindings>,
    enabled: bool,
    sphere_mode: Option<f32>,
}

fn sphere_mode(mat: &crate::model::Material, monitor: bool, loaded: bool) -> f32 {
    if monitor { -1. } else if !loaded { 0. } else if mat.sphere_mode == 3 { 3. }
    else if mat.sphere_add { 2. } else { 1. }
}

fn shared_path(dir: Option<&Path>, slot: u8) -> Option<PathBuf> {
    dir.filter(|_| slot < 10)
        .map(|dir| dir.join(format!("toon{:02}.bmp", slot + 1)))
}

fn texture_counts(images: &HashMap<PathBuf, Option<PaintImage>>) -> (usize, usize) {
    let loaded = images.values().filter(|v| v.is_some()).count();
    // A virtual screen does not require a physical screen.bmp.
    let missing = images
        .iter()
        .filter(|(p, v)| {
            v.is_none()
                && !p
                    .file_name()
                    .is_some_and(|s| s.eq_ignore_ascii_case("screen.bmp"))
        })
        .count();
    (loaded, missing)
}

impl MipmapRequest {
    pub(crate) fn prepare(self) -> MipmapUpdate {
        let result = self.build(false);
        self.uploader.queue.submit([]);
        MipmapUpdate { base: self.base, result }
    }

    pub(crate) fn reload(self) -> Result<ToonUpdate> {
        let result = self.build(true);
        self.uploader.queue.submit([]);
        result
    }

    fn build(&self, retry_missing: bool) -> Result<ToonUpdate> {
        let mut next = (*self.base).clone();
        next.settings.mipmaps = self.uploader.settings.mipmaps;
        next.remaining = TEXTURE_BUDGET;
        next.paints.by_content.clear();
        let mut last_submit = next.remaining;
        // Reserve space for the working set before retrying missing images.
        // A half-written replacement must never blank a working material.
        for (path, view) in &mut next.images {
            if view.is_none() {
                continue;
            }
            let before = next.remaining;
            let index = (!next.shared_only.contains_key(path)).then_some(&mut next.paints);
            *view = Some(self.uploader.load_paint(path, &mut next.remaining, index)
                .with_context(|| format!("テクスチャを再読み込みできません: {}", path.display()))?);
            if let Some(bytes) = next.shared_only.get_mut(path) {
                *bytes = before - next.remaining;
            }
            if last_submit - next.remaining >= 32 << 20 {
                self.uploader.queue.submit([]);
                last_submit = next.remaining;
            }
        }
        if retry_missing {
            for (path, view) in &mut next.images {
                if view.is_some() { continue; }
                let before = next.remaining;
                let index = (!next.shared_only.contains_key(path)).then_some(&mut next.paints);
                *view = self.uploader.load_paint(path, &mut next.remaining, index);
                if let Some(cost) = next.shared_only.get_mut(path) {
                    *cost = before - next.remaining;
                }
                if last_submit - next.remaining >= 32 << 20 {
                    self.uploader.queue.submit([]);
                    last_submit = next.remaining;
                }
            }
        }
        ensure!(!next.paints.overflow, "テクスチャがメモリに収まりません");
        self.bind(next)
    }

    fn bind(&self, mut next: SceneTextures) -> Result<ToonUpdate> {
        let loaded = |path: &PathBuf| next.images.get(path).is_some_and(Option::is_some);
        let image = |path: &Option<PathBuf>| {
            paint_view(path.as_ref().and_then(|p| next.images.get(p)?.as_ref()), &next.white)
        };
        let mut parts = Vec::with_capacity(self.parts.len());
        for p in &self.parts {
            let toon = p.toon.as_ref().and_then(|path| next.images.get(path)?.clone())
                .or_else(|| {
                    let path = shared_path(next.shared_toon.folder(), p.shared_toon)?;
                    next.images.get(&path)?.clone()
                })
                .or_else(|| next.ramps.fallback(&self.uploader, &next.shared_toon, p.shared_toon, &next.white));
            let ramp_view = paint_view(toon.as_ref(), &next.white);
            let (material, screen) = self.uploader.bind_material(
                &p.constants,
                &p.stroke_origin,
                image(&p.source),
                image(&p.sphere),
                ramp_view,
                self.screen.as_ref().filter(|_| p.monitor),
            );
            parts.push(ToonBinding {
                mesh: p.mesh,
                part: p.part,
                material,
                paint: p.source.as_ref().and_then(|path| next.images.get(path)?.clone()),
                ramp_view: ramp_view.clone(),
                sphere_view: image(&p.sphere).clone(),
                screen,
                enabled: p.white_toon_fallback || toon.is_some(),
                sphere_mode: Some(if p.monitor || p.sphere.as_ref().is_some_and(loaded) { p.sphere_mode } else { 0. }),
            });
        }
        Ok(ToonUpdate {
            base: self.base.clone(),
            counts: texture_counts(&next.images),
            textures: Arc::new(next),
            parts,
        })
    }
}

impl ToonRequest {
    pub(crate) fn prepare(self, source: ToonSource) -> Result<ToonUpdate> {
        // Clone cheap handles here, away from the editor. Drop the old
        // folder's exclusive entries, including cached misses, before loading.
        let mut next = (*self.base).clone();
        for (path, cost) in next.shared_only.drain() {
            next.images.remove(&path);
            next.remaining += cost;
        }
        next.shared_toon = source;
        let mut parts = Vec::with_capacity(self.parts.len());
        for p in self.parts {
            let toon = shared_path(next.shared_toon.folder(), p.index).and_then(|path| {
                next.images
                    .entry(path.clone())
                    .or_insert_with(|| {
                        let before = next.remaining;
                        let view = self.uploader.load_paint(&path, &mut next.remaining, None);
                        next.shared_only.insert(path, before - next.remaining);
                        view
                    })
                    .clone()
            }).or_else(|| next.ramps.fallback(&self.uploader, &next.shared_toon, p.index, &next.white));
            let monitor = if p.monitor {
                Some(
                    self.screen
                        .as_ref()
                        .context("スクリーンの描画先がありません")?,
                )
            } else {
                None
            };
            let (material, screen) = self.uploader.bind_material(
                &p.constants,
                &p.stroke_origin,
                paint_view(p.source.as_ref(), &next.white),
                &p.sphere,
                paint_view(toon.as_ref(), &next.white),
                monitor,
            );
            parts.push(ToonBinding {
                mesh: p.mesh,
                part: p.part,
                material,
                paint: p.source,
                ramp_view: paint_view(toon.as_ref(), &next.white).clone(),
                sphere_view: p.sphere,
                screen,
                enabled: toon.is_some(),
                sphere_mode: None,
            });
        }
        self.uploader.queue.submit([]);
        Ok(ToonUpdate {
            base: self.base,
            counts: texture_counts(&next.images),
            textures: Arc::new(next),
            parts,
        })
    }
}

#[test]
#[ignore = "requires a GPU and a scene with visible textured materials"]
fn resident_uv_stream_restores_after_morph() -> Result<()> {
    let path = PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").context("M3WE_TEST_SCENE")?);
    let mut doc = crate::edit::Document::open(&path)?;
    let at = doc.scene.end.min(60) as f32;
    let mut poses = doc.evaluated(at, false);
    let camera = doc.projected_output(&poses, at);
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.style = doc.output.style.clone();
    gpu.surfaces.clone_from(&doc.output.surfaces);
    gpu.upload(&doc.scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>())?;
    let before = gpu.draw(&poses, &camera, 512, 384)?;
    let original: Vec<_> = poses.iter_mut().map(|p| {
        let saved = (std::mem::take(&mut p.uvs), std::mem::take(&mut p.extra_uvs));
        p.uvs.resize(p.positions.len(), glam::Vec2::ZERO);
        p.extra_uvs.resize(p.positions.len(), glam::Vec2::ONE);
        saved
    }).collect();
    assert!(before != gpu.draw(&poses, &camera, 512, 384)?);
    for (p, (uv, extra)) in poses.iter_mut().zip(original) {
        p.uvs = uv;
        p.extra_uvs = extra;
    }
    assert!(before == gpu.draw(&poses, &camera, 512, 384)?);
    Ok(())
}

#[test]
#[ignore = "requires a GPU and a local textured scene"]
fn preview_quality_keeps_meshes_and_matches_a_fresh_renderer() -> Result<()> {
    let path = PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").context("M3WE_TEST_SCENE")?);
    let mut doc = crate::edit::Document::open(&path)?;
    let at = doc.frame as f32;
    let poses = doc.evaluated(at, false);
    let camera = doc.projected_output(&poses, at);
    let models = doc.scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>();
    let setup = |quality| -> Result<Renderer> {
        let mut r = Renderer::for_preview(quality)?;
        r.shared_toon = doc.output.toon_source();
        r.style = doc.output.style.clone();
        r.draw_order.clone_from(&doc.scene.draw_order);
        r.surfaces.clone_from(&doc.output.surfaces);
        r.upload(&models)?;
        Ok(r)
    };
    let render = |gpu: &mut Renderer| gpu.draw_pass(&poses, &camera, 512, 384, None, true);
    let mut gpu = setup(LiveQuality::default())?;
    let before = render(&mut gpu)?;
    let monitor = gpu.draw_monitor(&poses, &camera, 320, 240, true)?;
    let buffers = gpu.meshes.iter().map(|m| (m.vertex_buffer.clone(), m.indices.clone())).collect::<Vec<_>>();
    let textures = gpu.textures.as_ref().unwrap().images.clone();
    let samples = gpu.samples;
    let original = gpu.pipelines.clone();
    let screen = gpu.has_screen();
    assert!(gpu.set_live_filter(LiveFilter::BaseLevel));
    let base = render(&mut gpu)?;
    let mut fresh = setup(LiveQuality { msaa: true, filter: LiveFilter::BaseLevel })?;
    assert!(base == render(&mut fresh)?, "base-level sampling changed");
    let cold_buffers = fresh.meshes.iter()
        .map(|m| (m.vertex_buffer.clone(), m.indices.clone())).collect::<Vec<_>>();
    assert!(!fresh.live_mipmaps);
    if fresh.texture_counts.0 > 0 {
        assert!(!fresh.set_live_filter(LiveFilter::Trilinear));
        let request = fresh.mipmap_request(&models).unwrap();
        let worker = std::thread::spawn(move || request.prepare());
        assert!(base == render(&mut fresh)?, "preview changed before mipmaps were accepted");
        assert!(fresh.accept_mipmaps(worker.join().unwrap(), LiveFilter::Trilinear)?);
    } else {
        assert!(fresh.set_live_filter(LiveFilter::Trilinear));
    }
    assert!(before == render(&mut fresh)?, "cold mipmap upgrade differs from trilinear preview");
    assert!(monitor == fresh.draw_monitor(&poses, &camera, 320, 240, true)?, "cold monitor differs");
    assert!(fresh.mipmap_request(&models).is_none());
    assert_eq!(fresh.meshes.len(), cold_buffers.len());
    for (mesh, (vertices, indices)) in fresh.meshes.iter().zip(cold_buffers) {
        assert_eq!(mesh.vertex_buffer, vertices);
        assert_eq!(mesh.indices, indices);
    }
    drop(fresh);
    assert!(gpu.set_live_filter(LiveFilter::Anisotropic));
    if let Some(request) = gpu.msaa_change(false) {
        let update = std::thread::spawn(move || request.prepare()).join().unwrap();
        assert!(gpu.accept_msaa(update));
    }
    let switched = render(&mut gpu)?;
    let mut fresh = setup(LiveQuality { msaa: false, filter: LiveFilter::Anisotropic })?;
    assert!(switched == render(&mut fresh)?, "live switch differs from cold renderer");
    if let Some(request) = gpu.msaa_change(true) {
        let update = request.prepare();
        assert!(Arc::ptr_eq(&original, &update.pipelines));
        assert!(!fresh.accept_msaa(gpu.msaa_change(true).unwrap().prepare()));
        assert!(gpu.accept_msaa(update));
    }
    assert!(gpu.set_live_filter(LiveFilter::Trilinear));
    assert_eq!(gpu.samples, samples);
    assert!(before == render(&mut gpu)?, "restored preview differs");
    assert!(monitor == gpu.draw_monitor(&poses, &camera, 320, 240, true)?, "restored monitor differs");
    assert_eq!(gpu.textures.as_ref().unwrap().images, textures);
    assert_eq!(gpu.meshes.len(), buffers.len());
    for (mesh, (vertices, indices)) in gpu.meshes.iter().zip(buffers) {
        assert_eq!(mesh.vertex_buffer, vertices);
        assert_eq!(mesh.indices, indices);
    }
    println!("{} / {at} F / {} actors / {} textures / {samples} samples / screen={screen}", gpu.adapter_name, models.len(), textures.len());
    Ok(())
}

#[test]
#[ignore = "requires a preview GPU"]
fn mmd_accessory_faces_match_color_and_depth_on_style_change() -> Result<()> {
    let mut scene = crate::test_scene::scene();
    let sheet = &mut scene.actors[0].model;
    sheet.path = "panel.x".into();
    for m in &mut sheet.materials {
        m.edge = false;
        m.diffuse.w = 0.5;
    }
    let mut gpu = Renderer::new()?;
    gpu.style.edges = false;
    gpu.style.ground = false;
    gpu.style.transparent = true;
    gpu.upload(&[sheet])?;
    let poses = crate::scene::pose(&scene, 0.);
    let mut camera = Camera { target: Vec3::Y * 7., distance: -20., ..Default::default() };
    let pixel = 64 * 128 + 68;
    // MMD culls the rear even for translucent X files. Other looks retain
    // the two-sided preview, including when reusing the same uploaded mesh.
    for (look, yaw, visible) in [
        (Look::Mmd, 0., true),
        (Look::Mmd, std::f32::consts::PI, false),
        (Look::Soft, std::f32::consts::PI, true),
        (Look::Mmd, std::f32::consts::PI, false),
    ] {
        gpu.style.look = look;
        camera.rotation.y = yaw;
        let color = gpu.draw(&poses, &camera, 128, 128)?;
        let id = gpu.surface_map(&poses, 128, 128, 1)?[pixel][0];
        let depth = gpu.surface_map(&poses, 128, 128, 0)?[pixel][3];
        assert_eq!(color[pixel * 4 + 3] > 0, visible);
        assert_eq!(id > 0., visible);
        assert_eq!(depth > 0., visible);
    }
    Ok(())
}

#[test]
#[ignore = "requires a preview GPU"]
fn mmd_accessory_highlight_respects_gloss_and_style() -> Result<()> {
    let mut scene = crate::test_scene::scene();
    let model = &mut scene.actors[0].model;
    model.path = "test.x".into();
    for mat in &mut model.materials {
        mat.specular = Vec3::ONE;
        mat.power = 0.;
        mat.ambient = Vec3::ZERO;
        mat.diffuse = Vec3::splat(0.25).extend(0.8);
    }
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.style.ground = false;
    gpu.upload(&[model])?;
    let poses = crate::scene::pose(&scene, 0.);
    let camera = Camera { target: Vec3::Y * 6., ..Default::default() };
    let lit = gpu.draw(&poses, &camera, 224, 168)?;
    gpu.style.look = Look::Soft;
    let _ = gpu.draw(&poses, &camera, 224, 168)?;
    assert_eq!(gpu.meshes[0].parts[0].active[2], [0.; 4]);
    gpu.style.look = Look::Mmd;
    assert!(gpu.draw(&poses, &camera, 224, 168)? == lit);
    assert_eq!(gpu.meshes[0].parts[0].active[2], [0.1, 0.1, 0.1, 0.00001]);
    gpu.surfaces = vec![(0, SurfaceOptions { highlights: false, ..SurfaceOptions::for_actor(true) })];
    let unlit = gpu.draw(&poses, &camera, 224, 168)?;
    assert!(lit != unlit);
    for (a, b) in lit.chunks_exact(4).zip(unlit.chunks_exact(4)) {
        assert_eq!(a[3], b[3]);
        assert!(a[..3].iter().zip(b).all(|(&x, &y)| x.abs_diff(y) <= 26));
    }
    Ok(())
}

#[test]
#[ignore = "requires a preview GPU"]
fn mmd_material_color_keeps_diffuse_without_double_tinting() -> Result<()> {
    let scene = crate::test_scene::scene();
    let model = &scene.actors[0].model;
    let mut poses = crate::scene::pose(&scene, 0.);
    let camera = Camera { target: Vec3::Y * 6., ..Default::default() };
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.style.ground = false;
    gpu.upload(&[model])?;
    let original = gpu.draw(&poses, &camera, 224, 168)?;
    poses[0].materials = model.materials.clone();
    for mat in &mut poses[0].materials {
        mat.diffuse.x = 0.1;
        mat.diffuse.w = 0.7;
    }
    let diffuse = poses[0].materials.clone();
    for look in [Look::Mmd, Look::Soft, Look::Realistic, Look::Mmd] {
        gpu.style.look = look;
        poses[0].materials.clone_from(&diffuse);
        let dim = gpu.draw(&poses, &camera, 224, 168)?;
        for mat in &mut poses[0].materials {
            mat.tint_add = glam::Vec4::new(-0.8, -0.8, -0.5, 0.);
            mat.toon_tint.y = 0.2;
            mat.sphere_tint_add.z = -0.3;
        }
        let tinted = gpu.draw(&poses, &camera, 224, 168)?;
        assert_eq!(dim == tinted, look == Look::Mmd);
        if look == Look::Mmd { assert!(dim != original); }
    }
    poses[0].materials.clear();
    assert!(gpu.draw(&poses, &camera, 224, 168)? == original);
    Ok(())
}

#[test]
#[ignore = "requires a preview GPU"]
fn large_models_keep_all_images_in_either_order() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("M3WE-fit-{}", crate::project::guid()?));
    std::fs::create_dir(&dir)?;
    let a = dir.join("a.png");
    let b = dir.join("b.png");
    let small = dir.join("small.png");
    let image = |size, alpha| image::RgbaImage::from_pixel(size, size, image::Rgba([20, 90, 111, alpha]));
    image(16, 255).save(&a)?;
    image(16, 128).save(&b)?;
    image(4, 255).save(&small)?;
    let actor = |path: &PathBuf| {
        let mut m = Model::default();
        m.vertices.resize(3, Default::default());
        m.indices = vec![0, 1, 2];
        m.materials.push(crate::model::Material {
            count: 3, texture: Some(path.clone()), sphere: Some(small.clone()),
            ..Default::default()
        });
        m
    };
    let first = actor(&a);
    let second = actor(&b);
    let gpu = Renderer::for_preview(LiveQuality::default())?;
    let worker = gpu.uploader();
    for models in [[&first, &second], [&second, &first]] {
        let full = worker.fit_textures(&models, ToonSource::Off, 2112)?;
        assert_eq!(full.textures.remaining, 0);
        assert_eq!(full.texture_counts, (3, 0));
        let fit = worker.fit_textures(&models, ToonSource::Off, 1300)?;
        assert_eq!(fit.texture_counts, (3, 0));
        assert_eq!(fit.textures.remaining, 1300 - 2 * 8 * 8 * 4 - 4 * 4 * 4);
        assert!(!fit.textures.images[&a].as_ref().unwrap().has_alpha);
        assert!(fit.textures.images[&b].as_ref().unwrap().has_alpha);
    }
    worker.queue.submit([]);
    for path in [a, b, small] {
        std::fs::remove_file(path)?;
    }
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
#[ignore = "requires a preview GPU"]
fn texture_aliases_share_storage_until_one_image_changes() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("M3WE-alias-{}", crate::project::guid()?));
    std::fs::create_dir(&dir)?;
    let a = dir.join("a.png");
    let b = dir.join("b.png");
    let solid = |alpha| image::RgbaImage::from_pixel(4, 4, image::Rgba([32, 64, 128, alpha]));
    solid(255).save(&a)?;
    std::fs::copy(&a, &b)?;
    let mut model = Model::default();
    model.vertices.resize(3, Default::default());
    model.indices = vec![0, 1, 2];
    model.materials.push(crate::model::Material {
        count: 3, texture: Some(a.clone()), sphere: Some(b.clone()),
        ..Default::default()
    });
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.upload(&[&model])?;
    let check = |gpu: &Renderer, same: bool| {
        let textures = gpu.textures.as_ref().unwrap();
        let left = textures.images[&a].as_ref().unwrap();
        let right = textures.images[&b].as_ref().unwrap();
        assert_eq!(gpu.texture_counts, (2, 0));
        assert_eq!(left.view == right.view, same);
        assert!(!left.has_alpha);
        assert_eq!(right.has_alpha, !same);
        assert_eq!(TEXTURE_BUDGET - textures.remaining, if same { 64 } else { 128 });
    };
    check(&gpu, true);
    solid(128).save(&b)?;
    let split = gpu.reload_request(&[&model]).unwrap().reload()?;
    assert!(gpu.accept_toon(split));
    check(&gpu, false);
    std::fs::copy(&a, &b)?;
    let joined = gpu.reload_request(&[&model]).unwrap().reload()?;
    assert!(gpu.accept_toon(joined));
    check(&gpu, true);
    std::fs::remove_file(a)?;
    std::fs::remove_file(b)?;
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
#[ignore = "requires a preview GPU"]
fn texture_reload_keeps_geometry_and_rejects_partial_updates() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("M3WE-reload-{}", crate::project::guid()?));
    std::fs::create_dir(&dir)?;
    let paint = dir.join("paint.png");
    let extra = dir.join("sphere.png");
    let solid = |alpha| image::RgbaImage::from_pixel(4, 4, image::Rgba([64, 32, 128, alpha]));
    solid(255).save(&paint)?;
    let mut m = Model::default();
    m.vertices.resize(3, Default::default());
    m.indices = vec![0,1,2];
    m.materials.push(crate::model::Material {
        count: 3, texture: Some(paint.clone()), sphere: Some(extra.clone()), sphere_add: true,
        neutral_toon: true, ..Default::default()
    });
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.upload(&[&m])?;
    let initial = gpu.meshes[0].vertex_buffer.clone();
    let settings = gpu.upload_settings();
    assert_eq!(gpu.texture_counts, (1, 1));
    let stale = gpu.reload_request(&[&m]).unwrap().reload()?;
    solid(128).save(&paint)?;
    solid(255).save(&extra)?;
    let fresh = gpu.reload_request(&[&m]).unwrap().reload()?;
    assert!(gpu.accept_toon(fresh));
    assert!(!gpu.accept_toon(stale));
    assert_eq!(gpu.texture_counts, (2, 0));
    assert_eq!(initial, gpu.meshes[0].vertex_buffer);
    let part = &gpu.meshes[0].parts[0];
    assert!(part.paint.as_ref().unwrap().has_alpha);
    assert_eq!((part.original[1][3], part.original[8][0]), (2., 1.));
    assert!(gpu.upload_settings() == settings);
    let current = gpu.textures.clone().unwrap();
    std::fs::write(&paint, b"incomplete")?;
    assert!(gpu.reload_request(&[&m]).unwrap().reload().is_err());
    assert!(Arc::ptr_eq(&current, gpu.textures.as_ref().unwrap()));
    std::fs::remove_file(paint)?;
    std::fs::remove_file(extra)?;
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
#[ignore = "requires a GPU, a scene and a folder with standard toon BMPs"]
fn toon_rebind_keeps_existing_scene() -> Result<()> {
    let path = PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").unwrap());
    let dir = PathBuf::from(std::env::var_os("M3WE_TEST_TOON").unwrap());
    let (scene, _) = crate::project::open(&path)?;
    let index = (0..10)
        .find(|&i| shared_path(Some(&dir), i).unwrap().is_file())
        .context("toon01.bmp ～ toon10.bmp がありません")?;
    // Switching shared textures must not change a PMD material with no toon.
    let mut probe = Model::default();
    probe.vertices.resize(3, Default::default());
    probe.indices = vec![0, 1, 2, 0, 1, 2];
    probe.materials = vec![
        crate::model::Material {
            count: 3,
            ..Default::default()
        };
        2
    ];
    probe.materials[0].shared_toon = index;
    probe.materials[1].neutral_toon = true;
    let probe = probe.preview_copy();
    let mut models = scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>();
    models.push(&probe);
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.upload(&models)?;
    let textures = gpu.textures.clone().unwrap();
    let buffers = gpu
        .meshes
        .iter()
        .map(|m| (m.vertex_buffer.clone(), m.indices.clone()))
        .collect::<Vec<_>>();
    let initial = &gpu.meshes.last().unwrap().parts;
    let shared = initial[0].material.clone();
    let control = initial[1].material.clone();
    assert_eq!(initial[1].original[8][0], 1.);
    assert_eq!(initial[0].original[8][0], 1.);
    let fallback = initial[0].ramp_view.clone();
    let stale = gpu.toon_request(&models).unwrap().prepare(ToonSource::Off)?;
    let change = gpu.toon_request(&models).unwrap().prepare(ToonSource::Directory(dir))?;
    assert!(gpu.accept_toon(change));
    assert!(!gpu.accept_toon(stale));
    let parts = &gpu.meshes.last().unwrap().parts;
    assert_ne!(parts[0].material, shared);
    assert_ne!(parts[0].ramp_view, fallback);
    assert_eq!(parts[0].original[8][0], 1.);
    assert_eq!(parts[1].material, control);
    assert_eq!(parts[1].original[8][0], 1.);
    let restore = gpu.toon_request(&models).unwrap().prepare(ToonSource::Off)?;
    assert!(gpu.accept_toon(restore));
    assert_eq!(gpu.meshes.last().unwrap().parts[0].original[8][0], 0.);
    assert_eq!(gpu.meshes.last().unwrap().parts[1].original[8][0], 1.);
    let automatic = gpu.toon_request(&models).unwrap().prepare(ToonSource::Automatic)?;
    assert!(gpu.accept_toon(automatic));
    assert_eq!(gpu.meshes.last().unwrap().parts[0].ramp_view, fallback);
    let restored = gpu.textures.as_ref().unwrap();
    assert_eq!(restored.remaining, textures.remaining);
    assert_eq!(restored.images, textures.images);
    let reload = gpu.reload_request(&models).unwrap().reload()?;
    assert!(gpu.accept_toon(reload));
    assert_eq!(gpu.meshes.last().unwrap().parts[0].ramp_view, fallback);
    for (mesh, (vertices, indices)) in gpu.meshes.iter().zip(buffers) {
        assert_eq!(mesh.vertex_buffer, vertices);
        assert_eq!(mesh.indices, indices);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn memory_adapter(device: &gpu::Device, _: &gpu::Adapter) -> Option<metal::Device> {
    // SAFETY: retain the same Metal device as the preview. No driver state
    // is changed and the borrowed HAL handle stays inside this callback.
    unsafe {
        device.as_hal::<gpu::hal::api::Metal, _, _>(|hal| {
            Some(hal?.raw_device().lock().clone())
        })
    }
}

#[cfg(windows)]
fn memory_adapter(
    device: &gpu::Device,
    adapter: &gpu::Adapter,
) -> Option<windows::Win32::Graphics::Dxgi::IDXGIAdapter3> {
    use windows::{
        Win32::{
            Foundation::LUID,
            Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory4},
        },
        core::Interface,
    };
    let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory4>().ok()? };
    // Only copy the adapter identifier while wgpu holds its device lock.
    if let Some(id) = unsafe {
        device.as_hal::<gpu::hal::api::Dx12, _, _>(|d| d.map(|d| d.raw_device().GetAdapterLuid()))
    } {
        let luid = LUID { LowPart: id.LowPart, HighPart: id.HighPart };
        return unsafe { factory.EnumAdapterByLuid(luid).ok() };
    }
    // Other backends may not expose a LUID. Never guess between identical GPUs.
    let info = adapter.get_info();
    let mut matched = None;
    for index in 0.. {
        let Ok(candidate) = (unsafe { factory.EnumAdapters1(index) }) else { break };
        let desc = unsafe { candidate.GetDesc1().ok()? };
        if (desc.VendorId, desc.DeviceId) == (info.vendor, info.device) {
            if matched.is_some() {
                return None;
            }
            matched = Some(candidate.cast().ok()?);
        }
    }
    matched
}

fn has_tab_headroom(budget: u64, usage: u64, incoming: u64) -> bool {
    // Leave space for staging buffers, resized targets and a changing OS budget.
    budget.saturating_sub(usage).saturating_sub(incoming) >= (budget / 8).max(128 << 20)
}

#[test]
fn tab_headroom_reserves_staging_space_and_rejects_over_budget() {
    let mib = 1 << 20;
    assert!(has_tab_headroom(4096 * mib, 2560 * mib, 1024 * mib));
    assert!(!has_tab_headroom(4096 * mib, 2561 * mib, 1024 * mib));
    assert!(!has_tab_headroom(512 * mib, 385 * mib, 0));
    assert!(!has_tab_headroom(512 * mib, 600 * mib, 0));
    assert!(!has_tab_headroom(0, 0, 0));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
#[ignore = "requires a local scene and a GPU with room for one additional tab"]
fn tab_preview_reuses_meshes_and_reuploads_when_budget_is_unknown() -> Result<()> {
    let path = PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").context("M3WE_TEST_SCENE")?);
    let mut doc = crate::edit::Document::open(&path)?;
    let at = doc.frame as f32;
    let poses = doc.evaluated(at, false);
    let camera = doc.projected_output(&poses, at);
    let models = doc.scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>();
    let mut gpu = Renderer::for_preview(LiveQuality::default())?;
    gpu.shared_toon = doc.output.toon_source();
    gpu.style = doc.output.style.clone();
    gpu.draw_order.clone_from(&doc.scene.draw_order);
    gpu.surfaces.clone_from(&doc.output.surfaces);
    gpu.upload(&models)?;
    let render = |gpu: &mut Renderer| gpu.draw_pass(&poses, &camera, 512, 384, None, true);
    let before = render(&mut gpu)?;
    let device = gpu.device.clone();
    let original = gpu.meshes[0].vertex_buffer.clone();
    let toon = &doc.output.toon_source();
    let (a, b) = ((1, 0), (2, 0));
    ensure!(gpu.tab_headroom(0), "前のタブを保持する描画メモリの余裕がありません");
    assert!(!gpu.switch_tab(Some(a), b, &ToonSource::Automatic));
    assert!(gpu.meshes.is_empty());
    let other = crate::test_scene::scene();
    gpu.upload(&[&other.actors[0].model])?;
    assert!(gpu.switch_tab(Some(b), a, toon));
    assert_eq!(gpu.meshes[0].vertex_buffer, original);
    assert!(render(&mut gpu)? == before);
    assert!(gpu.has_cached_tab(b.0));
    let budget = gpu.preview_budget();
    gpu.limit_preview_cache(true, budget);
    assert!(!gpu.has_cached_tab(b.0));
    assert!(!gpu.tab_headroom(0));
    assert!(render(&mut gpu)? == before);
    gpu.limit_preview_cache(false, budget);
    assert!(!gpu.switch_tab(Some(a), (b.0, 1), &ToonSource::Automatic));
    assert!(gpu.switch_tab(None, a, toon));
    gpu.memory_adapter = None;
    assert!(!gpu.switch_tab(Some(a), b, &ToonSource::Automatic));
    assert!(gpu.previous_tab.is_none());
    assert!(!gpu.switch_tab(None, a, toon));
    let uploader = gpu.tab_uploader(&models);
    let data = std::thread::scope(|scope| {
        scope.spawn(|| uploader.prepare(&models, toon.clone())).join().unwrap()
    })?;
    assert!(gpu.accept_upload(data));
    assert_eq!(gpu.device, device);
    assert_ne!(gpu.meshes[0].vertex_buffer, original);
    assert!(render(&mut gpu)? == before);
    Ok(())
}

/// Wall-clock milestones for --benchmark and --ui-bench only. Waiting for
/// the GPU includes any queued work; these are not GPU timestamp queries.
#[derive(Default)]
pub(crate) struct DrawTiming {
    count: u64,
    pub(crate) longest: std::time::Duration,
    prepare: std::time::Duration,
    encode: std::time::Duration,
    submit: std::time::Duration,
    wait: std::time::Duration,
    copy: std::time::Duration,
    compose: std::time::Duration,
    presented: u64,
    sync_draw: bool,
    join: std::time::Duration,
    checks: Vec<(f32, String)>,
}

impl DrawTiming {
    pub(crate) fn record_present(
        &mut self, frame: f32, pixels: Option<&[u8]>,
        waiting: std::time::Duration, sync: bool,
    ) {
        self.presented += 1;
        self.join += waiting;
        self.sync_draw = sync;
        // Compare completed preview pixels at common timeline positions.
        // Only the benchmark reads these bytes, never normal playback.
        if self.checks.len() < 32 && frame % 30. == 0.
            && let Some(bytes) = pixels
        {
            use std::hash::{DefaultHasher, Hasher};
            let mut hash = DefaultHasher::new();
            hash.write(bytes);
            self.checks.push((frame, format!("{:016x}", hash.finish())));
        }
    }

    /// Cumulative elapsed and readback wait, including any monitor passes.
    pub(crate) fn totals_ms(&self) -> (f64, f64) {
        let total = self.prepare + self.encode + self.submit + self.wait + self.copy + self.compose;
        (total.as_secs_f64() * 1000., self.wait.as_secs_f64() * 1000.)
    }

    pub(crate) fn report(&self) -> serde_json::Value {
        let mean = |duration: std::time::Duration| {
            duration.as_secs_f64() * 1000. / self.count.max(1) as f64
        };
        serde_json::json!({
            "passes": self.count, "prepare_ms": mean(self.prepare), "encode_ms": mean(self.encode),
            "submit_ms": mean(self.submit), "wait_for_map_ms": mean(self.wait),
            "copy_ms": mean(self.copy), "postprocess_ms": mean(self.compose),
            "presented": self.presented, "sync_draw": self.sync_draw,
            "paint_wait_ms": self.join.as_secs_f64() * 1000. / self.presented.max(1) as f64,
            "pixel_checks": self.checks,
        })
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq,Default)]
pub(crate) enum ShadowCasters {
    #[default] All,
    Stage,
    Model(usize),
}
impl ShadowCasters {
    fn includes(self,i:usize,m:&Mesh)->bool{
        match self {
            Self::All=>true,
            Self::Model(id)=>id==i,
            Self::Stage=>m.accessory||m.parts.first().is_some_and(|p|p.active[3][0]<0.),
        }
    }
}
/// The first MME scene draw can feed a display target, a linear target or
/// a float target. Resolve in the requested domain before any post passes.
pub(crate) struct SceneInput {
    pub clear: gpu::Color,
    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    pub overlays: Vec<crate::mme_portable::MonitorDraw>,
    pub display_msaa: bool,
    pub floating: bool,
}
pub struct Renderer {
    instance: gpu::Instance,
    adapter: gpu::Adapter,
    pub(crate) timing: Option<DrawTiming>,
    pub(crate) adapter_time: std::time::Duration,
    pub(crate) device_time: std::time::Duration,
    pub(crate) backend: gpu::Backend,
    pub(crate) gpu_reduction: bool,
    link_pipeline: Arc<link::Conversions>,
    skin: Option<skin::Pipeline>,
    pub(crate) graph_counts:graph::Counts,
    hardware:dxr::State,
    pub(crate) adapter_name: String,
    pub style: Style,
    // Only for the main color render. The link, matte and overlay stages
    // must not clear to a postprocess target's color on a later request.
    pub(crate) scene_clear: Option<SceneInput>,
    /// Unique files resolved by the last successful model upload.
    pub(crate) texture_counts: (usize, usize),
    /// Output aspect of the offscreen camera feed. The live viewport uses
    /// smaller fixed targets, independent of the editor's overscan.
    pub(crate) capture_aspect: Option<f32>,
    pub surfaces: Vec<(usize, SurfaceOptions)>,
    /// Model IDs stay fixed. Only the order of draw calls changes.
    pub draw_order: Vec<usize>,
    draw_indices: Vec<usize>,
    draw_seen: Vec<bool>,
    /// Shared across meshes. Queue::write_buffer copies the supplied slice.
    surface_scratch: Vec<SurfaceVertex>,
    pub(crate) shared_toon: ToonSource,
    #[cfg(target_os = "macos")]
    memory_adapter: Option<metal::Device>,
    #[cfg(windows)]
    memory_adapter: Option<windows::Win32::Graphics::Dxgi::IDXGIAdapter3>,
    previous_tab: Option<((u64, u64), Uploaded)>,
    limit_cache: bool,
    matte: Option<([usize; 3], bool)>,
    // One visibility/depth pass can cover three shadow receivers. Its
    // channels contain shadow coverage, independent of albedo and outlines.
    shadow_channels: Option<[f32; 3]>,
    shadow_casters: ShadowCasters,
    pub(crate) post: composite::State,
    maps: Option<maps::Pass>,
    samples: u32,
    live_filter: Option<LiveFilter>,
    live_mipmaps: bool,
    anisotropy_supported: bool,
    generation: Arc<()>,
    textures: Option<Arc<SceneTextures>>,
    device: gpu::Device,
    queue: gpu::Queue,
    frame_layout: gpu::BindGroupLayout,
    screen: Option<Screens>,
    material_layout: gpu::BindGroupLayout,
    sampler: gpu::Sampler,
    msaa_supported: bool,
    pipeline_source: Arc<PipelineSource>,
    pipelines: Arc<StagePipelines>,
    alternate: Option<Arc<StagePipelines>>,
    shadow_layout: gpu::BindGroupLayout,
    shadows: ShadowMaps,
    floor_shader: gpu::ShaderModule,
    floor: Option<ModernGround>,
    meshes: Vec<Mesh>,
    output: Option<Output>,
    monitor_output: Option<Output>,
}

struct StagePipelines {
    solid: gpu::RenderPipeline,
    two_sided: gpu::RenderPipeline,
    additive: gpu::RenderPipeline,
    additive_inward: gpu::RenderPipeline,
    additive_open: gpu::RenderPipeline,
    wireframe: gpu::RenderPipeline,
    ink: gpu::RenderPipeline,
    ink_contour: gpu::RenderPipeline,
    shadow: gpu::RenderPipeline,
    ray_floor: gpu::RenderPipeline,
    caster: gpu::RenderPipeline,
    mmd_caster: gpu::RenderPipeline,
    far_caster: gpu::RenderPipeline,
}

struct PipelineSource {
    #[cfg(target_os = "macos")]
    triangle_layout: triangle::Layout,
    device: gpu::Device,
    layout: gpu::PipelineLayout,
    cast_layout: gpu::PipelineLayout,
    shader: gpu::ShaderModule,
    edge_resolve: std::sync::OnceLock<gpu::RenderPipeline>,
    float_pipelines: [std::sync::OnceLock<StagePipelines>; 2],
}

impl PipelineSource {
    fn build(&self, samples: u32) -> StagePipelines {
        self.build_for(samples, COLOR)
    }
    fn build_for(&self, samples: u32, format: gpu::TextureFormat) -> StagePipelines {
        let Self { device, layout, cast_layout, shader, .. } = self;
        let pipeline = |vs: &str, fs: &str, cull_mode, marked: bool, additive: bool| {
            let ground = marked && !additive;
            let depth_only = matches!(vs, "cast_shadow" | "cast_distant");
            let mut blend = gpu::BlendState::ALPHA_BLENDING;
            if additive {
                blend.color.dst_factor = gpu::BlendFactor::One;
            }
            let targets = [Some(gpu::ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: gpu::ColorWrites::ALL,
            })];
            let stencil = if marked {
                let face = gpu::StencilFaceState {
                    compare: if additive {
                        gpu::CompareFunction::NotEqual
                    } else {
                        gpu::CompareFunction::Equal
                    },
                    pass_op: if additive {
                        gpu::StencilOperation::Replace
                    } else {
                        gpu::StencilOperation::IncrementClamp
                    },
                    ..Default::default()
                };
                gpu::StencilState {
                    front: face,
                    back: face,
                    read_mask: 0xff,
                    write_mask: 0xff,
                }
            } else {
                Default::default()
            };
            #[cfg(target_os = "macos")]
            let (layout, fs) = if samples == 1 && fs == "shade" {
                (&self.triangle_layout.stage, "single_surface")
            } else {
                (layout, fs)
            };
            device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(if depth_only { cast_layout } else { layout }),
                vertex: gpu::VertexState {
                    module: shader,
                    entry_point: Some(vs),
                    buffers: match vs {
                        "atlas_vertex" => &[],
                        _ => &Vertex::LAYOUT,
                    },
                    compilation_options: Default::default(),
                },
                fragment: Some(gpu::FragmentState {
                    module: shader,
                    entry_point: Some(fs),
                    targets: if depth_only { &[] } else { &targets },
                    compilation_options: Default::default(),
                }),
                primitive: gpu::PrimitiveState {
                    topology: if fs == "wire" {
                        gpu::PrimitiveTopology::LineList
                    } else {
                        gpu::PrimitiveTopology::TriangleList
                    },
                    front_face: gpu::FrontFace::Cw,
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: Some(gpu::DepthStencilState {
                    format: if depth_only { SHADOW_FORMAT } else { DEPTH },
                    depth_write_enabled: !ground && !additive,
                    // The wire fragment writes the near depth. Strict comparison
                    // gives each covered sample a single blend even at shared edges.
                    depth_compare: if fs == "wire" {
                        gpu::CompareFunction::Less
                    } else {
                        gpu::CompareFunction::LessEqual
                    },
                    stencil,
                    bias: if depth_only && fs != "mmd_cutout" {
                        gpu::DepthBiasState {
                            constant: 2,
                            slope_scale: 1.35,
                            clamp: 0.,
                        }
                    } else if vs == "rim" && cull_mode == Some(gpu::Face::Back) {
                        CONTOUR_BIAS
                    } else {
                        Default::default()
                    },
                }),
                multisample: gpu::MultisampleState {
                    count: if depth_only { 1 } else { samples },
                    ..Default::default()
                },
                multiview: None,
                cache: None,
            })
        };
        // The passes only share immutable layouts and a shader. Compile them
        // on the existing worker pool, retaining an explicit pass-to-slot map.
        use rayon::prelude::*;
        let specs = [
            ("model", "shade", Some(gpu::Face::Back), false, false),
            ("model", "shade", None, false, false),
            ("model", "shade", Some(gpu::Face::Back), false, true),
            ("model", "shade", Some(gpu::Face::Front), true, true),
            ("model", "shade", Some(gpu::Face::Back), true, true),
            ("wire_vertex", "wire", None, false, false),
            ("rim", "ink", Some(gpu::Face::Front), false, false),
            ("rim", "ink", Some(gpu::Face::Back), false, false),
            ("project_ground", "shade_ground", None, true, false),
            ("atlas_vertex", "ray_floor", None, true, false),
            ("cast_shadow", "cutout", Some(gpu::Face::Back), false, false),
            ("cast_shadow", "mmd_cutout", Some(gpu::Face::Back), false, false),
            ("cast_distant", "cutout_distant", Some(gpu::Face::Back), false, false),
        ];
        let [solid, two_sided, additive, additive_inward, additive_open, wireframe, ink, ink_contour,
            shadow, ray_floor, caster, mmd_caster, far_caster]: [_; 13] = specs.into_par_iter()
            .map(|(vs,fs,cull,mark,add)| pipeline(vs,fs,cull,mark,add))
            .collect::<Vec<_>>().try_into().expect("one pipeline per pass");
        StagePipelines { solid, two_sided, additive, additive_inward, additive_open,
            wireframe, ink, ink_contour, shadow, ray_floor, caster, mmd_caster, far_caster }
    }
}

// Only immutable GPU handles cross to the worker. Keep rendering with the
// current pipelines until all passes at the new sample count are ready.
pub(crate) struct MsaaRequest {
    source: Arc<PipelineSource>,
    samples: u32,
    cached: Option<Arc<StagePipelines>>,
}

pub(crate) struct MsaaUpdate {
    source: Arc<PipelineSource>,
    samples: u32,
    pipelines: Arc<StagePipelines>,
}

impl MsaaRequest {
    pub(crate) fn prepare(self) -> MsaaUpdate {
        let pipelines = self.cached.unwrap_or_else(|| Arc::new(self.source.build(self.samples)));
        MsaaUpdate { source: self.source, samples: self.samples, pipelines }
    }
}

struct ShadowMaps {
    size: u32,
    distant: bool,
    near: gpu::TextureView,
    far: gpu::TextureView,
    compare: gpu::Sampler,
    placeholder: gpu::TextureView,
    hardware: Option<gpu::TextureView>,
    group: gpu::BindGroup,
}

// The depth and filter scratch space are shared. Each actor retains just the
// final weights, reusable by all camera and screen passes for this pose.
struct ModernGround {
    layout: gpu::BindGroupLayout,
    linear: gpu::Sampler,
    cast: gpu::RenderPipeline,
    blur: [gpu::RenderPipeline; 4],
    draw: gpu::RenderPipeline,
    float_draw: gpu::RenderPipeline,
    scratch: gpu::TextureView,
    depth: gpu::TextureView,
}

struct GroundPatch {
    mask: gpu::TextureView,
    bounds: Option<ground_fit::Bounds>,
    params: gpu::Buffer,
    sample_mask: gpu::BindGroup,
    sample_scratch: gpu::BindGroup,
    visible: bool,
    direction: [f32; 3],
}

fn ground_texture(device: &gpu::Device, depth: bool) -> gpu::TextureView {
    let usage = gpu::TextureUsages::RENDER_ATTACHMENT;
    texture(
        device,
        "Soft shadow on ground",
        gpu::Extent3d {
            width: FLOOR_MAP_SIZE,
            height: FLOOR_MAP_SIZE,
            depth_or_array_layers: 1,
        },
        if depth { SHADOW_FORMAT } else { FLOOR_FORMAT },
        1,
        if depth {
            usage
        } else {
            usage | gpu::TextureUsages::TEXTURE_BINDING
        },
    )
    .create_view(&Default::default())
}
impl ModernGround {
    fn new(
        device: &gpu::Device,
        frame: &gpu::BindGroupLayout,
        material: &gpu::BindGroupLayout,
        shader: &gpu::ShaderModule,
        samples: u32,
    ) -> Self {
        let layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("Ground patch"),
            entries: &[
                gpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: gpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: gpu::BindingType::Buffer {
                        ty: gpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                gpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Texture {
                        sample_type: gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                gpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Sampler(gpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let linear = device.create_sampler(&gpu::SamplerDescriptor {
            label: Some("Ground mask"),
            min_filter: gpu::FilterMode::Linear,
            mag_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });
        let stages = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: Some("Modern ground"),
            bind_group_layouts: &[frame, &layout],
            push_constant_ranges: &[],
        });
        let caster = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: Some("Textured ground shadow"),
            bind_group_layouts: &[frame, material, &layout],
            push_constant_ranges: &[],
        });
        let pipeline = |vs: &str, fs: &str, format: gpu::TextureFormat| {
            let cast = vs == "floor_blocker";
            let draw = vs == "floor_quad";
            device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(if cast { &caster } else { &stages }),
                vertex: gpu::VertexState {
                    module: shader,
                    entry_point: Some(vs),
                    buffers: if cast { &Vertex::LAYOUT } else { &[] },
                    compilation_options: Default::default(),
                },
                fragment: Some(gpu::FragmentState {
                    module: shader,
                    entry_point: Some(fs),
                    targets: &[Some(gpu::ColorTargetState {
                        format,
                        blend: draw.then_some(gpu::BlendState::ALPHA_BLENDING),
                        write_mask: gpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: (draw || cast).then_some(gpu::DepthStencilState {
                    format: if draw { DEPTH } else { SHADOW_FORMAT },
                    depth_write_enabled: cast,
                    depth_compare: gpu::CompareFunction::LessEqual,
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: gpu::MultisampleState {
                    count: if draw { samples } else { 1 },
                    ..Default::default()
                },
                multiview: None,
                cache: None,
            })
        };
        Self {
            cast: pipeline("floor_blocker", "floor_weights", FLOOR_FORMAT),
            blur: [
                "floor_first_x",
                "floor_first_z",
                "floor_second_x",
                "floor_second_z",
            ]
            .map(|fs| pipeline("floor_filter", fs, FLOOR_FORMAT)),
            draw: pipeline("floor_quad", "floor_soft", COLOR),
            float_draw: pipeline("floor_quad", "floor_soft", resolve::FLOAT_COLOR),
            scratch: ground_texture(device, false),
            depth: ground_texture(device, true),
            layout,
            linear,
        }
    }
    fn patch(&self, device: &gpu::Device, compute: bool) -> GroundPatch {
        let params = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("Ground projection"),
            size: 32,
            usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST
                | if compute { gpu::BufferUsages::STORAGE } else { gpu::BufferUsages::empty() },
            mapped_at_creation: false,
        });
        let mask = ground_texture(device, false);
        let group = |image: &gpu::TextureView| {
            device.create_bind_group(&gpu::BindGroupDescriptor {
                label: Some("Ground weights"),
                layout: &self.layout,
                entries: &[
                    gpu::BindGroupEntry {
                        binding: 6,
                        resource: params.as_entire_binding(),
                    },
                    gpu::BindGroupEntry {
                        binding: 7,
                        resource: gpu::BindingResource::TextureView(image),
                    },
                    gpu::BindGroupEntry {
                        binding: 8,
                        resource: gpu::BindingResource::Sampler(&self.linear),
                    },
                ],
            })
        };
        GroundPatch {
            sample_mask: group(&mask),
            sample_scratch: group(&self.scratch),
            mask,
            bounds: None,
            params,
            visible: false,
            direction: [0.; 3],
        }
    }

    // Fit the projected, deformed triangles rather than the actor's rest
    // box. The padding leaves space for both six-texel filter passes.
    fn bounds(mesh: &Mesh, ray: [f32; 4]) -> Option<[f32; 8]> {
        let dx = ray[0] / (-ray[1]).max(0.1);
        let dz = ray[2] / (-ray[1]).max(0.1);
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for part in mesh.parts.iter().filter(|p| Self::casts(p)) {
            for &idx in &part.ground_vertices {
                let [x, y, z] = mesh.vertices[idx as usize].position;
                let h = y.max(0.);
                let projected = Vec3::new(x + dx * h, h, z + dz * h);
                lo = lo.min(projected);
                hi = hi.max(projected);
            }
        }
        let width = (hi.x - lo.x).max(hi.z - lo.z) * 1.12;
        if !width.is_finite() || width < 0.00001 || !hi.is_finite() || !lo.is_finite() {
            return None;
        }
        let center = lo + (hi - lo) * 0.5;
        Some([
            center.x,
            center.z,
            width,
            hi.y + 0.01,
            -0.025 * mesh.edge_unit,
            0.009 * FLOOR_MAP_SIZE as f32 / width,
            0.,
            0.,
        ])
    }

    fn casts(part: &Part) -> bool {
        part.cast_ground && part.active[0][3] > 0.001 && part.screen.is_none()
    }

    fn prepare(
        &self,
        device: &gpu::Device,
        queue: &gpu::Queue,
        encoder: &mut gpu::CommandEncoder,
        camera: &gpu::BindGroup,
        ray: [f32; 4],
        mesh: &mut Mesh,
        compute: Option<&ground_fit::Kernels>,
        stats: &mut graph::Counts,
    ) -> Result<()> {
        // The eye and screen aspect do not enter the floor projection.
        // A static X accessory and a second camera can reuse the same map.
        let direction = [ray[0], ray[1], ray[2]];
        if mesh
            .ground_patch
            .as_ref()
            .is_some_and(|p| p.visible && p.direction == direction)
        {
            return Ok(());
        }
        let cpu = if mesh.gpu_pose {
            None
        } else if let Some(bounds) = Self::bounds(mesh, ray) {
            Some(bounds)
        } else {
            if let Some(p) = &mut mesh.ground_patch {
                p.visible = false;
            }
            return Ok(());
        };
        let patch = mesh.ground_patch.get_or_insert_with(|| self.patch(device, compute.is_some()));
        patch.direction = direction;
        if let Some(data) = cpu {
            queue.write_buffer(&patch.params, 0, bytemuck::cast_slice(&data));
            stats.cpu_ground_bounds += 1;
        } else {
            let kernels = compute.context("接地影の計算を準備できません")?;
            let fit = patch.bounds.get_or_insert_with(|| {
                ground_fit::Bounds::new(device, kernels, &mesh.vertex_buffer, &patch.params)
            });
            if !fit.encode(queue, encoder, kernels, &mesh.parts, ray, mesh.edge_unit) {
                patch.visible = false;
                return Ok(());
            }
            stats.gpu_ground_bounds += 1;
        }
        patch.visible = true;
        // Alternate between mask and scratch. The depth pass also binds the
        // scratch side so that the attachment is never simultaneously read.
        for step in 0..=self.blur.len() {
            let (dst, source) = if step % 2 == 0 {
                (&patch.mask, &patch.sample_scratch)
            } else {
                (&self.scratch, &patch.sample_mask)
            };
            let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some("Ground contact and penumbra"),
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: dst,
                    resolve_target: None,
                    ops: gpu::Operations {
                        load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT),
                        store: gpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: (step == 0).then_some(
                    gpu::RenderPassDepthStencilAttachment {
                        view: &self.depth,
                        depth_ops: Some(gpu::Operations {
                            load: gpu::LoadOp::Clear(1.),
                            store: gpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    },
                ),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, camera, &[]);
            if step == 0 {
                pass.set_pipeline(&self.cast);
                pass.set_bind_group(2, source, &[]);
                // The shadow patch is mutably borrowed for this pass.
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_vertex_buffer(1, mesh.surface_buffer.slice(..));
                pass.set_vertex_buffer(2, mesh.occlusion.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), gpu::IndexFormat::Uint32);
                for part in mesh.parts.iter().filter(|p| Self::casts(p)) {
                    pass.set_bind_group(1, &part.material, &[]);
                    pass.draw_indexed(part.indices.clone(), 0, 0..1);
                }
            } else {
                pass.set_pipeline(&self.blur[step - 1]);
                pass.set_bind_group(1, source, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        Ok(())
    }
}
impl ShadowMaps {
    fn new(device: &gpu::Device, layout: &gpu::BindGroupLayout, size: u32, distant: bool) -> Self {
        let depth = |n| {
            texture(
                device,
                "Directional shadow",
                gpu::Extent3d {
                    width: n,
                    height: n,
                    depth_or_array_layers: 1,
                },
                SHADOW_FORMAT,
                1,
                gpu::TextureUsages::RENDER_ATTACHMENT | gpu::TextureUsages::TEXTURE_BINDING,
            )
            .create_view(&Default::default())
        };
        // Small placeholders satisfy the scene bindings without allocating a
        // second full-size map when there is no X stage or the key is off.
        let near = depth(size);
        let far = depth(if distant { size } else { 1 });
        let compare = device.create_sampler(&gpu::SamplerDescriptor {
            compare: Some(gpu::CompareFunction::LessEqual),
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });
        let placeholder=texture(device,"DXR placeholder",gpu::Extent3d{width:1,height:1,depth_or_array_layers:1},
            gpu::TextureFormat::Rgba32Uint,1,gpu::TextureUsages::TEXTURE_BINDING)
            .create_view(&Default::default());
        let group=Self::binding(device,layout,&near,&compare,&far,&placeholder);
        Self {size,distant,near,far,group,compare,placeholder,hardware:None}
    }
    fn bind_rays(&mut self,device:&gpu::Device,layout:&gpu::BindGroupLayout,view:Option<gpu::TextureView>){
        if self.hardware!=view{
            self.hardware=view;
            self.group=Self::binding(device,layout,&self.near,&self.compare,&self.far,
                self.hardware.as_ref().unwrap_or(&self.placeholder));
        }
    }
    fn binding(device:&gpu::Device,layout:&gpu::BindGroupLayout,near:&gpu::TextureView,
        compare:&gpu::Sampler,far:&gpu::TextureView,rays:&gpu::TextureView)->gpu::BindGroup{
        device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("Stage lighting"),
            layout,
            entries: &[
                gpu::BindGroupEntry {binding:0,resource:gpu::BindingResource::TextureView(near)},
                gpu::BindGroupEntry {binding:1,resource:gpu::BindingResource::Sampler(compare)},
                gpu::BindGroupEntry {binding:2,resource:gpu::BindingResource::TextureView(far)},
                gpu::BindGroupEntry {binding:3,resource:gpu::BindingResource::TextureView(rays)},
            ],
        })
    }
}

fn texture(
    device: &gpu::Device,
    label: &str,
    size: gpu::Extent3d,
    format: gpu::TextureFormat,
    sample_count: u32,
    usage: gpu::TextureUsages,
) -> gpu::Texture {
    device.create_texture(&gpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count,
        dimension: gpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

impl Target {
    fn attachments(device: &gpu::Device, size: gpu::Extent3d, samples: u32) -> (Option<MultisampleViews>, gpu::TextureView) {
        use gpu::TextureUsages as Usage;
        // After resolving the colour the compositor can reuse the MSAA
        // storage for object masks at the same sample positions.
        let usage = if samples > 1 { Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING }
                    else { Usage::RENDER_ATTACHMENT };
        let depth = texture(device, "Depth + shadow mask", size, DEPTH, samples, usage);
        let msaa = (samples > 1).then(|| MultisampleViews {
            resolve_group: Default::default(),
            color: texture(device, "MSAA", size, COLOR, samples, usage).create_view(&Default::default()),
            depth: depth.create_view(&gpu::TextureViewDescriptor {
                aspect: gpu::TextureAspect::DepthOnly,
                usage: Some(Usage::TEXTURE_BINDING),
                ..Default::default()
            }),
        });
        (msaa, depth.create_view(&Default::default()))
    }
    fn change_samples(&mut self, device: &gpu::Device, samples: u32) {
        self.float_scene = None;
        // Retain resolved_view. The stage screen refers to it from material
        // bind groups, including the inner screen on the second camera pass.
        (self.msaa, self.depth) = Self::attachments(device, self.resolved.size(), samples);
    }
    fn frame_binding(
        device: &gpu::Device,
        layout: &gpu::BindGroupLayout,
        buffer: &gpu::Buffer,
        sampler: &gpu::Sampler,
    ) -> gpu::BindGroup {
        device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("Camera, lighting and texture filter"),
            layout,
            entries: &[
                gpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                gpu::BindGroupEntry { binding: 1, resource: gpu::BindingResource::Sampler(sampler) },
            ],
        })
    }
    fn set_sampler(&mut self, device: &gpu::Device, layout: &gpu::BindGroupLayout, sampler: &gpu::Sampler) {
        self.frame_group = Self::frame_binding(device, layout, &self.frame_buffer, sampler);
    }
    fn new(
        device: &gpu::Device,
        frame_layout: &gpu::BindGroupLayout,
        sampler: &gpu::Sampler,
        extent: gpu::Extent3d,
        usage: gpu::TextureUsages,
        samples: u32,
    ) -> Self {
        use gpu::TextureUsages as Usage;
        // Passes share an encoder but use independent uniforms. All queue
        // writes take effect before the first draw in the submitted buffer.
        let frame_buffer = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("Camera and lighting"),
            size: size_of::<Frame>() as u64,
            usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame_group = Self::frame_binding(device, frame_layout, &frame_buffer, sampler);
        let (msaa, depth) = Self::attachments(device, extent, samples);
        let resolved = texture(
            device,
            "BGRA",
            extent,
            COLOR,
            1,
            Usage::RENDER_ATTACHMENT | usage,
        );
        Self {
            float_scene: None,
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            monitor_depth: Default::default(),
            frame_buffer,
            frame_group,
            msaa,
            depth,
            resolved_view: resolved.create_view(&Default::default()),
            resolved,
        }
    }
}

impl Output {
    fn staging_buffer(device: &gpu::Device, size: u64) -> gpu::Buffer {
        device.create_buffer(&gpu::BufferDescriptor {
            label: Some("BGRA readback"),
            size,
            usage: gpu::BufferUsages::COPY_DST | gpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        })
    }

    fn new(
        device: &gpu::Device,
        frame_layout: &gpu::BindGroupLayout,
        sampler: &gpu::Sampler,
        extent: gpu::Extent3d,
        samples: u32,
        scale: u32,
    ) -> Result<Self> {
        let limits = device.limits();
        ensure!(
            extent.width > 0
                && extent.height > 0
                && extent.width.max(extent.height) <= limits.max_texture_dimension_2d
                && u64::from(extent.width) * u64::from(extent.height) <= 33_554_432,
            "描画サイズの上限を超えています"
        );
        let read_size = gpu::Extent3d {
            width: extent.width / scale,
            height: extent.height / scale,
            ..extent
        };
        let pitch = (read_size.width * 4).next_multiple_of(gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let size = u64::from(pitch) * u64::from(read_size.height);
        ensure!(size <= limits.max_buffer_size, "描画バッファが大きすぎます");
        let staging = Self::staging_buffer(device, size);
        let usage = if scale == 1 {
            gpu::TextureUsages::COPY_SRC | gpu::TextureUsages::TEXTURE_BINDING
        } else {
            gpu::TextureUsages::TEXTURE_BINDING
        };
        let target = Target::new(device, frame_layout, sampler, extent, usage, samples);
        let reduction = (scale != 1)
            .then(|| resolve::Reduction::new(device, &target.resolved_view, read_size));
        Ok(Self { post: Default::default(), extent, scale, reduction, pitch, staging, target })
    }

    fn submit(
        &self,
        queue: &gpu::Queue,
        mut encoder: gpu::CommandEncoder,
        fix_alpha: bool,
        timing: Option<&mut DrawTiming>,
    ) -> SubmittedFrame {
        let begin = timing.as_ref().map(|_| std::time::Instant::now());
        let source = self.reduction.as_ref()
            .map_or(&self.target.resolved, |filter| &filter.output);
        let extent = source.size();
        encoder.copy_texture_to_buffer(
            source.as_image_copy(),
            gpu::TexelCopyBufferInfo {
                buffer: &self.staging,
                layout: gpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.pitch),
                    rows_per_image: None,
                },
            },
            extent,
        );
        let rendered = queue.submit([encoder.finish()]);
        if let (Some(t), Some(begin)) = (timing, begin) {
            t.submit += begin.elapsed();
        }
        SubmittedFrame { rendered, extent, pitch: self.pitch, fix_alpha }
    }
}

impl SubmittedFrame {
    fn read(
        self,
        device: &gpu::Device,
        staging: &gpu::Buffer,
        mut timing: Option<&mut DrawTiming>,
    ) -> Result<Vec<u8>> {
        let queued = timing.as_ref().map(|_| std::time::Instant::now());
        let slice = staging.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(gpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        // A loader can submit texture batches on the same queue after this
        // frame. The staging buffer only depends on the render submission.
        device.poll(gpu::Maintain::WaitForSubmissionIndex(self.rendered));
        rx.recv().context("描画結果を取得できません")??;
        let ready = queued.map(|_| std::time::Instant::now());
        let data = slice.get_mapped_range();
        let row = self.extent.width as usize * 4;
        let mut pixels = if row == self.pitch as usize {
            data.to_vec()
        } else {
            let mut pixels = Vec::with_capacity(row * self.extent.height as usize);
            for line in data.chunks_exact(self.pitch as usize) {
                pixels.extend_from_slice(&line[..row]);
            }
            pixels
        };
        drop(data);
        staging.unmap();
        if let (Some(t), Some(queued), Some(ready)) = (timing.as_deref_mut(), queued, ready) {
            t.wait += ready - queued;
            t.copy += ready.elapsed();
        }
        if self.fix_alpha {
            let compose = ready.map(|_| std::time::Instant::now());
            // Premultiplied RGB can exceed alpha with additive lighting.
            for p in pixels.chunks_exact_mut(4) {
                p[3] = p[3].max(p[0]).max(p[1]).max(p[2]);
            }
            if let (Some(t), Some(compose)) = (timing, compose) {
                t.compose += compose.elapsed();
            }
        }
        Ok(pixels)
    }
}

impl Renderer {
    pub(crate) fn supports_dxr(&self)->bool {self.hardware.supported}
    pub(crate) fn sample_count(&self) -> u32 { self.samples }

    pub(crate) fn live_support(&self) -> Option<LiveSupport> {
        Some(LiveSupport::new(self.msaa_supported, self.anisotropy_supported,
            self.samples, self.live_filter?))
    }

    pub(crate) fn msaa_change(&self, enabled: bool) -> Option<MsaaRequest> {
        let samples = if enabled && self.msaa_supported { SAMPLES } else { 1 };
        (self.live_filter.is_some() && self.samples != samples).then(|| MsaaRequest {
            source: self.pipeline_source.clone(),
            samples,
            // Only 1x and 4x are used. At most one alternate set is retained.
            cached: self.alternate.clone(),
        })
    }

    pub(crate) fn accept_msaa(&mut self, update: MsaaUpdate) -> bool {
        if !Arc::ptr_eq(&self.pipeline_source, &update.source) || self.samples == update.samples {
            return false;
        }
        let samples = update.samples;
        self.alternate = Some(std::mem::replace(&mut self.pipelines, update.pipelines));
        self.samples = samples;
        if let Some(textures) = &mut self.textures {
            Arc::make_mut(textures).settings.samples = samples;
        }
        if let Some((_,cached))=&mut self.previous_tab {
            Arc::make_mut(&mut cached.textures).settings.samples=samples;
            if let Some(screen)=&mut cached.screen {
                screen.inner.change_samples(&self.device,samples);
                screen.feed.change_samples(&self.device,samples);
            }
        }
        for output in self.output.iter_mut().chain(&mut self.monitor_output) {
            output.target.change_samples(&self.device, samples);
        }
        if let Some(screen) = &mut self.screen {
            screen.inner.change_samples(&self.device, samples);
            screen.feed.change_samples(&self.device, samples);
        }
        self.floor = None;
        true
    }

    fn texture_filter(device: &gpu::Device, filter: Option<LiveFilter>, anisotropy: bool) -> gpu::Sampler {
        let mut desc = gpu::SamplerDescriptor {
            address_mode_u: gpu::AddressMode::Repeat,
            address_mode_v: gpu::AddressMode::Repeat,
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            mipmap_filter: gpu::FilterMode::Linear,
            anisotropy_clamp: if anisotropy && filter == Some(LiveFilter::Anisotropic) { 16 } else { 1 },
            ..Default::default()
        };
        if filter == Some(LiveFilter::BaseLevel) {
            desc.lod_max_clamp = 0.;
        }
        device.create_sampler(&desc)
    }

    // Sampling is a per-view choice. All materials (including screen.bmp)
    // share it, so there is no need to reload meshes or reopen textures.
    pub(crate) fn set_live_filter(&mut self, filter: LiveFilter) -> bool {
        if self.live_filter.is_none() {
            return false;
        }
        if !self.live_mipmaps && filter != LiveFilter::BaseLevel {
            if self.texture_counts.0 > 0 {
                return false;
            }
            // Empty scenes and virtual screens have no images to upgrade.
            self.live_mipmaps = true;
            if let Some(textures) = &mut self.textures {
                Arc::make_mut(textures).settings.mipmaps = true;
            }
        }
        if self.live_filter == Some(filter) {
            return true;
        }
        self.live_filter = Some(filter);
        self.sampler = Self::texture_filter(&self.device, self.live_filter, self.anisotropy_supported);
        for output in self.output.iter_mut().chain(&mut self.monitor_output) {
            output.target.set_sampler(&self.device, &self.frame_layout, &self.sampler);
        }
        if let Some(screen) = &mut self.screen {
            screen.inner.set_sampler(&self.device, &self.frame_layout, &self.sampler);
            screen.feed.set_sampler(&self.device, &self.frame_layout, &self.sampler);
        }
        true
    }

    // Only used when the editor has no current scene bound. The next upload
    // will use this filter, so do not upgrade the previous tab's materials.
    pub(crate) fn filter_for_next_upload(&mut self, filter: LiveFilter) {
        self.live_mipmaps = filter != LiveFilter::BaseLevel;
        self.set_live_filter(filter);
    }

    pub(crate) fn mipmap_request(&self, models: &[&Model]) -> Option<MipmapRequest> {
        if self.live_mipmaps { return None; }
        let mut task = self.reload_request(models)?;
        task.uploader.settings.mipmaps = true;
        Some(task)
    }

    pub(crate) fn reload_request(&self, models: &[&Model]) -> Option<MipmapRequest> {
        self.live_filter?;
        self.binding_request(models)
    }

    fn binding_request(&self, models: &[&Model]) -> Option<MipmapRequest> {
        let base = self.textures.as_ref()?;
        if models.len() != self.meshes.len()
            || base.shared_toon != self.shared_toon || base.settings != self.upload_settings()
        {
            return None;
        }
        let mut parts = Vec::new();
        for (mesh, (gpu, model)) in self.meshes.iter().zip(models).enumerate() {
            if gpu.vertices.len() != model.vertices.len() {
                return None;
            }
            for (part, current) in gpu.parts.iter().enumerate() {
                let mat = model.materials.get(current.slot)?;
                parts.push(PaintPart {
                    mesh,
                    part,
                    constants: current.constants.clone(),
                    stroke_origin: gpu.stroke_origin.clone(),
                    source: mat.texture.clone(),
                    sphere: mat.sphere.clone(),
                    white_toon_fallback: mat.white_toon_fallback(),
                    toon: mat.toon.clone(),
                    shared_toon: mat.shared_toon,
                    sphere_mode: sphere_mode(mat, current.screen.is_some(), true),
                    monitor: current.screen.is_some(),
                });
            }
        }
        Some(MipmapRequest {
            uploader: self.uploader(),
            base: base.clone(),
            screen: self.screen.as_ref().map(Screens::views),
            parts,
        })
    }

    pub(crate) fn accept_mipmaps(&mut self, update: MipmapUpdate, filter: LiveFilter) -> Result<bool> {
        // Stale failures are as irrelevant to the new scene as stale images.
        if filter == LiveFilter::BaseLevel || !self.textures.as_ref()
            .is_some_and(|base| Arc::ptr_eq(base, &update.base))
        {
            return Ok(false);
        }
        if !self.accept_toon(update.result?) {
            return Ok(false);
        }
        self.live_mipmaps = true;
        Ok(self.set_live_filter(filter))
    }
    #[cfg(windows)]
    pub(crate) fn driver_info(&self) -> String {
        let adapter = self.adapter.get_info();
        [adapter.driver, adapter.driver_info].into_iter()
            .filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" ")
    }
    #[cfg(feature = "mme-runtime")]
    pub(crate) fn fx_surface(&self, index: usize) -> Option<(SurfaceOptions, bool)> {
        self.meshes.get(index).map(|mesh| (mesh.surface, mesh.ground_shadow))
    }
    #[cfg(feature = "mme-runtime")]
    pub(crate) fn fx_screen(&self) -> Option<(&gpu::Device, &gpu::TextureView)> {
        let screen = self.screen.as_ref()?;
        (matches!(self.style.screen_mode, 1 | 2) || self.style.screen_mode == 3 && screen.movie)
            .then_some((&self.device, &screen.feed.resolved_view))
    }
    #[cfg(all(feature = "mme-runtime", any(windows, target_os = "macos")))]
    pub(crate) fn fx_capture_layers(&self) -> Option<[(&gpu::TextureView, &gpu::Texture); 2]> {
        let screen = self.screen.as_ref()?;
        fn target(t: &Target) -> &gpu::Texture {
            t.float_scene.as_ref().map_or(&t.resolved, |s| &s.texture)
        }
        matches!(self.style.screen_mode, 1 | 2).then_some([
            (&screen.dark, target(&screen.inner)),
            (&screen.inner.resolved_view, target(&screen.feed)),
        ])
    }
    #[cfg(all(feature = "mme-runtime", any(windows, target_os = "macos")))]
    pub(crate) fn fx_draw_overlays(
        &self,
        passes: &mut crate::mme_portable::PassEncoder<'_>,
        poses: &[Pose],
        overlays: &[crate::mme_portable::MonitorDraw],
        camera: &Camera,
        aspect: f32,
        inner: bool,
    ) -> Result<()> {
        let screen = self.screen.as_ref().context("スクリーンの描画先がありません")?;
        let output = if inner { &screen.inner } else { &screen.feed };
        if overlays.iter().any(|draw| draw.supported()) {
            let d = output.monitor_depth.get_or_init(||
                maps::MonitorDepth::new(&self.pipeline_source, output.resolved.size()));
            self.encode_map(passes.next_pass(), &output.frame_group, poses, maps::FX_DEPTH,
                &d.view, &d.depth, &d.pipelines)?;
            let layers = self.fx_capture_layers().context("MME monitor")?;
            let (previous, target) = layers[usize::from(!inner)];
            for draw in overlays.iter().filter(|draw| draw.supported()) {
                draw.draw(self, passes, target, &d.depth, poses, camera, aspect, previous)?;
            }
        }
        if let Some(s) = &output.float_scene {
            s.encode(passes.next_pass(), Some(&output.resolved_view));
        }
        Ok(())
    }
    /// The D3D9 command-line host owns a different device. Read only the
    /// resolved live feed; never treat its virtual name as a disk asset.
    #[cfg(all(windows, feature = "mme-runtime"))]
    pub(crate) fn fx_monitor_bgra(&self) -> Result<Option<(u32, u32, Vec<u8>)>> {
        if self.fx_screen().is_none() {
            return Ok(None);
        }
        let source = &self.screen.as_ref().context("モニターを取得できません")?.feed.resolved;
        let extent = source.size();
        let pitch = (extent.width * 4).next_multiple_of(gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = Output::staging_buffer(&self.device, u64::from(pitch) * u64::from(extent.height));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            source.as_image_copy(),
            gpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: gpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
            },
            extent,
        );
        let job = SubmittedFrame {
            rendered: self.queue.submit([encoder.finish()]),
            extent,
            pitch,
            fix_alpha: false,
        };
        Ok(Some((extent.width, extent.height, job.read(&self.device, &staging, None)?)))
    }
    #[cfg(feature = "mme-runtime")]
    pub(crate) fn fx_float_scene(&self) -> Option<&gpu::TextureView> {
        self.output.as_ref()?.target.float_scene.as_ref().map(resolve::FloatScene::view)
    }
    #[cfg(feature = "mme-runtime")]
    pub(crate) fn fx_context(&self) -> (gpu::Device, gpu::Queue) {
        (self.device.clone(), self.queue.clone())
    }

    pub fn new() -> Result<Self> {
        Self::create(None, PreviewDevice::Automatic)
    }
    pub(crate) fn for_preview(quality: LiveQuality) -> Result<Self> {
        Self::preview_on(quality, PreviewDevice::Automatic)
    }
    pub(crate) fn preview_on(quality: LiveQuality, device: PreviewDevice) -> Result<Self> {
        Self::create(Some(quality), device)
    }
    fn create(preview: Option<LiveQuality>, target: PreviewDevice) -> Result<Self> {
        Self::create_with_api(preview, target, None)
    }
    pub(crate) fn create_with_api(preview: Option<LiveQuality>, target: PreviewDevice, preferred: Option<gpu::Backends>) -> Result<Self> {
        Self::create_on(preview, target, preferred, None)
    }
    fn create_on(preview: Option<LiveQuality>, target: PreviewDevice, preferred: Option<gpu::Backends>, reuse: Option<&Self>) -> Result<Self> {
        let begin = std::time::Instant::now();
        let (instance, adapter) = match reuse {
            Some(r) => (r.instance.clone(), r.adapter.clone()),
            None => device_pair(target, preferred).context(match target {
                PreviewDevice::Automatic => "利用できる描画アダプターが見つかりません",
                PreviewDevice::Software => "この環境ではソフトウェア描画を利用できません",
            })?,
        };
        let adapter_time = begin.elapsed();
        crate::desktop::startup::mark("adapter");
        let info = adapter.get_info();
        let msaa_supported = [COLOR, DEPTH].into_iter().all(|format| {
                adapter
                    .get_texture_format_features(format)
                    .flags
                    .contains(gpu::TextureFormatFeatureFlags::MULTISAMPLE_X4)
            })
            && adapter
                .get_texture_format_features(COLOR)
                .flags
                .contains(gpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE);
        let samples = if msaa_supported && preview.is_none_or(|q| q.msaa) { SAMPLES } else { 1 };
        let live_filter = preview.map(|q| q.filter);
        let anisotropy_supported = adapter
                .get_downlevel_capabilities()
                .flags
                .contains(gpu::DownlevelFlags::ANISOTROPIC_FILTERING);
        let requesting = std::time::Instant::now();
        // Interactive views own a second swap chain and several small upload
        // heaps. Let them grow with the scene instead of reserving the large
        // throughput-oriented pools up front. Export retains its old policy.
        let mut descriptor = gpu::DeviceDescriptor::default();
        #[cfg(target_os = "macos")]
        {
            descriptor.required_features |= gpu::Features::SHADER_PRIMITIVE_INDEX;
        }
        #[cfg(feature = "mme-runtime")]
        {
            // Request the limits of this adapter. WebGPU's portable defaults can
            // reject supported FX resources before the driver sees them.
            let supported = adapter.limits();
            let limits = &mut descriptor.required_limits;
            limits.max_texture_dimension_1d = supported.max_texture_dimension_1d;
            limits.max_texture_dimension_2d = supported.max_texture_dimension_2d;
            limits.max_texture_dimension_3d = supported.max_texture_dimension_3d;
            limits.max_texture_array_layers = supported.max_texture_array_layers;
            limits.max_color_attachments = supported.max_color_attachments;
            limits.max_color_attachment_bytes_per_sample = supported.max_color_attachment_bytes_per_sample;
            limits.max_uniform_buffer_binding_size = supported.max_uniform_buffer_binding_size;
            limits.max_buffer_size = supported.max_buffer_size;
            limits.max_bindings_per_bind_group = supported.max_bindings_per_bind_group;
            limits.max_sampled_textures_per_shader_stage = supported.max_sampled_textures_per_shader_stage;
            limits.max_samplers_per_shader_stage = supported.max_samplers_per_shader_stage;
            limits.max_vertex_attributes = supported.max_vertex_attributes;
            limits.max_inter_stage_shader_components = supported.max_inter_stage_shader_components;
            descriptor.required_features |= adapter.features() & (gpu::Features::FLOAT32_FILTERABLE
                | gpu::Features::DEPTH32FLOAT_STENCIL8
                | gpu::Features::POLYGON_MODE_LINE | gpu::Features::POLYGON_MODE_POINT);
            // Only opt into non-WebGPU blending when all FP32 attachment
            // widths can be blended. This applies to preview and export.
            use gpu::TextureFormat::{R32Float, Rg32Float, Rgba32Float};
            let formats = gpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
            if adapter.features().contains(formats)
                && [R32Float, Rg32Float, Rgba32Float].iter().all(|&f|
                    adapter.get_texture_format_features(f).flags.contains(gpu::TextureFormatFeatureFlags::BLENDABLE))
            {
                descriptor.required_features |= formats;
            }
        }
        if preview.is_some() { descriptor.memory_hints = gpu::MemoryHints::MemoryUsage; }
        let (device, queue) = match reuse {
            Some(r) => (r.device.clone(), r.queue.clone()),
            None => pollster::block_on(adapter.request_device(&descriptor, None))
                .context("GPU の初期化に失敗しました")?,
        };
        let device_time = requesting.elapsed();
        crate::desktop::startup::mark("device-created");
        let shader = device.create_shader_module(gpu::ShaderModuleDescriptor {
            label: Some("Stage"),
            #[cfg(target_os = "macos")]
            source: gpu::ShaderSource::Wgsl(concat!(
                include_str!("stage.wgsl"), "\n", include_str!("macos/triangle.wgsl")
            ).into()),
            #[cfg(not(target_os = "macos"))]
            source: gpu::ShaderSource::Wgsl(include_str!("stage.wgsl").into()),
        });
        let uniform = gpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: gpu::ShaderStages::VERTEX_FRAGMENT,
            ty: gpu::BindingType::Buffer {
                ty: gpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let frame_layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("Frame"),
            entries: &[
                uniform,
                gpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Sampler(gpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampled = |binding| gpu::BindGroupLayoutEntry {
            binding,
            visibility: gpu::ShaderStages::FRAGMENT,
            ty: gpu::BindingType::Texture {
                sample_type: gpu::TextureSampleType::Float { filterable: true },
                view_dimension: gpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let material_layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("Material"),
            entries: &[
                uniform,
                sampled(1),
                gpu::BindGroupLayoutEntry { binding: 2, visibility: gpu::ShaderStages::VERTEX, ..uniform },
                sampled(3),
                sampled(4),
            ],
        });
        let sampler = Self::texture_filter(&device, live_filter, anisotropy_supported);
        let shadow_layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("Directional shadow"),
            entries: &[
                gpu::BindGroupLayoutEntry {
                    ty: gpu::BindingType::Texture {
                        sample_type: gpu::TextureSampleType::Depth,
                        view_dimension: gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    ..sampled(0)
                },
                gpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Sampler(gpu::SamplerBindingType::Comparison),
                    count: None,
                },
                gpu::BindGroupLayoutEntry {
                    ty: gpu::BindingType::Texture {
                        sample_type: gpu::TextureSampleType::Depth,
                        view_dimension: gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    ..sampled(2)
                },
                gpu::BindGroupLayoutEntry {
                    ty: gpu::BindingType::Texture {
                        sample_type:gpu::TextureSampleType::Uint,
                        view_dimension:gpu::TextureViewDimension::D2,
                        multisampled:false,
                    },
                    ..sampled(3)
                },
            ],
        });
        let shadows = ShadowMaps::new(&device, &shadow_layout, 1, false);
        let cast_layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: Some("Shadow caster"),
            bind_group_layouts: &[&frame_layout, &material_layout],
            push_constant_ranges: &[],
        });
        let layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: Some("Stage"),
            bind_group_layouts: &[&frame_layout, &material_layout, &shadow_layout],
            push_constant_ranges: &[],
        });
        let pipeline_source = Arc::new(PipelineSource {
            #[cfg(target_os = "macos")]
            triangle_layout: triangle::Layout::new(&device, &frame_layout, &material_layout, &shadow_layout),
            device: device.clone(), layout, cast_layout, shader: shader.clone(),
            edge_resolve: Default::default(),
            float_pipelines: Default::default(),
        });
        crate::desktop::startup::mark("shader-ready");
        let (pipelines, skin) = rayon::join(
            || {
                let p=Arc::new(pipeline_source.build(samples));
                crate::desktop::startup::mark("stage-pipelines");
                p
            },
            || {
                let p=preview.filter(|_|!matches!(info.device_type,gpu::DeviceType::Cpu))
                    .and_then(|_|skin::Pipeline::new(&device));
                crate::desktop::startup::mark("skin-pipelines");
                p
            },
        );
        Ok(Self {
            timing: None,
            adapter_time,
            device_time,
            backend: info.backend,
            link_pipeline: reuse.map(|r| r.link_pipeline.clone()).unwrap_or_default(),
            gpu_reduction: matches!(info.device_type,
                gpu::DeviceType::DiscreteGpu | gpu::DeviceType::IntegratedGpu),
            graph_counts:Default::default(),
            hardware:dxr::State::new(&device,preview.is_some()),
            skin,
            adapter_name: info.name,
            style: Style::default(),
            scene_clear: None,
            texture_counts: (0, 0),
            capture_aspect: None,
            surfaces: vec![],
            draw_order: vec![],
            draw_indices: vec![],
            draw_seen: vec![],
            surface_scratch: Vec::new(),
            msaa_supported,
            pipeline_source,
            pipelines,
            alternate: None,
            shared_toon: ToonSource::default(),
            #[cfg(any(windows, target_os = "macos"))]
            memory_adapter: preview.and_then(|_| memory_adapter(&device, &adapter)),
            instance,
            adapter,
            previous_tab: None,
            limit_cache: false,
            matte: None,
            shadow_channels: None,
            shadow_casters: ShadowCasters::All,
            maps: None,
            post: composite::State::default(),
            samples,
            live_filter,
            live_mipmaps: live_filter != Some(LiveFilter::BaseLevel),
            anisotropy_supported,
            generation: Arc::new(()),
            textures: None,
            device,
            queue,
            frame_layout,
            screen: None,
            material_layout,
            sampler,
            shadows,
            floor_shader: shader,
            floor: None,
            shadow_layout,
            meshes: vec![],
            output: None,
            monitor_output: None,
        })
    }

    fn upload_settings(&self) -> UploadSettings {
        UploadSettings {
            samples: self.samples,
            mipmaps: self.live_filter.map_or(self.style.mipmaps, |_| self.live_mipmaps),
            capture_aspect: self.capture_aspect,
            // Work-view capture targets are independent of the other tab's
            // screen mode. Exporters use job-specific target sizes.
            screen_mode: if self.capture_aspect.is_some() {
                self.style.screen_mode
            } else {
                0
            },
        }
    }

    pub(crate) fn uploader(&self) -> Uploader {
        Uploader {
            #[cfg(target_os = "macos")]
            triangle_layout: self.pipeline_source.triangle_layout.geometry.clone(),
            skin: self.skin.clone(),
            generation: self.generation.clone(),
            append: None,
            device: self.device.clone(),
            queue: self.queue.clone(),
            frame_layout: self.frame_layout.clone(),
            material_layout: self.material_layout.clone(),
            sampler: self.sampler.clone(),
            settings: self.upload_settings(),
            staged: None,
            defer_images: false,
        }
    }

    fn tab_headroom(&self, incoming: u64) -> bool {
        !self.limit_cache && self.preview_budget().is_some_and(|(budget, usage)| {
            has_tab_headroom(budget, usage, incoming)
        })
    }

    pub(crate) fn preview_budget(&self) -> Option<(u64, u64)> {
        #[cfg(target_os = "macos")]
        if let Some(device) = &self.memory_adapter {
            return Some((
                device.recommended_max_working_set_size(),
                device.current_allocated_size(),
            ));
        }
        #[cfg(windows)]
        if let Some(adapter) = &self.memory_adapter {
            use windows::Win32::Graphics::Dxgi::{
                DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
            };
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            // Query the process budget for the same adapter wgpu is using.
            if unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }
                .is_ok()
            {
                return Some((info.Budget, info.CurrentUsage));
            }
        }
        None
    }

    pub(crate) fn has_cached_tab(&self, id: u64) -> bool {
        matches!(self.previous_tab, Some(((tab, _), _)) if tab == id)
    }

    pub(crate) fn forget_tab(&mut self, id: u64) {
        if matches!(self.previous_tab, Some(((tab, _), _)) if tab == id) {
            self.previous_tab = None;
        }
    }

    pub(crate) fn limit_preview_cache(&mut self, limited: bool, budget: Option<(u64, u64)>) {
        self.limit_cache = limited;
        if limited || budget.is_none_or(|(total, used)| !has_tab_headroom(total, used, 0)) {
            self.previous_tab = None;
        }
    }

    /// Swap only per-scene resources. Never park the device, shared targets,
    /// pipelines or the previous tab's camera and physics state.
    pub(crate) fn switch_tab(
        &mut self,
        outgoing: Option<(u64, u64)>,
        incoming: (u64, u64),
        shared_toon: &ToonSource,
    ) -> bool {
        self.hardware.clear();
        self.shadows.bind_rays(&self.device,&self.shadow_layout,None);
        let cached = self.previous_tab.take().filter(|(key, data)| {
            *key == incoming && &data.textures.shared_toon == shared_toon
        });
        let scene = self.textures.take().map(|textures| Uploaded {
            generation: self.generation.clone(),
            append: None,
            device: self.device.clone(),
            textures,
            texture_counts: std::mem::take(&mut self.texture_counts),
            meshes: std::mem::take(&mut self.meshes),
            screen: self.screen.take(),
        });
        self.shared_toon = ToonSource::default();
        self.previous_tab = outgoing.zip(scene).filter(|_| self.tab_headroom(0));
        cached.is_some_and(|(_, data)| self.accept_upload(data))
    }

    /// For a cold switch, allow space for the new mesh and texture uploads
    /// before the worker starts allocating them. Mip chains can double the
    /// size of a thin texture. A warm switch already includes both in usage.
    pub(crate) fn tab_uploader(&mut self, models: &[&Model]) -> Uploader {
        if self.previous_tab.is_some() {
            let mesh_bytes = models.iter().map(|model| {
                (model.vertices.len() * (size_of::<Vertex>() + size_of::<SurfaceVertex>() + size_of::<f32>())
                    + size_of_val(model.indices.as_slice())) as u64 + if self.skin.is_some() { skin::memory(model) } else { 0 }
            }).sum::<u64>();
            let textures = TEXTURE_BUDGET as u64 * if self.live_mipmaps { 2 } else { 1 };
            if !self.tab_headroom(textures + mesh_bytes) {
                self.previous_tab = None;
            }
        }
        self.uploader()
    }

    pub(crate) fn append_uploader(&self) -> Uploader {
        Uploader {
            append: Some(AppendTarget {
                count: self.meshes.len(),
                textures: self.textures.clone(),
                screen: self.screen.as_ref().map(Screens::views),
            }),
            ..self.uploader()
        }
    }

    pub(crate) fn toon_request(&self, models: &[&Model]) -> Option<ToonRequest> {
        let base = self.textures.as_ref()?;
        if models.len() != self.meshes.len()
            || base.shared_toon != self.shared_toon
            || base.settings != self.upload_settings()
        {
            return None;
        }
        let image = |path: &Option<PathBuf>| -> Option<gpu::TextureView> {
            match path {
                Some(path) => Some(base.images.get(path)?.as_ref()?.view.clone()),
                None => None,
            }
        };
        let mut parts = Vec::new();
        for (mesh, (gpu, model)) in self.meshes.iter().zip(models).enumerate() {
            if gpu.vertices.len() != model.vertices.len() {
                return None;
            }
            for (part, current) in gpu.parts.iter().enumerate() {
                let mat = model.materials.get(current.slot)?;
                // A successfully loaded model-local toon always wins.
                if mat.shared_toon >= 10 || image(&mat.toon).is_some() {
                    continue;
                }
                parts.push(ToonPart {
                    mesh,
                    part,
                    index: mat.shared_toon,
                    constants: current.constants.clone(),
                    stroke_origin: gpu.stroke_origin.clone(),
                    source: current.paint.clone(),
                    sphere: image(&mat.sphere).unwrap_or_else(|| base.white.clone()),
                    monitor: current.screen.is_some(),
                });
            }
        }
        Some(ToonRequest {
            uploader: self.uploader(),
            base: base.clone(),
            screen: self.screen.as_ref().map(Screens::views),
            parts,
        })
    }

    pub(crate) fn accept_toon(&mut self, data: ToonUpdate) -> bool {
        // SceneTextures gets a fresh identity on every upload, append or toon
        // change. No device or mesh indices may be reused across that boundary.
        if !self
            .textures
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &data.base))
            || self.shared_toon != data.base.shared_toon
            || self.upload_settings() != data.base.settings
        {
            return false;
        }
        for binding in data.parts {
            let mesh = &mut self.meshes[binding.mesh];
            let part = &mut mesh.parts[binding.part];
            part.material = binding.material;
            part.paint = binding.paint;
            part.ramp_view = binding.ramp_view;
            part.sphere_view = binding.sphere_view;
            part.screen = binding.screen;
            part.original[8][0] = if binding.enabled { 1. } else { 0. };
            if let Some(mode) = binding.sphere_mode { part.original[1][3] = mode; }
            // Reapply the latest morph and surface controls on the next draw.
            mesh.material_override = true;
        }
        self.shared_toon.clone_from(&data.textures.shared_toon);
        self.texture_counts = data.counts;
        self.textures = Some(data.textures);
        true
    }

    /// A device can be recreated on the same physical adapter, and a new
    /// renderer can have different layouts. Reject before changing any state.
    pub(crate) fn accept_upload(&mut self, mut data: Uploaded) -> bool {
        if !Arc::ptr_eq(&self.generation, &data.generation)
            || self.device != data.device
            || self.upload_settings() != data.textures.settings
        {
            return false;
        }
        // The filter can change while the worker is preparing a screen.
        if let Some(screen) = &mut data.screen {
            screen.inner.set_sampler(&self.device, &self.frame_layout, &self.sampler);
            screen.feed.set_sampler(&self.device, &self.frame_layout, &self.sampler);
        }
        if let Some(base) = &data.append {
            let same_scene = match (&base.textures, &self.textures) {
                (Some(original), Some(current)) => {
                    Arc::ptr_eq(original, current)
                        && original.settings == data.textures.settings
                        && original.shared_toon == data.textures.shared_toon
                }
                (None, None) => base.count == 0,
                _ => false,
            };
            if !same_scene
                || base.count != self.meshes.len()
                || self.shared_toon != data.textures.shared_toon
                || base.screen.is_some() != self.screen.is_some()
                || (data.screen.is_some() && self.screen.is_some())
            {
                return false;
            }
            self.meshes.extend(data.meshes);
            if data.screen.is_some() {
                self.screen = data.screen;
            }
        } else {
            self.hardware.clear();
            self.shadows.bind_rays(&self.device,&self.shadow_layout,None);
            self.meshes = data.meshes;
            self.screen = data.screen;
        }
        self.shared_toon.clone_from(&data.textures.shared_toon);
        self.texture_counts = data.texture_counts;
        self.textures = Some(data.textures);
        true
    }

    pub fn upload(&mut self, models: &[&Model]) -> Result<()> {
        let data = self.uploader().prepare(models, self.shared_toon.clone())?;
        ensure!(self.accept_upload(data), "GPU の設定が変更されました");
        Ok(())
    }
}

impl Uploader {
    fn bind_material(
        &self,
        constants: &gpu::Buffer,
        stroke_origin: &gpu::Buffer,
        source: &gpu::TextureView,
        sphere: &gpu::TextureView,
        toon: &gpu::TextureView,
        monitor: Option<&ScreenViews>,
    ) -> (gpu::BindGroup, Option<ScreenBindings>) {
        let bind = |paint: &gpu::TextureView| {
            self.device.create_bind_group(&gpu::BindGroupDescriptor {
                label: Some("Material"),
                layout: &self.material_layout,
                entries: &[
                    gpu::BindGroupEntry {
                        binding: 0,
                        resource: constants.as_entire_binding(),
                    },
                    gpu::BindGroupEntry {
                        binding: 2,
                        resource: stroke_origin.as_entire_binding(),
                    },
                    gpu::BindGroupEntry {
                        binding: 1,
                        resource: gpu::BindingResource::TextureView(paint),
                    },
                    gpu::BindGroupEntry {
                        binding: 3,
                        resource: gpu::BindingResource::TextureView(sphere),
                    },
                    gpu::BindGroupEntry {
                        binding: 4,
                        resource: gpu::BindingResource::TextureView(toon),
                    },
                ],
            })
        };
        let material = bind(monitor.map_or(source, |views| &views.feed));
        let screen = monitor.map(|views| ScreenBindings {
            dark: bind(&views.dark),
            inner: bind(&views.inner),
            source: bind(source),
        });
        (material, screen)
    }

    fn paint(&self, rgba: image::RgbaImage) -> gpu::TextureView {
        self.paint_pixels(&rgba)
    }

    fn paint_pixels(&self, rgba: &image::RgbaImage) -> gpu::TextureView {
        let (width, height) = rgba.dimensions();
        let size = gpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let levels = if self.settings.mipmaps {
            width.max(height).ilog2() + 1
        } else {
            1
        };
        let tex = self.device.create_texture(&gpu::TextureDescriptor {
            label: Some("Paint"),
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: gpu::TextureDimension::D2,
            format: gpu::TextureFormat::Rgba8Unorm,
            usage: gpu::TextureUsages::COPY_DST | gpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        self.queue.write_texture(
            tex.as_image_copy(),
            rgba.as_raw(),
            gpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            size,
        );
        if levels > 1 {
            let mut rgba = std::borrow::Cow::Borrowed(rgba);
            for mip_level in 1..levels {
                let width = (width >> mip_level).max(1);
                let height = (height >> mip_level).max(1);
                rgba = std::borrow::Cow::Owned(mip::next(&rgba));
                self.queue.write_texture(
                    gpu::TexelCopyTextureInfo {
                        mip_level,
                        ..tex.as_image_copy()
                    },
                    rgba.as_raw(),
                    gpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: None,
                    },
                    gpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        tex.create_view(&Default::default())
    }

    fn load_paint(
        &self,
        path: &Path,
        remaining: &mut usize,
        mut index: Option<&mut PaintIndex>,
    ) -> Option<PaintImage> {
        use std::borrow::Cow;
        // After the first overflow, count remaining paths without attempting
        // more full-size uploads. The incomplete batch is never installed.
        if index.as_ref().is_some_and(|p| p.overflow) { return None; }
        if self.defer_images && index.is_some() { return None; }
        let max = self.paint_limit();
        // Resolve again on reload so a replacement file cannot silently
        // redirect the previously approved local texture path.
        let local = crate::project::local(path, false).ok()?;
        let limit = if index.is_some() { IMAGE_BUDGET } else { (*remaining).min(IMAGE_BUDGET) } as u64;
        let ready = self.staged.as_ref().filter(|_| index.is_some())
            .and_then(|set| set.get(path, &local, max));
        let source = if ready.is_none() { Some(staging::Source::open(&local, index.is_some())?) } else { None };
        let key = ready.map(|p| p.key).unwrap_or_else(|| source.as_ref().and_then(|s|s.key));
        if let Some(existing) = key.and_then(|k| index.as_deref()?.by_content.get(&k)) {
            return Some(existing.clone());
        }
        let mut rgba = match ready {
            Some(p) => Cow::Borrowed(&p.pixels),
            None => Cow::Owned(source?.decode(max, limit)?),
        };
        if let Some(paints) = index.as_deref_mut() {
            while rgba.as_raw().len() > paints.max_bytes {
                rgba = Cow::Owned(mip::next(&rgba));
            }
            if rgba.as_raw().len() > *remaining {
                paints.overflow = true;
                return None;
            }
        }
        *remaining = remaining.checked_sub(rgba.as_raw().len())?;
        let has_alpha = match (&rgba, ready) {
            (Cow::Borrowed(_), Some(p)) => p.has_alpha,
            _ => staging::has_alpha(&rgba),
        };
        let paint = PaintImage { view: self.paint_pixels(&rgba), has_alpha };
        if let (Some(key), Some(paints)) = (key, index) {
            paints.by_content.insert(key, paint.clone());
        }
        Some(paint)
    }

    pub(crate) fn prepare(
        self,
        models: &[&Model],
        shared_toon: ToonSource,
    ) -> Result<Uploaded> {
        let result = self.fit_textures(models, shared_toon, TEXTURE_BUDGET);
        // write_texture only stages the bytes. Start the transfers even if
        // the editor is idle, and release pending writes on failed imports.
        self.queue.submit([]);
        result
    }

    fn fit_textures(&self, models: &[&Model], shared_toon: ToonSource, budget: usize) -> Result<Uploaded> {
        let first = self.build(models, shared_toon.clone(), budget, IMAGE_BUDGET)?;
        if !first.textures.paints.overflow {
            return Ok(first);
        }
        // Keep ordinary scenes at full resolution. If a scene would otherwise
        // lose whole materials, share the available space across model paths.
        // Resolve the same mip level regardless of material or actor order.
        let previous = self.append.as_ref().and_then(|a| a.textures.as_deref());
        let room = previous.map_or(budget, |p| p.remaining);
        let unique = first.textures.images.len().saturating_sub(previous.map_or(0, |p| p.images.len()));
        let shared = first.textures.shared_only.values().sum::<usize>()
            .saturating_sub(previous.map_or(0, |p| p.shared_only.values().sum()));
        let cap = room.saturating_sub(shared) / unique.max(1);
        drop(first);
        self.queue.submit([]);
        ensure!(cap >= 4, "テクスチャが多すぎます");
        let scaled = self.build(models, shared_toon, budget, cap.min(IMAGE_BUDGET))?;
        ensure!(!scaled.textures.paints.overflow, "テクスチャがメモリに収まりません");
        Ok(scaled)
    }

    fn build(&self, models: &[&Model], shared_toon: ToonSource, budget: usize, cap: usize) -> Result<Uploaded> {
        // Keep the current scene usable until all of its replacement is ready.
        let mut meshes = Vec::with_capacity(models.len());
        let first_actor = self.append.as_ref().map_or(0, |base| base.count);
        let previous = self
            .append
            .as_ref()
            .and_then(|base| base.textures.as_deref());
        let pixel = |rgba| self.paint(image::RgbaImage::from_raw(1, 1, rgba).unwrap());
        let white = previous.map_or_else(|| pixel(vec![255; 4]), |old| old.white.clone());
        let mut ramps = previous.map(|scene| scene.ramps.clone()).unwrap_or_default();
        let mut screen = None;
        let mut views = self.append.as_ref().and_then(|base| base.screen.clone());
        // Copy path keys and reference-counted views on the worker, never
        // texture contents. The size limit covers the entire resulting scene.
        let mut images = previous.map_or_else(HashMap::new, |old| old.images.clone());
        let mut paints = previous.map_or_else(|| PaintIndex::new(cap), |old| old.paints.clone());
        paints.max_bytes = paints.max_bytes.min(cap);
        let mut shared_only = previous.map_or_else(HashMap::new, |old| old.shared_only.clone());
        let mut texture_budget = previous.map_or(budget, |old| old.remaining);
        let mut last_submit = texture_budget;
        let mut cached = |path: &PathBuf, shared: bool| {
            if !shared {
                shared_only.remove(path);
            }
            images
                .entry(path.clone())
                .or_insert_with(|| {
                    let before = texture_budget;
                    let view = self.load_paint(path, &mut texture_budget, (!shared).then_some(&mut paints));
                    if shared {
                        shared_only.insert(path.clone(), before - texture_budget);
                    }
                    // Let the GPU transfer large batches while the CPU
                    // decodes subsequent textures. Avoid a submit per file.
                    if last_submit - texture_budget >= 32 << 20 {
                        self.queue.submit([]);
                        last_submit = texture_budget;
                    }
                    view
                })
                .clone()
        };
        let max_bytes = self.device.limits().max_buffer_size;
        for (index, model) in models.iter().enumerate() {
            let accessory = model
                .path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("x"));
            let size = model.vertices.len() as u64 * size_of::<Vertex>() as u64;
            ensure!(
                size <= max_bytes && size_of_val(model.indices.as_slice()) as u64 <= max_bytes,
                "モデルが GPU バッファに収まりません: {}",
                model.name
            );
            ensure!(
                model
                    .indices
                    .iter()
                    .all(|&i| (i as usize) < model.vertices.len()),
                "頂点インデックスが範囲外です: {}",
                model.name
            );
            let mut original_uv: Vec<_> = model
                .vertices
                .iter()
                .enumerate()
                .map(|(vertex_index, v)| SurfaceVertex {
                    uv: v.uv.to_array(),
                    extra_uv: model
                        .extra_uvs
                        .get(vertex_index)
                        .map_or([0.; 2], |uv| [uv[0].x, uv[0].y]),
                    edge_scale: v.edge_scale,
                    mouth_detail: 0.,
                })
                .collect();
            let has_lips = mark_mouth_detail(&mut original_uv, model);
            let eyes = if has_lips { eye_vertices(model) } else { Vec::new() };
            let compute = self.skin.as_ref().filter(|_|skin::Resident::fits(&self.device, model, accessory));
            let mut vertex_usage = gpu::BufferUsages::VERTEX | gpu::BufferUsages::COPY_DST | gpu::BufferUsages::COPY_SRC;
            if cfg!(target_os = "macos") || compute.is_some() {
                vertex_usage |= gpu::BufferUsages::STORAGE;
            }
            let vertices = vec![Vertex::zeroed(); model.vertices.len()];
            let vertex_buffer = self.device.create_buffer(&gpu::BufferDescriptor {
                label: Some("Posed vertices"),
                size: size.max(4),
                usage: vertex_usage,
                mapped_at_creation: false,
            });
            let indices = self
                .device
                .create_buffer_init(&gpu::util::BufferInitDescriptor {
                    label: Some("Triangles"),
                    contents: bytemuck::cast_slice(&model.indices),
                    usage: gpu::BufferUsages::INDEX | gpu::BufferUsages::COPY_SRC
                        | if cfg!(target_os = "macos") { gpu::BufferUsages::STORAGE }
                          else { gpu::BufferUsages::empty() },
                });
            let mut parts = Vec::with_capacity(model.materials.len());
            let mut on_floor = Vec::new();
            let mut first = 0u32;
            let stroke_origin = self.device.create_buffer(&gpu::BufferDescriptor {
                label: Some("Model outline and ground shadow origin"),
                size: size_of::<[f32; 4]>() as u64,
                usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            for (slot, mat) in model.materials.iter().enumerate() {
                let end = first.checked_add(mat.count).context("面の数が多すぎます")?;
                ensure!(
                    end as usize <= model.indices.len() && mat.count % 3 == 0,
                    "材質の面数が不正です: {}",
                    model.name
                );
                let range = first..end;
                first = end;
                if range.is_empty() {
                    continue;
                }
                let monitor = mat
                    .texture
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .is_some_and(|s| s.eq_ignore_ascii_case("screen.bmp"));
                if monitor {
                    // All monitor materials share both persistent camera feeds.
                    views.get_or_insert_with(|| {
                        let target = |width, height| {
                            Target::new(
                                &self.device,
                                &self.frame_layout,
                                &self.sampler,
                                gpu::Extent3d {
                                    width,
                                    height,
                                    depth_or_array_layers: 1,
                                },
                                gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::COPY_DST
                                    | if cfg!(all(windows, feature="mme-runtime")) {
                                        gpu::TextureUsages::COPY_SRC
                                    } else {
                                        gpu::TextureUsages::empty()
                                    },
                                self.settings.samples,
                            )
                        };
                        let (w, h) = if let Some(a) = self
                            .settings
                            .capture_aspect
                            .filter(|_| self.settings.screen_mode == 1)
                        {
                            if a >= 1. {
                                (1024, (1024. / a).round().max(1.) as u32)
                            } else {
                                ((1024. * a).round().max(1.) as u32, 1024)
                            }
                        } else {
                            (1024, 768)
                        };
                        // Export settings remain fixed for the whole job.
                        // A disabled screen needs only a valid binding, and
                        // a movie screen never runs the recursive capture.
                        let fixed = self.settings.capture_aspect.is_some();
                        let targets = Screens {
                            inner: if !fixed {
                                target(384, 288)
                            } else if matches!(self.settings.screen_mode, 1 | 2) {
                                target(w, h)
                            } else {
                                target(1, 1)
                            },
                            feed: if fixed && self.settings.screen_mode == 0 {
                                target(1, 1)
                            } else {
                                target(w, h)
                            },
                            dark: pixel(vec![16, 21, 31, 255]),
                            movie: false,
                        };
                        let bindings = targets.views();
                        screen = Some(targets);
                        bindings
                    });
                }
                let source = mat.texture.as_ref().and_then(|p| cached(p, false));
                let sphere = mat.sphere.as_ref().and_then(|p| cached(p, false));
                let toon = mat
                    .toon
                    .as_ref()
                    .and_then(|p| cached(p, false))
                    .or_else(|| {
                        let path = shared_path(shared_toon.folder(), mat.shared_toon)?;
                        cached(&path, true)
                    })
                    .or_else(|| ramps.fallback(self, &shared_toon, mat.shared_toon, &white));
                let mode = sphere_mode(mat, monitor, sphere.is_some());
                let data = material_data(
                    mat,
                    mode,
                    if accessory { 1. } else { 0. },
                    (first_actor + index + 1) as f32,
                    if mat.white_toon_fallback() || toon.is_some() { 1. } else { 0. },
                );
                let constants = self
                    .device
                    .create_buffer_init(&gpu::util::BufferInitDescriptor {
                        label: Some("Material"),
                        contents: bytemuck::cast_slice(&data),
                        usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
                    });
                let (material, monitor_bindings) = self.bind_material(
                    &constants,
                    &stroke_origin,
                    paint_view(source.as_ref(), &white),
                    paint_view(sphere.as_ref(), &white),
                    paint_view(toon.as_ref(), &white),
                    views.as_ref().filter(|_| monitor),
                );
                // Fit a soft shadow to projected positions, not
                // triangles. A vertex shared by six faces needs just one
                // projection. Keep material boundaries for animated opacity.
                let mut ground_vertices = Vec::new();
                if mat.cast_ground && monitor_bindings.is_none() {
                    on_floor.resize(model.vertices.len(), false);
                    for &i in &model.indices[range.start as usize..range.end as usize] {
                        if !std::mem::replace(&mut on_floor[i as usize], true) {
                            ground_vertices.push(i);
                        }
                    }
                    for &i in &ground_vertices {
                        on_floor[i as usize] = false;
                    }
                }
                let indices = &model.indices[range.start as usize..range.end as usize];
                let has_lip_morph = has_lips && indices.iter()
                    .any(|&i| original_uv[i as usize].mouth_detail != 0.);
                parts.push(Part {
                    // The same shell must face the camera in the viewport and
                    // the export, or a lamp will brighten the wrong side of the set.
                    inward_winding: accessory
                        && mat.double_sided
                        && inward_shell(
                            model,
                            &model.indices[range.start as usize..range.end as usize],
                        ),
                    original: data,
                    active: data,
                    slot,
                    constants: constants.clone(),
                    cast_ground: mat.cast_ground,
                    ground_vertices: ground_vertices.into_boxed_slice(),
                    // Determine this once on upload. Model-relative ink needs
                    // the extra silhouette only on animated facial materials.
                    has_lip_morph,
                    face_depth: if has_lip_morph { mark_face(model, indices, &eyes, &mut original_uv) } else { 0. },
                    cast_shadow: mat.cast_shadow,
                    mmd_cast_shadow: mat.casts_mmd_shadow(accessory),
                    indices: range,
                    material,
                    paint: source,
                    ramp_view: paint_view(toon.as_ref(), &white).clone(),
                    sphere_view: paint_view(sphere.as_ref(), &white).clone(),
                    edge: mat.edge,
                    source_double_sided: mat.double_sided,
                    double_sided: mat.double_sided,
                    translucent: mat.diffuse.w < 1.0,
                    screen: monitor_bindings,
                });
            }
            ensure!(
                first as usize == model.indices.len(),
                "材質の面数が一致しません: {}",
                model.name
            );
            // Accessory keys can switch shadows at any frame. Keep the
            // material mask in the mesh and check the animated flag at draw time.
            let ground_shadow = model.materials.iter().any(|m| m.cast_ground);
            // Use the undeformed height as the reference for model-relative widths.
            let edge_unit = if model.vertices.is_empty() {
                1.
            } else {
                let (low, high) = model
                    .vertices
                    .iter()
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                        (lo.min(v.pos.y), hi.max(v.pos.y))
                    });
                ((high - low) / 16.).max(0.00001)
            };
            let surface_buffer = self.device.create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: Some("UV and edge widths"),
                contents: bytemuck::cast_slice(&original_uv),
                usage: vertex_usage,
            });
            meshes.push(Mesh {
                #[cfg(target_os = "macos")]
                triangles: triangle::bind(&self.device, &self.triangle_layout, &indices, &vertex_buffer, &surface_buffer)?,
                rays: None, ray_ready: false,
                occlusion: self.device.create_buffer(&gpu::BufferDescriptor {
                    label: Some("Self-occlusion"),
                    size: (vertices.len().max(1)*size_of::<f32>()) as u64,
                    usage: vertex_usage,
                    mapped_at_creation: false,
                }),
                skin: compute.map(|p|skin::Resident::new(p, &self.device, model, accessory,
                    &vertex_buffer, &surface_buffer, &original_uv)),
                gpu_pose: false,
                surface: SurfaceOptions::for_actor(accessory),
                edge_unit,
                accessory,
                has_screen: parts.iter().any(|p| p.screen.is_some()),
                material_override: true,
                mmd_lighting: false,
                fx_owner: false,
                accessory_shadow_off: false,
                x_upload: None,
                original_uv,
                surface_buffer,
                uv_morphed: false,
                wire: None,
                vertices,
                vertex_buffer,
                indices,
                parts,
                ground_shadow,
                stroke_origin,
                last_stroke_origin: [0.; 4],
                ground_patch: None,
            });
        }
        let texture_counts = texture_counts(&images);
        Ok(Uploaded {
            generation: self.generation.clone(),
            append: self.append.clone(),
            device: self.device.clone(),
            textures: Arc::new(SceneTextures {
                images,
                paints,
                shared_only,
                remaining: texture_budget,
                white,
                ramps,
                settings: self.settings,
                shared_toon,
            }),
            texture_counts,
            meshes,
            screen,
        })
    }
}

impl Renderer {
    /// Read exactly what was submitted to the main preview, without rendering
    /// the pose a second time or including any of the editor's overlays.
    pub(crate) fn last_preview(&self) -> Result<image::RgbaImage> {
        let output = self.output.as_ref().context("プレビュー画像がありません")?;
        let encoder = self.device.create_command_encoder(&Default::default());
        let frame = output.submit(&self.queue, encoder, false, None);
        let size = frame.extent;
        let mut pixels = frame.read(&self.device, &output.staging, None)?;
        // The preview target uses BGRA, while PNG encodes RGBA.
        for p in pixels.chunks_exact_mut(4) { p.swap(0,2); }
        image::RgbaImage::from_raw(size.width, size.height, pixels)
            .context("プレビュー画像の大きさが一致しません")
    }

    pub(crate) fn has_screen(&self) -> bool {
        self.screen.is_some()
    }

    /// Source Reader returns top-down, opaque BGRA, matching the camera feed.
    pub(crate) fn monitor_movie(&mut self, frame: Option<&image::RgbaImage>) {
        let Some(screen) = &mut self.screen else {
            return;
        };
        screen.movie = frame.is_some();
        let Some(src) = frame else { return };
        let tex = &screen.feed.resolved;
        let (w, h) = (tex.width(), tex.height());
        let scaled;
        let src = if src.dimensions() == (w, h) {
            src
        } else {
            scaled = image::imageops::resize(src, w, h, image::imageops::FilterType::Triangle);
            &scaled
        };
        self.queue.write_texture(
            tex.as_image_copy(),
            src.as_raw(),
            gpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: None,
            },
            gpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
    pub fn draw_matte(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        width: u32,
        height: u32,
        index: usize,
        visible: bool,
    ) -> Result<Vec<u8>> {
        self.draw_pass(poses, camera, width, height, Some((index, visible)), true)
    }
    // When exporting multiple passes from one pose, transfer the skinned
    // vertices and material uniforms once. Every pass keeps its own depth.
    pub(crate) fn draw_pass(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        width: u32,
        height: u32,
        matte: Option<(usize, bool)>,
        upload_pose: bool,
    ) -> Result<Vec<u8>> {
        self.draw_scaled_pass(poses, camera, (width, height), 1, matte, upload_pose)
    }
    /// The camera and all stage passes use the larger surface. Only the
    /// final readback has the requested output size.
    pub(crate) fn draw_scaled_pass(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        size: (u32, u32),
        scale: u32,
        matte: Option<(usize, bool)>,
        upload_pose: bool,
    ) -> Result<Vec<u8>> {
        let targets = matte.map(|(i, visible)| ([i; 3], visible));
        let mut pixels = self.draw_channels(poses, camera, size, scale, targets, upload_pose)?;
        if matte.is_some() {
            expand_matte(&mut pixels);
        }
        Ok(pixels)
    }
    pub(crate) fn set_stage_receivers(&mut self,stages:&[usize]){
        // Negative designates a stage receiver with model shading. Only
        // positive values select the accessory shader or distant shadow.
        for (i,mesh) in self.meshes.iter_mut().enumerate(){
            if !mesh.accessory{
                let flag=if stages.contains(&i){-1.}else{0.};
                if mesh.parts.first().is_none_or(|p|p.original[3][0]==flag){continue}
                for part in &mut mesh.parts{
                    part.original[3][0]=flag;
                    part.active[3][0]=flag;
                    self.queue.write_buffer(&part.constants,0,bytemuck::cast_slice(&part.active));
                }
            }
        }
    }
    pub(crate) fn draw_shadow_channels(
        &mut self, poses: &[Pose], camera: &Camera, (w,h): (u32,u32),
        scale: u32, channels: [f32;3], casters:ShadowCasters, upload_pose: bool,
    ) -> Result<Vec<u8>> {
        ensure!(matches!(scale,1|2|4), "描画倍率を確認してください");
        let width=w.checked_mul(scale).context("描画の幅が大きすぎます")?;
        let height=h.checked_mul(scale).context("描画の高さが大きすぎます")?;
        self.shadow_channels=Some(channels);
        self.shadow_casters=casters;
        let result=self.render_pass(poses,camera,(width,height),scale,upload_pose,WireView::default(),None);
        self.shadow_channels=None;
        self.shadow_casters=ShadowCasters::All;
        result
    }
    // Visible masks share all geometry, depth and opacity. Each channel
    // receives a different white target with the same black occluders.
    pub(crate) fn draw_channels(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        (width, height): (u32, u32),
        scale: u32,
        matte: Option<([usize; 3], bool)>,
        upload_pose: bool,
    ) -> Result<Vec<u8>> {
        ensure!(matches!(scale, 1 | 2 | 4), "描画倍率を確認してください");
        let w = width.checked_mul(scale).context("描画の幅が大きすぎます")?;
        let h = height.checked_mul(scale).context("描画の高さが大きすぎます")?;
        ensure!(
            matte.is_none_or(|m| m.0.iter().all(|&i| i < poses.len())),
            "マット対象が見つかりません"
        );
        self.matte = matte;
        let result = self.render_pass(
            poses,
            camera,
            (w, h),
            scale,
            upload_pose,
            WireView::default(),
            None,
        );
        self.matte = None;
        result
    }
    pub fn draw(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        self.render_pass(poses, camera, (width, height), 1, true, WireView::default(), None)
    }
    // Only the editing view can request the debug layer. The topology buffer
    // is created once on first use per visible mesh, alongside the triangles.
    // Switching modes does not reload textures or rebuild the device.
    /// The monitor already sent the authored pose for all visible meshes.
    /// Only the active model has a different vertex alpha in the work view.
    pub(crate) fn update_work_alpha(&mut self, index: usize, pose: &Pose) -> Result<usize> {
        let mesh = self.meshes.get_mut(index).context("操作モデルが見つかりません")?;
        let alpha = pose.opacity.clamp(0., 1.);
        if alpha > 0. && pose.gpu_weights.is_some() && !mesh.parts.is_empty() {
            mesh.skin.as_mut().context("GPU 頂点変形を準備できません")?
                .update_opacity(&self.queue,alpha,pose.x_transform.map_or(1.,|(_,_,scale)|scale));
            mesh.x_upload = None;
            return Ok(0);
        }
        if alpha <= 0. || mesh.parts.is_empty() || mesh.vertices.first().is_none_or(|v| v.opacity == alpha) {
            return Ok(0);
        }
        ensure!(mesh.vertices.len() == pose.positions.len(), "ポーズの頂点数がモデルと一致しません");
        for vertex in &mut mesh.vertices {
            vertex.opacity = alpha;
        }
        // The next monitor frame must restore authored alpha even for a
        // stationary accessory whose transform would otherwise hit the cache.
        mesh.x_upload = None;
        if let Some(patch) = &mut mesh.ground_patch {
            patch.visible = false;
        }
        let bytes = bytemuck::cast_slice(&mesh.vertices);
        self.queue.write_buffer(&mesh.vertex_buffer, 0, bytes);
        Ok(bytes.len())
    }

    pub(crate) fn draw_work_view(
        &mut self,
        actors: &[crate::motion::Actor],
        poses: &[Pose],
        camera: &Camera,
        size: (u32, u32),
        upload_pose: bool,
        wire: WireView,
        coverage: Option<&mut Vec<u8>>,
    ) -> Result<Vec<u8>> {
        self.prepare_wire(actors, poses, wire)?;
        self.render_pass(poses, camera, size, 1, upload_pose, wire, coverage)
    }

    // Direct presentation and offscreen views need the same lazily-built
    // index buffers. Reuse them until the model is replaced or unloaded.
    pub(crate) fn prepare_wire(
        &mut self,
        actors: &[crate::motion::Actor],
        poses: &[Pose],
        wire: WireView,
    ) -> Result<()> {
        if wire.mode != WireMode::Off {
            ensure!(
                actors.len() == self.meshes.len() && poses.len() == actors.len(),
                "モデルとメッシュの数が一致しません"
            );
            for ((mesh, actor), pose) in self.meshes.iter_mut().zip(actors).zip(poses) {
                if mesh.wire.is_some() || pose.opacity <= 0. || mesh.parts.is_empty() {
                    continue;
                }
                let triangles = actor.model.indices.as_slice();
                ensure!(
                    triangles.len() <= u32::MAX as usize / 2
                        && size_of_val(triangles) as u64
                            <= self.device.limits().max_buffer_size / 2,
                    "ワイヤーの頂点数が大きすぎます"
                );
                let lines = wire_indices(triangles);
                mesh.wire = Some(self.device.create_buffer_init(
                    &gpu::util::BufferInitDescriptor {
                        label: Some("Work view mesh edges"),
                        contents: bytemuck::cast_slice(&lines),
                        usage: gpu::BufferUsages::INDEX,
                    },
                ));
            }
        }
        Ok(())
    }
    // Keep the auxiliary camera's color, depth and readback allocations apart
    // from the main viewport. Meshes, textures and the device stay shared.
    pub(crate) fn draw_monitor(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        width: u32,
        height: u32,
        upload_pose: bool,
    ) -> Result<Vec<u8>> {
        std::mem::swap(&mut self.output, &mut self.monitor_output);
        let result = self.render_pass(
            poses,
            camera,
            (width, height),
            1,
            upload_pose,
            WireView::default(),
            None,
        );
        std::mem::swap(&mut self.output, &mut self.monitor_output);
        result
    }
    pub(crate) fn release_monitor(&mut self) {
        self.monitor_output = None;
    }

    // Queue the displayed pose before the next edit can change GPU state.
    // Return immediately after submission, without mapping a preview buffer.
    pub(crate) fn submit_capture(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        (width, height): (u32, u32),
        wire: WireView,
        matte: Option<(usize, bool)>,
    ) -> Result<CaptureReadback> {
        ensure!(matte.is_none_or(|(i, _)| i < poses.len()), "マット対象が見つかりません");
        let separate = self.output.as_ref().is_none_or(|o| {
            (o.extent.width, o.extent.height) != (width, height) || o.scale != 1
        });
        let previous = separate.then(|| self.output.take());
        self.matte = matte.map(|(i, visible)| ([i; 3], visible));
        let wire = if matte.is_some() { WireView::default() } else { wire };
        let submitted = self.submit_pass(poses, camera, (width, height), 1, false, wire, false, Destination::Readback,&mut graph::Graph::default());
        self.matte = None;
        let (frame, staging) = if let Some(original) = previous {
            // Restore the interactive target on both success and error.
            let temporary = std::mem::replace(&mut self.output, original);
            (submitted?, temporary.context("出力画像を取得できません")?.staging)
        } else {
            let frame = submitted?;
            // Reuse color/depth, but the preview must not overwrite a buffer
            // that is still owned by the capture worker.
            let output = self.output.as_mut().unwrap();
            let next = Output::staging_buffer(&self.device, output.staging.size());
            (frame, std::mem::replace(&mut output.staging, next))
        };
        Ok(CaptureReadback { frame, device: self.device.clone(), staging, matte: matte.is_some() })
    }

    pub(crate) fn redraw_camera(
        &mut self, poses: &[Pose], camera: &Camera, size: (u32, u32),
    ) -> Result<Vec<u8>> {
        self.render_pass(poses, camera, size, 1, false, WireView::default(), None)
    }

    fn render_pass(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        size: (u32, u32),
        scale: u32,
        upload_pose: bool,
        wire: WireView,
        coverage: Option<&mut Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let begin = self.timing.as_ref().map(|_| std::time::Instant::now());
        let submitted = self.submit_pass(poses, camera, size, scale, upload_pose, wire, coverage.is_some(), Destination::Readback,&mut graph::Graph::default())?;
        let output = self.output.as_ref().unwrap();
        let mut pixels = submitted.read(&self.device, &output.staging, self.timing.as_mut())?;
        let compose = begin.map(|_| std::time::Instant::now());
        if let Some(mask) = coverage {
            // Coverage is needed only by the live viewport before plate composition.
            mask.clear();
            if self.style.transparent {
                mask.extend(pixels.chunks_exact(4).map(|p| p[3]));
            } else {
                mask.extend(pixels.chunks_exact_mut(4).map(|p| std::mem::replace(&mut p[3], 255)));
            }
        }
        if let (Some(t), Some(compose), Some(begin)) = (&mut self.timing, compose, begin) {
            t.count += 1;
            t.compose += compose.elapsed();
            t.longest = t.longest.max(begin.elapsed());
        }
        Ok(pixels)
    }

    fn submit_pass(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        (width, height): (u32, u32),
        scale: u32,
        upload_pose: bool,
        wire: WireView,
        coverage: bool,
        destination: Destination,
        graph:&mut graph::Graph,
    ) -> Result<SubmittedFrame> {
        let alt=self.post.second_view(destination != Destination::Preview).filter(|_|self.matte.is_none()
            && self.shadow_channels.is_none() && !wire.lines_only() && !coverage);
        if let Some((other,weight))=alt {
            self.submit_view(poses,&other,(width,height),scale,upload_pose,wire,coverage,
                destination,graph,Some(-1.))?;
            return self.submit_view(poses,camera,(width,height),scale,false,wire,coverage,
                destination,graph,Some(weight));
        }
        self.submit_view(poses,camera,(width,height),scale,upload_pose,wire,coverage,destination,graph,None)
    }
    fn submit_view(
        &mut self,
        poses:&[Pose],
        camera:&Camera,
        (width,height):(u32,u32),
        scale:u32,
        upload_pose:bool,
        wire:WireView,
        coverage:bool,
        destination: Destination,
        graph:&mut graph::Graph,
        shot:Option<f32>,
    )->Result<SubmittedFrame>{
        let readback = destination != Destination::Preview;
        let prepare = self.timing.as_ref().map(|_| std::time::Instant::now());
        ensure!(
            poses.len() == self.meshes.len(),
            "モデルとポーズの数が一致しません"
        );
        self.draw_indices.clear();
        self.draw_seen.resize(poses.len(), false);
        self.draw_seen.fill(false);
        for index in self.draw_order.iter().copied().chain(0..poses.len()) {
            if let Some(used) = self.draw_seen.get_mut(index)
                && !*used
            {
                *used = true;
                self.draw_indices.push(index);
            }
        }
        let extent = gpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        if self.output.as_ref().is_none_or(|o| o.extent != extent || o.scale != scale) {
            // Give up the superseded preview before allocating its replacement.
            if self.limit_cache { self.output = None; }
            self.output = Some(Output::new(
                &self.device,
                &self.frame_layout,
                &self.sampler,
                extent,
                self.samples,
                scale,
            )?);
        }
        // Keep the same working format through both camera views, grading,
        // plate composition and reduction. Invalidate typed scratch surfaces
        // only when the scene input switches precision.
        let output = self.output.as_mut().unwrap();
        let wide = self.scene_clear.as_ref().is_some_and(|input| input.floating)
            && self.matte.is_none() && self.shadow_channels.is_none() && wire.mode == WireMode::Off;
        if wide != output.target.float_scene.is_some() {
            output.post.take();
            output.target.float_scene = wide.then(||
                resolve::FloatScene::new(&self.device, extent, self.samples, scale));
        }
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        if let Some(screen) = &mut self.screen {
            // A direct object pass and its enclosing scene must agree on
            // the target format, even for recursive monitor captures.
            let wide = self.scene_clear.as_ref().is_some_and(|s| {
                s.overlays.iter().any(|p| p.supported() && p.floating())
            });
            for dest in [&mut screen.inner, &mut screen.feed] {
                if wide {
                    dest.float_scene.get_or_insert_with(|| resolve::FloatScene::new(
                        &self.device, dest.resolved.size(), self.samples, 1));
                } else {
                    dest.float_scene = None;
                }
            }
        }
        let output = self.output.as_ref().unwrap();
        let mut camera = *camera;
        if self.style.shadows != Shadows::Soft {
            camera.shadow_distance = camera.shadow_step_distance;
        }
        if self.matte.is_some() || matches!(self.style.shadows, Shadows::Off | Shadows::Floor | Shadows::Dxr) {
            camera.shadow_mode = 0;
        }
        if self.matte.is_none() && self.style.shadows == Shadows::Soft && !camera.shadow_keyed {
            camera.shadow_mode = 1;
        }
        // Lines alone do not need shadow or stage screen passes. Retain the
        // monitor's shadow maps to avoid reallocating them twice per frame.
        if wire.lines_only() {
            camera.shadow_mode = 0;
        }
        if self.matte.is_none() && !wire.lines_only() {
            let active = camera.shadow_mode != 0;
            let size = if !active {
                1
            } else if self.style.high_resolution_shadows {
                4096
            } else {
                SHADOW_SIZE
            };
            // The camera-centred map misses far walls and rigging. Use
            // the stage-only map in both modes, never on the performers.
            let distant = active && !(self.style.look == Look::Mmd && self.style.shadows == Shadows::Scene)
                && self
                    .meshes
                    .iter()
                    .zip(poses)
                    .any(|(mesh, pose)| mesh.accessory && pose.cast && pose.opacity >= 0.45
                        && mesh.parts.iter().any(|part| part.cast_shadow && part.screen.is_none()));
            if self.shadows.size != size || self.shadows.distant != distant {
                self.shadows = ShadowMaps::new(&self.device, &self.shadow_layout, size, distant);
            }
        }
        let camera = &camera;
        let mut frame = Frame::new(camera, width as f32 / height as f32, self.shadows.size);
        let size = [width, height];
        frame.set_raster(size, self.post.output_pixels(size, readback), self.samples);
        if self.scene_clear.is_some() {
            let vp = fx_camera_matrix(camera, width as f32 / height as f32);
            frame.world_to_clip = fx_projection(vp, width, height).to_cols_array_2d();
        } else if self.style.look == Look::Mmd && !self.style.requires_dxr() {
            let vp = Mat4::from_cols_array_2d(&frame.world_to_clip);
            frame.world_to_clip = fx_projection(vp, width, height).to_cols_array_2d();
        }
        frame.sampling[1] = u32::from(self.scene_clear.is_some() ||
            (self.style.look == Look::Mmd && !self.style.requires_dxr()));
        if self.style.look == Look::Mmd && self.style.shadows == Shadows::Scene && camera.shadow_mode != 0 {
            let (view, projection) = fx_light_matrices(camera);
            frame.world_to_shadow = (projection * view).to_cols_array_2d();
            frame.shadow_params[1] = 1. / self.shadows.size as f32;
            frame.sampling[1] |= 2;
        }
        frame.sampling[0] = u32::from(self.live_filter == Some(LiveFilter::BaseLevel));
        frame.right[3] = (self.style.ground_brightness * 0.5).clamp(0., 1.);
        frame.up[3] = self.style.ground_opacity.clamp(0., 1.);
        if let Some((ids, _)) = self.matte {
            frame.matte_ids[..3].copy_from_slice(&ids.map(|i| (i + 1) as f32));
        }
        if let Some(ids) = self.shadow_channels {
            frame.matte_ids=[ids[0],ids[1],ids[2],1.];
        }
        // The spare channel is shared with the monitor pass. No pipeline
        // rebuild or changes to per-model materials are needed on a switch.
        frame.shadow_params[2] = match self.style.look {
            Look::Mmd => 0.,
            Look::Soft => 1.,
            Look::Realistic => 2.,
        };
        frame.shadow_params[3] = if self.style.shadows == Shadows::Soft
            || (self.style.shadows == Shadows::Scene && self.style.look != Look::Mmd)
        { 1. } else { 0. };
        let mut needs_screen = false;
        for (index, (mesh, pose)) in self.meshes.iter_mut().zip(poses).enumerate() {
            // An accessory with a material FX is drawn by its effect, not
            // again as the original, untransformed carrier geometry.
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            {
                mesh.fx_owner = self.scene_clear.as_ref().is_some_and(|input| {
                    input.overlays.iter().any(|draw| draw.owner == Some(index))
                });
            }
            if pose.opacity <= 0.0 || mesh.parts.is_empty() {
                continue;
            }
            let surface = self
                .surfaces
                .iter()
                .find(|v| v.0 == index && v.1.is_valid())
                .map(|v| v.1)
                .unwrap_or_else(|| SurfaceOptions::for_actor(mesh.accessory));
            needs_screen |= self.matte.is_none() && self.shadow_channels.is_none()
                && surface.textures
                && !wire.lines_only()
                && matches!(self.style.screen_mode, 1 | 2)
                && self.screen.is_some()
                && mesh.has_screen;
            if !upload_pose {
                continue;
            }
            ensure!(
                (pose.gpu_weights.is_some() && mesh.skin.is_some())
                    || (mesh.vertices.len() == pose.positions.len()
                    && mesh.vertices.len() == pose.normals.len()),
                "ポーズの頂点数がモデルと一致しません"
            );
            let alpha = pose.opacity.clamp(0.0, 1.0);
            // Static materials need no CPU remapping per frame. Retain one
            // reset after a material morph returns to its neutral state.
            let mmd_lighting = self.style.look == Look::Mmd;
            if mmd_lighting && !mesh.accessory {
                // MMD 9.32 uses the second joint by index, independent of its
                // name. Keep it per actor so camera moves never rewrite materials.
                let origin = pose.joints.get(1).filter(|p| p.is_finite())
                    .map_or([0.; 4], |p| p.extend(1.).to_array());
                if origin != mesh.last_stroke_origin {
                    self.queue.write_buffer(&mesh.stroke_origin, 0, bytemuck::bytes_of(&origin));
                    mesh.last_stroke_origin = origin;
                }
            }
            let accessory_shadow_off = mesh.accessory && mmd_lighting && !pose.cast;
            if mesh.surface != surface || mesh.mmd_lighting != mmd_lighting
                || mesh.accessory_shadow_off != accessory_shadow_off
                || mesh.material_override || !pose.materials.is_empty()
            {
                mesh.surface = surface;
                mesh.mmd_lighting = mmd_lighting;
                mesh.accessory_shadow_off = accessory_shadow_off;
                mesh.material_override = !pose.materials.is_empty();
                for part in &mut mesh.parts {
                    // X files can put different artwork on two coincident faces.
                    // Use MMD's winding in all passes, including masks and depth.
                    part.double_sided = part.source_double_sided
                        && !(mesh.accessory && mmd_lighting && !surface.additive);
                    let original = &part.original;
                    let mut data = pose.materials.get(part.slot).map_or(*original, |mat| {
                        material_data(
                            mat,
                            original[1][3],
                            original[3][0],
                            original[3][1],
                            original[8][0],
                        )
                    });
                    // MMD 9.32 applies material colour and opacity, leaving the
                    // extra PMX texture, sphere and toon factors to effects.
                    if mmd_lighting {
                        data[4..7].copy_from_slice(&original[4..7]);
                        data[9..12].copy_from_slice(&original[9..12]);
                    }
                    mesh.surface.adjust(&mut data, part, mesh.edge_unit, mmd_lighting);
                    if accessory_shadow_off { data[3][3] = 0.; }
                    if part.active != data {
                        if part.cast_ground
                            && (part.active[0][3] != data[0][3] || part.active[8][1] != data[8][1])
                            && let Some(patch) = &mut mesh.ground_patch
                        {
                            patch.visible = false;
                        }
                        self.queue
                            .write_buffer(&part.constants, 0, bytemuck::cast_slice(&data));
                        part.active = data;
                        part.translucent = data[0][3] < 1.;
                    }
                }
            }
            let uv_morphed = !pose.uvs.is_empty() || !pose.extra_uvs.is_empty();
            // Rigid attachments can span thousands of triangles. If their
            // final transform and opacity haven't moved, the GPU still has
            // exactly the right vertex buffer from the previous sample.
            let upload = pose.x_transform.map(|placement| (placement, alpha));
            if upload.is_some() && mesh.x_upload == upload && mesh.gpu_pose == pose.gpu_weights.is_some()
                && !uv_morphed && !mesh.uv_morphed {
                continue;
            }
            mesh.x_upload = upload;
            mesh.gpu_pose = pose.gpu_weights.is_some();
            if let Some(weights) = &pose.gpu_weights {
                mesh.skin.as_mut().context("GPU 頂点変形を準備できません")?
                    .stage(&self.queue,pose,alpha,weights)?;
                if let Some(patch) = &mut mesh.ground_patch { patch.visible = false; }
                // On a switch back to CPU, reset any UV offsets written on the GPU.
                mesh.uv_morphed = !mesh.accessory;
                continue;
            }
            if uv_morphed {
                let changed = &mut self.surface_scratch;
                changed.clone_from(&mesh.original_uv);
                for (dst, uv) in changed.iter_mut().zip(&pose.uvs) {
                    dst.uv = uv.to_array();
                }
                for (dst, uv) in changed.iter_mut().zip(&pose.extra_uvs) {
                    dst.extra_uv = uv.to_array();
                }
                self.queue.write_buffer(&mesh.surface_buffer, 0, bytemuck::cast_slice(changed));
            } else if mesh.uv_morphed {
                self.queue.write_buffer(&mesh.surface_buffer, 0, bytemuck::cast_slice(&mesh.original_uv));
            }
            mesh.uv_morphed = uv_morphed;
            for ((dst, pos), normal) in mesh
                .vertices
                .iter_mut()
                .zip(&pose.positions)
                .zip(&pose.normals)
            {
                dst.position = pos.to_array();
                dst.normal = normal.to_array();
                dst.opacity = alpha;
            }
            if let Some(patch) = &mut mesh.ground_patch {
                patch.visible = false;
            }
            self.queue
                .write_buffer(&mesh.vertex_buffer, 0, bytemuck::cast_slice(&mesh.vertices));
        }
        let encode = prepare.map(|_| std::time::Instant::now());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let additive = self.matte.is_none() && self.shadow_channels.is_none()
            && self.style.transparent
            && self.meshes.iter().any(|m| m.surface.additive);
        let fix_alpha = additive && !wide;
        let shadows=self.style.shadows==Shadows::Dxr;
        let reflection=self.style.dxr.enabled() && self.shadow_channels.is_none();
        let floor=shadows && self.style.ground && frame.up[3]>0.;
        let flags=reflection as u32 | ((shadows as u32)<<1) | ((floor as u32)<<2);
        let hardware=self.hardware.supported && flags!=0 && self.matte.is_none() && !wire.lines_only();
        if !hardware && (upload_pose || !self.style.requires_dxr()) {
            self.hardware.clear();
            self.shadows.bind_rays(&self.device,&self.shadow_layout,None);
        }
        let request = graph::Request {
            hardware,frame:&frame, maps:&self.shadows, rebuild_pose:upload_pose,
            compute:self.meshes.iter().filter(|m|m.skin.as_ref().is_some_and(|s|s.queued)).count(),
            trace: if upload_pose {self.meshes.iter().filter(|m|m.rays.is_some())
                .map(|m|m.vertices.len() as u64*4).sum()} else {0},
            contact:self.style.shadows == Shadows::Soft && self.style.ground && frame.up[3]>0.
                && frame.light_ray[1] < -0.02 && self.matte.is_none() && !wire.lines_only(),
            feed:needs_screen && self.screen.is_some(), reduce:output.reduction.is_some() && shot!=Some(-1.),
            reflect_feed:hardware && reflection,
        };
        for node in graph.compile(request,&mut self.graph_counts) {
            use graph::Node;
            match node {
                Node::Deform => self.skin.as_ref().context("GPU 頂点変形が無効です")?
                    .encode(&mut self.meshes,&mut encoder,&self.queue),
                Node::Occlusion => self.skin.as_ref().and_then(|p|p.rays.as_ref())
                    .context("レイトレーシングを準備できません")?.encode(&self.meshes,&mut encoder),
                Node::Hardware => {
                    let texture=self.hardware.trace(dxr::Request{
                        source:&self.pipeline_source,queue:&self.queue,encoder:&mut encoder,
                        meshes:&self.meshes,poses,frame:&frame,frame_group:&output.target.frame_group,
                        extent,style:self.style.dxr,flags,casters:self.shadow_casters,upload_pose,readback,
                        screen: if needs_screen {
                            dxr::ScreenSource::Camera
                        } else if self.style.screen_mode == 3 && self.screen.as_ref().is_some_and(|s| s.movie) {
                            dxr::ScreenSource::Movie
                        } else {
                            dxr::ScreenSource::None
                        },
                    })?;
                    if texture.is_some() {
                        // Soft shadows interleave emitter samples across adjacent rays.
                        let soft = shadows && self.style.dxr.spread > 0.;
                        frame.light_count[1] = flags | ((soft as u32) << 3);
                    }
                    self.shadows.bind_rays(&self.device,&self.shadow_layout,texture);
                }
                Node::Contact => {
                    for (i,(mesh, pose)) in self.meshes.iter_mut().zip(poses).enumerate() {
                        if !self.shadow_casters.includes(i,mesh) || !mesh.ground_shadow
                            || !pose.cast
                            || mesh.surface.additive
                            || pose.opacity <= 0.
                            || mesh.parts.is_empty()
                        {
                            continue;
                        }
                        let floor = self.floor.get_or_insert_with(|| {
                            ModernGround::new(
                                &self.device,
                                &self.frame_layout,
                                &self.material_layout,
                                &self.floor_shader,
                                self.samples,
                            )
                        });
                        floor.prepare(
                            &self.device,
                            &self.queue,
                            &mut encoder,
                            &output.target.frame_group,
                            frame.light_ray,
                            mesh,
                            self.skin.as_ref().and_then(|p| p.contact.as_ref()),
                            &mut self.graph_counts,
                        )?;
                    }
                }
                Node::Depth => {
                    // The main uniform is written before submit in encode_stage.
                    // The depth attachment is never sampled during this pass.
                    for far in [false, true] {
                        if far && !self.shadows.distant {
                            break;
                        }
                        let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                            label: Some("Directional shadow"),
                            color_attachments: &[],
                            depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                                view: if far {
                                    &self.shadows.far
                                } else {
                                    &self.shadows.near
                                },
                                depth_ops: Some(gpu::Operations {
                                    load: gpu::LoadOp::Clear(1.),
                                    store: gpu::StoreOp::Store,
                                }),
                                stencil_ops: None,
                            }),
                            timestamp_writes: None,
                            occlusion_query_set: None,
                        });
                        let mmd_depth = frame.sampling[1] & 2 != 0;
                        let alpha_test = if mmd_depth { 0.01 } else { 0.45 };
                        pass.set_pipeline(if far { &self.pipelines.far_caster }
                            else if mmd_depth { &self.pipelines.mmd_caster }
                            else { &self.pipelines.caster });
                        pass.set_bind_group(0, &output.target.frame_group, &[]);
                        for &index in &self.draw_indices {
                            let (mesh, pose) = (&self.meshes[index], &poses[index]);
                            if mesh.fx_owner || !self.shadow_casters.includes(index,mesh) || (far && !mesh.accessory)
                                || !pose.cast
                                || mesh.surface.additive
                                || pose.opacity < alpha_test
                                || mesh.parts.is_empty()
                            {
                                continue;
                            }
                            mesh.bind_vertices(&mut pass);
                            pass.set_index_buffer(mesh.indices.slice(..), gpu::IndexFormat::Uint32);
                            for part in &mesh.parts {
                                // X has no per-material shadow bit. In MMD the accessory
                                // switch enables ZPlot; the pixel shader then tests alpha.
                                // Other styles can keep their opaque-caster policy.
                                let cast = if mmd_depth { part.mmd_cast_shadow } else { part.cast_shadow };
                                if !cast || part.active[0][3] < alpha_test || part.screen.is_some() {
                                    continue;
                                }
                                pass.set_bind_group(1, &part.material, &[]);
                                pass.draw_indexed(part.indices.clone(), 0, 0..1);
                            }
                        }
                    }
                }
                Node::Inner | Node::Feed => {
                    let targets = self.screen.as_ref().context("スクリーンの描画先がありません")?;
                    let monitor = Camera {
                        fov: camera.output_fov,
                        preview_half_height: None,
                        ..*camera
                    };
                    let aspect = if self.style.screen_mode == 2 {
                        4. / 3.
                    } else {
                        camera.aspect.max(0.001)
                    };
                    let mut capture = Frame::new(&monitor, aspect, self.shadows.size);
                    let (output, stage) = if matches!(node, Node::Inner) {
                        (&targets.inner, StagePass::Inner)
                    } else {
                        (&targets.feed, StagePass::Feed)
                    };
                    let size = output.resolved.size();
                    let raster = [size.width, size.height];
                    capture.set_raster(raster, self.post.output_pixels(raster, true), self.samples);
                    capture.sampling = frame.sampling;
                    if frame.sampling[1] & 1 != 0 {
                        let projection = if self.scene_clear.is_some() {
                            fx_camera_matrix(&monitor, aspect)
                        } else {
                            Mat4::from_cols_array_2d(&capture.world_to_clip)
                        };
                        capture.world_to_clip = fx_projection(projection, size.width, size.height)
                            .to_cols_array_2d();
                    }
                    capture.world_to_shadow = frame.world_to_shadow;
                    capture.shadow_params[1] = frame.shadow_params[1];
                    capture.right[3] = frame.right[3];
                    capture.up[3] = frame.up[3];
                    capture.shadow_params[2..].copy_from_slice(&frame.shadow_params[2..]);
                    capture.share_rays(&frame);
                    self.encode_stage(&mut encoder, poses, output, &capture, stage);
                    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
                    if let Some(input) = self.scene_clear.as_ref() {
                        let mut passes = crate::mme_portable::PassEncoder::new(
                            &mut encoder, &self.device, &self.queue,
                        );
                        self.fx_draw_overlays(&mut passes, poses, &input.overlays, &monitor,
                            aspect, matches!(node, Node::Inner))?;
                    }
                }
                Node::View => {
                    self.encode_stage(
                        &mut encoder, poses, &output.target, &frame, StagePass::Main { wire, coverage, additive },
                    );
                    if self.matte.is_none() && self.shadow_channels.is_none() && !wire.lines_only() {
                        self.post.encode(self,output,poses,camera,&mut encoder,readback,fix_alpha)?;
                        if let Some(weight)=shot {
                            self.post.blend_views(self,output,&mut encoder,weight);
                        }
                    }
                    if let Some(scene) = &output.target.float_scene
                        && shot != Some(-1.)
                    {
                        let display = (destination != Destination::Shared)
                            .then_some(&output.target.resolved_view);
                        scene.encode(&mut encoder, display);
                    }
                }
                Node::Resolve if wide && destination == Destination::Shared => {
                    // The FX input already has a floating-point reduction.
                }
                Node::Resolve => output.reduction.as_ref().context("縮小先がありません")?
                    .encode(&mut encoder, scale, fix_alpha),
            }
        }
        if let (Some(t), Some(prepare), Some(encode)) = (&mut self.timing, prepare, encode) {
            t.prepare += encode - prepare;
            t.encode += encode.elapsed();
        }
        if destination != Destination::Readback || shot==Some(-1.) {
            // A native viewport samples the resolved color directly. The GPU
            // queue orders the subsequent composition; no map or wait here.
            let started=self.timing.as_ref().map(|_|std::time::Instant::now());
            let rendered = self.queue.submit([encoder.finish()]);
            if let (Some(t),Some(start))=(&mut self.timing,started){
                t.submit+=start.elapsed();
                t.count+=1;
            }
            return Ok(SubmittedFrame { rendered, extent, pitch: 0, fix_alpha });
        }
        Ok(output.submit(&self.queue, encoder, fix_alpha && output.reduction.is_none(), self.timing.as_mut()))
    }

    fn encode_stage(
        &self,
        encoder: &mut gpu::CommandEncoder,
        poses: &[Pose],
        output: &Target,
        frame: &Frame,
        stage: StagePass,
    ) {
        self.queue
            .write_buffer(&output.frame_buffer, 0, bytemuck::bytes_of(frame));
        // Supersampled jobs have their own resolve. Masks and wireframes
        // retain exact per-pixel coverage and discrete selection colours.
        let float_scene = output.float_scene.as_ref();
        let pipelines = if float_scene.is_some() {
            self.pipeline_source.float_pipelines[usize::from(self.samples > 1)]
                .get_or_init(|| self.pipeline_source.build_for(self.samples, resolve::FLOAT_COLOR))
        } else {
            self.pipelines.as_ref()
        };
        let resolved = float_scene.map_or(&output.resolved_view, |s| &s.color);
        let additive_coverage = float_scene
            .filter(|_| matches!(stage, StagePass::Main { additive: true, .. }))
            .map(|s| s.additive(&self.device));
        let samples = match float_scene {
            Some(s) => s.msaa.as_ref(),
            None => output.msaa.as_ref().map(|a| &a.color),
        };
        let fine_edges = output.msaa.as_ref().filter(|_| float_scene.is_none()).filter(|_| {
            matches!(stage, StagePass::Main { wire, .. } if wire.mode == WireMode::Off)
                && self.matte.is_none()
                && self.shadow_channels.is_none()
                && frame.light_count[3] as f32 <= 1.5 * frame.output_pixels[1]
        });
        {
            let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some(match stage {
                    StagePass::Inner => "Inner screen capture",
                    StagePass::Feed => "Screen capture",
                    StagePass::Main { .. } => "Stage",
                }),
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: additive_coverage.map_or(samples.unwrap_or(resolved), |a| &a.view),
                    resolve_target: samples.filter(|_| fine_edges.is_none() && additive_coverage.is_none()).map(|_| resolved),
                    ops: gpu::Operations {
                        load: gpu::LoadOp::Clear(
                            if self.matte.is_some() || self.shadow_channels.is_some()
                                || (self.style.transparent && matches!(stage, StagePass::Main { .. }))
                            {
                                gpu::Color::TRANSPARENT
                            } else if matches!(stage, StagePass::Main { coverage: true, .. }) {
                                // Keep the configured RGB clear. Coverage uses the alpha byte.
                                gpu::Color { a: 0., ..self.scene_clear.as_ref().map_or(gpu::Color::WHITE, |s| s.clear) }
                            } else if matches!(stage, StagePass::Main { .. }) {
                                self.scene_clear.as_ref().map_or(gpu::Color::WHITE, |s| s.clear)
                            } else {
                                gpu::Color::WHITE
                            },
                        ),
                        store: if output.msaa.is_some() && fine_edges.is_none() && additive_coverage.is_none() {
                            gpu::StoreOp::Discard
                        } else {
                            gpu::StoreOp::Store
                        },
                    },
                })],
                depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                    view: &output.depth,
                    depth_ops: Some(gpu::Operations {
                        load: gpu::LoadOp::Clear(1.0),
                        store: if fine_edges.is_some() { gpu::StoreOp::Store } else { gpu::StoreOp::Discard },
                    }),
                    stencil_ops: Some(gpu::Operations {
                        load: gpu::LoadOp::Clear(0),
                        store: gpu::StoreOp::Discard,
                    }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &output.frame_group, &[]);
            pass.set_bind_group(2, &self.shadows.group, &[]);
            let wire = match stage {
                StagePass::Main { wire, .. } => wire,
                StagePass::Inner | StagePass::Feed => WireView::default(),
            };
            enum Layer {
                Solid,
                Shadow,
                Translucent,
                Additive,
                Outline,
            }
            // The floor uses 0 and 1. Keep distinct stencil references for
            // open shells so one light never masks a different light.
            let mut reference = 1;
            for layer in [
                Layer::Solid,
                Layer::Shadow,
                Layer::Translucent,
                Layer::Additive,
                Layer::Outline,
            ] {
                if wire.lines_only() {
                    break;
                }
                if matches!(layer, Layer::Shadow)
                    && (self.matte.is_some()
                        || self.style.shadows == Shadows::Off
                        || self.style.ground_opacity <= 0.
                        || (!self.style.ground && self.style.shadows != Shadows::Floor))
                {
                    continue;
                }
                if matches!(layer,Layer::Shadow) && self.style.shadows==Shadows::Dxr {
                    // The ground is one depth-tested surface. Blend it once,
                    // independently of the number of casters and lights.
                    if frame.light_count[1]&4!=0
                        && let Some(part)=self.meshes.iter().find_map(|m|m.parts.first()) {
                        pass.set_pipeline(&pipelines.ray_floor);
                        pass.set_bind_group(1,&part.material,&[]);
                        pass.draw(0..3,0..1);
                    }
                    continue;
                }
                if matches!(layer, Layer::Outline) && !self.style.edges {
                    continue;
                }
                for &index in &self.draw_indices {
                    let (mesh, pose) = (&self.meshes[index], &poses[index]);
                    if mesh.fx_owner { continue; }
                    // In MMD the on-stage screen sees the same additive
                    // lights as the output camera.
                    let additive = mesh.surface.additive
                        && self.matte.is_none()
                        && (mesh.mmd_lighting || matches!(stage, StagePass::Main { .. }));
                    if !matches!(layer, Layer::Outline)
                        && additive != matches!(layer, Layer::Additive)
                    {
                        continue;
                    }
                    if self
                        .matte
                        .is_some_and(|(ids, visible)| !visible && ids[0] != index)
                    {
                        continue;
                    }
                    if pose.opacity <= 0.0 || mesh.parts.is_empty() {
                        continue;
                    }
                    if matches!(layer, Layer::Shadow)
                        && (!self.shadow_casters.includes(index,mesh) || !mesh.ground_shadow
                            || !pose.cast
                            || frame.light_ray[1] >= -0.02
                            || (self.style.shadows == Shadows::Soft && mesh.surface.additive))
                    {
                        continue;
                    }
                    if matches!(layer, Layer::Shadow)
                        && self.style.shadows == Shadows::Soft
                        && let Some(floor) = &self.floor
                        && let Some(patch) = mesh.ground_patch.as_ref().filter(|p| p.visible)
                    {
                        pass.set_pipeline(if float_scene.is_some() { &floor.float_draw } else { &floor.draw });
                        pass.set_bind_group(1, &patch.sample_mask, &[]);
                        pass.draw(0..6, 0..1);
                        continue;
                    }
                    #[cfg(target_os = "macos")]
                    if self.samples == 1 && matches!(layer, Layer::Solid | Layer::Translucent | Layer::Additive) {
                        let Some(group) = mesh.triangles.as_ref() else { continue };
                        pass.set_bind_group(3, group, &[]);
                    }
                    mesh.bind_vertices(&mut pass);
                    pass.set_index_buffer(mesh.indices.slice(..), gpu::IndexFormat::Uint32);
                    let mmd_ground = matches!(layer, Layer::Shadow) && mesh.mmd_lighting
                        && !mesh.accessory && self.style.shadows != Shadows::Soft;
                    for part in &mesh.parts {
                        if matches!(layer, Layer::Shadow) && !part.cast_ground {
                            continue;
                        }
                        let opacity = if mmd_ground { part.active[13][1] } else { part.active[0][3] };
                        if opacity <= 0. {
                            continue;
                        }
                        // Mask passes do not update monitor textures.
                        // Give these surfaces their actual opaque footprint.
                        let material = match (&part.screen, stage) {
                            (Some(screen), _) if self.matte.is_some() || self.shadow_channels.is_some() => &screen.dark,
                            (Some(screen), _)
                                if self.style.screen_mode == 0
                                    || (self.style.screen_mode == 3
                                        && !self.screen.as_ref().is_some_and(|s| s.movie)) =>
                            {
                                &screen.source
                            }
                            (Some(screen), StagePass::Inner) => &screen.source,
                            (Some(screen), StagePass::Feed) => &screen.inner,
                            _ => &part.material,
                        };
                        // Primitive indices restart for each material draw.
                        let first = if cfg!(target_os = "macos") && self.samples == 1
                            && !matches!(layer, Layer::Outline | Layer::Shadow) {
                            part.indices.start
                        } else { 0 };
                        let pipeline = match layer {
                            Layer::Shadow if part.screen.is_some()
                                || (part.translucent && (mesh.accessory || !mesh.mmd_lighting)) => continue,
                            Layer::Shadow => &pipelines.shadow,
                            Layer::Outline if part.active[3][2] != 0. && part.active[7][3] > 0. => {
                                &pipelines.ink
                            }
                            Layer::Outline => continue,
                            // MMD uses the authored face winding even for additive X
                            // meshes. Reversing a cone samples its opposite UVs.
                            Layer::Additive if !mesh.mmd_lighting && part.inward_winding && reference < 255 => {
                                // Draw the outside first. When the viewer looks
                                // into the opening, the rear surface is visible
                                // only where the first draw did not contribute.
                                reference += 1;
                                pass.set_stencil_reference(reference);
                                pass.set_pipeline(&pipelines.additive_inward);
                                pass.set_bind_group(1, material, &[]);
                                pass.draw_indexed(part.indices.clone(), 0, first..first + 1);
                                &pipelines.additive_open
                            }
                            Layer::Additive => &pipelines.additive,
                            Layer::Solid | Layer::Translucent => {
                                let transparent = part.translucent || pose.opacity < 1.0;
                                if transparent != matches!(layer, Layer::Translucent) {
                                    continue;
                                }
                                if part.double_sided {
                                    &pipelines.two_sided
                                } else {
                                    &pipelines.solid
                                }
                            }
                        };
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(1, material, &[]);
                        if matches!(layer, Layer::Outline) {
                            let count = part.rear_instances(pose.opacity, frame.output_pixels[2]);
                            if count > 0 {
                                pass.draw_indexed(part.indices.clone(), 0, 0..count);
                            }
                            if part.needs_contour(pose.opacity) {
                                pass.set_pipeline(&pipelines.ink_contour);
                                pass.draw_indexed(part.indices.clone(), 0, 2..3);
                            }
                        } else {
                            pass.draw_indexed(part.indices.clone(), 0, first..first + 1);
                        }
                    }
                }
            }
            if wire.mode != WireMode::Off {
                // The first wire fragment wins a sample, giving the active
                // model priority and preventing dense shared edges darkening.
                pass.set_pipeline(&pipelines.wireframe);
                let selected = std::iter::once(wire.selected).filter(|&i| i < poses.len());
                let others = self
                    .draw_indices
                    .iter()
                    .copied()
                    .filter(|&i| i != wire.selected);
                for index in selected.chain(others) {
                    let mesh = &self.meshes[index];
                    let Some(edges) = &mesh.wire else { continue };
                    if poses[index].opacity <= 0. {
                        continue;
                    }
                    mesh.bind_vertices(&mut pass);
                    pass.set_index_buffer(edges.slice(..), gpu::IndexFormat::Uint32);
                    // The low bit always marks the selected mesh, regardless of theme.
                    let palette = if !wire.lines_only() { 0 } else if wire.light_surface { 4 } else { 2 };
                    let variant = palette + u32::from(index == wire.selected);
                    for part in &mesh.parts {
                        if part.active[0][3] <= 0.001 {
                            continue;
                        }
                        pass.set_bind_group(1, &part.material, &[]);
                        pass.draw_indexed(
                            part.indices.start * 2..part.indices.end * 2,
                            0,
                            variant..variant + 1,
                        );
                    }
                }
            }
        }
        if let Some(blend) = additive_coverage {
            blend.encode(encoder, resolved);
        } else if let Some(msaa) = fine_edges {
            resolve::fine_edges(&self.device, encoder, &self.pipeline_source.edge_resolve,
                                msaa, &output.resolved_view,
                                !self.style.transparent && matches!(stage, StagePass::Main { coverage: true, .. }),
                                self.scene_clear.as_ref().map_or(self.style.look == Look::Mmd, |s| s.display_msaa)
                                    && !self.style.transparent && self.matte.is_none());
        }
    }
}

#[cfg(test)]
mod wire_tests {
    use super::{Style, WireMode, WireView, wire_indices};

    #[test]
    fn wireframe_is_preview_only_and_keeps_material_ranges() {
        let edges = wire_indices(&[8, 1, 2, 2, 1, 7]);
        assert_eq!(&edges[..6], &[8, 1, 1, 2, 2, 8]);
        assert_eq!(&edges[6..], &[2, 1, 1, 7, 7, 2]);
        let normal = WireView::default();
        assert_eq!(WireMode::Off.for_view(true, 7), normal);
        for mode in [WireMode::Overlay, WireMode::Lines] {
            let view = mode.for_view(true, 7);
            assert_eq!(view.mode, mode);
            assert_eq!(view.selected, 7);
            assert_eq!(view.lines_only(), mode == WireMode::Lines);
            assert_eq!(mode.for_view(false, 7), normal);
        }
        // Older projects stored a debug flag together with output settings.
        let style: Style = serde_json::from_str(r#"{"wireframe":true}"#).unwrap();
        assert_eq!(style, Style::default());
    }
}
