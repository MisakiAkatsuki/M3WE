//! Execute MMDPass=object with the project's posed geometry, including
//! child effects selected by an offscreen render target's DefaultEffect.
use super::assignment::{Assignment, Slots};
use super::{
    attachments::{self, Pool, Reset, Surface},
    effect::{Effect, Role, Step},
    playback::Target,
    *,
};
use crate::motion::Scene;
use wgpu::{self as g, util::DeviceExt};

fn matches(mask: &str, name: &str) -> bool {
    if mask == "*.*" || mask == "*" {
        return true;
    }
    // Wildcards consume Unicode characters. Avoid recursive backtracking and
    // file system glob expansion: the only candidates are loaded actors.
    let mask = mask.to_lowercase().chars().collect::<Vec<_>>();
    let name = name.to_lowercase().chars().collect::<Vec<_>>();
    let (mut i, mut j, mut star, mut restart) = (0, 0, None, 0);
    while j < name.len() {
        if mask.get(i) == Some(&'*') {
            i += 1;
            star = Some(i);
            restart = j;
        } else if mask.get(i).is_some_and(|&c| c == '?' || c == name[j]) {
            i += 1;
            j += 1;
        } else if let Some(index) = star {
            restart += 1;
            j = restart;
            i = index;
        } else {
            return false;
        }
    }
    mask[i..].iter().all(|&c| c == '*')
}
pub(super) type Groups = Vec<(Option<PathBuf>, Vec<Slots>)>;

// Select in draw order. A row can be present with an empty selection
// after a later row has taken all of its subsets.
pub(super) fn owners(scene: &Scene, selected: &[Slots]) -> Vec<usize> {
    let mut order = scene.draw_order.clone();
    if order.len() < scene.actors.len() {
        let used: std::collections::HashSet<_> = order.iter().copied().collect();
        order.extend((0..scene.actors.len()).filter(|i| !used.contains(i)));
    }
    order.retain(|&i| match selected.get(i) {
        Some(Slots::Some(slots)) => !slots.is_empty(),
        Some(Slots::All) => true,
        _ => false,
    });
    order
}

// A target can give different models or accessories their own child
// effect. Do not resolve or load rules which did not match the scene.
pub fn resolve(
    path: &Path,
    rules: &str,
    scene: &Scene,
    owner: Option<usize>,
    root: &Path,
    slang: &compiler::Slang,
    target: &str,
    assignments: &[crate::export::FxAssignment],
) -> Result<Groups> {
    // None is an explicit request for the built-in material. Hidden
    // objects are not in a group. Rules are ordered, including wildcards.
    let mut groups = Vec::<(Option<PathBuf>, Vec<Slots>)>::new();
    let mut add = |idx: usize, file: Option<PathBuf>, slots: Slots| -> Result<()> {
        let choice = if let Some(n) = groups.iter().position(|(p, _)| *p == file) {
            n
        } else {
            groups.push((file, vec![Slots::None; scene.actors.len()]));
            groups.len() - 1
        };
        let selected = &mut groups[choice].1[idx];
        match (selected, slots) {
            (Slots::Some(a), Slots::Some(b)) => {
                a.extend(b);
                a.sort_unstable();
            }
            (dst, v) => *dst = v,
        }
        Ok(())
    };
    let mut overrides = assignments
        .iter()
        .filter(|a| a.target == target)
        .map(|a| Ok((a, effect::subsets(&a.subset)?, false)))
        .collect::<Result<Vec<_>>>()?;
    for (idx, actor) in scene.actors.iter().enumerate() {
        let source = &actor.model.path;
        let name = source
            .file_name()
            .context("モデル名がありません")?
            .to_string_lossy();
        // Later user rows override earlier rows on the same material.
        // Leave all other materials under the effect's own DefaultEffect.
        let mut remaining = None;
        let materials = &actor.model.materials;
        for (mapping, ranges, found) in overrides.iter_mut().rev() {
            if !matches(&mapping.object, &name) {
                continue;
            }
            let free = remaining.get_or_insert_with(|| vec![true; materials.len()]);
            let mut selected = Vec::new();
            for (n, free_slot) in free.iter_mut().enumerate() {
                if ranges.is_empty() || ranges.iter().any(|r| r.contains(&n)) {
                    *found = true;
                    if std::mem::replace(free_slot, false) {
                        selected.push(n);
                    }
                }
            }
            if !selected.is_empty() && !mapping.effect.eq_ignore_ascii_case("hide") {
                let file = if target == assignment::MAIN && mapping.effect.eq_ignore_ascii_case("self") {
                    Some(path.to_owned())
                } else {
                    super::assignment::selected_effect(&mapping.effect, path, root)
                        .with_context(|| format!("{} · {} · {}", target, name, mapping.effect))?
                };
                add(idx, file, Slots::Some(selected))?;
            }
        }
        if remaining.as_ref().is_some_and(|free| !free.contains(&true)) {
            continue;
        }
        let unassigned = |slots: Slots| match &remaining {
            Some(free) => Slots::Some(
                (0..free.len())
                    .filter(|&n| free[n] && slots.contains(n))
                    .collect(),
            ),
            None => slots,
        };
        let mut selection = "none";
        for rule in rules.split(';').filter(|s| !s.trim().is_empty()) {
            let (mask, rhs) = rule
                .split_once('=')
                .context("DefaultEffect の書式を確認してください")?;
            let mask = mask.trim();
            if if mask.eq_ignore_ascii_case("self") || mask.eq_ignore_ascii_case("(self)") {
                owner == Some(idx)
            } else {
                matches(mask, &name)
            } {
                selection = rhs.trim();
                break;
            }
        }
        let file = match selection.to_ascii_lowercase().as_str() {
            "hide" => continue,
            "none" => None,
            "main_default" => {
                // Do not execute adjacent project files outside the user's
                // trusted FX directory, even when the model itself is open.
                let model = local(source)?;
                if !model.starts_with(root) {
                    None
                } else if let Some(emd) = Assignment::load(&model, root, slang)? {
                    for (path, slots) in emd.partition(&model, root, &actor.model.materials)? {
                        if let Slots::Some(indices) = unassigned(slots)
                            && !indices.is_empty()
                        {
                            add(idx, path, Slots::Some(indices))?;
                        }
                    }
                    continue;
                } else {
                    let candidate = model.with_extension("fx");
                    candidate.is_file().then(|| local(&candidate)).transpose()?
                }
            }
            _ => {
                let child = selection.replace('\\', "/");
                ensure!(
                    !child.is_empty() && Path::new(&child).is_relative() && !child.contains(':'),
                    "材質の参照先を確認してください"
                );
                Some(local(&path.with_file_name(child))?)
            }
        };
        if let Some(p) = &file {
            ensure!(
                p.starts_with(root)
                    && p.is_file()
                    && matches!(crate::project::extension(p).as_str(), "fx" | "fxsub"),
                "材質を同じ配布フォルダー内に置いてください"
            );
        }
        add(idx, file, unassigned(Slots::All))?;
    }
    for (mapping, _, found) in overrides {
        ensure!(
            found,
            "{} · {} [{}] に該当するモデル・材質がありません / No matching model or material",
            target,
            mapping.object,
            mapping.subset
        );
    }
    Ok(groups)
}

// screen.bmp can be supplied by the renderer without a disk file. Bind
// the current feed at draw time so camera and movie changes are respected.
struct MonitorBindings {
    uniform: bool,
    slots: Vec<u32>,
    images: Vec<(u32, g::TextureView, Option<g::Sampler>)>,
}
impl MonitorBindings {
    fn bind(
        &self,
        gpu: &Renderer,
        uniforms: &g::Buffer,
        pipeline: &g::RenderPipeline,
        source: Option<&g::TextureView>,
    ) -> Option<g::BindGroup> {
        let (device, feed) = gpu.fx_screen()?;
        let feed = source.unwrap_or(feed);
        let mut entries = Vec::with_capacity(1 + 2 * self.images.len());
        if self.uniform {
            entries.push(g::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            });
        }
        for (i, view, sampler) in &self.images {
            entries.push(g::BindGroupEntry {
                binding: *i,
                resource: g::BindingResource::TextureView(if self.slots.contains(i) {
                    feed
                } else {
                    view
                }),
            });
            if let Some(s) = sampler {
                entries.push(g::BindGroupEntry {
                    binding: *i + 1,
                    resource: g::BindingResource::Sampler(s),
                });
            }
        }
        Some(device.create_bind_group(&g::BindGroupDescriptor {
            label: Some("MATERIALTEXTURE screen"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        }))
    }
}
struct Part {
    slot: usize,
    shadowed: Option<bool>,
    program: usize,
    index: std::ops::Range<u32>,
    group: Option<g::BindGroup>,
    additive_group: Option<g::BindGroup>,
    monitor: Option<MonitorBindings>,
    uniforms: g::Buffer,
    layout: iteration::Layout,
    toon: [f32; 4],
}
struct Mesh {
    actor: usize,
    plans: [Schedule; 2],
    vertex: g::Buffer,
    index: g::Buffer,
    parts: Vec<Part>,
}
struct Program {
    counter: playback::Counter,
    reads: std::collections::BTreeSet<String>,
    feedback: playback::Feedback,
    role: Role,
    pipeline: g::RenderPipeline,
    additive: Option<g::RenderPipeline>,
    surface: Surface,
    quad: Option<g::Buffer>,
    reference: u32,
    blend: g::Color,
}
/// Script state is evaluated in the same object and material scope as the
/// corresponding draw. A clear or skipped loop may have no Part of its own.
#[derive(Clone, Copy)]
struct Scope {
    actor: usize,
    slot: usize,
    role: Role,
    toon: [f32; 4],
}
// All drawing paths use the first matching rule, including an empty
// technique. Texture predicates apply only to the two object roles.
fn select(
    fx: &Effect,
    label: &str,
    slot: usize,
    material: &crate::model::Material,
    model_mesh: bool,
) -> Option<std::ops::Range<usize>> {
    let flags = [
        material.texture.is_some(),
        material.sphere.is_some(),
        model_mesh,
    ];
    fx.variants
        .iter()
        .find(|v| {
            (v.role == label || label == "object" && v.role.is_empty())
                && (v.subsets.is_empty() || v.subsets.iter().any(|r| r.contains(&slot)))
                && (!matches!(label, "object" | "object_ss")
                    || v.flags
                        .iter()
                        .zip(flags)
                        .all(|(a, b)| a.is_none_or(|v| v == b)))
        })
        .map(|v| v.range.clone())
        .or_else(|| fx.defaults.get(label).cloned())
}
impl Scope {
    fn constants(
        self,
        frame: &FrameData,
        model: &crate::model::Model,
        pose: &scene::Pose,
        model_mesh: bool,
        style: crate::render::SurfaceOptions,
    ) -> Vec<[f32; 4]> {
        let Self {
            slot, role, toon, ..
        } = self;
        let mut u = frame.to_vec();
        let m = pose.materials.get(slot).unwrap_or(&model.materials[slot]);
        u[21] = m.diffuse.to_array();
        u[21][3] *= pose.opacity;
        u[22] = m.ambient.extend(1.).to_array();
        u[23] = m.specular.extend(m.power).to_array();
        u[24] = m.edge_color.to_array();
        bind_light(&mut u, model_mesh);
        bind_material(&mut u, model_mesh, m.implicit_x);
        if model_mesh && matches!(role, Role::Edge | Role::Ground) {
            // Same reference point as the normal renderer. The fourth word
            // carries the angular scale until it becomes the all-edges flag.
            if let Some(origin) = pose.joints.get(1).filter(|p| p.is_finite())
                && frame[STROKE][3] > 0.
            {
                let eye = glam::Vec3::from_slice(&frame[1]);
                u[STROKE][0] = eye.distance(*origin) * frame[STROKE][3];
            }
        }
        u[STROKE][3] = 0.;
        if role == Role::Edge {
            if style.all_edges && (!m.edge || m.edge_color.w <= 0.) {
                u[24] = [0., 0., 0., 1.];
            }
            if let Some(rgb) = style.line_color {
                for (channel, shift) in [16, 8, 0].into_iter().enumerate() {
                    u[24][channel] = ((rgb >> shift) & 255) as f32 / 255.;
                }
            }
            u[24][3] *= pose.opacity;
            let width = if style.all_edges && (!m.edge || m.edge_size <= 0.) {
                1.
            } else {
                m.edge_size.max(0.)
            };
            u[STROKE][0] *= style.width * width;
            u[STROKE][2] = if style.fixed_width {
                style.width_px
            } else {
                0.
            };
            u[STROKE][3] = u8::from(style.all_edges) as f32;
        } else if role == Role::Ground {
            u[STROKE][0] *= style.width * m.edge_size.max(0.);
            u[GROUND][3] *= pose.opacity * m.edge_color.w.clamp(0., 1.);
        }
        if model_mesh {
            u[25] = m.tint.to_array();
            u[26] = m.tint_add.to_array();
            u[56] = m.sphere_tint.to_array();
            u[57] = m.sphere_tint_add.to_array();
            u[58] = m.toon_tint.to_array();
            u[59] = m.toon_tint_add.to_array();
        } else {
            // Accessories never use the model material morph deltas.
            for row in [25, 56, 58] {
                u[row] = [1.; 4];
            }
            for row in [26, 57, 59] {
                u[row] = [0.; 4];
            }
        }
        u[55] = toon;
        u[60] = [
            m.texture.is_some(),
            m.sphere.is_some(),
            model_mesh,
            m.sphere.is_some() && m.sphere_add,
        ]
        .map(|v| u8::from(v) as f32);
        u[FLAGS][0] = u8::from(m.sphere.is_some() && m.sphere_mode == 3) as f32;
        u[FLAGS][1] = u8::from(style.additive) as f32;
        u[FLAGS][2] = u8::from(m.receive_shadow && self_shadow(pose, frame)) as f32;
        u[61][..3].copy_from_slice(&[
            model.vertices.len() as f32,
            model.materials.len() as f32,
            slot as f32,
        ]);
        u
    }
}
// An X accessory's shadow switch is keyed independently of the camera.
// It controls selection of object vs object_ss, including omitted MMDPass.
pub(super) fn self_shadow(pose: &scene::Pose, frame: &FrameData) -> bool {
    frame[61][3] != 0. && (pose.x_transform.is_none() || pose.cast)
}

#[test]
fn mmd_accessory_shadow_key_selects_role_per_frame() {
    let mut data = [[0.; 4]; ROWS];
    let mut pose = scene::Pose {
        cast: false,
        ..Default::default()
    };
    data[61][3] = 1.;
    assert!(self_shadow(&pose, &data)); // model, independent of accessory keys
    pose.x_transform = Some((glam::Vec3::ZERO, glam::Quat::IDENTITY, 10.));
    for mode in [0., 1., 2.] {
        data[61][3] = mode;
        for cast in [false, true, false] {
            pose.cast = cast;
            assert_eq!(self_shadow(&pose, &data), cast && mode != 0.);
        }
    }
}

/// A stage screen has its own camera and depth, but it is not another
/// animation tick. Produce private simulation textures once for all views.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Full,
    Inputs,
    Visible,
}
impl Phase {
    fn includes(self, screen: bool) -> bool {
        match self {
            Self::Full => true,
            Self::Inputs => !screen,
            Self::Visible => screen,
        }
    }
}

enum Command {
    Draw {
        program: usize,
        parts: Vec<(usize, usize)>,
    },
    Clear(Scope, Reset),
    Repeat(Scope, iteration::Repeat),
}
#[derive(Default)]
struct Schedule {
    commands: Vec<Command>,
    edge: Vec<Command>,
    ground: Vec<Command>,
}
impl Schedule {
    fn batch(&mut self, role: Role) -> &mut Vec<Command> {
        match role {
            Role::Edge => &mut self.edge,
            Role::Ground => &mut self.ground,
            _ => &mut self.commands,
        }
    }
    fn push(&mut self, role: Role, program: usize, m: usize, p: usize, quad: bool) {
        let dst = self.batch(role);
        // Draw=Buffer in an object technique runs once per assigned subset.
        // Keep each binding and each feedback snapshot, including consecutive
        // invocations of the same full-screen shader.
        if !quad
            && let Some(Command::Draw { program: id, parts }) = dst.last_mut()
            && *id == program
        {
            parts.push((m, p))
        } else {
            dst.push(Command::Draw {
                program,
                parts: vec![(m, p)],
            })
        }
    }
}
pub struct Geometry {
    cancel: Cancellation,
    pub(super) sampled_shared: std::collections::BTreeSet<String>,
    meshes: Vec<Mesh>,
    programs: Vec<Program>,
    movies: animation::Resources,
    base: Option<Surface>,
    pub(super) clear_depth: effect::DepthValue,
    target: String,
    pub(super) clear: Option<effect::ColorValue>,
    monitor_blit: [std::sync::OnceLock<mips::Chain>; 2],
}

// Generated ramps must not alias the white texture for an absent material
// image, or a different material's toon slot. Keep mip variants separate.
#[derive(Clone, PartialEq, Eq, Hash)]
enum MaterialImage {
    File(PathBuf),
    Toon(u8),
    White,
}
#[derive(Default)]
struct Textures {
    cache: HashMap<(MaterialImage, u32), (g::Texture, g::TextureView)>,
    shadows: HashMap<PathBuf, [u8; 4]>,
}
impl Textures {
    fn image(
        &mut self,
        device: &g::Device,
        queue: &g::Queue,
        path: &Option<PathBuf>,
        ramp: Option<u8>,
        levels: u32,
    ) -> Result<(g::Texture, g::TextureView)> {
        let source = match (path, ramp) {
            (Some(file), _) => MaterialImage::File(file.clone()),
            (None, Some(slot)) => MaterialImage::Toon(slot),
            _ => MaterialImage::White,
        };
        let key = (source, levels);
        if let Some(v) = self.cache.get(&key) {
            return Ok(v.clone());
        }
        let image = match &key.0 {
            MaterialImage::File(p) => crate::export::read_rgba(
                p,
                device.limits().max_texture_dimension_2d,
                isize::MAX as u64,
            )
            .with_context(|| format!("材質画像の読み込み {}", p.display()))?,
            MaterialImage::Toon(slot) => crate::render::ToonSource::fx_strip(*slot),
            MaterialImage::White => image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4])),
        };
        if let Some(p) = path {
            self.shadows
                .insert(p.clone(), image.get_pixel(0, image.height() - 1).0);
        }
        let max = 1 + image.width().max(image.height()).ilog2();
        let levels = if levels == 0 { max } else { levels.min(max) };
        let size = g::Extent3d {
            width: image.width(),
            height: image.height(),
            depth_or_array_layers: 1,
        };
        let tex = asset::allocate(
            device,
            &g::TextureDescriptor {
                label: None,
                size,
                mip_level_count: levels,
                sample_count: 1,
                dimension: g::TextureDimension::D2,
                format: g::TextureFormat::Rgba8Unorm,
                usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        )?;
        let mut mip = image;
        for level in 0..levels {
            asset::upload(
                queue,
                &tex,
                level,
                [mip.width(), mip.height(), 1],
                &mip,
                device.limits().max_buffer_size,
            )?;
            if level + 1 < levels {
                mip = image::imageops::thumbnail(
                    &mip,
                    (mip.width() / 2).max(1),
                    (mip.height() / 2).max(1),
                );
            }
        }
        let view = tex.create_view(&Default::default());
        self.cache.insert(key, (tex.clone(), view.clone()));
        Ok((tex, view))
    }
}
// Both the geometry and the producer of a previous-frame matrix must
// work in the same pixel convention, including during camera movement.
impl Geometry {
    pub(super) fn counters(&self) -> impl Iterator<Item = &playback::Counter> {
        self.programs.iter().map(|p| &p.counter)
    }
    // Moving an update before a screen draw is safe only if the draw
    // cannot observe that write. Inspect actual execution order, including
    // repeated commands and the selected shadow role.
    pub(super) fn capture_plan(&self, shadow: bool) -> Capture {
        if !self.target.is_empty() {
            return Capture::None;
        }
        let mut visible = false;
        let mut inputs = false;
        let mut sampled = std::collections::BTreeSet::new();
        let plans = self.meshes.iter().map(|m| &m.plans[usize::from(shadow)]);
        for commands in plans.clone().map(|p| &p.commands)
            .chain(plans.clone().map(|p| &p.ground))
            .chain(plans.map(|p| &p.edge))
        {
            let mut loops = Vec::new();
            for (i, command) in commands.iter().enumerate() {
                // A second traversal checks reads at the end of an iteration
                // against writes at its start, also covering nested loops.
                let block = match command {
                    Command::Repeat(_, iteration::Repeat::End) => {
                        let Some(start) = loops.pop() else { return Capture::None };
                        &commands[start..i]
                    }
                    Command::Repeat(..) => { loops.push(i + 1); continue; }
                    _ => std::slice::from_ref(command),
                };
                for op in block {
                    let surface = match op {
                        Command::Repeat(..) => continue,
                        Command::Clear(_, Reset::Color(s, _)) if s.direct() => continue,
                        Command::Clear(_, Reset::Depth(s, _)) if s.screen_depth() => continue,
                        Command::Clear(_, Reset::Color(s, _) | Reset::Depth(s, _)) => s,
                        Command::Draw { program, .. } => {
                            let p = &self.programs[*program];
                            if p.reads.contains("") { return Capture::None; }
                            if p.surface.direct() {
                                visible = true;
                                sampled.extend(p.reads.iter().map(String::as_str));
                                continue;
                            }
                            &p.surface
                        }
                    };
                    if surface.names.iter().any(|n| n.is_empty() || sampled.contains(n.as_str())) {
                        return Capture::None;
                    }
                    inputs = true;
                }
            }
        }
        if !visible { Capture::None } else if inputs || !sampled.is_empty() {
            Capture::Prepared
        } else {
            Capture::Direct
        }
    }
    pub(super) fn samples_for(&self, name: &str) -> Option<u32> {
        if self.target == name {
            self.base.as_ref().map(|s| s.samples)
        } else {
            None
        }
    }
    // Auxiliary material passes are replayable if every write is preceded
    // by an unconditional reset and no read observes the previous view.
    // Shared resources and temporal history must not advance per camera.
    pub(super) fn captures_materials(&self, poses: &[scene::Pose], data: &FrameData) -> bool {
        let Some(base) = &self.base else { return false };
        if self.clear.is_none() || base.shared {
            return false;
        }
        let mut screen = false;
        let mut read_before_clear = std::collections::HashSet::new();
        let mut scratch = std::collections::HashSet::new();
        for mesh in &self.meshes {
            let pose = &poses[mesh.actor];
            if pose.opacity <= 0. {
                continue;
            }
            let plan = &mesh.plans[usize::from(self_shadow(pose, data))];
            for commands in [&plan.commands, &plan.ground, &plan.edge] {
                let mut colors = std::collections::HashSet::from([&self.target]);
                let mut depths = base.depth.iter().collect::<std::collections::HashSet<_>>();
                let mut conditional = false;
                for command in commands {
                    match command {
                        Command::Repeat(..) => conditional = true,
                        Command::Clear(_, Reset::Color(s, _)) => {
                            if s.shared || conditional {
                                return false;
                            }
                            scratch.extend(s.names.iter());
                            colors.extend(s.names.iter());
                        }
                        Command::Clear(_, Reset::Depth(s, _)) => {
                            if s.shared || conditional {
                                return false;
                            }
                            depths.extend(s.depth.iter());
                        }
                        Command::Draw { program, parts } => {
                            let p = &self.programs[*program];
                            if p.surface.shared
                                || p.feedback.active()
                                || p.surface
                                    .names
                                    .iter()
                                    .any(|target| !colors.contains(target))
                                || p.surface
                                    .depth
                                    .as_ref()
                                    .is_some_and(|z| !depths.contains(z))
                            {
                                return false;
                            }
                            read_before_clear
                                .extend(p.reads.iter().filter(|name| !colors.contains(*name)));
                            screen |= parts
                                .iter()
                                .any(|&(i, j)| self.meshes[i].parts[j].monitor.is_some());
                        }
                    }
                }
            }
        }
        screen && scratch.is_disjoint(&read_before_clear)
    }
    pub fn new(
        device: &g::Device,
        queue: &g::Queue,
        compiler: &compiler::Slang,
        fx: &Effect,
        scene: &Scene,
        target: &g::Texture,
        name: &str,
        clear: [f32; 4],
        selected: &[Slots],
        targets: &HashMap<String, Target>,
        ramps: &crate::render::ToonSource,
    ) -> Result<Self> {
        Self::group(
            device,
            queue,
            compiler,
            &[(fx, selected)],
            scene,
            target,
            name,
            clear,
            1.,
            name != effect::SHADOW && !fx.overlay,
            None,
            targets,
            ramps,
        )
    }

    // Keep one depth attachment and the original per-actor draw order.
    pub fn group(
        device: &g::Device,
        queue: &g::Queue,
        compiler: &compiler::Slang,
        effects: &[(&Effect, &[Slots])],
        scene: &Scene,
        _target: &g::Texture,
        name: &str,
        clear: [f32; 4],
        clear_depth: f32,
        antialias: bool,
        single: Option<(usize, Surface)>,
        targets: &HashMap<String, Target>,
        ramps: &crate::render::ToonSource,
    ) -> Result<Self> {
        compiler.cancel.check()?;
        let single_pass = single.as_ref().map(|(i, _)| *i);
        let mut pool = Pool::new(device, targets, name, antialias);
        pool.connect(effects.iter().map(|(fx, _)| *fx));
        let base = if single.is_none() {
            Some(pool.base(effects[0].0)?)
        } else {
            None
        };
        let mut programs = Vec::new();
        let mut sampled_shared = std::collections::BTreeSet::new();
        let mut program_map = HashMap::new();
        let mut textures = Textures::default();
        let mut files = asset::Pool::default();
        let mut movies = animation::Resources::default();
        let mut meshes = Vec::new();
        let mut seen = vec![false; scene.actors.len()];
        for actor in scene
            .draw_order
            .iter()
            .copied()
            .chain(0..scene.actors.len())
        {
            if actor >= seen.len() || std::mem::replace(&mut seen[actor], true) {
                continue;
            }
            if !effects
                .iter()
                .any(|(_, filter)| !matches!(filter[actor], Slots::None))
            {
                continue;
            }
            let model = &scene.actors[actor].model;
            if model.indices.is_empty() {
                continue;
            }
            ensure!(
                model
                    .indices
                    .iter()
                    .all(|&x| (x as usize) < model.vertices.len())
                    && model.vertices.len() as u64 * 112 <= device.limits().max_buffer_size,
                "モデルの頂点を確認してください"
            );
            let vertex = asset::gpu_buffer(
                device,
                &g::BufferDescriptor {
                    label: Some("MME vertices"),
                    size: model.vertices.len() as u64 * 112,
                    usage: g::BufferUsages::VERTEX | g::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            )?;
            let index = asset::checked_gpu(device, "MME indices", || {
                device.create_buffer_init(&g::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&model.indices),
                    usage: g::BufferUsages::INDEX,
                })
            })?;
            let mut plans: [Schedule; 2] = Default::default();
            let mut parts = Vec::new();
            let mut offset = 0u32;
            for (slot, material) in model.materials.iter().enumerate() {
                if material.count == 0 {
                    continue;
                }
                let end = offset
                    .checked_add(material.count)
                    .context("材質の範囲を確認してください")?;
                let Some((effect_id, &(fx, _))) = effects
                    .iter()
                    .enumerate()
                    .find(|(_, (_, filter))| filter[actor].contains(slot))
                else {
                    offset = end;
                    continue;
                };
                let (toon, fallback) = ramps.fx_ramp(material);
                let find = |label: &str| {
                    select(
                        fx,
                        label,
                        slot,
                        material,
                        scene.actors[actor].accessory.is_empty(),
                    )
                };
                let normal = find("object");
                let ss = find("object_ss");
                let mut variants = Vec::with_capacity(4);
                if let Some(id) = single_pass {
                    let k = fx
                        .steps
                        .iter()
                        .position(|s| s == &Step::Draw(id))
                        .context("Draw=Geometry")?;
                    variants.push((k..k + 1, None, Role::Object))
                } else if name == effect::SHADOW {
                    if let Some(plot) = find("zplot") {
                        variants.push((plot, None, Role::ZPlot))
                    }
                } else {
                    if let Some(a) = normal {
                        variants.push((a, material.receive_shadow.then_some(false), Role::Object));
                    }
                    if material.receive_shadow
                        && let Some(b) = ss
                    {
                        variants.push((b, Some(true), Role::Object));
                    }
                    for (label, role) in [("edge", Role::Edge), ("shadow", Role::Ground)] {
                        if let Some(v) = find(label) {
                            variants.push((v, None, role));
                        }
                    }
                }
                let color = if let Some(path) = &toon {
                    textures.image(device, queue, &toon, None, 1)?;
                    textures.shadows.get(path).copied().unwrap_or(fallback)
                } else {
                    fallback
                };
                for (range, shadowed, role) in variants {
                    let scope = Scope {
                        actor,
                        slot,
                        role,
                        toon: color.map(|x| x as f32 / 255.),
                    };
                    for step in &fx.steps[range] {
                        let active = |idx: usize| shadowed.is_none_or(|s| s == (idx == 1));
                        if let Step::Repeat(r) = step {
                            for (idx, plan) in plans.iter_mut().enumerate() {
                                if active(idx) {
                                    plan.batch(role).push(Command::Repeat(scope, *r));
                                }
                            }
                            continue;
                        }
                        let i = if let Step::Draw(id) = step {
                            *id
                        } else {
                            let clear = pool.reset(fx, step)?;
                            for (idx, plan) in plans.iter_mut().enumerate() {
                                if active(idx) {
                                    plan.batch(role).push(Command::Clear(scope, clear.clone()))
                                }
                            }
                            continue;
                        };
                        // X import keeps both sides for the editor. MMD's default
                        // winding applies to accessories in the colour and shadow
                        // passes alike, including synthesized passes without a
                        // technique ID. An explicit CullMode still takes priority.
                        let two_sided = material.double_sided
                            && scene.actors[actor].accessory.is_empty();
                        let key = (effect_id, i, two_sided);
                        if !program_map.contains_key(&key) {
                            let pass = &fx.passes[i];
                            let code = compiler.shader(i, fx, pass)?;
                            let id = programs.len();
                            let surface = if let Some((_, s)) = &single {
                                s.clone()
                            } else {
                                pass.validation("targets", pool.pass(fx, pass))?
                            };
                            let color = &targets[&surface.names[0]].tex;
                            let extra = surface.names[1..]
                                .iter()
                                .map(|name| &targets[name].tex)
                                .collect::<Vec<_>>();
                            let quad = if pass.mesh {
                                None
                            } else {
                                Some(attachments::quad(device, fx, pass, color)?)
                            };
                            let make_pipeline = |additive| {
                                pass.validation(
                                    "pipeline",
                                    playback::pipeline(
                                        device,
                                        pass,
                                        color,
                                        &extra,
                                        code.clone(),
                                        None,
                                        if !pass.mesh {
                                            None
                                        } else {
                                            match pass.role {
                                                Role::Edge => Some(g::Face::Front),
                                                Role::Ground => None,
                                                _ => (!two_sided).then_some(g::Face::Back),
                                            }
                                        },
                                        &surface,
                                        additive,
                                    ),
                                )
                            };
                            let pipeline = make_pipeline(None)?;
                            let additive = pass
                                .additive
                                .map(|state| make_pipeline(Some(state)))
                                .transpose()?;
                            programs.push(Program {
                                counter: playback::Counter::new(pass),
                                reads: Default::default(),
                                feedback: playback::Feedback::new(
                                    device, &surface, targets, fx, &code,
                                )?,
                                role,
                                pipeline,
                                additive,
                                surface,
                                quad,
                                reference: pass.reference,
                                blend: pass.blend_factor,
                            });
                            program_map.insert(key, (id, code));
                        }
                        let (program, code) = &program_map[&key];
                        let uniforms = fx.layout.buffer(device)?;
                        let mut entries = vec![];
                        if code.contains("@binding(0)") {
                            entries.push(g::BindGroupEntry {
                                binding: 0,
                                resource: uniforms.as_entire_binding(),
                            })
                        }
                        let mut images = Vec::new();
                        let mut screens = Vec::new();
                        for (idx, s) in fx.samplers.iter().enumerate() {
                            let b = idx as u32 * 2 + 1;
                            if !code.contains(&format!("@binding({b})")) {
                                continue;
                            }
                            if fx.shared.contains(&s.texture) {
                                sampled_shared.insert(s.texture.clone());
                            }
                            let view = if fx.animations.contains_key(&s.texture) {
                                movies.bind(device, compiler, fx, effect_id, &s.texture)?.1
                            } else if let Some(map) = fx.maps.get(&s.texture) {
                                files
                                    .load(device, queue, compiler, effect_id, &s.texture, map)?
                                    .1
                            } else if !fx.images.contains_key(&s.texture)
                                && let Some(src) = targets.get(&s.source(targets))
                            {
                                programs[*program].reads.insert(s.source(targets));
                                programs[*program].feedback.view(src).clone()
                            } else {
                                let (path, ramp) = match fx.images.get(&s.texture).map(String::as_str) {
                                    Some("MATERIALTEXTURE") => (&material.texture, None),
                                    Some("MATERIALSPHEREMAP") => (&material.sphere, None),
                                    Some("MATERIALTOONTEXTURE") => (&toon, ramps.fx_builtin_slot(material)),
                                    _ => bail!("未対応の材質テクスチャ {}", s.texture),
                                };
                                let path = if let Some(file) = path
                                    && fx
                                        .images
                                        .get(&s.texture)
                                        .is_some_and(|v| v == "MATERIALTEXTURE")
                                    && file
                                        .file_name()
                                        .is_some_and(|v| v.eq_ignore_ascii_case("screen.bmp"))
                                {
                                    screens.push(b);
                                    if file.is_file() { path } else { &None }
                                } else {
                                    path
                                };
                                textures
                                    .image(
                                        device,
                                        queue,
                                        path,
                                        ramp,
                                        fx.levels
                                            .get(&s.texture)
                                            .copied()
                                            .unwrap_or(if s.use_levels { 0 } else { 1 }),
                                    )?
                                    .1
                            };
                            let sampler = s.sampler(device);
                            images.push((b, view, sampler));
                        }
                        for (b, view, sampler) in &images {
                            entries.push(g::BindGroupEntry {
                                binding: *b,
                                resource: g::BindingResource::TextureView(view),
                            });
                            if code.contains(&format!("@binding({})", b + 1)) {
                                entries.push(g::BindGroupEntry {
                                    binding: b + 1,
                                    resource: g::BindingResource::Sampler(sampler),
                                });
                            }
                        }
                        // Inferred wgpu bind group layouts are pipeline-specific.
                        let (group, additive_group) = if entries.is_empty() {
                            (None, None)
                        } else {
                            device.push_error_scope(g::ErrorFilter::Validation);
                            let bind = |p: &g::RenderPipeline| {
                                device.create_bind_group(&g::BindGroupDescriptor {
                                    label: None,
                                    layout: &p.get_bind_group_layout(0),
                                    entries: &entries,
                                })
                            };
                            let p = &programs[*program];
                            let groups = (Some(bind(&p.pipeline)), p.additive.as_ref().map(bind));
                            fx.passes[i]
                                .validation("bindings", playback::check(device, "材質画像"))?;
                            groups
                        };
                        let pass = &fx.passes[i];
                        for (idx, plan) in plans.iter_mut().enumerate() {
                            if active(idx) {
                                plan.push(role, *program, meshes.len(), parts.len(), !pass.mesh)
                            }
                        }
                        parts.push(Part {
                            slot,
                            shadowed,
                            program: *program,
                            index: offset..end,
                            uniforms,
                            layout: fx.layout,
                            toon: color.map(|x| x as f32 / 255.),
                            group,
                            additive_group,
                            monitor: (!screens.is_empty()).then(|| MonitorBindings {
                                uniform: code.contains("@binding(0)"),
                                slots: screens,
                                images: images
                                    .into_iter()
                                    .map(|(i, view, sampler)| {
                                        (
                                            i,
                                            view,
                                            code.contains(&format!("@binding({})", i + 1))
                                                .then_some(sampler),
                                        )
                                    })
                                    .collect(),
                            }),
                        });
                    }
                }
                offset = end;
            }
            ensure!(
                offset as usize == model.indices.len(),
                "材質の面数を確認してください"
            );
            meshes.push(Mesh {
                actor,
                plans,
                vertex,
                index,
                parts,
            });
        }
        ensure!(!meshes.is_empty(), "材質を描画できるモデルがありません");
        Ok(Self {
            cancel: compiler.cancel.clone(),
            monitor_blit: Default::default(),
            sampled_shared,
            meshes,
            programs,
            base,
            clear_depth: effect::DepthValue::Literal(clear_depth),
            movies,
            target: name.to_owned(),
            clear: Some(effect::ColorValue::Literal(clear)),
        })
    }
    pub fn render(
        &self,
        queue: &g::Queue,
        encoder: &mut PassEncoder<'_>,
        targets: &HashMap<String, Target>,
        scene: &Scene,
        poses: &[scene::Pose],
        data: &FrameData,
        surface: Option<&g::TextureView>,
        controls: &[(usize, Control)],
        gpu: &Renderer,
        enclosing: Option<&iteration::Cursor>,
        backdrop: Option<&mips::Backdrop<'_>>,
        monitor: Option<&MonitorView<'_>>,
        phase: Phase,
        screen_input: Option<&g::TextureView>,
    ) -> Result<()> {
        self.movies.update(queue, data)?;
        for mesh in &self.meshes {
            let model = &scene.actors[mesh.actor].model;
            let pose = &poses[mesh.actor];
            if pose.opacity <= 0. {
                continue;
            }
            ensure!(
                pose.x_transform.is_some()
                    || (model.vertices.len() == pose.positions.len()
                        && model.vertices.len() == pose.normals.len()),
                "変形後の頂点数が一致しません"
            );
            let vertices = model
                .vertices
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let (p, n) = if pose.x_transform.is_some() {
                        (v.pos, v.normal)
                    } else {
                        (pose.positions[i], pose.normals[i])
                    };
                    let uv = pose.uvs.get(i).copied().unwrap_or(v.uv);
                    let mut row = [0.; 28];
                    row[..12].copy_from_slice(&[
                        p.x,
                        p.y,
                        p.z,
                        1.,
                        uv.x,
                        uv.y,
                        0.,
                        1.,
                        n.x,
                        n.y,
                        n.z,
                        v.edge_scale,
                    ]);
                    if let Some(extra) = pose.uv_channels.get(i).or_else(|| model.extra_uvs.get(i))
                    {
                        for (dst, src) in row[12..].chunks_exact_mut(4).zip(extra) {
                            dst.copy_from_slice(&src.to_array())
                        }
                    }
                    row
                })
                .collect::<Vec<_>>();
            queue.write_buffer(&mesh.vertex, 0, bytemuck::cast_slice(&vertices));
        }
        // The standard stage has already supplied its screen textures. Repaint
        // them using the selected material programs, in the same inner-to-outer
        // order. Each view samples only its predecessor. Leave the real scene
        // last so no capture can replace the frame used by post effects.
        if let Some(view) = monitor && let Some(layers) = gpu.fx_capture_layers() {
            let first = layers[0].1;
            let slot = &self.monitor_blit[usize::from(first.format() == g::TextureFormat::Rgba16Float)];
            if slot.get().is_none() {
                let blit = mips::Chain::transfer(&gpu.fx_context().0, &targets[&self.target].view, first)?;
                let _ = slot.set(blit);
            }
            let blit = slot.get().context("MME monitor")?;
            for (i, (input, output)) in layers.into_iter().enumerate() {
                self.render_view(queue, encoder, targets, scene, poses, &view.data, surface, controls,
                    gpu, enclosing, backdrop, Some(input), true, Phase::Full)?;
                blit.transfer_to(encoder, output);
                // The material pass replaces the stage. Restore its visible
                // accessories before the next screen samples this view.
                gpu.fx_draw_overlays(encoder, poses, view.overlays, &view.camera, view.aspect, i == 0)?;
            }
        }
        self.render_view(queue, encoder, targets, scene, poses, data, surface, controls,
            gpu, enclosing, backdrop, screen_input, monitor.is_some(), phase)
    }
    fn render_view(
        &self,
        queue: &g::Queue,
        encoder: &mut PassEncoder<'_>,
        targets: &HashMap<String, Target>,
        scene: &Scene,
        poses: &[scene::Pose],
        data: &FrameData,
        surface: Option<&g::TextureView>,
        controls: &[(usize, Control)],
        gpu: &Renderer,
        enclosing: Option<&iteration::Cursor>,
        backdrop: Option<&mips::Backdrop<'_>>,
        monitor_input: Option<&g::TextureView>,
        multi_view: bool,
        phase: Phase,
    ) -> Result<()> {
        if let Some(base) = &self.base
            && surface.is_none()
            && phase != Phase::Inputs
        {
            let mut pass = base.begin(
                encoder,
                targets,
                None,
                self.clear.map(|c| c.value(data)),
                Some(self.clear_depth.value(data)),
            );
            if let Some(plate) = backdrop {
                plate.paint(
                    &mut pass,
                    targets[&self.target].tex.format(),
                    base.samples,
                    base.has_depth().then_some(base.depth_format),
                )?;
            }
            drop(pass);
        }
        let object = |actor: usize| {
            let pose = &poses[actor];
            let mut frame = data.to_vec();
            let viewport = &targets[&self.target].tex;
            frame[0][0] = viewport.width() as f32;
            frame[0][1] = viewport.height() as f32;
            for (start, control) in controls {
                let which = if control.current {
                    actor
                } else if let Some(i) = super::control_target(scene, &control.file, Some(actor)) {
                    i
                } else {
                    continue;
                };
                control.actor(
                    &scene.actors[which],
                    &poses[which],
                    frame[0][2] * 30.,
                    &mut frame[*start..*start + 4],
                );
            }
            super::set_world(&mut frame, pose.x_transform);
            let luma = (gpu.style.ground_brightness * 0.5).clamp(0., 1.);
            frame[GROUND] = [luma, luma, luma, gpu.style.ground_opacity.clamp(0., 1.)];
            frame
        };
        let subset = |frame: &FrameData, scope: Scope| {
            let actor = &scene.actors[scope.actor];
            let (style, _) = gpu.fx_surface(scope.actor).unwrap_or_default();
            scope.constants(
                frame,
                &actor.model,
                &poses[scope.actor],
                actor.accessory.is_empty(),
                style,
            )
        };
        let script_frame = |scope: Scope| subset(&object(scope.actor), scope);
        for mesh in &self.meshes {
            let pose = &poses[mesh.actor];
            if pose.opacity <= 0. {
                continue;
            }
            let frame = object(mesh.actor);
            let receive = self_shadow(pose, data);
            for part in &mesh.parts {
                // Match the selected schedule before looking up attachments.
                // An inactive technique may write a private render target
                // which is intentionally absent from a stage screen capture.
                if part.shadowed.is_some_and(|s| s != receive) {
                    continue;
                }
                let prog = &self.programs[part.program];
                if !phase.includes(prog.surface.direct()) {
                    continue;
                }
                let tex = &targets
                    .get(&prog.surface.names[0])
                    .context("MME の描画先が見つかりません")?
                    .tex;
                let mut u = subset(
                    &frame,
                    Scope {
                        actor: mesh.actor,
                        slot: part.slot,
                        role: prog.role,
                        toon: part.toon,
                    },
                );
                if prog.quad.is_none() {
                    u[RASTER] = [1. / tex.width() as f32, -1. / tex.height() as f32, 0., 0.];
                }
                let constants = bytemuck::cast_slice(&u[..part.layout.rows]);
                if multi_view || surface.is_some() && gpu.has_screen() {
                    // Queue writes precede the entire submission. Record each
                    // camera's constants next to its draws instead.
                    use g::util::DeviceExt;
                    let src =
                        gpu.fx_context()
                            .0
                            .create_buffer_init(&g::util::BufferInitDescriptor {
                                label: Some("MME capture constants"),
                                contents: constants,
                                usage: g::BufferUsages::COPY_SRC,
                            });
                    encoder
                        .copies()
                        .copy_buffer_to_buffer(&src, 0, &part.uniforms, 0, src.size());
                } else {
                    queue.write_buffer(&part.uniforms, 0, constants);
                }
            }
        }
        let plans = || {
            self.meshes.iter().filter_map(|mesh| {
                let pose = &poses[mesh.actor];
                let receive = self_shadow(pose, data);
                (self.target != effect::SHADOW || receive)
                    .then_some(&mesh.plans[usize::from(receive)])
            })
        };
        // Adjacent subsets in the same technique must keep a single
        // render pass even when a loop controls visibility. Reopening a
        // multisampled surface between subsets can quantize interpolants
        // on tile-based GPUs. A repeated subset starts a fresh batch before
        // its loop counters are overwritten.
        let flush = |id: usize, batch: &mut Vec<(usize, usize)>, encoder: &mut PassEncoder<'_>| {
            let program = &self.programs[id];
            let parts = batch.as_slice();
            program.feedback.capture(encoder.copies());
            let mut rp = program.surface.begin(encoder, targets, surface, None, None);
            rp.set_pipeline(&program.pipeline);
            let mut additive = false;
            rp.set_stencil_reference(program.reference & program.surface.layout.stencil);
            rp.set_blend_constant(program.blend);
            let mut last = None;
            for &(index, part) in parts {
                let mesh = &self.meshes[index];
                let pose = &poses[mesh.actor];
                if pose.opacity <= 0. {
                    continue;
                }
                let part = &mesh.parts[part];
                let m = pose
                    .materials
                    .get(part.slot)
                    .unwrap_or(&scene.actors[mesh.actor].model.materials[part.slot]);
                if self.target == effect::SHADOW
                    && (data[61][3] == 0. || !m.casts_mmd_shadow(pose.x_transform.is_some()))
                {
                    continue;
                }
                if program.role == Role::Edge {
                    let (s, _) = gpu.fx_surface(mesh.actor).unwrap_or_default();
                    if !s.edges
                        || pose.x_transform.is_some()
                        || m.diffuse.w <= 0.
                        || !s.all_edges && (!m.edge || m.edge_color.w <= 0. || m.edge_size <= 0.)
                        || (if s.fixed_width { s.width_px } else { s.width }) <= 0.
                    {
                        continue;
                    }
                }
                if program.role == Role::Ground
                    && (!m.cast_ground
                        || m.edge_color.w <= 0.
                        || !gpu.fx_surface(mesh.actor).is_some_and(|s| s.1))
                {
                    continue;
                }
                let variant = program
                    .additive
                    .as_ref()
                    .filter(|_| gpu.fx_surface(mesh.actor).is_some_and(|s| s.0.additive));
                let pipeline = variant.unwrap_or(&program.pipeline);
                if additive != variant.is_some() {
                    rp.set_pipeline(pipeline);
                    additive = variant.is_some();
                }
                let group = if additive {
                    &part.additive_group
                } else {
                    &part.group
                };
                let dynamic = part
                    .monitor
                    .as_ref()
                    .and_then(|m| m.bind(gpu, &part.uniforms, pipeline, monitor_input));
                if let Some(group) = dynamic.as_ref().or(group.as_ref()) {
                    rp.set_bind_group(0, group, &[]);
                }
                if let Some(quad) = &program.quad {
                    attachments::draw_quad(&mut rp, quad);
                } else {
                    if last != Some(index) {
                        rp.set_vertex_buffer(0, mesh.vertex.slice(..));
                        rp.set_index_buffer(mesh.index.slice(..), g::IndexFormat::Uint32);
                        last = Some(index)
                    }
                    rp.draw_indexed(part.index.clone(), 0, 0..1);
                }
                if monitor_input.is_none() {
                    program.counter.record();
                }
            }
            drop(rp);
            program.surface.finish(encoder, targets);
            batch.clear();
        };
        let draw = |commands: &[Command], encoder: &mut PassEncoder<'_>| -> Result<()> {
            let mut pending = None;
            let mut batch = Vec::<(usize, usize)>::new();
            let mut cursor = iteration::Cursor::watching(&self.cancel);
            while let Some(i) = cursor.next(commands.len(), data, |i| {
                if let Command::Repeat(scope, r) = commands[i] {
                    Some(r.resolve(&script_frame(scope)))
                } else {
                    None
                }
            })? {
                let (id, parts) = match &commands[i] {
                    Command::Repeat(..) => unreachable!(),
                    Command::Clear(scope, reset) => {
                        if !phase.includes(reset.screen()) { continue; }
                        if let Some(id) = pending.take() {
                            flush(id, &mut batch, encoder);
                        }
                        if poses[scope.actor].opacity > 0. {
                            reset.run(encoder, targets, surface, &script_frame(*scope))
                        }
                        continue;
                    }
                    Command::Draw { program, parts } => (*program, parts),
                };
                let program = &self.programs[id];
                if !phase.includes(program.surface.direct()) { continue; }
                if let Some(prev) = pending
                    && (prev != id || program.quad.is_some() || batch.last() >= parts.first())
                {
                    flush(prev, &mut batch, encoder);
                }
                pending = Some(id);
                batch.extend_from_slice(parts);
                let indices = enclosing.unwrap_or(&cursor);
                if indices.active() {
                    for &(mesh, part) in parts {
                        let part = &self.meshes[mesh].parts[part];
                        indices.write(
                            &gpu.fx_context().0,
                            encoder.copies(),
                            &part.uniforms,
                            part.layout,
                        );
                    }
                }
            }
            if let Some(id) = pending {
                flush(id, &mut batch, encoder);
            }
            Ok(())
        };
        for plan in plans() {
            draw(&plan.commands, encoder)?;
        }
        if gpu.style.shadows != crate::render::Shadows::Off
            && gpu.style.ground_opacity > 0.
            && (gpu.style.ground || gpu.style.shadows == crate::render::Shadows::Floor)
        {
            for plan in plans() {
                draw(&plan.ground, encoder)?;
            }
        }
        if gpu.style.edges {
            for plan in plans() {
                draw(&plan.edge, encoder)?;
            }
        }
        if let Some(base) = &self.base && phase != Phase::Inputs {
            base.finish(encoder, targets)
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "material_tests.rs"]
mod material_tests;
